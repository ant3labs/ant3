//! Process-local admission for authorized model calls.

use ant3_plugin_api::{
    CancellationToken,
    model::{
        CapacityAdmission, CapacityWait, CapacityWaitReason, ContextBudget,
        DEFAULT_MODEL_CONCURRENCY, FailureKind, LiveOutput, ModelBackend, ModelInput, ModelPurpose,
        ModelReply, ModelServiceError,
    },
    tool::{Error, Result},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Notify;

/// Native Runs can persist waits after this much time in the local queue.
const INLINE_RUN_WAIT: Duration = Duration::from_secs(5);
const QUEUE_RECHECK_MS: i64 = 5_000;
const SUCCESSES_TO_INCREASE_LIMIT: usize = 3;

struct Queue {
    state: Mutex<State>,
    changed: Notify,
}

struct State {
    configured: usize,
    limit: usize,
    in_flight: usize,
    cooldown_until_ms: i64,
    successes: usize,
    next_ticket: u64,
    waiting: BTreeMap<u64, i64>,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                configured: DEFAULT_MODEL_CONCURRENCY,
                limit: DEFAULT_MODEL_CONCURRENCY,
                in_flight: 0,
                cooldown_until_ms: 0,
                successes: 0,
                next_ticket: 0,
                waiting: BTreeMap::new(),
            }),
            changed: Notify::new(),
        }
    }
}

static QUEUES: LazyLock<Mutex<BTreeMap<String, Arc<Queue>>>> = LazyLock::new(Mutex::default);

fn queue_for(group: &str) -> Arc<Queue> {
    QUEUES
        .lock()
        .unwrap()
        .entry(group.into())
        .or_default()
        .clone()
}

/// Apply the complete model service configuration. Existing permits finish
/// normally. Updated limits apply to the next admission on the same queue.
pub fn configure_model_capacity(limits: BTreeMap<String, usize>) {
    let mut queues = QUEUES.lock().unwrap();
    for group in limits.keys() {
        queues.entry(group.clone()).or_default();
    }
    for (group, queue) in queues.iter() {
        let limit = limits
            .get(group)
            .copied()
            .unwrap_or(DEFAULT_MODEL_CONCURRENCY);
        let mut state = queue.state.lock().unwrap();
        if state.configured != limit {
            let was_at_configured_limit =
                state.limit == state.configured && state.cooldown_until_ms <= now_ms();
            state.configured = limit;
            state.limit = if was_at_configured_limit {
                limit
            } else {
                state.limit.min(limit)
            };
            state.successes = 0;
            queue.changed.notify_waiters();
        }
    }
}

/// The caller supplies the purpose and opts into parking only if it can
/// checkpoint and subsequently re-claim the same Run.
#[derive(Clone, Copy, Default)]
pub struct ModelCall {
    pub purpose: ModelPurpose,
    pub park_run: bool,
    pub queued_at_ms: Option<i64>,
}

struct Waiter<'a> {
    queue: &'a Queue,
    ticket: u64,
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        if self
            .queue
            .state
            .lock()
            .unwrap()
            .waiting
            .remove(&self.ticket)
            .is_some()
        {
            self.queue.changed.notify_waiters();
        }
    }
}

struct Permit<'a>(&'a Queue);

