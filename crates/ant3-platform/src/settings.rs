//! Operator-tunable runtime mechanics, persisted in the settings table.
//!
//! Values are read on every use so a change applies to the next sweep, deposit
//! or settlement without a restart. Defaults honour the legacy environment
//! switches (`ANT3_SELF_SELECT`, `ANT3_BOARD_EXPLORATION`) on first boot; once
//! saved, the stored value wins.
use crate::{domain::*, store::Store};
use ant3_domain::division::{POOR_PRESET_FAILURES, SELF_SELECT_POOL_MAX};
use ant3_domain::energy::{
    ENERGY_ACCEPT_REFUND, ENERGY_COMPLETE_REFUND, ENERGY_DEFAULT,
    ENERGY_UNKNOWN_COST,
};
use ant3_domain::traces::{PERCEPTION_THRESHOLD, TRACE_HALF_LIFE_MS, TRACE_MAX_STRENGTH};
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

impl Store {
    pub fn workshop_sections(&self) -> PResult<Vec<(&'static str, Value)>> {
        self.transaction(|tx| Settings::workshop_sections(tx))
    }

    pub fn apply_workshop_section(&self, key: &str, value: &Value) -> PResult<bool> {
        self.transaction(|tx| Settings::apply_workshop_section(tx, key, value))
    }

    /// Stable per workshop database. Never derive routing hints from user text or paths.
    pub fn prompt_cache_namespace(&self) -> PResult<String> {
        use rusqlite::OptionalExtension;
        self.transaction(|tx| {
            let load = || tx.query_row(
                "SELECT json_extract(value,'$') FROM settings WHERE key='prompt_cache_namespace'",
                [], |row| row.get::<_, String>(0),
            );
            if let Some(id) = load().optional()? {
                return Ok(id);
            }
            tx.execute(
                "INSERT OR IGNORE INTO settings(key,value,updated_at)
                 VALUES ('prompt_cache_namespace',json_quote(lower(hex(randomblob(16)))),unixepoch()*1000)",
                [],
            )?;
            Ok(load()?)
        })
    }
}

