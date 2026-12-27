//! Daemon-level generic contribution runtime assembled for built-in manifests.
use crate::builtin_manifests::builtin_registry;
use crate::store::Store;
use ant3_plugin_api::Result as PluginResult;
use ant3_plugin_api::action::ActionHandler;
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
