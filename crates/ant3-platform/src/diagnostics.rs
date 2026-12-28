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
        self.record(
            "ops.backup_created",
            "daemon",
            json!({
                "file": result["file"],
                "bytes": result["bytes"],
                "schema_version": result["schema_version"],
                "integrity": result["integrity"],
            }),
        )?;
        Ok(result)
    }
}

fn database_file(database: &ant3_storage::Database) -> PResult<std::path::PathBuf> {
    let path = database.database_file()?;
    Ok(path)
}
