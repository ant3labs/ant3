//! Process-local admission for authorized model calls.

use ant3_plugin_api::{
    CancellationToken,
    model::{
        CapacityAdmission, CapacityWait, CapacityWaitReason, DEFAULT_EXECUTION_SLOTS, FailureKind,
        LiveOutput, ModelBackend, ModelContextLimits, ModelInput, ModelPurpose, ModelReply,
        ModelServiceError, TokenUsage,
    },
    tool::{Error, Result},
};
use crate::model_budget::{BudgetReservation, check_global_budget, record_global_budget, reserve_global_budget};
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
const MAX_RETRY_AFTER_SECONDS: u64 = 300;
const SUCCESSES_TO_INCREASE_LIMIT: usize = 3;

struct Admission {
    slots: usize,
    in_flight: usize,
    next_ticket: u64,
    groups: BTreeMap<String, Queue>,
}

struct Queue {
    override_limit: Option<usize>,
    limit: usize,
    in_flight: usize,
    cooldown_until_ms: i64,
    successes: usize,
    waiting: BTreeMap<u64, (i64, usize)>,
    occupied: usize,
}

impl Queue {
    fn new(slots: usize) -> Self {
        Self {
            override_limit: None,
            limit: slots,
            in_flight: 0,
            cooldown_until_ms: 0,
            successes: 0,
            waiting: BTreeMap::new(),
            occupied: 0,
        }
    }

    fn ceiling(&self, slots: usize) -> usize {
        self.override_limit.unwrap_or(slots).min(slots)
    }

    fn reconfigure(&mut self, previous_slots: usize, slots: usize, override_limit: Option<usize>) {
        let previous = self.ceiling(previous_slots);
        self.override_limit = override_limit;
        let ceiling = self.ceiling(slots);
        if previous != ceiling {
            let at_ceiling = self.limit == previous && self.cooldown_until_ms <= now_ms();
            self.limit = if at_ceiling {
                ceiling
            } else {
                self.limit.min(ceiling)
            };
            self.successes = 0;
        }
    }
}

static ADMISSION: LazyLock<Mutex<Admission>> = LazyLock::new(|| {
    Mutex::new(Admission {
        slots: DEFAULT_EXECUTION_SLOTS,
        in_flight: 0,
        next_ticket: 0,
        groups: BTreeMap::new(),
    })
});
static CHANGED: Notify = Notify::const_new();

/// Update the shared concurrency setting. Active requests finish normally.
pub fn configure_model_slots(slots: usize) {
    let mut state = ADMISSION.lock().unwrap();
    let previous = state.slots;
    state.slots = slots;
    for queue in state.groups.values_mut() {
        queue.reconfigure(previous, slots, queue.override_limit);
    }
    CHANGED.notify_waiters();
}

/// Safe process-local admission snapshot for runtime diagnostics.
pub fn admission_status() -> Value {
    let state = ADMISSION.lock().unwrap();
    let now = now_ms();
    let groups = state
        .groups
        .iter()
        .map(|(group, queue)| {
            let oldest_order = queue.waiting.values().map(|&(order, _)| order).min();
            serde_json::json!({
                "group": group,
                "limit": queue.limit,
                "ceiling": queue.ceiling(state.slots),
                "in_flight": queue.in_flight,
                "waiting": queue.waiting.len(),
                "occupied_slots": queue.occupied,
                "oldest_wait_ms": oldest_order
                    .map(|order| now.saturating_sub(order).max(0))
                    .unwrap_or(0),
                "cooldown_remaining_ms": queue.cooldown_until_ms.saturating_sub(now).max(0),
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "slots": state.slots,
        "in_flight": state.in_flight,
        "groups": groups,
    })
}

/// Apply optional per-service limits under the shared concurrency setting.
pub fn configure_model_capacity(limits: BTreeMap<String, usize>) {
    let mut state = ADMISSION.lock().unwrap();
    let slots = state.slots;
    for group in limits.keys() {
        state
            .groups
            .entry(group.clone())
            .or_insert_with(|| Queue::new(slots));
    }
    for (group, queue) in &mut state.groups {
        queue.reconfigure(slots, slots, limits.get(group).copied());
    }
    CHANGED.notify_waiters();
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
    group: &'a str,
    ticket: u64,
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        let mut state = ADMISSION.lock().unwrap();
        if state
            .groups
            .get_mut(self.group)
            .unwrap()
            .waiting
            .remove(&self.ticket)
            .is_some()
        {
            CHANGED.notify_waiters();
        }
    }
}

struct Permit<'a>(&'a str, usize);

