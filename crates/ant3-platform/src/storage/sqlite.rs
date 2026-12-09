use crate::domain::*;
use ant3::{
    Result as HResult,
    session::{Session, SessionStore},
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone)]
pub struct Store(
    ant3_storage::Database,
    Arc<Mutex<(u64, ant3_models::Models)>>,
    Option<Arc<Path>>,
    Arc<Path>,
);

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelServiceInput {
    pub id: Option<String>,
    pub protocol: Protocol,
    pub name: String,
    pub base_url: String,
    pub models: Vec<String>,
    pub default_model: Option<String>,
    pub api_key: Option<String>,
}

impl ModelServiceInput {
    fn selected_model(&self) -> PResult<Option<&str>> {
        match self.default_model.as_deref() {
            Some(model) if !self.models.iter().any(|name| name == model) => {
                Err(fault(400, "invalid_default_model"))
            }
            selected => Ok(selected),
        }
    }
}

fn load_model_services(tx: &Transaction<'_>) -> PResult<ant3_models::Models> {
    let mut models = ant3_models::Models::default();
    let mut query = tx.prepare(
        "SELECT protocol, default_model, base_url, api_key, is_default
         FROM model_services ORDER BY is_default, rowid"
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let protocol = serde_json::from_value(json!(row.get::<_, String>(0)?))?;
        let provider = ant3_models::Provider::new(protocol, row.get(1)?, row.get(2)?, row.get(3)?)?;
        let protocol = provider.protocol.clone();
        models.set_provider(provider)?;
        if row.get::<_, bool>(4)? {
            models.preferred = Some(models.get(&protocol)?);
        }
    }
    Ok(models)
}

fn inherited_key(tx: &Transaction<'_>, id: Option<&str>, protocol: &str, base: &str) -> PResult<String> {
    let key = tx.query_row(
        "SELECT api_key FROM model_services WHERE id=? AND protocol=? AND rtrim(base_url,'/')=?",
        params![id, protocol, base],
        |row| row.get(0),
    ).optional()?;
    Ok(key.unwrap_or_default())
}