impl Permit<'_> {
    fn observe(&self, result: &mut Result<ModelReply>, group: &str) {
        let mut state = self.0.state.lock().unwrap();
        let now = now_ms();
        match result {
            Err(error) => {
                state.successes = 0;
                let default_ms = match FailureKind::from_error(error) {
                    Some(FailureKind::Capacity) => 5_000,
                    Some(FailureKind::RateLimit) => 10_000,
                    _ => return,
                };
                let hinted_ms = error.details["retry_after_seconds"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_mul(1_000);
                let delay = i64::try_from(hinted_ms).unwrap_or(i64::MAX).max(default_ms);
                state.cooldown_until_ms = state.cooldown_until_ms.max(now.saturating_add(delay));
                state.limit = (state.limit / 2).max(1);
                error.details["capacity_group"] = serde_json::json!(group);
                error.details["capacity_cooldown_until_ms"] =
                    serde_json::json!(state.cooldown_until_ms);
            }
            Ok(_) if now >= state.cooldown_until_ms && state.limit < state.configured => {
                state.successes += 1;
                if state.successes == SUCCESSES_TO_INCREASE_LIMIT {
                    state.limit += 1;
                    state.successes = 0;
                }
            }
            _ => {}
        }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().in_flight -= 1;
        self.0.changed.notify_waiters();
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}

fn priority_offset(purpose: ModelPurpose) -> i64 {
    match purpose {
        ModelPurpose::Summary => 0,
        ModelPurpose::Execution | ModelPurpose::Routing | ModelPurpose::Compaction => 2_000,
        ModelPurpose::Title | ModelPurpose::Learning | ModelPurpose::Probe => 10_000,
    }
}

impl Queue {
    async fn acquire<'a>(
        &'a self,
        group: &str,
        scope: &str,
        live: &LiveOutput,
        call: ModelCall,
        cancel: &CancellationToken,
    ) -> Result<Permit<'a>> {
        let start = Instant::now();
        let queued_at = call.queued_at_ms.unwrap_or_else(now_ms).min(now_ms());
        let ticket = {
            let mut state = self.state.lock().unwrap();
            let ticket = state.next_ticket;
            state.next_ticket += 1;
            state.waiting.insert(
                ticket,
                queued_at.saturating_add(priority_offset(call.purpose)),
            );
            ticket
        };
        let _waiter = Waiter {
            queue: self,
            ticket,
        };
        self.changed.notify_waiters();
        loop {
            let changed = self.changed.notified();
            if cancel.is_cancelled() {
                return Err(Error::new("cancelled"));
            }
            let now = now_ms();
            let cooldown = {
                let mut state = self.state.lock().unwrap();
                if now >= state.cooldown_until_ms
                    && state.in_flight < state.limit
                    && state
                        .waiting
                        .iter()
                        .min_by_key(|(_, order)| *order)
                        .map(|(&id, _)| id)
                        == Some(ticket)
                {
                    state.waiting.remove(&ticket);
                    state.in_flight += 1;
                    live.record_admission(CapacityAdmission {
                        group: group.to_owned(),
                        scope: scope.to_owned(),
                        purpose: call.purpose,
                        queued_ms: now.saturating_sub(queued_at).max(0) as u64,
                        in_flight: state.in_flight,
                        limit: state.limit,
                    });
                    self.changed.notify_waiters();
                    return Ok(Permit(self));
                }
                (state.cooldown_until_ms > now).then_some(state.cooldown_until_ms)
            };
            let until = cooldown.unwrap_or_else(|| now.saturating_add(QUEUE_RECHECK_MS));
            let delay = Duration::from_millis(until.saturating_sub(now) as u64);
            let inline_left = INLINE_RUN_WAIT.saturating_sub(start.elapsed());
            if call.park_run
                && (inline_left.is_zero() || cooldown.is_some() && delay >= inline_left)
            {
                return Err(CapacityWait {
                    group: group.to_owned(),
                    queued_at_ms: queued_at,
                    wake_at_ms: until,
                    reason: if cooldown.is_some() {
                        CapacityWaitReason::Cooldown
                    } else {
                        CapacityWaitReason::Queue
                    },
                }
                .into_error());
            }
            let sleep = if call.park_run {
                delay.min(inline_left)
            } else {
                delay.min(INLINE_RUN_WAIT)
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(Error::new("cancelled")),
                _ = changed => {},
                _ = tokio::time::sleep(sleep) => {},
            }
        }
    }
}

pub(crate) struct ScheduledModel {
    inner: Arc<dyn ModelBackend>,
    queue: Arc<Queue>,
    group: String,
    scope: String,
    call: ModelCall,
    resumed_queue_at: AtomicI64,
}

impl ScheduledModel {
    pub(crate) fn wrap(
        inner: Arc<dyn ModelBackend>,
        scope: &str,
        call: ModelCall,
    ) -> Arc<dyn ModelBackend> {
        let Some(group) = inner.capacity_group().map(str::to_owned) else {
            return inner;
        };
        Arc::new(Self {
            inner,
            queue: queue_for(&group),
            group,
            scope: scope.into(),
            call,
            resumed_queue_at: AtomicI64::new(call.queued_at_ms.unwrap_or_default()),
        })
    }

    async fn invoke(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
        streamed: bool,
    ) -> Result<ModelReply> {
        let purpose = live.purpose().unwrap_or(self.call.purpose);
        let park_run = self.call.park_run
            && !matches!(
                purpose,
                ModelPurpose::Title | ModelPurpose::Learning | ModelPurpose::Probe
            );
        let queued_at = if park_run {
            self.resumed_queue_at.swap(0, Ordering::Relaxed)
        } else {
            0
        };
        let permit = self
            .queue
            .acquire(
                &self.group,
                &self.scope,
                live,
                ModelCall {
                    purpose,
                    park_run,
                    queued_at_ms: (queued_at > 0).then_some(queued_at),
                },
                &cancel,
            )
            .await?;
        let request = async {
            if streamed {
                self.inner
                    .complete_streamed(input, live, cancel.clone())
                    .await
            } else {
                self.inner.complete(input, live, cancel.clone()).await
            }
        };
        let mut result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Error::new("cancelled")),
            result = request => result,
        };
        permit.observe(&mut result, &self.group);
        result
    }
}

#[async_trait::async_trait]
impl ModelBackend for ScheduledModel {
    fn metadata(&self) -> Value {
        self.inner.metadata()
    }
    fn context_budget(&self) -> ContextBudget {
        self.inner.context_budget()
    }
    fn capacity_group(&self) -> Option<&str> {
        Some(&self.group)
    }
    async fn complete(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        self.invoke(input, live, cancel, false).await
    }
    async fn complete_streamed(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        self.invoke(input, live, cancel, true).await
    }
    async fn discover_models(&self) -> std::result::Result<Vec<String>, ModelServiceError> {
        self.inner.discover_models().await
    }
    async fn test_connection(&self) -> std::result::Result<(), ModelServiceError> {
        let cancel = CancellationToken::new();
        let call = ModelCall {
            purpose: ModelPurpose::Probe,
            ..Default::default()
        };
        let live = LiveOutput::internal();
        let _permit = tokio::time::timeout(
            INLINE_RUN_WAIT,
            self.queue
                .acquire(&self.group, &self.scope, &live, call, &cancel),
        )
        .await
        .map_err(|_| ModelServiceError {
            status: 503,
            code: CapacityWait::ERROR_CODE.into(),
        })?
        .map_err(|error| ModelServiceError {
            status: 503,
            code: error.code,
        })?;
        self.inner.test_connection().await
    }
}
