//! Generic runtime for manifest-declared actions, jobs and event subscriptions.
use crate::ContributionRegistry;
use crate::trigger::CronSchedule;
use ant3_plugin_api::action::{ActionContext, ActionHandler};
use ant3_plugin_api::contribution::JobTrigger;
use ant3_plugin_api::{CancellationToken, Result};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::task::JoinHandle;

const TICK: Duration = Duration::from_millis(250);
const INITIAL_RETRY_MS: i64 = 1_000;
const MAX_RETRY_MS: i64 = 30_000;

pub trait RuntimeHost: Send + Sync {
    fn enabled_plugins(&self) -> std::result::Result<BTreeSet<String>, String>;
    fn events_after(&self, after: i64) -> std::result::Result<Vec<Value>, String>;
    fn latest_event_seq(&self) -> std::result::Result<i64, String>;
    fn event_cursor(
        &self,
        plugin_id: &str,
        subscription: &str,
    ) -> std::result::Result<Option<i64>, String>;
    fn save_event_cursor(
        &self,
        plugin_id: &str,
        subscription: &str,
        seq: i64,
    ) -> std::result::Result<(), String>;
}

struct Inner {
    registry: Arc<ContributionRegistry>,
    host: Arc<dyn RuntimeHost>,
    handlers: RwLock<BTreeMap<(String, String), Arc<dyn ActionHandler>>>,
    sequence: AtomicU64,
}

#[derive(Clone)]
pub struct ContributionRuntime {
    inner: Arc<Inner>,
}

impl ContributionRuntime {
    pub fn new(registry: ContributionRegistry, host: Arc<dyn RuntimeHost>) -> Self {
        Self {
            inner: Arc::new(Inner {
                registry: Arc::new(registry),
                host,
                handlers: RwLock::new(BTreeMap::new()),
                sequence: AtomicU64::new(0),
            }),
        }
    }

    pub fn registry(&self) -> &ContributionRegistry {
        &self.inner.registry
    }

    pub fn host(&self) -> &Arc<dyn RuntimeHost> {
        &self.inner.host
    }

    pub fn register_action(
        &self,
        plugin_id: &str,
        action: &str,
        handler: Arc<dyn ActionHandler>,
    ) -> Result<()> {
        let manifest = self
            .inner
            .registry
            .manifest(plugin_id)
            .ok_or_else(|| "plugin_not_found".to_owned())?;
        let contribution = manifest
            .contributions
            .actions
            .iter()
            .find(|item| item.id == action)
            .ok_or_else(|| "action_not_declared".to_owned())?;
        if contribution
            .permissions
            .iter()
            .any(|permission| !manifest.permissions.contains(permission))
        {
            return Err("action_permission_not_declared".into());
        }
        let mut handlers = self
            .inner
            .handlers
            .write()
            .map_err(|_| "action_registry_locked".to_owned())?;
        let key = (plugin_id.to_owned(), action.to_owned());
        if handlers.contains_key(&key) {
            return Err("duplicate_action_handler".into());
        }
        handlers.insert(key, handler);
        Ok(())
    }

    pub fn has_handler(&self, plugin_id: &str, action: &str) -> bool {
        self.inner
            .handlers
            .read()
            .map(|handlers| handlers.contains_key(&(plugin_id.to_owned(), action.to_owned())))
            .unwrap_or(false)
    }

