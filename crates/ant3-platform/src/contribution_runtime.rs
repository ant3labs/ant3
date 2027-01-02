//! Daemon-level generic contribution runtime assembled for built-in manifests.
use crate::builtin_manifests::builtin_registry;
use crate::store::Store;
use ant3_plugin_api::Result as PluginResult;
use ant3_plugin_api::action::{ActionContext, ActionHandler};
use ant3_plugin_host::{ContributionRuntime, RuntimeHost};
use ant3_storage::error::{PResult, fault};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

struct HostRuntime {
    store: Store,
}

impl RuntimeHost for HostRuntime {
    fn enabled_plugins(&self) -> Result<BTreeSet<String>, String> {
        self.store
            .builtin_plugin_states()
            .map(|states| {
                states
                    .into_iter()
                    .filter_map(|(id, enabled)| enabled.then_some(id))
                    .collect()
            })
            .map_err(|error| error.1)
    }

    fn events_after(&self, after: i64) -> Result<Vec<Value>, String> {
        self.store
            .database()
            .events_after(after)
            .map_err(|error| error.1)
    }

    fn latest_event_seq(&self) -> Result<i64, String> {
        self.store
            .database()
            .latest_event_seq()
            .map_err(|error| error.1)
    }

    fn event_cursor(&self, plugin_id: &str, subscription: &str) -> Result<Option<i64>, String> {
        self.store
            .database()
            .contribution_event_cursor(plugin_id, subscription)
            .map_err(|error| error.1)
    }

    fn save_event_cursor(
        &self,
        plugin_id: &str,
        subscription: &str,
        seq: i64,
    ) -> Result<(), String> {
        self.store
            .database()
            .save_contribution_event_cursor(plugin_id, subscription, seq, ant3_storage::now())
            .map_err(|error| error.1)
    }
}

struct StoreScheduleRuntime {
    store: Store,
}

impl ant3_automation::runtime::ScheduleRuntime for StoreScheduleRuntime {
    fn release_due(&self, at: i64) -> PluginResult<usize> {
        let Some(_operation) = self.store.begin_core_operation().map_err(|error| error.1)? else {
            return Ok(0);
        };
        self.store
            .release_due_board_tasks(at)
            .map_err(|error| error.1)
    }
}

struct MemoryLearningAction {
    store: Store,
}

#[async_trait::async_trait]
impl ActionHandler for MemoryLearningAction {
    async fn call(&self, context: ActionContext) -> PluginResult<Value> {
        loop {
            if context.cancel.is_cancelled() {
                self.store.memory_learning.clear();
                return Ok(serde_json::json!({"stopped": true}));
            }
            let notified = self.store.memory_learning.notified();
            if let Some(job) = self.store.memory_learning.pop() {
                let host = crate::worker_runtime::Host::new(Arc::new(self.store.clone()));
                ant3_worker::learning::run(host, job, context.cancel.clone()).await;
                continue;
            }
            tokio::select! {
                _ = context.cancel.cancelled() => {
                    self.store.memory_learning.clear();
                    return Ok(serde_json::json!({"stopped": true}));
                }
                _ = notified => {}
            }
        }
    }
}

struct KnowledgeIndexAction {
    store: Store,
}

#[async_trait::async_trait]
impl ActionHandler for KnowledgeIndexAction {
    async fn call(&self, context: ActionContext) -> PluginResult<Value> {
        self.store.recover_colony_scans().map_err(|error| error.1)?;
        loop {
            if context.cancel.is_cancelled() {
                break;
            }
            if let Some(job) = self.store.take_colony_scan().map_err(|error| error.1)? {
                let root = job.root.clone();
                let known = self
                    .store
                    .colony_folder_known_files(&job.id)
                    .unwrap_or_default();
                let result =
                    ant3_worker::colony_index::scan_colony_folder(&root, known, &context.cancel)
                        .await
                        .map_err(|error| match error.1.as_str() {
                            "colony_folder_timeout" => "colony_scan_timeout",
                            "colony_folder_permission_denied" => "colony_folder_permission_denied",
                            _ => "colony_folder_unavailable",
                        });
                if context.cancel.is_cancelled() {
                    break;
                }
                if let Err(error) = self.store.finish_colony_scan(job, result) {
                    eprintln!("colony index writer: {error}");
                }
                continue;
            }
            tokio::select! {
                _ = context.cancel.cancelled() => break,
                _ = tokio::time::sleep(std::time::Duration::from_millis(400)) => {}
            }
        }
        Ok(serde_json::json!({"stopped": true}))
    }
}

struct KnowledgeHarvestAction {
    store: Store,
}

#[async_trait::async_trait]
impl ActionHandler for KnowledgeHarvestAction {
    async fn call(&self, context: ActionContext) -> PluginResult<Value> {
        if context.input["data"]["state"].as_str() != Some("passed") {
            return Ok(serde_json::json!({"skipped": true}));
        }
        let audit = context.input["data"]["id"]
            .as_str()
            .ok_or_else(|| "invalid_audit_event".to_owned())?;
        let job = self
            .store
            .database()
            .audit_detail(audit)
            .map_err(|error| error.1)?;
        self.store
            .harvest_knowledge(&job)
            .map_err(|error| error.1)?;
        Ok(serde_json::json!({"harvested": true}))
    }
}

/// Build the generic contribution runtime and register the built-in actions
/// owned by Platform-backed plugins.
pub fn build(store: &Store) -> PResult<ContributionRuntime> {
    let runtime = ContributionRuntime::new(
        builtin_registry()?.clone(),
        Arc::new(HostRuntime {
            store: store.clone(),
        }),
    );
    let schedule = Arc::new(StoreScheduleRuntime {
        store: store.clone(),
    });
    register(
        &runtime,
        "ant3-automation",
        "schedule.tick",
        ant3_automation::runtime::schedule_tick_handler(schedule),
    )?;
    register(
        &runtime,
        "ant3-automation",
        "schedule.parse_message",
        ant3_automation::runtime::schedule_parse_message_handler(),
    )?;
    register(
        &runtime,
        "ant3-memory",
        "memory.learn",
        Arc::new(MemoryLearningAction {
            store: store.clone(),
        }),
    )?;
    register(
        &runtime,
        "ant3-knowledge",
        "knowledge.index_scan",
        Arc::new(KnowledgeIndexAction {
            store: store.clone(),
        }),
    )?;
    register(
        &runtime,
        "ant3-knowledge",
        "knowledge.harvest_event",
        Arc::new(KnowledgeHarvestAction {
            store: store.clone(),
        }),
    )?;
    let snippets = store.plugin_domain_access(ant3_snippets::PLUGIN_ID);
    for (action, handler) in ant3_snippets::action_handlers(snippets) {
        register(
            &runtime,
            ant3_snippets::PLUGIN_ID,
            action,
            handler,
        )?;
    }
    Ok(runtime)
}

fn register(
    runtime: &ContributionRuntime,
    plugin_id: &str,
    action: &str,
    handler: Arc<dyn ActionHandler>,
) -> PResult<()> {
    runtime
        .register_action(plugin_id, action, handler)
        .map_err(|error| fault(500, &error))
}