pub mod tuning;
pub use ant3_domain::permissions::{AntPermissions, ExecutionPermissions};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub collaboration: bool,
    pub review_level: ant3_domain::collaboration::ReviewLevel,
    pub collaboration_preferences: ant3_domain::collaboration::Preferences,
    pub default_work_ant: String,
    pub traces: TraceSettings,
    pub self_select: SelfSelectSettings,
    pub energy: EnergySettings,
    pub acp_default_models: BTreeMap<String, String>,
    pub ant_permissions: AntPermissions,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            collaboration: true,
            review_level: Default::default(),
            collaboration_preferences: Default::default(),
            default_work_ant: AntKind::Worker.preset().0.into(),
            traces: TraceSettings::default(),
            self_select: SelfSelectSettings::default(),
            energy: EnergySettings::default(),
            acp_default_models: BTreeMap::new(),
            ant_permissions: AntPermissions::default(),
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
            pool_max: SELF_SELECT_POOL_MAX as i64,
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
    pub(crate) fn effective_permissions(&self, tx: &Transaction<'_>, kind: AntKind) -> PResult<ExecutionPermissions> {
        let mut rights = self.ant_permissions.for_kind(kind);
        let mut query = tx.prepare("SELECT value FROM settings WHERE key LIKE 'workshop-ceiling:%'")?;
        for row in query.query_map([], |r| r.get::<_, String>(0))? {
            let ceiling: AntPermissions = serde_json::from_str(&row?)?;
            rights = rights.intersect(ceiling.for_kind(kind));
        }
        Ok(rights)
    }

    pub(crate) fn default_work_kind(&self) -> PResult<AntKind> {
        AntKind::ALL.into_iter().find(|kind| kind.preset().0 == self.default_work_ant)
            .ok_or_else(|| fault(400, "invalid_default_work_ant"))
    }

    /// Shared settings are allowlisted. Local credentials, models and grants stay local.
    pub fn workshop_sections(tx: &Transaction<'_>) -> PResult<Vec<(&'static str, Value)>> {
        let mut settings = Self::load(tx)?.to_json();
        Ok(Self::SHARED.iter().map(|&key| (key, settings[key].take())).collect())
    }

    const SHARED: &'static [&'static str] = &[
        "review_level", "collaboration", "collaboration_preferences", "default_work_ant",
        "traces", "self_select", "energy",
    ];

    pub fn apply_workshop_section(tx: &Transaction<'_>, key: &str, value: &Value) -> PResult<bool> {
        if !Self::SHARED.contains(&key) { return Ok(false); }
        let mut settings = Self::load(tx)?.to_json();
        settings[key] = value.clone();
        let Ok(candidate) = serde_json::from_value::<Self>(settings) else { return Ok(false) };
        if candidate.validate().is_err() { return Ok(false); }
        tx.execute(
            "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
            params![key, value.to_string(), now()],
        )?;
        Ok(true)
    }

    pub(crate) fn load(tx: &Transaction<'_>) -> PResult<Self> {
        let mut settings = Self::default();
        let mut stmt = tx.prepare("SELECT key,value FROM settings")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (key, body) in rows {
            match key.as_str() {
                "review_level" => settings.review_level = serde_json::from_str(&body)?,
                "collaboration" => settings.collaboration = serde_json::from_str(&body)?,
                "collaboration_preferences" => settings.collaboration_preferences = serde_json::from_str(&body)?,
                "default_work_ant" => settings.default_work_ant = serde_json::from_str(&body)?,
                "traces" => settings.traces = serde_json::from_str(&body)?,
                "self_select" => settings.self_select = serde_json::from_str(&body)?,
                "energy" => settings.energy = serde_json::from_str(&body)?,
                "acp_default_models" => settings.acp_default_models = serde_json::from_str(&body)?,
                "ant_permissions" => settings.ant_permissions = serde_json::from_str(&body)?,
                _ => {}
            }
        }
        settings.ant_permissions = settings.ant_permissions.resolved();
        settings.validate()?;
        Ok(settings)
    }
    pub(crate) fn save(tx: &Transaction<'_>, settings: &Self) -> PResult<()> {
        settings.validate()?;
        for (key, section) in [
            ("review_level", json!(settings.review_level)),
            ("collaboration", json!(settings.collaboration)),
            ("collaboration_preferences", json!(settings.collaboration_preferences)),
            ("default_work_ant", json!(settings.default_work_ant)),
            ("traces", serde_json::to_value(&settings.traces)?),
            ("self_select", serde_json::to_value(&settings.self_select)?),
            ("energy", serde_json::to_value(&settings.energy)?),
            ("ant_permissions", serde_json::to_value(settings.ant_permissions)?),
            (
                "acp_default_models",
                serde_json::to_value(&settings.acp_default_models)?,
            ),
        ] {
            tx.execute(
                "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
                params![key, section.to_string(), now()],
            )?;
        }
        Ok(())
    }
    pub(crate) fn merged(base: &Self, patch: &Value) -> PResult<Self> {
        let mut current = serde_json::to_value(base)?;
        merge(&mut current, patch);
        let mut next: Self = serde_json::from_value(current).map_err(|_| fault(400, "invalid_settings"))?;
        next.ant_permissions = next.ant_permissions.resolved();
        Ok(next)
    }
    pub fn validate(&self) -> PResult<()> {
        self.default_work_kind()?;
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
        if !(1..=crate::limits::TRACE_MAX_HALF_LIFE_MINUTES).contains(&t.half_life_minutes)
            || !(1.0..=crate::limits::TRACE_STRENGTH_CONFIG_MAX).contains(&t.max_strength)
            || !(0.0..=t.max_strength).contains(&t.perception_threshold)
        {
            return Err(fault(400, "invalid_settings"));
        }
        let s = &self.self_select;
        if !(1..=crate::limits::SELF_SELECT_POOL_MAX as i64).contains(&s.pool_max)
            || !(1..=100).contains(&s.poor_failures)
        {
            return Err(fault(400, "invalid_settings"));
        }
        let e = &self.energy;
        if !(1..=ant3_domain::energy::ENERGY_MAX).contains(&e.default_budget)
            || !(0..=crate::limits::ENERGY_ADJUSTMENT_MAX).contains(&e.unknown_cost)
            || !(0..=crate::limits::ENERGY_ADJUSTMENT_MAX).contains(&e.complete_refund)
            || !(0..=crate::limits::ENERGY_ADJUSTMENT_MAX).contains(&e.accept_refund)
        {
            return Err(fault(400, "invalid_settings"));
        }
        Ok(())
    }
    pub fn to_json(&self) -> Value {
        json!({
            "collaboration": self.collaboration,
            "review_level": self.review_level,
            "collaboration_preferences": self.collaboration_preferences,
            "default_work_ant": self.default_work_ant,
            "traces": self.traces,
            "self_select": self.self_select,
            "energy": self.energy,
            "acp_default_models": self.acp_default_models,
            "ant_permissions": self.ant_permissions,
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
        self.transaction(|tx| Settings::load(tx)?.effective_permissions(tx,kind))
    }

    pub fn settings_config(&self) -> PResult<Settings> {
        self.transaction(Settings::load)
    }
    pub fn settings(&self) -> PResult<Value> {
        Ok(self.settings_config()?.to_json())
    }
    pub fn update_settings(&self, patch: Value) -> PResult<Value> {
        self.transaction(|tx| {
            let next = Settings::merged(&Settings::load(tx)?, &patch)?;
            Settings::save(tx, &next)?;
            Ok(next.to_json())
        })
    }
}