    pub fn action_ids(&self, plugin_id: &str) -> Vec<String> {
        self.inner
            .handlers
            .read()
            .map(|handlers| {
                handlers
                    .keys()
                    .filter(|(id, _)| id == plugin_id)
                    .map(|(_, action)| action.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    async fn invoke_handler(
        &self,
        plugin_id: &str,
        action: &str,
        job_id: Option<&str>,
        trigger: &str,
        input: Value,
        idempotency_key: &str,
        cancel: CancellationToken,
    ) -> Result<Value> {
        let enabled = self.inner.host.enabled_plugins()?;
        if !enabled.contains(plugin_id) {
            return Err("plugin_disabled".into());
        }
        let manifest = self
            .inner
            .registry
            .manifest(plugin_id)
            .ok_or_else(|| "plugin_not_found".to_owned())?;
        let contribution = manifest
            .contributions
            .actions
            .iter()
            .find(|item| item.id == action)
            .ok_or_else(|| "action_not_declared".to_owned())?;
        if contribution
            .permissions
            .iter()
            .any(|permission| !manifest.permissions.contains(permission))
        {
            return Err("action_permission_denied".into());
        }
        let handler = self
            .inner
            .handlers
            .read()
            .map_err(|_| "action_registry_locked".to_owned())?
            .get(&(plugin_id.to_owned(), action.to_owned()))
            .cloned()
            .ok_or_else(|| "action_handler_missing".to_owned())?;
        let context = ActionContext {
            plugin_id: plugin_id.to_owned(),
            action: action.to_owned(),
            job_id: job_id.map(str::to_owned),
            trigger: trigger.to_owned(),
            idempotency_key: idempotency_key.to_owned(),
            now_ms: now_ms(),
            input,
            cancel,
        };
        handler.call(context).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn invoke(
        &self,
        plugin_id: &str,
        action: &str,
        job_id: Option<&str>,
        trigger: &str,
        input: Value,
        idempotency_key: &str,
        cancel: CancellationToken,
    ) -> Result<Value> {
        self.invoke_handler(
            plugin_id,
            action,
            job_id,
            trigger,
            input,
            idempotency_key,
            cancel,
        )
        .await
    }

    /// Invoke a globally declared action by id. Returns `Ok(None)` when no
    /// enabled plugin contributes the action, and errors only when an enabled
    /// contribution failed.
    pub async fn invoke_action(
        &self,
        action: &str,
        input: Value,
        idempotency_key: &str,
        cancel: CancellationToken,
    ) -> Result<Option<Value>> {
        let Some(plugin_id) = self.inner.registry.action_owner(action).map(str::to_owned) else {
            return Ok(None);
        };
        let enabled = self.inner.host.enabled_plugins()?;
        if !enabled.contains(&plugin_id) {
            return Ok(None);
        }
        self.invoke_handler(
            &plugin_id,
            action,
            None,
            "host",
            input,
            idempotency_key,
            cancel,
        )
        .await
        .map(Some)
    }

    pub fn next_key(&self, prefix: &str) -> String {
        let sequence = self.inner.sequence.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}:{}:{sequence}", now_ms())
    }

    pub async fn run(self, shutdown: CancellationToken) {
        let manifests = self.registry().manifests().to_vec();
        let feeds = feed_specs(&manifests);
        let mut daemons: BTreeMap<(String, String), DaemonState> = BTreeMap::new();
        let mut intervals: BTreeMap<(String, String), IntervalState> = BTreeMap::new();
        let mut calendars: BTreeMap<(String, String), CalendarState> = BTreeMap::new();
        let mut files: BTreeMap<(String, String), FileState> = BTreeMap::new();
        let mut feed_states: BTreeMap<(String, String), FeedState> = BTreeMap::new();
        let mut warned_jobs: BTreeSet<(String, String)> = BTreeSet::new();
        let mut warned_feeds: BTreeSet<(String, String)> = BTreeSet::new();
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = ticker.tick() => {}
            }
            let now = now_ms();
            let enabled = match self.inner.host.enabled_plugins() {
                Ok(enabled) => enabled,
                Err(error) => {
                    eprintln!("Contribution runtime cannot read plugin states: {error}");
                    continue;
                }
            };

            let active_jobs = manifests
                .iter()
                .filter(|manifest| enabled.contains(&manifest.id))
                .flat_map(|manifest| {
                    manifest
                        .contributions
                        .jobs
                        .iter()
                        .map(|job| (manifest.id.clone(), job.id.clone()))
                })
                .collect::<BTreeSet<_>>();
            retain_jobs(
                &active_jobs,
                &mut daemons,
                &mut intervals,
                &mut calendars,
                &mut files,
            );

            for manifest in &manifests {
                if !enabled.contains(&manifest.id) {
                    continue;
                }
                for job in &manifest.contributions.jobs {
                    let key = (manifest.id.clone(), job.id.clone());
                    if !self.has_handler(&manifest.id, &job.action) {
                        if warned_jobs.insert(key.clone()) {
                            eprintln!(
                                "Contribution job {}.{} has no handler for action {}",
                                manifest.id, job.id, job.action
                            );
                        }
                        continue;
                    }
                    warned_jobs.remove(&key);
                    match &job.trigger {
                        JobTrigger::Daemon => {
                            if let Some(state) = daemons.get_mut(&key)
                                && state.task.is_finished()
                                && state.restart_at.is_none()
                            {
                                state.restart_at = Some(now + state.delay_ms);
                                state.delay_ms = (state.delay_ms * 2).min(MAX_RETRY_MS);
                            }
                            if daemons
                                .get(&key)
                                .is_some_and(|state| state.restart_at.is_some_and(|at| now >= at))
                            {
                                daemons.remove(&key);
                            }
                            if let std::collections::btree_map::Entry::Vacant(entry) =
                                daemons.entry(key)
                            {
                                let task = spawn_invoke(
                                    &self,
                                    manifest.id.clone(),
                                    job.action.clone(),
                                    Some(job.id.clone()),
                                    "daemon".into(),
                                    Value::Null,
                                    self.next_key(&format!("{}.{}:daemon", manifest.id, job.id)),
                                );
                                entry.insert(DaemonState {
                                    task,
                                    restart_at: None,
                                    delay_ms: INITIAL_RETRY_MS,
                                });
                            }
                        }
                        JobTrigger::Interval { every_ms } => {
                            let state =
                                intervals
                                    .entry(key.clone())
                                    .or_insert_with(|| IntervalState {
                                        next_due: now,
                                        task: None,
                                    });
                            if state.task.as_ref().is_some_and(|task| task.is_finished()) {
                                state.task = None;
                            }
                            if state.task.is_none() && now >= state.next_due {
                                state.next_due = now + *every_ms;
                                state.task = Some(spawn_invoke(
                                    &self,
                                    manifest.id.clone(),
                                    job.action.clone(),
                                    Some(job.id.clone()),
                                    "interval".into(),
                                    Value::Null,
                                    format!("{}.{}:{now}", manifest.id, job.id),
                                ));
                            }
                        }
                        JobTrigger::Calendar { expression } => {
                            let state = calendars.entry(key.clone()).or_insert_with(|| {
                                CalendarState::new(expression, now, &manifest.id, &job.id)
                            });
                            if state.task.as_ref().is_some_and(|task| task.is_finished()) {
                                state.task = None;
                            }
                            if state.task.is_none() && state.next_due.is_some_and(|at| now >= at) {
                                let next = state
                                    .schedule
                                    .as_ref()
                                    .and_then(|schedule| schedule.next_after(now));
                                state.next_due = next;
                                state.task = Some(spawn_invoke(
                                    &self,
                                    manifest.id.clone(),
                                    job.action.clone(),
                                    Some(job.id.clone()),
                                    "calendar".into(),
                                    Value::Null,
                                    format!("{}.{}:{now}", manifest.id, job.id),
                                ));
                            }
                        }
                        JobTrigger::File { path } => {
                            let Some(path) = path else {
                                continue;
                            };
                            let current = file_version(path);
                            let state = files.entry(key.clone()).or_insert_with(|| FileState {
                                baseline: current.clone(),
                                task: None,
                            });
                            if state.task.as_ref().is_some_and(|task| task.is_finished()) {
                                state.task = None;
                            }
                            if state.task.is_none()
                                && state.baseline.is_some()
                                && state.baseline != current
                            {
                                state.baseline = current;
                                state.task = Some(spawn_invoke(
                                    &self,
                                    manifest.id.clone(),
                                    job.action.clone(),
                                    Some(job.id.clone()),
                                    "file".into(),
                                    serde_json::json!({"path": path}),
                                    format!("{}.{}:{now}", manifest.id, job.id),
                                ));
                            }
                        }
                        JobTrigger::Event { .. } => {}
                    }
                }
            }

            deliver_events(
                &self,
                &feeds,
                &enabled,
                now,
                &mut feed_states,
                &mut warned_feeds,
            )
            .await;
        }

        for (_, state) in daemons {
            state.task.abort();
        }
        for (_, state) in intervals {
            if let Some(task) = state.task {
                task.abort();
            }
        }
        for (_, state) in calendars {
            if let Some(task) = state.task {
                task.abort();
            }
        }
        for (_, state) in files {
            if let Some(task) = state.task {
                task.abort();
            }
        }
    }
}

struct TaskState {
    handle: JoinHandle<()>,
    cancel: CancellationToken,
}

impl TaskState {
    fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    fn abort(self) {
        self.cancel.cancel();
        let mut handle = self.handle;
        tokio::spawn(async move {
            if tokio::time::timeout(Duration::from_secs(2), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        });
    }
}

struct DaemonState {
    task: TaskState,
    restart_at: Option<i64>,
    delay_ms: i64,
}

struct IntervalState {
    next_due: i64,
    task: Option<TaskState>,
}

struct CalendarState {
    schedule: Option<CronSchedule>,
    next_due: Option<i64>,
    task: Option<TaskState>,
}

impl CalendarState {
    fn new(expression: &str, now: i64, plugin_id: &str, job_id: &str) -> Self {
        match CronSchedule::parse(expression) {
            Ok(schedule) => {
                let next_due = schedule.next_after(now);
                Self {
                    schedule: Some(schedule),
                    next_due,
                    task: None,
                }
            }
            Err(error) => {
                eprintln!("Contribution job {plugin_id}.{job_id} has invalid calendar: {error}");
                Self {
                    schedule: None,
                    next_due: None,
                    task: None,
                }
            }
        }
    }
}

struct FileState {
    baseline: Option<String>,
    task: Option<TaskState>,
}

#[derive(Default)]
struct FeedState {
    retry_at: i64,
    delay_ms: i64,
}

fn retain_jobs(
    active: &BTreeSet<(String, String)>,
    daemons: &mut BTreeMap<(String, String), DaemonState>,
    intervals: &mut BTreeMap<(String, String), IntervalState>,
    calendars: &mut BTreeMap<(String, String), CalendarState>,
    files: &mut BTreeMap<(String, String), FileState>,
) {
    let stale = daemons
        .keys()
        .chain(intervals.keys())
        .chain(calendars.keys())
        .chain(files.keys())
        .filter(|key| !active.contains(*key))
        .cloned()
        .collect::<BTreeSet<_>>();
    for key in stale {
        if let Some(state) = daemons.remove(&key) {
            state.task.abort();
        }
        if let Some(state) = intervals.remove(&key)
            && let Some(task) = state.task
        {
            task.abort();
        }
        if let Some(state) = calendars.remove(&key)
            && let Some(task) = state.task
        {
            task.abort();
        }
        if let Some(state) = files.remove(&key)
            && let Some(task) = state.task
        {
            task.abort();
        }
    }
}

fn spawn_invoke(
    runtime: &ContributionRuntime,
    plugin_id: String,
    action: String,
    job_id: Option<String>,
    trigger: String,
    input: Value,
    idempotency_key: String,
) -> TaskState {
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    let runtime = runtime.clone();
    let label = match &job_id {
        Some(job_id) => format!("{plugin_id}.{job_id}"),
        None => format!("{plugin_id}.{action}"),
    };
    let handle = tokio::spawn(async move {
        if let Err(error) = runtime
            .invoke_handler(
                &plugin_id,
                &action,
                job_id.as_deref(),
                &trigger,
                input,
                &idempotency_key,
                task_cancel.clone(),
            )
            .await
            && !task_cancel.is_cancelled()
        {
            eprintln!("Contribution job {label} failed: {error}");
        }
    });
    TaskState { handle, cancel }
}

struct FeedSpec {
    plugin_id: String,
    feed_key: String,
    action: String,
    kinds: Vec<String>,
    filter: Option<Value>,
    job_id: Option<String>,
}

fn feed_specs(manifests: &[ant3_plugin_api::PluginManifest]) -> Vec<FeedSpec> {
    let mut feeds = Vec::new();
    for manifest in manifests {
        for event in &manifest.contributions.events {
            feeds.push(FeedSpec {
                plugin_id: manifest.id.clone(),
                feed_key: format!("event:{}", event.id),
                action: event.action.clone(),
                kinds: event.on.clone(),
                filter: event.filter.clone(),
                job_id: None,
            });
        }
        for job in &manifest.contributions.jobs {
            if let JobTrigger::Event { on } = &job.trigger {
                feeds.push(FeedSpec {
                    plugin_id: manifest.id.clone(),
                    feed_key: format!("job:{}", job.id),
                    action: job.action.clone(),
                    kinds: on.clone(),
                    filter: None,
                    job_id: Some(job.id.clone()),
                });
            }
        }
    }
    feeds
}

#[allow(clippy::too_many_arguments)]
async fn deliver_events(
    runtime: &ContributionRuntime,
    feeds: &[FeedSpec],
    enabled: &BTreeSet<String>,
    now: i64,
    states: &mut BTreeMap<(String, String), FeedState>,
    warned_feeds: &mut BTreeSet<(String, String)>,
) {
    let host = runtime.host().as_ref();
    for feed in feeds {
        let key = (feed.plugin_id.clone(), feed.feed_key.clone());
        if !enabled.contains(&feed.plugin_id) {
            let _ = advance_disabled_cursor(host, &feed.plugin_id, &feed.feed_key);
            continue;
        }
        if !runtime.has_handler(&feed.plugin_id, &feed.action) {
            if warned_feeds.insert(key) {
                eprintln!(
                    "Contribution event {}.{} has no handler for action {}",
                    feed.plugin_id, feed.feed_key, feed.action
                );
            }
            continue;
        }
        warned_feeds.remove(&key);
        let state = states.entry(key).or_default();
        if state.delay_ms == 0 {
            state.delay_ms = INITIAL_RETRY_MS;
        }
        if now < state.retry_at {
            continue;
        }
        let cursor = match host.event_cursor(&feed.plugin_id, &feed.feed_key) {
            Ok(Some(cursor)) => cursor,
            Ok(None) => match host.latest_event_seq() {
                Ok(latest) => {
                    if let Err(error) =
                        host.save_event_cursor(&feed.plugin_id, &feed.feed_key, latest)
                    {
                        eprintln!(
                            "Contribution event cursor save failed for {}.{}: {error}",
                            feed.plugin_id, feed.feed_key
                        );
                        continue;
                    }
                    latest
                }
                Err(error) => {
                    eprintln!(
                        "Contribution event cursor unavailable for {}.{}: {error}",
                        feed.plugin_id, feed.feed_key
                    );
                    continue;
                }
            },
            Err(error) => {
                eprintln!(
                    "Contribution event cursor read failed for {}.{}: {error}",
                    feed.plugin_id, feed.feed_key
                );
                continue;
            }
        };
        let events = match host.events_after(cursor) {
            Ok(events) => events,
            Err(error) => {
                eprintln!(
                    "Contribution event feed failed for {}.{}: {error}",
                    feed.plugin_id, feed.feed_key
                );
                continue;
            }
        };
        let mut last_ok = cursor;
        for event in events {
            let Some(seq) = event["seq"].as_i64() else {
                continue;
            };
            if seq <= last_ok {
                continue;
            }
            if !event_matches(&event, &feed.kinds, feed.filter.as_ref()) {
                last_ok = seq;
                continue;
            }
            let idempotency_key = format!("{}.{}:{seq}", feed.plugin_id, feed.feed_key);
            match runtime
                .invoke_handler(
                    &feed.plugin_id,
                    &feed.action,
                    feed.job_id.as_deref(),
                    &format!("event:{}", feed.feed_key),
                    event,
                    &idempotency_key,
                    CancellationToken::new(),
                )
                .await
            {
                Ok(_) => {
                    last_ok = seq;
                    state.delay_ms = INITIAL_RETRY_MS;
                    state.retry_at = 0;
                }
                Err(error) => {
                    eprintln!(
                        "Contribution event delivery failed for {}.{}: {error}",
                        feed.plugin_id, feed.feed_key
                    );
                    state.retry_at = now + state.delay_ms;
                    state.delay_ms = (state.delay_ms * 2).min(MAX_RETRY_MS);
                    break;
                }
            }
        }
        if last_ok > cursor
            && let Err(error) = host.save_event_cursor(&feed.plugin_id, &feed.feed_key, last_ok)
        {
            eprintln!(
                "Contribution event cursor save failed for {}.{}: {error}",
                feed.plugin_id, feed.feed_key
            );
        }
    }
}

fn advance_disabled_cursor(
    host: &dyn RuntimeHost,
    plugin_id: &str,
    feed_key: &str,
) -> std::result::Result<(), String> {
    let Some(cursor) = host.event_cursor(plugin_id, feed_key)? else {
        return Ok(());
    };
    let latest = host.latest_event_seq()?;
    if latest > cursor {
        host.save_event_cursor(plugin_id, feed_key, latest)?;
    }
    Ok(())
}

fn event_matches(event: &Value, kinds: &[String], filter: Option<&Value>) -> bool {
    let kind = event["kind"].as_str().unwrap_or_default();
    if !kinds
        .iter()
        .any(|candidate| candidate == "*" || candidate == kind)
    {
        return false;
    }
    let Some(filter) = filter.and_then(Value::as_object) else {
        return true;
    };
    filter.iter().all(|(path, expected)| {
        path.split('.')
            .try_fold(event, |current, key| current.get(key))
            .is_some_and(|actual| actual == expected)
    })
}

fn file_version(path: &str) -> Option<String> {
    let path = std::path::Path::new(path);
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}:{}", meta.len(), modified.as_nanos()))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default()
}
