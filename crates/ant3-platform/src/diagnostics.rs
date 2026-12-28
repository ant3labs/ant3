//! Operator-facing runtime diagnostics and online SQLite backups.

use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde_json::{Value, json};

impl Store {
    pub fn diagnostics_overview(&self) -> PResult<Value> {
        let at = now();
        let mut value = self.database().diagnostics_overview(at)?;
        let settings = self.settings_config()?;
        let mut storage = self.storage_stats()?;
        storage["checkpoints"] = value["checkpoints"].clone();
        value["storage"] = storage;
        value["concurrency"] = json!({
            "max_concurrent_runs": settings.concurrency.max_concurrent_runs,
            "max_agents_per_root": settings.concurrency.effective_max_agents_per_root(),
        });
        value["budgets"] = serde_json::to_value(&settings.budgets)?;
        value["retention"] = serde_json::to_value(&settings.retention)?;
        value["model_capacity"] = ant3_plugin_host::admission_status();
        value["global_budget"] = crate::global_budget::overview(self.database())?;
        value["model_services"] = Value::Array(
            self.database()
                .model_service_records()?
                .into_iter()
                .map(|record| {
                    json!({
                        "id": record.id,
                        "protocol": record.protocol,
                        "name": record.name,
                        "has_key": record.has_key,
                        "is_default": record.is_default,
                        "default_model": record.default_model,
                    })
                })
                .collect(),
        );
        Ok(value)
    }

    pub fn backup_database(&self) -> PResult<Value> {
        let database = self.database();
        let path = database_file(database)?;
        let data_dir = path
            .parent()
            .ok_or_else(|| fault(500, "backup_path_invalid"))?;
        let backups = data_dir.join("Backups");
        std::fs::create_dir_all(&backups).map_err(|_| fault(500, "backup_write_failed"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700));
        }
        let at = now();
        let file_name = format!(
            "ant3-{at}-{}.db",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
        let destination = backups.join(&file_name);
        let mut result = database.backup_to(&destination)?;
        result["file"] = json!(file_name);
        result["created_at"] = json!(at);
        result["backup_dir"] = json!(backups);
        let keep = self.settings_config()?.retention.backup_keep;
        let pruned = if keep > 0 {
            prune_online_backups(&backups, keep as usize, &file_name)
        } else {
            Vec::new()
        };
        result["pruned"] = json!(pruned);
        self.record(
            "ops.backup_created",
            "daemon",
            json!({
                "file": result["file"],
                "bytes": result["bytes"],
                "schema_version": result["schema_version"],
                "integrity": result["integrity"],
                "pruned": result["pruned"],
            }),
        )?;
        Ok(result)
    }
}

fn database_file(database: &ant3_storage::Database) -> PResult<std::path::PathBuf> {
    let path = database.database_file()?;
    Ok(path)
}

fn prune_online_backups(
    backups: &std::path::Path,
    keep: usize,
    current: &str,
) -> Vec<String> {
    let mut files = std::fs::read_dir(backups)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("ant3-") && name.ends_with(".db"))
        })
        .collect::<Vec<_>>();
    files.sort();
    if files.len() <= keep.max(1) {
        return Vec::new();
    }
    let keep = keep.max(1);
    let remove = files.len() - keep;
    let mut pruned = Vec::new();
    for path in files.into_iter().take(remove) {
        if path.file_name().and_then(|name| name.to_str()) == Some(current) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            pruned.push(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_owned(),
            );
        }
    }
    pruned
}