fn migrate_inline_state(tx: &Transaction<'_>) -> PResult<()> {
    for (table, column, ddl) in [
        ("board_tasks", "progress_run_id",
            "ALTER TABLE board_tasks ADD COLUMN progress_run_id TEXT REFERENCES runs(id);
             ALTER TABLE board_tasks ADD COLUMN progress_message TEXT;
             ALTER TABLE board_tasks ADD COLUMN progress_updated_at INTEGER;
             ALTER TABLE board_tasks ADD COLUMN retry_attempts INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE board_tasks ADD COLUMN rework_chain INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE board_tasks ADD COLUMN rework_not_before INTEGER;"),
        ("instances", "expires_at", "ALTER TABLE instances ADD COLUMN expires_at INTEGER;"),
        ("fleets", "wandering", "ALTER TABLE fleets ADD COLUMN wandering INTEGER NOT NULL DEFAULT 0;"),
    ] {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
            params![table, column],
            |row| row.get(0),
        )?;
        if !exists {
            tx.execute_batch(ddl)?;
        }
    }

    for (table, move_rows) in [
        ("board_progress",
            "UPDATE board_tasks SET (progress_run_id,progress_message,progress_updated_at) =
                (SELECT run_id,message,updated_at FROM board_progress WHERE task_id=board_tasks.id)
             WHERE id IN (SELECT task_id FROM board_progress);
             DROP TABLE board_progress;"),
        ("board_task_retries",
            "UPDATE board_tasks SET retry_attempts =
                (SELECT attempts FROM board_task_retries WHERE task_id=board_tasks.id)
             WHERE id IN (SELECT task_id FROM board_task_retries);
             DROP TABLE board_task_retries;"),
        ("board_rework_chains",
            "UPDATE board_tasks SET (rework_chain,rework_not_before) =
                (SELECT chain,not_before FROM board_rework_chains WHERE task_id=board_tasks.id)
             WHERE id IN (SELECT task_id FROM board_rework_chains);
             DROP TABLE board_rework_chains;"),
        ("instance_deadlines",
            "UPDATE instances SET expires_at =
                (SELECT d.expires_at FROM instance_deadlines d WHERE d.instance_id=instances.id)
             WHERE id IN (SELECT instance_id FROM instance_deadlines);
             DROP TABLE instance_deadlines;"),
        ("wander_stock",
            "UPDATE fleets SET wandering=1 WHERE id IN (SELECT fleet_id FROM wander_stock);
             DROP TABLE wander_stock;"),
    ] {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
            [table],
            |row| row.get(0),
        )?;
        if exists {
            tx.execute_batch(move_rows)?;
        }
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS instances_expiry ON instances(expires_at)
         WHERE state!='terminated' AND expires_at IS NOT NULL;",
    )?;
    Ok(())
}

fn retire_codex_presets(tx: &Transaction<'_>) -> PResult<()> {
    let has_retired: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('presets') WHERE name='retired')",
        [],
        |row| row.get(0),
    )?;
    if !has_retired {
        tx.execute_batch("ALTER TABLE presets ADD COLUMN retired INTEGER NOT NULL DEFAULT 0;")?;
    }

    let definitions = {
        let mut statement = tx.prepare(
            "SELECT p.name, p.version, p.body, s.value FROM presets p
             LEFT JOIN settings s ON s.key='preset-configuration:' || p.name || '@' || p.version
             WHERE p.retired=0",
        )?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (name, version, body, configuration) in definitions {
        let mut definition: Value = serde_json::from_str(&body)?;
        if let Some(configuration) = configuration {
            let mut configuration: Value = serde_json::from_str(&configuration)?;
            // Current built-in roles remain available with their other settings.
            if AntKind::from_preset(&name, &version).is_some()
                && let Some(plugins) = configuration["plugins"].as_array_mut()
            {
                let before = plugins.len();
                plugins.retain(|plugin| plugin["id"] != "external.codex");
                if before != plugins.len() {
                    tx.execute(
                        "UPDATE settings SET value=?,updated_at=? WHERE key=?",
                        params![configuration.to_string(), now(), format!("preset-configuration:{name}@{version}")],
                    )?;
                }
            }
            definition["configuration"] = configuration;
        }
        if crate::presets::is_retired(&definition) {
            tx.execute(
                "UPDATE presets SET retired=1 WHERE name=? AND version=?",
                params![name, version],
            )?;
        }
    }

    // Instances retain foreign keys to their original templates. Drain the fleet
    // through the normal lifecycle and keep the stored definitions for history.
    tx.execute_batch(
        "UPDATE fleet_slots SET enabled=0 WHERE fleet_id IN (
            SELECT f.id FROM fleets f JOIN presets p
              ON p.name=f.preset_name AND p.version=f.preset_version
            WHERE p.retired=1 AND f.state IN ('provisioning','active'));
         UPDATE fleets SET state='draining', desired_count=0, revision=revision+1
         WHERE state IN ('provisioning','active') AND EXISTS (
            SELECT 1 FROM presets p
            WHERE p.name=fleets.preset_name AND p.version=fleets.preset_version AND p.retired=1);",
    )?;
    Ok(())
}

impl Store {
    pub fn open(path: &Path) -> PResult<Self> {
        let database = ant3_storage::Database::open(path)?;
        let store = Self(database, Default::default(), None, path.into());
        store.board_transaction(|tx| {
            let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
            // The fixed research template was removed; retire its tables on legacy databases.
            if version < 20 {
                tx.execute_batch("DROP TABLE IF EXISTS research_verification_policies; DROP TABLE IF EXISTS research_delegation_policies; DROP TABLE IF EXISTS research_members; DROP TABLE IF EXISTS research_jobs;")?;
            }
            // The explicit Goal DAG subsystem was removed; the shared task board is the
            // only coordination path. Retire its tables child-first so foreign keys hold.
            if version < 22 {
                tx.execute_batch(
                    "DROP TABLE IF EXISTS workspace_verification_reads;
                    DROP TABLE IF EXISTS verification_reads;
                    DROP TABLE IF EXISTS goal_verifications;
                    DROP TABLE IF EXISTS verification_policies;
                    DROP TABLE IF EXISTS goal_rework_scopes;
                    DROP TABLE IF EXISTS goal_rework_allocations;
                    DROP TABLE IF EXISTS task_delegations;
                    DROP TABLE IF EXISTS task_delegation_scopes;
                    DROP TABLE IF EXISTS task_attempts;
                    DROP TABLE IF EXISTS task_claim_policies;
                    DROP TABLE IF EXISTS goal_context_reviews;
                    DROP TABLE IF EXISTS goal_context_snapshots;
                    DROP TABLE IF EXISTS goal_context;
                    DROP TABLE IF EXISTS channel_notifications;
                    DROP TABLE IF EXISTS channel_posts;
                    DROP TABLE IF EXISTS channel_members;
                    DROP TABLE IF EXISTS goal_team_channels;
                    DROP TABLE IF EXISTS channels;
                    DROP TABLE IF EXISTS autonomy_intents;
                    DROP TABLE IF EXISTS artifacts;
                    DROP TABLE IF EXISTS goal_rounds;
                    DROP TABLE IF EXISTS work_items;
                    DROP TABLE IF EXISTS goals;",
                )?;
                // Surviving tables lose their Goal linkage columns; rebuild them so
                // no foreign key keeps pointing at the retired goals table.
                let has: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name='goal_id')",
                    [],
                    |r| r.get(0),
                )?;
                if has {
                    tx.execute_batch(
                        "CREATE TABLE messages_new(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,sender_kind TEXT NOT NULL,sender_instance_id TEXT REFERENCES instances(id),source_run_id TEXT REFERENCES runs(id),recipient_id TEXT NOT NULL REFERENCES instances(id),text TEXT NOT NULL,correlation_id TEXT NOT NULL,causation_id TEXT REFERENCES messages_new(id),depth INTEGER NOT NULL,created_at INTEGER NOT NULL);
                        INSERT INTO messages_new SELECT seq,id,sender_kind,sender_instance_id,source_run_id,recipient_id,text,correlation_id,causation_id,depth,created_at FROM messages ORDER BY seq;
                        DROP TABLE messages; ALTER TABLE messages_new RENAME TO messages;
                        CREATE INDEX IF NOT EXISTS messages_correlation ON messages(correlation_id,seq);
                        CREATE INDEX IF NOT EXISTS messages_recipient ON messages(recipient_id,seq);
                        CREATE INDEX IF NOT EXISTS messages_sender ON messages(sender_instance_id,seq);
                        CREATE INDEX IF NOT EXISTS messages_source_run ON messages(source_run_id);",
                    )?;
                }
                let has: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace_artifacts') WHERE name='goal_id')",
                    [],
                    |r| r.get(0),
                )?;
                if has {
                    tx.execute_batch(
                        "CREATE TABLE workspace_artifacts_new(id TEXT PRIMARY KEY,instance_id TEXT NOT NULL REFERENCES instances(id),run_id TEXT NOT NULL REFERENCES runs(id),kind TEXT NOT NULL,name TEXT NOT NULL,path TEXT,media_type TEXT NOT NULL,content TEXT NOT NULL,digest TEXT NOT NULL,bytes INTEGER NOT NULL,created_at INTEGER NOT NULL);
                        INSERT INTO workspace_artifacts_new SELECT id,instance_id,run_id,kind,name,path,media_type,content,digest,bytes,created_at FROM workspace_artifacts;
                        DROP TABLE workspace_artifacts; ALTER TABLE workspace_artifacts_new RENAME TO workspace_artifacts;",
                    )?;
                }
            }
            if version < 30 {
                tx.execute_batch("UPDATE settings SET value=json_set(value,'$.reserve',0,'$.tokens_per_energy',1,'$.default_budget',CASE json_extract(value,'$.default_budget') WHEN 100000 THEN 100000000 ELSE json_extract(value,'$.default_budget') END) WHERE key='energy';
                    UPDATE settings SET value=json_set(value,'$.idle_burn_per_min',0,'$.pool_max',CASE json_extract(value,'$.pool_max') WHEN 8 THEN 64 ELSE json_extract(value,'$.pool_max') END) WHERE key='self_select';")?;
            }
            if version < 31 {
                migrate_inline_state(tx)?;
            }
            if version < 32 {
                super::schema32::migrate(tx, version)?;
            }
            if version < 33 {
                super::schema33::migrate(tx)?;
            }
            if version < 34 && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='model_providers')",
                [], |row| row.get::<_, bool>(0),
            )? {
                tx.execute_batch(
                    "INSERT INTO model_services(id,protocol,name,base_url,models,api_key,is_default)
                     SELECT 'legacy-' || protocol, protocol,
                       CASE protocol WHEN 'openai-responses' THEN 'OpenAI Responses'
                         WHEN 'openai-compatible' THEN 'OpenAI Chat' ELSE 'Anthropic Messages' END,
                       rtrim(base_url,'/'), json_array(model), api_key,
                       ROW_NUMBER() OVER (ORDER BY CASE protocol WHEN 'openai-responses' THEN 0
                         WHEN 'openai-compatible' THEN 1 ELSE 2 END) = 1
                     FROM model_providers;
                     DROP TABLE model_providers;"
                )?;
            }
            if version < 38 {
                let has_default_model: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('model_services') WHERE name='default_model')",
                    [],
                    |row| row.get(0),
                )?;
                if !has_default_model {
                    tx.execute_batch("ALTER TABLE model_services ADD COLUMN default_model TEXT;")?;
                }
                tx.execute(
                    "UPDATE model_services SET default_model=json_extract(models, '$[0]') WHERE default_model IS NULL",
                    [],
                )?;
            }
            // Provider outages do not measure a preset's ability. Keep billed
            // energy and run history while removing the old capability penalty.
            if version < 29 {
                crate::division::repair_provider_failures(tx)?;
            }
            if version < 39 {
                tx.execute(
                    "INSERT OR IGNORE INTO colony_memory_documents(id,name,text)
                     SELECT 'legacy','记忆',json_extract(value,'$') FROM settings
                     WHERE key='colony_memory' AND json_type(value)='text'
                       AND trim(json_extract(value,'$'),char(9,10,13,32))<>''",
                    [],
                )?;
                tx.execute("DELETE FROM settings WHERE key='colony_memory'", [])?;
            }
            if version < 40 {
                retire_codex_presets(tx)?;
            }
            if version < 41 {
                crate::colony_environment::migrate_colony_index_exclusions(tx)?;
            }
            tx.execute(
                "UPDATE board_tasks SET energy_budget=? WHERE parent_id IS NULL AND energy_budget IS NULL",
                [crate::energy::ENERGY_DEFAULT],
            )?;
            tx.pragma_update(None, "user_version", ant3_storage::SCHEMA_VERSION)?;
            Ok(())
        })?;
        store.1.lock().unwrap().1 = store.transaction(load_model_services)?;
        Ok(store)
    }
    pub fn set_workspace_root(&self, root: &Path) -> PResult<()> {
        self.0.set_workspace_root(root)
    }

    pub fn set_shell_cwd(&mut self, cwd: PathBuf) {
        self.2 = Some(cwd.into());
    }

    pub fn shell_cwd(&self) -> Option<&Path> {
        self.2.as_deref()
    }

    pub fn set_imported_history_path(&mut self, path: PathBuf) {
        self.3 = path.into();
    }

    pub(crate) fn imported_history_path(&self) -> &Path {
        &self.3
    }

    pub fn save_model_provider(&self, protocol: Protocol, model: String, base_url: String, api_key: Option<String>) -> PResult<()> {
        let existing = self.transaction(|tx| {
            Ok(tx.query_row(
                "SELECT id, name, models FROM model_services WHERE protocol=? ORDER BY is_default DESC, rowid DESC LIMIT 1",
                [json!(protocol).as_str()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
            ).optional()?)
        })?;
        let default_model = Some(model.clone());
        let (id, name, models) = if let Some((id, name, models)) = existing {
            let mut models: Vec<String> = serde_json::from_str(&models)?;
            models.retain(|existing| existing != &model);
            models.insert(0, model);
            (Some(id), name, models)
        } else {
            (None, json!(protocol).as_str().unwrap_or_default().into(), vec![model])
        };
        self.save_model_service(ModelServiceInput { id, name, protocol, base_url, models, default_model, api_key })
    }

    pub fn save_model_service(&self, input: ModelServiceInput) -> PResult<()> {
        let protocol = json!(input.protocol);
        let name = input.name.trim();
        let base = input.base_url.trim().trim_end_matches('/');
        let models = &input.models;
        if name.is_empty() || models.is_empty() || models.len() > crate::limits::MODEL_SERVICE_MODELS
            || models.iter().any(|model| model.trim().is_empty() || model.len() > crate::limits::MODEL_SERVICE_MODEL_BYTES) {
            return Err(fault(400, "invalid_model_service"));
        }
        let selected = input.selected_model()?.map(str::to_owned);
        let mut cache = self.1.lock().unwrap();
        let current = self.transaction(|tx| {
            let existing_default = if selected.is_none() && let Some(id) = &input.id {
                tx.query_row("SELECT default_model FROM model_services WHERE id=?", [id], |row| {
                    row.get::<_, String>(0)
                }).optional()?
            } else {
                None
            };
            let default_model = selected.as_deref()
                .or_else(|| existing_default.as_ref().filter(|model| models.contains(model)).map(String::as_str))
                .unwrap_or(&models[0]);
            let key = match input.api_key {
                Some(key) => key,
                None => inherited_key(tx, input.id.as_deref(), protocol.as_str().unwrap_or_default(), base)?,
            };
            ant3_models::Provider::new(input.protocol, default_model.into(), base.into(), key.clone())?;
            if let Some(id) = input.id {
                let count = tx.execute(
                    "UPDATE model_services SET protocol=?, name=?, base_url=?, models=?, api_key=?, default_model=? WHERE id=?",
                    params![protocol.as_str(),name,base,json!(models).to_string(),key,default_model,id],
                )?;
                if count == 0 {
                    return Err(fault(404, "model_service_missing"));
                }
            } else {
                tx.execute(
                    "INSERT INTO model_services(id,protocol,name,base_url,models,api_key,default_model,is_default)
                     VALUES(?,?,?,?,?,?,?, NOT EXISTS(SELECT 1 FROM model_services))",
                    params![uuid::Uuid::new_v4().to_string(),protocol.as_str(),name,base,json!(models).to_string(),key,default_model],
                )?;
            }
            load_model_services(tx)
        })?;
        cache.1 = current;
        cache.0 += 1;
        Ok(())
    }

    pub fn update_model_service(&self, id: &str, delete: bool) -> PResult<()> {
        let mut cache = self.1.lock().unwrap();
        let current = self.transaction(|tx| {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM model_services WHERE id=?)",[id], |r| r.get(0))?;
            if !exists {
                return Err(fault(404, "model_service_missing"));
            }
            if delete {
                tx.execute("DELETE FROM model_services WHERE id=?", [id])?;
                tx.execute("UPDATE model_services SET is_default=1
                    WHERE id=(SELECT id FROM model_services ORDER BY rowid LIMIT 1)
                      AND NOT EXISTS(SELECT 1 FROM model_services WHERE is_default=1)", [])?;
            } else {
                tx.execute("UPDATE model_services SET is_default=0 WHERE is_default=1", [])?;
                tx.execute("UPDATE model_services SET is_default=1 WHERE id=?", [id])?;
            }
            load_model_services(tx)
        })?;
        cache.1 = current;
        cache.0 += 1;
        Ok(())
    }

    pub fn model_service_for_probe(&self, input: ModelServiceInput) -> PResult<ant3_models::Provider> {
        let base = input.base_url.trim().trim_end_matches('/');
        let model = input.selected_model()?
            .or_else(|| input.models.first().map(String::as_str))
            .unwrap_or("discovery")
            .to_owned();
        let key = match input.api_key {
            Some(key) => key,
            None => self.transaction(|tx| inherited_key(tx, input.id.as_deref(), json!(input.protocol).as_str().unwrap_or_default(), base))?,
        };
        Ok(ant3_models::Provider::new(input.protocol, model, base.into(), key)?)
    }

    pub fn model_services(&self) -> PResult<Vec<Value>> {
        self.transaction(|tx| {
            let mut query = tx.prepare("SELECT id,protocol,name,base_url,models,api_key != '',is_default,default_model FROM model_services ORDER BY rowid")?;
            let rows = query.query_map([], |row| Ok((
                row.get::<_,String>(0)?, row.get::<_,String>(1)?, row.get::<_,String>(2)?,
                row.get::<_,String>(3)?, row.get::<_,String>(4)?, row.get::<_,bool>(5)?, row.get::<_,bool>(6)?,
                row.get::<_,String>(7)?,
            )))?;
            rows.map(|row| {
                let (id, protocol, name, base_url, models, has_key, is_default, default_model) = row?;
                let models: Vec<String> = serde_json::from_str(&models)?;
                Ok(json!({"id":id,"protocol":protocol,"name":name,"base_url":base_url,"models":models,"has_key":has_key,"is_default":is_default,"default_model":default_model}))
            }).collect()
        })
    }

    pub fn saved_providers(&self) -> PResult<Vec<Value>> {
        let mut services = self.model_services()?;
        services.sort_by_key(|service| service["is_default"].as_bool().unwrap_or(false));
        let mut active = std::collections::BTreeMap::new();
        for service in services {
            if let Some(protocol) = service["protocol"].as_str() {
                active.insert(protocol.to_owned(), json!({
                    "protocol":protocol, "base_url":service["base_url"],
                    "model":service["default_model"], "has_key":service["has_key"],
                }));
            }
        }
        Ok(active.into_values().collect())
    }

    pub fn configured_models(&self, defaults: &ant3_models::Models) -> (u64, ant3_models::Models) {
        let cache = self.1.lock().unwrap();
        let overrides = &cache.1;
        (cache.0, ant3_models::Models {
            preferred: overrides.preferred.clone(),
            compatible: overrides.compatible.clone().or_else(||defaults.compatible.clone()),
            responses: overrides.responses.clone().or_else(||defaults.responses.clone()),
            anthropic: overrides.anthropic.clone().or_else(||defaults.anthropic.clone()),
        })
    }
    pub fn workspace_root(&self) -> PResult<PathBuf> {
        self.0.workspace_root()
    }
    pub fn memory() -> PResult<Self> {
        Self::open(Path::new(":memory:"))
    }
    pub(crate) fn lock(&self) -> PResult<MutexGuard<'_, Connection>> {
        self.0.lock()
    }
    pub fn transaction<T>(&self, f: impl FnOnce(&Transaction<'_>) -> PResult<T>) -> PResult<T> {
        self.0.transaction(f)
    }
    pub fn publish(&self, preset: Preset) -> PResult<Value> {
        self.publish_definition(serde_json::to_value(preset)?)
    }
    pub fn install(&self, bundle: Bundle) -> PResult<Value> {
        bundle.validate()?;
        if crate::organization::package(&bundle.id).is_some() {
            return Err(fault(409, "plugin_kind_conflict"));
        }
        self.transaction(|tx| {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM plugins WHERE id=? AND kind='process')",
                [&bundle.id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(fault(409, "plugin_kind_conflict"));
            }
            let body = serde_json::to_string(&bundle)?;
            if let Some(existing) = tx
                .query_row(
                    "SELECT body FROM plugins WHERE id=? AND version=? AND kind='prompt-bundle'",
                    params![bundle.id, bundle.version],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                if existing != body {
                    return Err(fault(409, "plugin_version_immutable"));
                }
                return Ok(serde_json::from_str(&body)?);
            }
            let digest = format!(
                "sha256:{}",
                Sha256::digest(body.as_bytes())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            );
            tx.execute(
                "INSERT INTO plugins(id,version,body,digest,created_at) VALUES(?,?,?,?,?)",
                params![bundle.id, bundle.version, body, digest, now()],
            )?;
            event(
                tx,
                "plugin.installed",
                &bundle.id,
                json!({"version":bundle.version,"digest":digest,"kind":"prompt-bundle"}),
            )?;
            Ok(json!({"id":bundle.id,"version":bundle.version,"digest":digest}))
        })
    }
    pub fn spawn(&self, input: &Spawn, key: &str) -> PResult<Value> {
        self.spawn_with_ttl(input, key, None)
    }
    pub fn spawn_with_ttl(
        &self,
        input: &Spawn,
        key: &str,
        ttl_seconds: Option<u64>,
    ) -> PResult<Value> {
        if ttl_seconds.is_some_and(|ttl| ttl == 0 || ttl > 30 * 24 * 60 * 60) {
            return Err(fault(400, "invalid_ttl"));
        }
        if input.count == 0
            || input.count > crate::limits::INSTANCES
            || key.is_empty()
            || key.len() > crate::limits::COMMAND_KEY_BYTES
        {
            return Err(fault(400, "invalid_spawn_or_idempotency_key"));
        }
        self.transaction(|tx| {
            let fingerprint = match ttl_seconds {
                Some(ttl) => json!({"spawn":input,"ttl_seconds":ttl}).to_string(),
                None => serde_json::to_string(input)?,
            };
            if let Some((old,response)) = tx.query_row("SELECT fingerprint,response FROM commands WHERE scope='platform' AND key=?",[format!("spawn:{key}")], |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? {
                if old != fingerprint { return Err(fault(409,"idempotency_conflict")); }
                return Ok(serde_json::from_str(&response)?);
            }
            crate::lifecycle::reconcile(tx)?;
            let current = crate::fleets::quota_used(tx)?;
            if current + input.count > crate::limits::INSTANCES { return Err(fault(409,"instance_quota_exceeded")); }
            let template: String = tx.query_row("SELECT body FROM presets WHERE name=? AND version=? AND retired=0",params![input.preset_name,input.preset_version],|r|r.get(0)).optional()?.ok_or_else(||fault(404,"preset_not_found"))?;
            let snapshot=crate::presets::instantiate_configured(tx, serde_json::from_str(&template)?, &serde_json::Map::new())?.to_string();
            let fleet = id("fleet");
            let expires_at = ttl_seconds.map(|ttl| now() + (ttl * 1000) as i64);
            tx.execute("INSERT INTO fleets(id,preset_name,preset_version,snapshot,mode,desired_count,state,revision,ttl_seconds,created_at) VALUES(?,?,?,?,'finite',?,'active',1,?,?)",params![fleet,input.preset_name,input.preset_version,snapshot,input.count,ttl_seconds,now()])?;
            let mut ids=vec![];
            for slot in 0..input.count {
                let agent=id("agent");
                tx.execute(
                    "INSERT INTO instances(id,fleet_id,preset_name,preset_version,state,snapshot,created_at,expires_at,slot,generation) VALUES(?,?,?,?,'ready',?,?,?,?,1)",
                    params![agent,fleet,input.preset_name,input.preset_version,snapshot,now(),expires_at,slot],
                )?;
                tx.execute("INSERT INTO fleet_slots(fleet_id,slot,generation,enabled,fulfilled,instance_id) VALUES(?,?,1,1,1,?)",params![fleet,slot,agent])?;
                event(tx,"instance.created",&agent,json!({"fleet_id":fleet}))?;
                ids.push(agent);
            }
            let response=json!({"fleet_id":fleet,"instance_ids":ids,"count":input.count,"mode":"finite","state":"completed","expires_at":expires_at});
            tx.execute("INSERT INTO commands(scope,key,fingerprint,response) VALUES('platform',?,?,?)",params![format!("spawn:{key}"),fingerprint,response.to_string()])?;
            Ok(response)
        })
    }
    pub fn transition(&self, agent: &str, action: &str) -> PResult<Value> {
        self.transaction(|tx| {
            crate::lifecycle::reconcile(tx)?;
            if action == "drain" {
                return crate::lifecycle::drain(tx, agent, false);
            }
            let state: String = tx
                .query_row("SELECT state FROM instances WHERE id=?", [agent], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| fault(404, "instance_not_found"))?;
            let next = match (state.as_str(), action) {
                ("ready" | "suspended", "terminate") => "terminated",
                ("ready", "suspend") => "suspended",
                ("suspended", "resume") => "ready",
                ("terminated", "terminate") => "terminated",
                ("suspended", "suspend") => "suspended",
                ("ready", "resume") => "ready",
                _ => return Err(fault(409, "invalid_transition_or_instance_busy")),
            };
            tx.execute(
                "UPDATE instances SET state=? WHERE id=?",
                params![next, agent],
            )?;
            event(
                tx,
                "instance.transitioned",
                agent,
                json!({"from":state,"to":next}),
            )?;
            Ok(json!({"id":agent,"state":next}))
        })
    }
    /// Low-level fixture for storage, provider and recovery tests.
    #[cfg(feature = "test-support")]
    pub fn enqueue(&self, agent: &str, input: &RunInput, key: &str) -> PResult<Value> {
        if input.text.trim().is_empty()
            || input.text.len() > crate::limits::RUN_INPUT_BYTES
            || key.is_empty()
            || key.len() > crate::limits::COMMAND_KEY_BYTES
        {
            return Err(fault(400, "invalid_run_or_idempotency_key"));
        }
        self.transaction(|tx| {
            let fingerprint = serde_json::to_string(input)?;
            let command = format!("run:{agent}:{key}");
            if let Some((old, response)) = tx
                .query_row(
                    "SELECT fingerprint,response FROM commands WHERE scope='platform' AND key=?",
                    [&command],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
            {
                if old != fingerprint {
                    return Err(fault(409, "idempotency_conflict"));
                }
                return Ok(serde_json::from_str(&response)?);
            }
            let state: String = tx
                .query_row("SELECT state FROM instances WHERE id=?", [agent], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| fault(404, "instance_not_found"))?;
            let expired: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM instances WHERE id=? AND expires_at<=?)",params![agent,now()],|r|r.get(0))?;
            if state != "ready" || expired {
                return Err(fault(409, "instance_not_ready"));
            }
            let run = id("run");
            tx.execute(
                "INSERT INTO runs(id,instance_id,state,input,created_at) VALUES(?,?,'queued',?,?)",
                params![run, agent, input.text, now()],
            )?;
            tx.execute("UPDATE instances SET state='busy' WHERE id=?", [agent])?;
            event(tx, "run.queued", &run, json!({"instance_id":agent}))?;
            let response = json!({"id":run,"instance_id":agent,"state":"queued"});
            tx.execute(
                "INSERT INTO commands(scope,key,fingerprint,response) VALUES('platform',?,?,?)",
                params![command, fingerprint, response.to_string()],
            )?;
            Ok(response)
        })
    }
    pub fn claim(&self) -> PResult<Option<Value>> {
        self.transaction(|tx| {
            crate::lifecycle::reconcile(tx)?;
            let row = tx.query_row(
                "SELECT r.id,r.instance_id,r.input,i.snapshot,coalesce(w.resume_count,0),r.state,json_extract(r.report,'$.question.id'),
                        coalesce(json_extract(r.report,'$.operator_paused'),0)
                 FROM runs r JOIN instances i ON i.id=r.instance_id
                 LEFT JOIN run_waits w ON w.run_id=r.id
                 WHERE r.state='queued' OR (r.state='waiting' AND w.wake_at<=? AND r.cancel_requested=0)
                 ORDER BY CASE r.state WHEN 'waiting' THEN w.wake_at ELSE r.created_at END,r.rowid LIMIT 1",
                [now()],
                |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,
                    row.get::<_,String>(3)?,row.get::<_,u32>(4)?,row.get::<_,String>(5)?,row.get::<_,Option<String>>(6)?,row.get::<_,bool>(7)?)),
            ).optional()?;
            let Some((run, agent, input, snapshot, mut resume_count, state, question, operator_resume)) = row else {
                return Ok(None);
            };
            if state == "waiting" {
                resume_count += 1;
                tx.execute("UPDATE run_waits SET resume_count=?,wake_at=NULL WHERE run_id=?",params![resume_count,run])?;
                tx.execute("DELETE FROM run_pauses WHERE run_id=?", [&run])?;
                event(tx,"run.resumed",&run,json!({"instance_id":agent,"resume_count":resume_count}))?;
            }
            tx.execute("UPDATE runs SET state='running',started_at=coalesce(started_at,?) WHERE id=?",params![now(),run])?;
            event(tx,"run.started",&run,json!({"instance_id":agent}))?;
            Ok(Some(json!({
                "id":run,"instance_id":agent,"input":input,"snapshot":serde_json::from_str::<Value>(&snapshot)?,
                "resume_count":resume_count,"user_answered":question.is_some(),"operator_resume":operator_resume,
            })))
        })
    }
    pub fn run_delivery_id(run: &str, resume_count: u32) -> String {
        if resume_count == 0 {
            run.to_owned()
        } else {
            format!("{run}:resume:{resume_count}")
        }
    }
    pub fn finish(&self, run: &str, agent: &str, state: &str, report: Value) -> PResult<()> {
        self.transaction(|tx| {
            finish_run(tx, run, agent, state, report)?;
            crate::lifecycle::reconcile(tx)
        })
    }
    pub fn cancel(&self, run: &str) -> PResult<Value> {
        self.transaction(|tx| {
            let (state,agent):(String,String)=tx.query_row("SELECT state,instance_id FROM runs WHERE id=?",[run],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(||fault(404,"run_not_found"))?;
            let cancelled = matches!(state.as_str(), "queued" | "waiting");
            if cancelled {
                cancel_parked_run(tx, run, &agent)?;
            } else if state == "running" {
                tx.execute("UPDATE runs SET cancel_requested=1 WHERE id=?",[run])?;
            }
            event(tx,"run.cancel_requested",run,json!({"previous_state":state}))?;
            crate::lifecycle::reconcile(tx)?;
            Ok(json!({"id":run,"state":if cancelled {"cancelled"} else {&state},"cancel_requested":cancelled || state=="running"}))
        })
    }
    pub fn cancel_requested(&self, run: &str) -> PResult<bool> {
        Ok(self
            .lock()?
            .query_row("SELECT cancel_requested FROM runs WHERE id=?", [run], |r| {
                r.get(0)
            })?)
    }
    pub fn recover_startup(&self) -> PResult<()> {
        self.transaction(|tx| {
            // Exclusive process lock must be held by the daemon before this method.
            let mut statement = tx.prepare(
                "SELECT r.id,r.instance_id,coalesce(w.resume_count,0)
                 FROM runs r LEFT JOIN run_waits w ON w.run_id=r.id WHERE r.state='running'",
            )?;
            let rows = statement
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, u32>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(statement);
            for (run, agent, resume_count) in rows {
                let existing = tx
                    .query_row("SELECT body FROM sessions WHERE id=?", [&agent], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?;
                let session = existing
                    .map(|body| serde_json::from_str::<Session>(&body))
                    .transpose()?;
                let delivery = serde_json::to_string(&(
                    "platform",
                    Self::run_delivery_id(&run, resume_count),
                ))?;
                let known = session.as_ref().and_then(|s| s.completed.get(&delivery));
                if resume_count > 0 && known.is_some_and(|report| {
                    report.error.as_ref().is_some_and(|e| e.code == "interrupted_before_dispatch")
                }) && tx.query_row("SELECT cancel_requested=0 FROM runs WHERE id=?", [&run], |r| r.get::<_,bool>(0))? {
                    // The answer is already in the task input log or session. Allocate
                    // a fresh delivery for a model turn that started no tools.
                    tx.execute("UPDATE run_waits SET resume_count=resume_count+1 WHERE run_id=?", [&run])?;
                    tx.execute("UPDATE runs SET state='queued' WHERE id=?", [&run])?;
                    tx.execute("UPDATE run_input_cursors SET closed=0 WHERE run_id=?", [&run])?;
                    event(tx,"run.recovered",&run,json!({"state":"queued"}))?;
                    continue;
                }
                let (state, report) = if let Some(report) = known {
                    let state = match report.error.as_ref().map(|e| e.code.as_str()) {
                        None => "completed",
                        Some("interrupted_outcome_unknown") => "interrupted",
                        Some("cancelled") => "cancelled",
                        Some(_) => "failed",
                    };
                    (state, serde_json::to_value(report)?)
                } else if resume_count > 0
                    && session
                        .as_ref()
                        .is_some_and(|s| !s.inputs.contains_key(&delivery))
                {
                    // The timer was claimed, but the next model turn was never admitted.
                    let cancelled: bool = tx.query_row(
                        "SELECT cancel_requested FROM runs WHERE id=?",
                        [&run],
                        |r| r.get(0),
                    )?;
                    if cancelled {
                        ("cancelled", json!({"error":{"code":"cancelled"}}))
                    } else {
                        tx.execute("UPDATE runs SET state='queued' WHERE id=?", [&run])?;
                        event(tx, "run.recovered", &run, json!({"state":"queued"}))?;
                        continue;
                    }
                } else {
                    (
                        "interrupted",
                        json!({"error":{"code":"interrupted_outcome_unknown"}}),
                    )
                };
                finish_run(tx, &run, &agent, state, report)?;
                let state: String =
                    tx.query_row("SELECT state FROM runs WHERE id=?", [&run], |r| r.get(0))?;
                event(tx, "run.recovered", &run, json!({"state":state}))?;
            }
            Ok(())
        })
    }
    pub fn run(&self, id: &str) -> PResult<Value> {
        let body: String = self.lock()?.query_row(
            "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,'report',json(report),'created_at',created_at,'started_at',started_at,'finished_at',finished_at) FROM runs WHERE id=?",
            [id], |r| r.get(0),
        ).optional()?.ok_or_else(|| fault(404, "run_not_found"))?;
        Ok(serde_json::from_str(&body)?)
    }
    pub fn instance_exists(&self, agent: &str) -> PResult<bool> {
        Ok(self.lock()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM instances WHERE id=?)",
            [agent],
            |r| r.get(0),
        )?)
    }
    pub fn active_sessions(&self) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut stmt =
            connection.prepare("SELECT id FROM instances WHERE state IN ('busy','draining')")?;
        Ok(stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }
    pub fn list(&self, table: &str) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let sql = match table {
            "presets" => {
                "SELECT json_object('name',name,'version',version,'definition',json(body),'configuration',json((SELECT value FROM settings WHERE key='preset-configuration:' || name || '@' || version)),'created_at',created_at) FROM presets WHERE retired=0 ORDER BY CASE WHEN (name='default-ant' AND version='2.0.0') OR (name IN ('worker-ant','soldier-ant') AND version='1.0.0') THEN 0 ELSE 1 END,created_at DESC LIMIT ?"
            }
            "plugins" => {
                "SELECT json_object('id',id,'version',version,'definition',json(body),'digest',digest,'created_at',created_at) FROM plugins WHERE kind='prompt-bundle' ORDER BY created_at DESC LIMIT ?"
            }
            "instances" => {
                "SELECT json_object('id',id,'fleet_id',fleet_id,'preset_name',preset_name,'preset_version',preset_version,'state',state,'created_at',created_at,'snapshot',json(snapshot),'expires_at',expires_at,'slot',slot,'generation',generation) FROM instances ORDER BY (state != 'terminated') DESC,created_at DESC,id LIMIT ?"
            }
            "runs" => {
                "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,'report',json(report),'created_at',created_at,'started_at',started_at,'finished_at',finished_at) FROM runs ORDER BY created_at DESC,rowid DESC LIMIT ?"
            }
            _ => return Err(fault(404, "collection_not_found")),
        };
        let limit = if table == "runs" {
            crate::limits::SNAPSHOT_RUNS
        } else {
            crate::limits::SNAPSHOT_COLLECTION
        };
        let mut stmt = connection.prepare(sql)?;
        let rows = stmt
            .query_map([limit], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|body| Ok(serde_json::from_str(&body)?))
            .collect()
    }
    pub fn events(&self, after: i64) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut stmt = connection.prepare(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 AND seq>? ORDER BY seq LIMIT 200",
        )?;
        let rows = stmt
            .query_map([after], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(|(seq,kind,subject,body,at)|Ok(json!({"seq":seq,"kind":kind,"subject":subject,"data":serde_json::from_str::<Value>(&body)?,"at":at}))).collect()
    }
    pub fn latest_events(&self, limit: i64) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut stmt = connection.prepare(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 ORDER BY seq DESC LIMIT ?",
        )?;
        let mut rows = stmt
            .query_map([limit], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.reverse();
        rows.into_iter().map(|(seq,kind,subject,body,at)|Ok(json!({"seq":seq,"kind":kind,"subject":subject,"data":serde_json::from_str::<Value>(&body)?,"at":at}))).collect()
    }
    pub fn record(&self, kind: &str, subject: &str, body: Value) -> PResult<()> {
        self.transaction(|tx| event(tx, kind, subject, body))
    }
}
fn finish_run(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    mut state: &str,
    report: Value,
) -> PResult<()> {
    let (cancelled, resumed, previous) = tx
        .query_row(
            "SELECT r.cancel_requested,coalesce(w.resume_count,0)>0,r.report FROM runs r
         LEFT JOIN run_waits w ON w.run_id=r.id
         WHERE r.id=? AND r.instance_id=? AND r.state='running'",
            params![run, agent],
            |r| {
                Ok((
                    r.get::<_, bool>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| fault(409, "run_not_owned"))?;
    let mut report = if resumed {
        merge_resumed_report(previous.as_deref(), report)?
    } else {
        report
    };
    let pause_requested: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=?)",
        [run], |row| row.get(0),
    )?;
    if pause_requested && !cancelled && !outcome_unknown(&report)
        && (state == "completed" || report["error"]["code"] == "cancelled")
    {
        if let Some(fields) = report.as_object_mut() {
            fields.remove("error");
            fields.remove("wait");
            fields.remove("question");
        }
        report["operator_paused"] = json!(true);
        tx.execute(
            "INSERT INTO run_waits(run_id,wake_at) VALUES(?,NULL)
             ON CONFLICT(run_id) DO UPDATE SET wake_at=NULL",
            [run],
        )?;
        tx.execute("UPDATE run_input_cursors SET closed=0 WHERE run_id=?", [run])?;
        tx.execute(
            "UPDATE runs SET state='waiting',report=? WHERE id=?",
            params![report.to_string(), run],
        )?;
        event(tx, "run.paused", run, json!({"instance_id":agent}))?;
        return Ok(());
    }
    if state == "completed" && !report["question"].is_null() && !outcome_unknown(&report) {
        let question: ant3::UserQuestion = serde_json::from_value(report["question"].clone())?;
        if !cancelled {
            let count: u32 = tx.query_row(
                "SELECT coalesce((SELECT resume_count FROM run_waits WHERE run_id=?),0)",
                [run], |row| row.get(0),
            )?;
            let id = format!("{run}:{count}");
            report["question"] = json!({"id":id,"prompt":question.prompt,"choices":question.choices});
            tx.execute(
                "INSERT INTO run_waits(run_id,wake_at) VALUES(?,NULL) ON CONFLICT(run_id) DO UPDATE SET wake_at=NULL",
                [run],
            )?;
            tx.execute("UPDATE runs SET state='waiting',report=? WHERE id=?",params![report.to_string(),run])?;
            event(tx,"run.question",run,report["question"].clone())?;
            return Ok(());
        }
        state = "cancelled";
        report["error"] = json!({"code":"cancelled"});
    }
    if outcome_unknown(&report) {
        state = "interrupted";
        if let Some(fields) = report.as_object_mut() {
            fields.remove("wait");
        fields.remove("question");
        }
    } else if state == "completed" && !report["wait"].is_null() {
        let wait: ant3::TimerWait = serde_json::from_value(report["wait"].clone())?;
        if !cancelled {
            tx.execute(
                "INSERT INTO run_waits(run_id,wake_at) VALUES(?,?) ON CONFLICT(run_id) DO UPDATE SET wake_at=excluded.wake_at",
                params![run,wait.wake_at_ms],
            )?;
            tx.execute(
                "UPDATE runs SET state='waiting',report=? WHERE id=?",
                params![report.to_string(), run],
            )?;
            event(
                tx,
                "run.waiting",
                run,
                json!({"instance_id":agent,"wake_at_ms":wait.wake_at_ms,"reason":wait.reason}),
            )?;
            return Ok(());
        }
        state = "cancelled";
        report
            .as_object_mut()
            .expect("wait is an object field")
            .remove("wait");
        report["error"] = json!({"code":"cancelled"});
    }
    if let Some(fields) = report.as_object_mut() {
        fields.remove("wait");
        fields.remove("question");
    }
    settle_run(tx, run, agent, state, &report)
}

fn merge_resumed_report(previous: Option<&str>, mut current: Value) -> PResult<Value> {
    let previous: Value = previous
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or(Value::Null);
    if let Some(mut observations) = previous["observations"].as_array().cloned() {
        if let Some(current) = current["observations"].as_array() {
            observations.extend(current.iter().cloned());
        }
        current["observations"] = json!(observations);
    }
    for field in ["generation_ms", "execution_ms"] {
        if let Some(elapsed) = previous[field].as_u64() {
            current[field] = json!(elapsed.saturating_add(current[field].as_u64().unwrap_or(0)));
        }
    }
    if let Some(old) = previous["usage"].as_object() {
        if let Some(usage) = current["usage"].as_object_mut() {
            for field in ["input", "output", "cached_input"] {
                let sum = old
                    .get(field)
                    .and_then(Value::as_u64)
                    .zip(usage.get(field).and_then(Value::as_u64))
                    .map(|(earlier, later)| earlier.saturating_add(later));
                if let Some(sum) = sum {
                    usage.insert(field.into(), json!(sum));
                } else {
                    usage.remove(field);
                }
            }
        } else {
            current["usage"] = previous["usage"].clone();
        }
    }
    Ok(current)
}

pub(crate) fn cancel_parked_run(tx: &Transaction<'_>, run: &str, agent: &str) -> PResult<()> {
    let previous: Option<String> =
        tx.query_row("SELECT report FROM runs WHERE id=?", [run], |r| r.get(0))?;
    let mut report: Value = previous
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_else(|| json!({}));
    if let Some(fields) = report.as_object_mut() {
        fields.remove("wait");
        fields.remove("question");
    }
    report["error"] = json!({"code":"cancelled"});
    tx.execute("UPDATE runs SET cancel_requested=1 WHERE id=?", [run])?;
    settle_run(tx, run, agent, "cancelled", &report)
}

fn settle_run(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    state: &str,
    report: &Value,
) -> PResult<()> {
    tx.execute("DELETE FROM run_waits WHERE run_id=?", [run])?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    tx.execute(
        "UPDATE runs SET state=?,report=?,finished_at=? WHERE id=?",
        params![state, report.to_string(), now(), run],
    )?;
    tx.execute(
        "UPDATE instances SET state='ready' WHERE id=? AND state='busy'",
        [agent],
    )?;
    event(
        tx,
        "run.settled",
        run,
        json!({"instance_id":agent,"state":state}),
    )?;
    crate::energy::settle(tx, run, report)?;
    Ok(())
}

pub(crate) fn event(tx: &Transaction<'_>, kind: &str, subject: &str, body: Value) -> PResult<()> {
    tx.execute(
        "INSERT INTO events(kind,subject,body,at) VALUES(?,?,?,?)",
        params![kind, subject, body.to_string(), now()],
    )?;
    Ok(())
}

pub(crate) fn ledger_event(
    tx: &Transaction<'_>, kind: &str, root: &str, run: Option<&str>, body: Value, at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT INTO events(kind,subject,body,at,ledger_root_id,ledger_run_id)
         VALUES(?1,?2,?3,?4,?2,?5) ON CONFLICT DO NOTHING",
        params![kind, root, body.to_string(), at, run],
    )? == 1)
}

#[async_trait::async_trait]
impl SessionStore for Store {
    async fn load(&self, id: &str) -> HResult<Session> {
        self.0.load(id).await
    }
    async fn save(&self, id: &str, expected_revision: u64, session: &Session) -> HResult<()> {
        self.0.save(id, expected_revision, session).await
    }
}
