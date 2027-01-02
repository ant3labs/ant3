//! Operator-tunable runtime mechanics, persisted in the settings table.
//!
//! Values are read on every use so a change applies to the next sweep, deposit
//! or settlement without a restart. Defaults honour the legacy environment
//! switches (`ANT3_SELF_SELECT`, `ANT3_BOARD_EXPLORATION`) on first boot; once
//! saved, the stored value wins.
use crate::core_host::algorithms::division::{POOR_PRESET_FAILURES, SELF_SELECT_POOL_DEFAULT};
use crate::core_host::energy::{
    ENERGY_ACCEPT_REFUND, ENERGY_COMPLETE_REFUND, ENERGY_DEFAULT, ENERGY_UNKNOWN_COST,
};
use crate::core_host::roles::AntKind;
use crate::core_host::traces::{PERCEPTION_THRESHOLD, TRACE_HALF_LIFE_MS, TRACE_MAX_STRENGTH};
use crate::store::Store;
use ant3_plugin_api::identity::valid_name;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

impl Store {
    /// Stable per workshop database. Never derive routing hints from user text or paths.
    pub fn prompt_cache_namespace(&self) -> PResult<String> {
        self.ensure_prompt_cache_namespace()
    }
}

pub mod tuning;
pub use crate::core_host::roles::AntPermissions;
pub use ant3_plugin_api::permissions::ExecutionPermissions;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub core_enabled: bool,
    pub collaboration: bool,
    pub review_level: crate::core_host::collaboration::ReviewLevel,
    pub collaboration_preferences: crate::core_host::collaboration::Preferences,
    pub default_work_ant: String,
    pub concurrency: ConcurrencySettings,
    pub traces: TraceSettings,
    pub self_select: SelfSelectSettings,
    pub energy: EnergySettings,
    pub acp_default_models: BTreeMap<String, String>,
    pub ant_permissions: AntPermissions,
    pub context: ant3_plugin_api::model::ContextSettings,
    pub budgets: ant3_plugin_api::model::RunBudgetSettings,
    pub global_budget: ant3_plugin_api::model::GlobalBudgetSettings,
    pub retention: RetentionSettings,
    pub keep_awake: bool,
    pub workshop_preset: String,
}