impl Permit<'_> {
    fn observe(&self, result: &mut Result<ModelReply>, group: &str) {
        let mut admission = ADMISSION.lock().unwrap();
        let slots = admission.slots;
        let state = admission.groups.get_mut(self.0).unwrap();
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
                    .min(MAX_RETRY_AFTER_SECONDS)
                    .saturating_mul(1_000);
                let delay = i64::try_from(hinted_ms).unwrap_or(300_000).max(default_ms);
                state.cooldown_until_ms = state.cooldown_until_ms.max(now.saturating_add(delay));
                state.limit = (state.limit / 2).max(1);
                error.details["capacity_group"] = serde_json::json!(group);
                error.details["capacity_cooldown_until_ms"] =
                    serde_json::json!(state.cooldown_until_ms);
            }
            Ok(_) if now >= state.cooldown_until_ms && state.limit < state.ceiling(slots) => {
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
        let mut state = ADMISSION.lock().unwrap();
        state.in_flight -= 1;
        let queue = state.groups.get_mut(self.0).unwrap();
        queue.in_flight -= 1;
        queue.occupied -= self.1;
        CHANGED.notify_waiters();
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

async fn acquire<'a>(
    group: &'a str,
    scope: &str,
    live: &LiveOutput,
    call: ModelCall,
    cancel: &CancellationToken,
    weight: usize,
) -> Result<Permit<'a>> {
    let start = Instant::now();
    let queued_at = call.queued_at_ms.unwrap_or_else(now_ms).min(now_ms());
    let ticket = {
        let mut state = ADMISSION.lock().unwrap();
        let ticket = state.next_ticket;
        state.next_ticket += 1;
        let slots = state.slots;
        state
            .groups
            .entry(group.to_owned())
            .or_insert_with(|| Queue::new(slots))
            .waiting
            .insert(
                ticket,
                (queued_at.saturating_add(priority_offset(call.purpose)), weight),
            );
        ticket
    };
    let _waiter = Waiter { group, ticket };
    CHANGED.notify_waiters();
    loop {
        let changed = CHANGED.notified();
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let now = now_ms();
        let cooldown = {
            let mut state = ADMISSION.lock().unwrap();
            // A cooling service cannot block ready work from another service.
            let next = if state.in_flight < state.slots {
                state
                    .groups
                    .values()
                    .filter(|queue| now >= queue.cooldown_until_ms && queue.limit > 0)
                    .filter_map(|queue| {
                        let (&id, &(order, weight)) = queue.waiting.iter()
                            .min_by_key(|(id, (order, _))| (*order, **id))?;
                        let weight = weight.min(queue.limit);
                        (queue.occupied + weight <= queue.limit).then_some((order, id))
                    })
                    .min()
                    .map(|(_, id)| id)
            } else {
                None
            };
            if next == Some(ticket) {
                state.in_flight += 1;
                let (total_in_flight, total_limit) = (state.in_flight, state.slots);
                let queue = state.groups.get_mut(group).unwrap();
                queue.waiting.remove(&ticket);
                queue.in_flight += 1;
                let weight = weight.min(queue.limit);
                queue.occupied += weight;
                live.record_admission(CapacityAdmission {
                    group: group.to_owned(),
                    scope: scope.to_owned(),
                    purpose: call.purpose,
                    queued_ms: now.saturating_sub(queued_at).max(0) as u64,
                    in_flight: queue.in_flight,
                    limit: queue.limit,
                    total_in_flight,
                    total_limit,
                });
                CHANGED.notify_waiters();
                return Ok(Permit(group, weight));
            }
            let until = state.groups.get(group).unwrap().cooldown_until_ms;
            (until > now).then_some(until)
        };
        let until = cooldown.unwrap_or_else(|| now.saturating_add(QUEUE_RECHECK_MS));
        let delay = Duration::from_millis(until.saturating_sub(now) as u64);
        let inline_left = INLINE_RUN_WAIT.saturating_sub(start.elapsed());
        if call.park_run && (inline_left.is_zero() || cooldown.is_some() && delay >= inline_left) {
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

pub(crate) struct ScheduledModel {
    inner: Arc<dyn ModelBackend>,
    group: Option<String>,
    scope: String,
    call: ModelCall,
    resumed_queue_at: AtomicI64,
}

fn partial_usage(live: &LiveOutput, estimated_input: u64, reply: Option<&TokenUsage>) -> TokenUsage {
    reply.cloned().unwrap_or(TokenUsage {
        input: estimated_input,
        output: live.partial_output_tokens(),
        cached_input: None,
    })
}

struct GlobalUsageDropGuard<'a> {
    live: &'a LiveOutput,
    purpose: ModelPurpose,
    sent_before: u64,
    estimated_input: u64,
    reservation: Option<Box<dyn BudgetReservation>>,
    done: bool,
}

impl GlobalUsageDropGuard<'_> {
    fn commit_usage(&mut self, usage: &TokenUsage) {
        if let Some(reservation) = self.reservation.take() {
            reservation.commit(Some(usage));
        } else {
            record_global_budget(self.purpose, Some(usage));
        }
    }
}

