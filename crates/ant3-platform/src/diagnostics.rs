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
        let workspace = self.workspace_root().ok();
        // Keep file writes and mutating shell/ACP commands out while both the
        // database snapshot and workspace tree are captured together.
        let _workspace_lock = workspace
            .as_ref()
            .map(|root| {
                ant3_plugin_host::WriteGuard::wait_workspace_bounded(
                    root.clone(),
                    std::time::Duration::from_secs(30),
                    || false,
                )
                .map_err(|code| fault(409, code))
            })
            .transpose()?;
        let mut result = database.backup_to(&destination)?;
        let bundle = match ant3_storage::repositories::backup::write_workspace_snapshot(
            &destination,
            data_dir,
            workspace.as_deref(),
        ) {
            Ok(bundle) => bundle,
            Err(error) => {
                let _ = std::fs::remove_file(&destination);
                return Err(error);
            }
        };
        drop(_workspace_lock);
        result["file"] = json!(file_name);
        result["created_at"] = json!(at);
        result["backup_dir"] = json!(backups);
        result["workspace_backup"] = bundle;
        result["workspace_files"] = result["workspace_backup"]["workspace_files"].clone();
        result["workspace_bytes"] = result["workspace_backup"]["workspace_bytes"].clone();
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
                "workspace_files": result["workspace_files"],
                "workspace_bytes": result["workspace_bytes"],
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
            let files_dir = ant3_storage::repositories::backup::backup_files_dir(&path);
            if files_dir.is_dir() {
                let _ = std::fs::remove_dir_all(files_dir);
            }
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