impl Default for Settings {
    fn default() -> Self {
        let rights = ExecutionPermissions {
            mode: Some(ant3_plugin_api::permissions::ApprovalMode::FullAccess),
            ..ExecutionPermissions::default()
        };
        Self {
            core_enabled: true,
            collaboration: true,
            review_level: Default::default(),
            collaboration_preferences: Default::default(),
            default_work_ant: AntKind::Worker.preset().0.into(),
            concurrency: ConcurrencySettings::default(),
            traces: TraceSettings::default(),
            self_select: SelfSelectSettings::default(),
            energy: EnergySettings::default(),
            acp_default_models: BTreeMap::new(),
            ant_permissions: AntPermissions {
                queen: rights,
                worker: rights,
                soldier: rights,
            },
            context: ant3_plugin_api::model::ContextSettings::default(),
            budgets: ant3_plugin_api::model::RunBudgetSettings::default(),
            global_budget: ant3_plugin_api::model::GlobalBudgetSettings::default(),
            retention: RetentionSettings::default(),
            keep_awake: true,
            workshop_preset: "balanced".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionSettings {
    /// Days to retain terminal-run `execution.text_delta` fragments. Zero keeps all.
    pub stream_event_days: i64,
    /// Days to retain sessions of terminated instances. Zero keeps all.
    pub terminal_session_days: i64,
    /// Database size warning threshold in bytes. Zero disables the flag.
    pub database_warn_bytes: i64,
    /// Number of online database backups to keep. Zero keeps all backups.
    pub backup_keep: i64,
}

impl Default for RetentionSettings {
    fn default() -> Self {
        Self {
            stream_event_days: 0,
            terminal_session_days: 0,
            database_warn_bytes: 1024 * 1024 * 1024,
            backup_keep: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TraceSettings {
    pub half_life_minutes: i64,
    pub max_strength: f64,
    pub perception_threshold: f64,
    pub exploration: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SelfSelectSettings {
    pub enabled: bool,
    pub pool_max: i64,
    pub poor_failures: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConcurrencySettings {
    pub max_concurrent_runs: i64,
    pub max_agents_per_root: Option<i64>,
}

impl Default for ConcurrencySettings {
    fn default() -> Self {
        Self {
            max_concurrent_runs: crate::core_host::limits::DEFAULT_MAX_CONCURRENT_RUNS as i64,
            max_agents_per_root: None,
        }
    }
}

impl ConcurrencySettings {
    pub fn effective_max_agents_per_root(&self) -> i64 {
        self.max_agents_per_root
            .unwrap_or(self.max_concurrent_runs)
            .min(self.max_concurrent_runs)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnergySettings {
    pub default_budget: i64,
    pub unknown_cost: i64,
    pub complete_refund: i64,
    pub accept_refund: i64,
}

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

impl Default for TraceSettings {
    fn default() -> Self {
        Self {
            half_life_minutes: TRACE_HALF_LIFE_MS / 60_000,
            max_strength: TRACE_MAX_STRENGTH,
            perception_threshold: PERCEPTION_THRESHOLD,
            exploration: env_on("ANT3_BOARD_EXPLORATION"),
        }
    }
}
impl Default for SelfSelectSettings {
    fn default() -> Self {
        Self {
            enabled: env_on("ANT3_SELF_SELECT"),
            pool_max: SELF_SELECT_POOL_DEFAULT as i64,
            poor_failures: POOR_PRESET_FAILURES as i64,
        }
    }
}
impl Default for EnergySettings {
    fn default() -> Self {
        Self {
            default_budget: ENERGY_DEFAULT,
            unknown_cost: ENERGY_UNKNOWN_COST,
            complete_refund: ENERGY_COMPLETE_REFUND,
            accept_refund: ENERGY_ACCEPT_REFUND,
        }
    }
}

impl TraceSettings {
    pub fn half_life_ms(&self) -> i64 {
        self.half_life_minutes * 60_000
    }
}

impl Settings {
    fn effective_permissions_from_values(
        &self,
        values: &[String],
        kind: AntKind,
    ) -> PResult<ExecutionPermissions> {
        let mut rights = self.ant_permissions.for_kind(kind);
        for body in values {
            let ceiling: AntPermissions = serde_json::from_str(body)?;
            rights = rights.intersect(ceiling.for_kind(kind));
        }
        Ok(rights)
    }

    pub(crate) fn effective_permissions_from_storage(
        &self,
        database: &ant3_storage::Database,
        kind: AntKind,
    ) -> PResult<ExecutionPermissions> {
        self.effective_permissions_from_values(&database.workshop_ceiling_values()?, kind)
    }

    pub(crate) fn default_work_kind(&self) -> PResult<AntKind> {
        AntKind::ALL
            .into_iter()
            .find(|kind| kind.preset().0 == self.default_work_ant)
            .ok_or_else(|| fault(400, "invalid_default_work_ant"))
    }

    pub(crate) const SHARED: &'static [&'static str] = &[
        "review_level",
        "collaboration",
        "collaboration_preferences",
        "default_work_ant",
        "traces",
        "self_select",
        "energy",
    ];

    pub(crate) fn from_rows(rows: &[(String, String)]) -> PResult<Self> {
        let mut settings = Self::default();
        for (key, body) in rows {
            match key.as_str() {
                "core_enabled" => settings.core_enabled = serde_json::from_str(body)?,
                "review_level" => settings.review_level = serde_json::from_str(body)?,
                "collaboration" => settings.collaboration = serde_json::from_str(body)?,
                "collaboration_preferences" => {
                    settings.collaboration_preferences = serde_json::from_str(body)?
                }
                "default_work_ant" => settings.default_work_ant = serde_json::from_str(body)?,
                "concurrency" => settings.concurrency = serde_json::from_str(body)?,
                "traces" => settings.traces = serde_json::from_str(body)?,
                "self_select" => settings.self_select = serde_json::from_str(body)?,
                "energy" => settings.energy = serde_json::from_str(body)?,
                "acp_default_models" => settings.acp_default_models = serde_json::from_str(body)?,
                "ant_permissions" => settings.ant_permissions = serde_json::from_str(body)?,
                "context" => settings.context = serde_json::from_str(body)?,
                "budgets" => settings.budgets = serde_json::from_str(body)?,
                "global_budget" => settings.global_budget = serde_json::from_str(body)?,
                "retention" => settings.retention = serde_json::from_str(body)?,
                "keep_awake" => settings.keep_awake = serde_json::from_str(body)?,
                "workshop_preset" => settings.workshop_preset = serde_json::from_str(body)?,
                _ => {}
            }
        }
        settings.ant_permissions = settings.ant_permissions.resolved();
        settings.validate()?;
        Ok(settings)
    }
    pub(crate) fn storage_rows(&self) -> PResult<Vec<(String, String)>> {
        self.validate()?;
        Ok([
            ("review_level", json!(self.review_level)),
            ("collaboration", json!(self.collaboration)),
            (
                "collaboration_preferences",
                json!(self.collaboration_preferences),
            ),
            ("default_work_ant", json!(self.default_work_ant)),
            ("concurrency", serde_json::to_value(&self.concurrency)?),
            ("traces", serde_json::to_value(&self.traces)?),
            ("self_select", serde_json::to_value(&self.self_select)?),
            ("energy", serde_json::to_value(&self.energy)?),
            (
                "ant_permissions",
                serde_json::to_value(self.ant_permissions)?,
            ),
            (
                "acp_default_models",
                serde_json::to_value(&self.acp_default_models)?,
            ),
            ("context", serde_json::to_value(&self.context)?),
            ("budgets", serde_json::to_value(&self.budgets)?),
            ("global_budget", serde_json::to_value(&self.global_budget)?),
            ("retention", serde_json::to_value(&self.retention)?),
            ("keep_awake", json!(self.keep_awake)),
            ("workshop_preset", json!(self.workshop_preset)),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_string()))
        .collect())
    }
    pub(crate) fn merged(base: &Self, patch: &Value) -> PResult<Self> {
        let mut current = serde_json::to_value(base)?;
        merge(&mut current, patch);
        let mut next: Self =
            serde_json::from_value(current).map_err(|_| fault(400, "invalid_settings"))?;
        next.ant_permissions = next.ant_permissions.resolved();
        Ok(next)
    }
    pub fn validate(&self) -> PResult<()> {
        self.default_work_kind()?;
        if !matches!(
            self.workshop_preset.as_str(),
            "balanced" | "visual" | "brainstorm" | "fast"
        ) {
            return Err(fault(400, "invalid_workshop_preset"));
        }
        self.context
            .validate()
            .map_err(|_| fault(400, "invalid_context_settings"))?;
        if !self.budgets.validate() {
            return Err(fault(400, "invalid_budget_settings"));
        }
        if !self.global_budget.validate() {
            return Err(fault(400, "invalid_global_budget_settings"));
        }
        self.collaboration_preferences.validate()?;
        if self.acp_default_models.iter().any(|(executor, model)| {
            !valid_name(executor)
                || model.trim().is_empty()
                || model.len() > 512
                || model.chars().any(char::is_control)
        }) {
            return Err(fault(400, "invalid_acp_default_model"));
        }
        let t = &self.traces;
        if !(1..=crate::core_host::limits::TRACE_MAX_HALF_LIFE_MINUTES)
            .contains(&t.half_life_minutes)
            || !(1.0..=crate::core_host::limits::TRACE_STRENGTH_CONFIG_MAX)
                .contains(&t.max_strength)
            || !(0.0..=t.max_strength).contains(&t.perception_threshold)
        {
            return Err(fault(400, "invalid_settings"));
        }
        let s = &self.self_select;
        if !(1..=crate::core_host::limits::SELF_SELECT_POOL_MAX as i64).contains(&s.pool_max)
            || !(1..=100).contains(&s.poor_failures)
        {
            return Err(fault(400, "invalid_settings"));
        }
        let c = &self.concurrency;
        if !(1..=crate::core_host::limits::MAX_CONCURRENT_RUNS as i64)
            .contains(&c.max_concurrent_runs)
            || c.max_agents_per_root.is_some_and(|limit| {
                !(1..=crate::core_host::limits::MAX_CONCURRENT_RUNS as i64).contains(&limit)
            })
        {
            return Err(fault(400, "invalid_settings"));
        }
        let e = &self.energy;
        if !(1..=crate::core_host::energy::ENERGY_MAX).contains(&e.default_budget)
            || !(0..=crate::core_host::limits::ENERGY_ADJUSTMENT_MAX).contains(&e.unknown_cost)
            || !(0..=crate::core_host::limits::ENERGY_ADJUSTMENT_MAX).contains(&e.complete_refund)
            || !(0..=crate::core_host::limits::ENERGY_ADJUSTMENT_MAX).contains(&e.accept_refund)
        {
            return Err(fault(400, "invalid_settings"));
        }
        let r = &self.retention;
        if !(0..=3650).contains(&r.stream_event_days)
            || !(0..=3650).contains(&r.terminal_session_days)
            || !(0..=1_000_000_000_000).contains(&r.database_warn_bytes)
            || !(0..=1000).contains(&r.backup_keep)
        {
            return Err(fault(400, "invalid_settings"));
        }
        Ok(())
    }
    pub fn to_json(&self) -> Value {
        json!({
            "core_enabled": self.core_enabled,
            "collaboration": self.collaboration,
            "review_level": self.review_level,
            "collaboration_preferences": self.collaboration_preferences,
            "default_work_ant": self.default_work_ant,
            "concurrency": self.concurrency,
            "traces": self.traces,
            "self_select": self.self_select,
            "energy": self.energy,
            "acp_default_models": self.acp_default_models,
            "ant_permissions": self.ant_permissions,
            "context": self.context,
            "budgets": self.budgets,
            "global_budget": self.global_budget,
            "retention": self.retention,
            "keep_awake": self.keep_awake,
            "workshop_preset": self.workshop_preset,
        })
    }
}

fn merge(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(target), Value::Object(patch)) => {
            for (key, value) in patch {
                match target.get_mut(key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (target, patch) => {
            *target = patch.clone();
        }
    }
}

impl Store {
    /// Execute under the intersection of member ceilings. Do not write these
    /// effective grants back to local configuration, even while a peer is offline.
    pub fn workshop_permissions(&self, kind: AntKind) -> PResult<ExecutionPermissions> {
        let settings = Settings::from_rows(&self.database().settings_rows()?)?;
        settings
            .effective_permissions_from_values(&self.database().workshop_ceiling_values()?, kind)
    }

    pub fn settings_config(&self) -> PResult<Settings> {
        Settings::from_rows(&self.database().settings_rows()?)
    }
    pub fn max_concurrent_runs(&self) -> PResult<usize> {
        Ok(self.settings_config()?.concurrency.max_concurrent_runs as usize)
    }
    pub fn max_agents_per_root(&self) -> PResult<usize> {
        Ok(self
            .settings_config()?
            .concurrency
            .effective_max_agents_per_root() as usize)
    }
    pub fn settings(&self) -> PResult<Value> {
        Ok(self.settings_config()?.to_json())
    }

    pub fn colony_settings_view(&self, mut value: Value) -> PResult<Value> {
        let concurrency: ConcurrencySettings =
            serde_json::from_value(value["concurrency"].clone())?;
        let models = self.model_services()?;
        let services = self
            .effective_model_services(&models)
            .into_iter()
            .map(|service| {
                json!({
                    "id": service["id"],
                    "name": service["name"],
                    "group": service["capacity"]["group"],
                    "max_concurrent": service["capacity"]["max_concurrent"],
                })
            })
            .collect::<Vec<_>>();
        value["colony_limits"] = json!({
            "effective_agents_per_root": concurrency.effective_max_agents_per_root(),
            "max_execution_slots": crate::core_host::limits::MAX_CONCURRENT_RUNS,
            "max_waiting_pool": crate::core_host::limits::SELF_SELECT_POOL_MAX,
            "max_instances": crate::limits::INSTANCES,
            "max_open_roots": crate::core_host::limits::BOARD_ACTIVE_ROOTS,
            "max_split_children": crate::core_host::limits::BOARD_SPLIT_CHILDREN,
            "max_split_depth": crate::core_host::limits::BOARD_SPLIT_DEPTH,
            "parallel_routing_decisions": crate::scheduling::routing::PARALLEL_ROUTING_DECISIONS,
            "background_learning": ant3_worker::LEARNING_CONCURRENCY,
            "model_services": services,
        });
        Ok(value)
    }
    pub fn update_settings(&self, patch: Value) -> PResult<Value> {
        let _guard = self.settings_update.lock().unwrap();
        let previous = self.settings_config()?;
        let next = Settings::merged(&previous, &patch)?;
        self.database()
            .save_platform_settings(next.core_enabled, &next.storage_rows()?, now())?;
        ant3_plugin_host::configure_model_slots(next.concurrency.max_concurrent_runs as usize);
        let value = next.to_json();
        let previous_value = previous.to_json();
        if previous_value != value {
            let changed = crate::runtime_config::changed_keys(&previous_value, &value);
            let previous_digest = crate::runtime_config::config_digest(&previous_value)?;
            let digest = crate::runtime_config::config_digest(&value)?;
            self.record(
                "settings.changed",
                "daemon",
                json!({
                    "changed": changed,
                    "previous_digest": previous_digest,
                    "digest": digest,
                }),
            )?;
        }
        self.core_status()?;
        Ok(value)
    }

    pub fn prune_storage(&self) -> PResult<Value> {
        const BATCH: usize = 500;
        const BATCHES: usize = 8;
        let retention = self.settings_config()?.retention;
        let at = now();
        let mut pruned_stream_events = 0;
        let mut pruned_sessions = 0;
        let mut more_stream_events = false;
        let mut more_sessions = false;
        if retention.stream_event_days > 0 {
            let cutoff = at.saturating_sub(
                retention
                    .stream_event_days
                    .saturating_mul(24 * 60 * 60 * 1000),
            );
            for batch in 0..BATCHES {
                let count = self.database().prune_stream_events(cutoff, BATCH)?;
                pruned_stream_events += count;
                if count < BATCH {
                    break;
                }
                more_stream_events = batch + 1 == BATCHES;
                std::thread::yield_now();
            }
        }
        if retention.terminal_session_days > 0 {
            let cutoff = at.saturating_sub(
                retention
                    .terminal_session_days
                    .saturating_mul(24 * 60 * 60 * 1000),
            );
            for batch in 0..BATCHES {
                let count = self.database().prune_terminal_sessions(cutoff, BATCH)?;
                pruned_sessions += count;
                if count < BATCH {
                    break;
                }
                more_sessions = batch + 1 == BATCHES;
                std::thread::yield_now();
            }
        }
        // The control tick calls this hourly: keep WAL/statistics bounded even
        // when retention is disabled or nothing was removed this pass.
        let maintenance = Some(self.database().maintain_storage()?);
        Ok(json!({
            "pruned_stream_events": pruned_stream_events,
            "pruned_sessions": pruned_sessions,
            "more": more_stream_events || more_sessions,
            "maintenance": maintenance,
            "at": at,
        }))
    }

    pub fn storage_stats(&self) -> PResult<Value> {
        let retention = self.settings_config()?.retention;
        let mut stats = self.database().storage_stats()?;
        let total_bytes = stats["database_bytes"].as_i64().unwrap_or_default()
            + stats["wal_bytes"].as_i64().unwrap_or_default();
        stats["warn_bytes"] = json!(retention.database_warn_bytes);
        stats["over_warn_bytes"] = json!(
            retention.database_warn_bytes > 0 && total_bytes >= retention.database_warn_bytes
        );
        Ok(stats)
    }
}