impl Drop for GlobalUsageDropGuard<'_> {
    fn drop(&mut self) {
        if !self.done && self.live.sent_request_count() > self.sent_before {
            let usage = partial_usage(self.live, self.estimated_input, None);
            self.commit_usage(&usage);
        }
    }
}

impl ScheduledModel {
    pub(crate) fn wrap(
        inner: Arc<dyn ModelBackend>,
        scope: &str,
        call: ModelCall,
    ) -> Arc<dyn ModelBackend> {
        let group = inner.capacity_group().map(str::to_owned);
        Arc::new(Self {
            inner,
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
        check_global_budget(purpose, park_run)?;
        let estimated_input = serde_json::to_vec(&input)
            .map(|bytes| u64::try_from(bytes.len().div_ceil(3)).unwrap_or(u64::MAX))
            .unwrap_or(0);
        let queued_at = if park_run {
            self.resumed_queue_at.swap(0, Ordering::Relaxed)
        } else {
            0
        };
        let permit = match self.group.as_deref() {
            Some(group) => Some(
                acquire(
                    group,
                    &self.scope,
                    live,
                    ModelCall {
                        purpose,
                        park_run,
                        queued_at_ms: (queued_at > 0).then_some(queued_at),
                    },
                    &cancel,
                    estimated_input.div_ceil(65_536).clamp(1, 64) as usize,
                )
                .await?,
            ),
            None => None,
        };
        // Atomically check and reserve after queueing: concurrent calls cannot all
        // pass max_requests, and unreleased reservations roll back on drop.
        let reservation = reserve_global_budget(
            purpose,
            estimated_input.min(i64::MAX as u64) as i64,
            park_run,
        )?;
        let sent_before = live.sent_request_count();
        let mut usage_guard = GlobalUsageDropGuard {
            live,
            purpose,
            sent_before,
            estimated_input,
            reservation,
            done: false,
        };
        let request = async {
            if streamed {
                self.inner
                    .complete_streamed(input, live, cancel.clone())
                    .await
            } else {
                self.inner.complete(input, live, cancel.clone()).await
            }
        };
        let first_output_limit = Duration::from_secs(
            (90 + 45 * estimated_input.div_ceil(65_536)).min(300),
        );
        let first_output_timeout = async {
            if !streamed || self.group.is_none() {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(first_output_limit).await;
            if !live.waiting_for_first_output() {
                std::future::pending::<()>().await;
            }
        };
        let mut result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Error::new("cancelled")),
            result = request => result,
            _ = first_output_timeout => Err(Error::new("provider_timeout").explain(
                "Model service did not produce output before the first-output deadline.",
                serde_json::json!({"model_failure": FailureKind::Transport,
                    "phase": "first_output", "timeout_seconds": first_output_limit.as_secs()}),
            )),
        };
        if let (Some(group), Some(permit)) = (self.group.as_deref(), permit) {
            permit.observe(&mut result, group);
        }
        if result.is_ok() || live.sent_request_count() > sent_before {
            let usage = partial_usage(
                live,
                estimated_input,
                result.as_ref().ok().and_then(|reply| reply.usage.as_ref()),
            );
            usage_guard.commit_usage(&usage);
        }
        usage_guard.done = true;
        result
    }
}

#[async_trait::async_trait]
impl ModelBackend for ScheduledModel {
    fn metadata(&self) -> Value {
        self.inner.metadata()
    }
    fn context_limits(&self) -> ModelContextLimits {
        self.inner.context_limits()
    }
    fn capacity_group(&self) -> Option<&str> {
        self.group.as_deref()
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
        check_global_budget(ModelPurpose::Probe, false).map_err(|error| ModelServiceError {
            status: 503,
            code: error.code,
        })?;
        let cancel = CancellationToken::new();
        let call = ModelCall {
            purpose: ModelPurpose::Probe,
            ..Default::default()
        };
        let live = LiveOutput::internal();
        let _permit = match self.group.as_deref() {
            Some(group) => Some(
                tokio::time::timeout(
                    INLINE_RUN_WAIT,
                    acquire(group, &self.scope, &live, call, &cancel, 1),
                )
                .await
                .map_err(|_| ModelServiceError {
                    status: 503,
                    code: CapacityWait::ERROR_CODE.into(),
                })?
                .map_err(|error| ModelServiceError {
                    status: 503,
                    code: error.code,
                })?,
            ),
            None => None,
        };
        let result = self.inner.test_connection().await;
        record_global_budget(ModelPurpose::Probe, None);
        result
    }
}
