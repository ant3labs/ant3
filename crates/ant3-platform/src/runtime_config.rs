//! Run-scoped configuration snapshots, drift checks and config change events.

use crate::core_host::roles::AntKind;
use crate::settings::Settings;
use crate::store::Store;
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub(crate) fn config_digest(value: &Value) -> PResult<String> {
    let bytes = serde_json::to_vec(value)?;
    Ok(format!(
        "sha256:{}",
        Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}

pub(crate) fn changed_keys(previous: &Value, next: &Value) -> Vec<String> {
    let (Some(previous), Some(next)) = (previous.as_object(), next.as_object()) else {
        return if previous == next {
            Vec::new()
        } else {
            vec!["value".into()]
        };
    };
    let mut keys = std::collections::BTreeSet::new();
    for key in previous.keys().chain(next.keys()) {
        if previous.get(key) != next.get(key) {
            keys.insert(key.clone());
        }
    }
    keys.into_iter().collect()
}

fn role_permissions(store: &Store) -> PResult<Map<String, Value>> {
    let mut roles = Map::new();
    for (name, kind) in [
        ("queen", AntKind::Queen),
        ("worker", AntKind::Worker),
        ("soldier", AntKind::Soldier),
    ] {
        roles.insert(
            name.into(),
            serde_json::to_value(store.workshop_permissions(kind)?)?,
        );
    }
    Ok(roles)
}

fn role_name(kind: AntKind) -> &'static str {
    match kind {
        AntKind::Queen => "queen",
        AntKind::Worker => "worker",
        AntKind::Soldier => "soldier",
    }
}

impl Store {
    pub(crate) fn capture_run_config(&self, run: &str, snapshot: &Value) -> PResult<()> {
        let settings = self.settings_config()?;
        let settings_json = settings.to_json();
        let settings_digest = config_digest(&settings_json)?;
        let plugin_states = self.builtin_plugin_states()?;
        let permissions = role_permissions(self)?;
        let configuration = snapshot
            .get("configuration")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let kind = AntKind::from_preset(
            snapshot["name"].as_str().unwrap_or_default(),
            snapshot["version"].as_str().unwrap_or_default(),
        )
        .unwrap_or(AntKind::Worker);
        let role = role_name(kind);
        let body = json!({
            "role": role,
            "preset": {
                "name": snapshot["name"],
                "version": snapshot["version"],
                "protocol": snapshot["protocol"],
            },
            "configuration": configuration,
            "settings": settings_json,
            "settings_digest": settings_digest,
            "plugin_states": plugin_states,
            "permissions": permissions,
            "model_limits": {
                "context": settings.context,
                "budgets": settings.budgets,
                "model": configuration.get("model"),
            },
            "tool_catalog": {
                "tool_groups": configuration.get("tool_groups"),
                "skills": configuration.get("skills"),
                "plugins": configuration.get("plugins"),
                "prompt_catalog": ant3::prompt_catalog(),
            },
        });
        let digest = config_digest(&body)?;
        let (stored, stored_digest, inserted) =
            self.database()
                .ensure_run_config_snapshot(run, &digest, &body, now())?;
        if inserted {
            self.record(
                "run.config_captured",
                run,
                json!({
                    "digest": digest,
                    "settings_digest": body["settings_digest"],
                    "role": role,
                    "plugin_count": body["plugin_states"].as_object().map_or(0, Map::len),
                }),
            )?;
        } else if stored_digest != digest {
            let changed = changed_keys(&stored, &body);
            self.record(
                "run.config_drift",
                run,
                json!({
                    "captured_digest": stored_digest,
                    "current_digest": digest,
                    "changed": changed,
                    "active_uses_captured": true,
                }),
            )?;
        }
        Ok(())
    }

    pub fn run_config_snapshot_for(&self, run: &str) -> PResult<Option<Value>> {
        self.database().run_config_snapshot(run)
    }
}

impl Settings {
    pub(crate) fn execution_settings(&self) -> ant3_worker::host::ExecutionSettings {
        ant3_worker::host::ExecutionSettings {
            collaboration: self.collaboration,
            collaboration_guidance: self.collaboration_preferences.guidance(),
            core_enabled: self.core_enabled,
            unknown_energy_cost: self.energy.unknown_cost,
            context: self.context.clone(),
            budgets: self.budgets.clone(),
        }
    }
}
