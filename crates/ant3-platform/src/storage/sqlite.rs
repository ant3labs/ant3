use ant3_plugin_api::lease::RunLease;
use ant3_storage::error::{Fault, PResult, fault};
use ant3_storage::now;
use crate::{
    scheduling::leases::require_dispatched_lease,
};
use ant3::{
    Result as HResult,
    session::{Session, SessionStore},
};
use rusqlite::{Connection, Transaction};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone)]
pub struct Store {
    database: ant3_storage::Database,
    board_registry: ant3_storage::registry::board::BoardRegistry,
    pub(crate) core_runtime: Arc<crate::core_host::CoreRuntime>,
    execution_lease: Option<Arc<RunLease>>,
    pub(crate) web_pages: Arc<Mutex<crate::board::PageCache>>,
    pub(crate) startup_models: Arc<std::collections::BTreeMap<String, Arc<ant3_models::Provider>>>,
    pub(super) model_services: Arc<Mutex<(u64, ant3_models::Models)>>,
    shell_cwd: Option<Arc<Path>>,
    imported_history_path: Arc<Path>,
}

pub use super::model_services::ModelServiceInput;

impl Store {
    pub fn open(path: &Path) -> PResult<Self> {
        let database = ant3_storage::Database::open(path)?;
        database.upgrade()?;
        database.prepare_model_experience_views()?;
        let models = super::model_services::load(database.model_service_records()?)?;
        let board_registry = ant3_storage::registry::board::BoardRegistry::new(database.clone());
        let store=Self {
            database,
            board_registry,
            core_runtime: Arc::new(crate::core_host::CoreRuntime::new()?),
            execution_lease: None,
            web_pages: Arc::default(),
            startup_models: Arc::default(),
            model_services: Arc::new(Mutex::new((0, models))),
            shell_cwd: None,
            imported_history_path: path.into(),
        };
        store.core_status()?;
        Ok(store)
    }
    pub fn set_workspace_root(&self, root: &Path) -> PResult<()> {
        self.database.set_workspace_root(root)
    }

    pub fn set_shell_cwd(&mut self, cwd: PathBuf) {
        self.shell_cwd = Some(cwd.into());
    }

    pub fn shell_cwd(&self) -> Option<&Path> {
        self.shell_cwd.as_deref()
    }

    pub fn set_imported_history_path(&mut self, path: PathBuf) {
        self.imported_history_path = path.into();
    }

    pub(crate) fn imported_history_path(&self) -> &Path {
        &self.imported_history_path
    }

    pub fn workspace_root(&self) -> PResult<PathBuf> {
        self.database.workspace_root()
    }
    pub fn setting_json(&self, key: &str) -> PResult<Option<String>> {
        self.database.setting_json(key)
    }
    pub fn ensure_prompt_cache_namespace(&self) -> PResult<String> {
        self.database.ensure_prompt_cache_namespace()
    }
    pub fn set_setting_json(&self, key: &str, value: &str) -> PResult<()> {
        self.database.set_setting_json(key, value)
    }
    pub fn owned_workspace_ids(&self) -> PResult<std::collections::HashSet<String>> {
        self.database.owned_workspace_ids()
    }
    pub fn desktop_provider_connections(&self) -> PResult<std::collections::BTreeMap<String, bool>> {
        self.database.desktop_provider_connections()
    }
    pub fn model_service_records(
        &self,
    ) -> PResult<Vec<ant3_storage::repositories::models::ModelServiceRecord>> {
        self.database.model_service_records()
    }
    pub(crate) fn storage_next_board_title(
        &self,
    ) -> PResult<Option<ant3_storage::repositories::board_titles::BoardTitleRecord>> {
        self.database.next_board_title()
    }
    pub(crate) fn storage_finish_board_title(
        &self,
        task: &str,
        initial_title: &str,
        title: &str,
    ) -> PResult<()> {
        self.database.finish_board_title(task, initial_title, title)
    }
    pub fn model_service_for_protocol(
        &self,
        protocol: &str,
    ) -> PResult<Option<ant3_storage::repositories::models::ModelServiceRecord>> {
        self.database.model_service_for_protocol(protocol)
    }
    pub fn model_service_key(
        &self,
        id: Option<&str>,
        protocol: &str,
        base_url: &str,
    ) -> PResult<String> {
        self.database.model_service_key(id, protocol, base_url)
    }
    pub fn model_service_default_model(&self, id: &str) -> PResult<Option<String>> {
        self.database.model_service_default_model(id)
    }
    pub fn save_model_service_record(
        &self,
        record: &ant3_storage::repositories::models::ModelServiceWrite<'_>,
    ) -> PResult<()> {
        self.database.save_model_service(record)
    }
    pub fn model_service_exists(&self, id: &str) -> PResult<bool> {
        self.database.model_service_exists(id)
    }
    pub fn delete_model_service(&self, id: &str) -> PResult<()> {
        self.database.delete_model_service(id)
    }
    pub fn set_default_model_service(&self, id: &str) -> PResult<()> {
        self.database.set_default_model_service(id)
    }
    pub fn storage_information_sources(
        &self,
        kind: &str,
        query: &str,
        limit: u64,
        offset: u64,
        explore: bool,
    ) -> PResult<(Vec<Value>, bool)> {
        self.database.information_sources(kind, query, limit, offset, explore)
    }
    pub fn storage_source_candidates(&self, task: &str, words: &str) -> PResult<Vec<Value>> {
        self.database.source_candidates(task, words)
    }
    pub fn record_site_in_storage(
        &self,
        host: &str,
        outcome: &str,
        kind: Option<&str>,
        topics: &[&str],
    ) -> PResult<bool> {
        self.database.record_site(host, outcome, kind, topics)
    }
    pub fn command_count_for_scope(&self, scope: &str) -> PResult<usize> {
        self.database.command_count_for_scope(scope)
    }
    pub fn operation_fleet_active(&self, fleet: &str) -> PResult<bool> {
        self.database.operation_fleet_active(fleet)
    }
    pub fn operation_fleet_active_count(&self, fleet: &str) -> PResult<usize> {
        self.database.operation_fleet_active_count(fleet)
    }
    pub fn run_has_operation(&self, run: &str, scope: &str) -> PResult<bool> {
        self.database.run_has_operation(run, scope)
    }
    pub fn reserve_workshop_command(
        &self,
        workshop: &str,
        key: &str,
        fingerprint: &str,
        owner: &str,
        body: &str,
        created_at: i64,
    ) -> PResult<ant3_storage::repositories::workshop::CommandOwner> {
        self.database.reserve_workshop_command(
            workshop, key, fingerprint, owner, body, created_at,
        )
    }
    pub fn finish_workshop_command(
        &self,
        workshop: &str,
        key: &str,
        fingerprint: &str,
        status: u16,
    ) -> PResult<()> {
        self.database
            .finish_workshop_command(workshop, key, fingerprint, status)
    }
    pub fn workshop_command_owner(&self, workshop: &str, key: &str) -> PResult<Option<String>> {
        self.database.workshop_command_owner(workshop, key)
    }
    pub fn stale_workshop_commands(
        &self,
        workshop: &str,
        before: i64,
        limit: usize,
    ) -> PResult<Vec<String>> {
        self.database.stale_workshop_commands(workshop, before, limit)
    }
    pub fn touch_workshop_command(&self, workshop: &str, key: &str, at: i64) -> PResult<()> {
        self.database.touch_workshop_command(workshop, key, at)
    }
    pub fn running_workshop_tasks(&self) -> PResult<usize> {
        self.database.running_workshop_tasks()
    }
    pub fn workshop_membership_body(&self) -> PResult<Option<String>> {
        self.database.workshop_membership_body()
    }
    pub fn workshop_mirror(&self, workshop: &str, peer: &str) -> PResult<Option<(i64, String)>> {
        self.database.workshop_mirror(workshop, peer)
    }
    pub fn cleanup_workshop_ceilings(&self, peer_ids: &[String]) -> PResult<()> {
        self.database.cleanup_workshop_ceilings(peer_ids)
    }
    pub fn prepare_workshop_knowledge(&self) -> PResult<()> {
        self.database.prepare_workshop_knowledge()
    }
    pub fn workshop_checkpoint(
        &self,
        workshop: &str,
        key: &str,
        run: &str,
    ) -> PResult<Option<ant3_storage::repositories::workshop::WorkshopCheckpointRecord>> {
        self.database.workshop_checkpoint(workshop, key, run)
    }
    pub fn terminal_workshop_run(
        &self,
        workshop: &str,
        task: &str,
        run: &str,
    ) -> PResult<Option<ant3_storage::repositories::workshop::WorkshopTerminalRun>> {
        self.database.terminal_workshop_run(workshop, task, run)
    }
    pub fn insert_workshop_checkpoint(
        &self,
        checkpoint: &ant3_storage::repositories::workshop::WorkshopCheckpointInsert<'_>,
    ) -> PResult<()> {
        self.database.insert_workshop_checkpoint(checkpoint)
    }
    pub fn pending_workshop_checkpoints(
        &self,
        workshop: &str,
        target: &str,
        now: i64,
    ) -> PResult<Vec<String>> {
        self.database
            .pending_workshop_checkpoints(workshop, target, now)
    }
    pub fn workshop_lineage_exists(&self, workshop: &str, previous_run: &str) -> PResult<bool> {
        self.database.workshop_lineage_exists(workshop, previous_run)
    }
    pub fn workshop_lineage(
        &self,
        workshop: &str,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopLineageRecord>> {
        self.database.workshop_lineage(workshop)
    }
    pub fn incarnated_agents(&self) -> PResult<Vec<(String, String)>> {
        self.database.incarnated_agents()
    }
    pub fn workshop_placements(
        &self,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopPlacement>> {
        self.database.workshop_placements()
    }
    pub fn workshop_offers(
        &self,
        workshop: &str,
        now: i64,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopOfferRecord>> {
        self.database.workshop_offers(workshop, now)
    }
    pub fn workshop_participation_exists(&self, workshop: &str, root: &str) -> PResult<bool> {
        self.database.workshop_participation_exists(workshop, root)
    }
    pub fn workshop_participation_records(
        &self,
        workshop: &str,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopParticipationRecord>> {
        self.database.workshop_participation_records(workshop)
    }
    pub fn workspace_artifact_chunk(
        &self,
        artifact: &str,
        digest: &str,
        offset: usize,
        chunk_size: usize,
    ) -> PResult<Vec<u8>> {
        self.database
            .workspace_artifact_chunk(artifact, digest, offset, chunk_size)
    }
    pub fn cached_workshop_chunk(
        &self,
        key: &ant3_storage::repositories::workshop::WorkshopChunkKey<'_>,
    ) -> PResult<Option<Vec<u8>>> {
        self.database.cached_workshop_chunk(key)
    }
    pub fn save_workshop_chunk(
        &self,
        key: &ant3_storage::repositories::workshop::WorkshopChunkKey<'_>,
        body: &[u8],
        checksum: &str,
    ) -> PResult<()> {
        self.database.save_workshop_chunk(key, body, checksum)
    }
    pub fn discard_workshop_artifact(
        &self,
        key: &ant3_storage::repositories::workshop::WorkshopChunkKey<'_>,
    ) -> PResult<()> {
        self.database.discard_workshop_artifact(key)
    }
    pub fn save_workshop_replica(
        &self,
        workshop: &str,
        source: &str,
        artifact: &str,
        digest: &str,
        bytes: usize,
        verified_at: i64,
    ) -> PResult<()> {
        self.database
            .save_workshop_replica(workshop, source, artifact, digest, bytes, verified_at)
    }
    pub fn next_workshop_artifact(&self, workshop: &str, device: &str) -> PResult<Option<String>> {
        self.database.next_workshop_artifact(workshop, device)
    }
    pub fn workshop_snapshot_version(&self) -> PResult<i64> {
        self.database.workshop_snapshot_version()
    }
    pub fn workshop_messages_after(
        &self,
        after: i64,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopMessage>> {
        self.database.workshop_messages_after(after)
    }
    pub fn workshop_public_presets(&self) -> PResult<Vec<String>> {
        self.database.workshop_public_presets()
    }
    pub fn workshop_experience(
        &self,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopExperience>> {
        self.database.workshop_experience()
    }
    pub fn workshop_chat_cursor(&self, workshop: &str, peer: &str) -> PResult<i64> {
        self.database.workshop_chat_cursor(workshop, peer)
    }
    pub fn workshop_activity_cursor(&self, workshop: &str, peer: &str) -> PResult<i64> {
        self.database.workshop_activity_cursor(workshop, peer)
    }
    pub fn missing_preset_definition(&self, name: &str, version: &str) -> PResult<bool> {
        self.database.missing_preset_definition(name, version)
    }
    pub fn replace_workshop_knowledge(
        &self,
        workshop: &str,
        peer: &str,
        rows: &[ant3_storage::repositories::workshop::WorkshopKnowledgeRow<'_>],
    ) -> PResult<()> {
        self.database.replace_workshop_knowledge(workshop, peer, rows)
    }
    pub fn workshop_settlement_rows(
        &self,
        workshop: &str,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopSettlementRow>> {
        self.database.workshop_settlement_rows(workshop)
    }
    pub fn workshop_records(&self, workshop: &str) -> PResult<Vec<(String, String)>> {
        self.database.workshop_records(workshop)
    }
    pub fn workshop_current_records(&self) -> PResult<Vec<(String, String)>> {
        self.database.workshop_current_records()
    }
    pub fn save_workshop_record(&self, workshop: &str, key: &str, body: &str) -> PResult<()> {
        self.database.save_workshop_record(workshop, key, body)
    }
    pub fn delete_colony_memory_document(&self, id: &str) -> PResult<()> {
        self.database.delete_colony_memory_document(id)
    }
    pub fn colony_memory_document_fits(
        &self,
        id: &str,
        name: &str,
        additional_bytes: usize,
    ) -> PResult<bool> {
        self.database
            .colony_memory_document_fits(id, name, additional_bytes)
    }
    pub fn upsert_colony_memory_document(&self, id: &str, name: &str, text: &str) -> PResult<()> {
        self.database.upsert_colony_memory_document(id, name, text)
    }
    pub fn clear_learned_memory(&self, id: &str, user_kind: bool, scope: &str) -> PResult<()> {
        self.database.clear_learned_memory(id, user_kind, scope)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_learned_memory(
        &self,
        id: &str,
        kind: &str,
        scope: &str,
        name: &str,
        text: &str,
        observed: i64,
        expires: Option<i64>,
        corrected: i64,
    ) -> PResult<bool> {
        self.database.upsert_learned_memory(
            id, kind, scope, name, text, observed, expires, corrected,
        )
    }
    pub fn save_preset_configuration(
        &self,
        key: &str,
        instructions: &str,
        preset: &str,
        at: i64,
    ) -> PResult<bool> {
        self.database
            .save_preset_configuration(key, instructions, preset, at)
    }
    pub fn save_workshop_permission_ceiling(
        &self,
        peer: &str,
        body: &str,
        at: i64,
    ) -> PResult<()> {
        self.database.save_workshop_permission_ceiling(peer, body, at)
    }
    pub fn replace_workshop_experience(
        &self,
        device: &str,
        rows: &[(String, String, u32, u32, i64)],
    ) -> PResult<()> {
        self.database.replace_workshop_experience(device, rows)
    }
    pub fn import_workshop_chat_message(
        &self,
        workshop: &str,
        peer: &str,
        seq: i64,
        at: i64,
        body: &str,
        reply_seq: Option<i64>,
    ) -> PResult<bool> {
        self.database
            .import_workshop_chat_message(workshop, peer, seq, at, body, reply_seq)
    }
    pub fn save_workshop_mirror(
        &self,
        workshop: &str,
        peer: &str,
        version: i64,
        body: &str,
    ) -> PResult<()> {
        self.database.save_workshop_mirror(workshop, peer, version, body)
    }
    pub fn workshop_model_started(&self, run: &str) -> PResult<Option<String>> {
        self.database.workshop_model_started(run)
    }
    pub fn workshop_lineage_agent(
        &self,
        workshop: &str,
        task: &str,
    ) -> PResult<Option<String>> {
        self.database.workshop_lineage_agent(workshop, task)
    }
    pub fn mark_workshop_participation_sent(&self, workshop: &str, root: &str) -> PResult<()> {
        self.database.mark_workshop_participation_sent(workshop, root)
    }
    pub fn record_workshop_settlement(
        &self,
        workshop: &str,
        root: &str,
        subject: &str,
        body: &str,
        at: i64,
    ) -> PResult<()> {
        self.database
            .record_workshop_settlement(workshop, root, subject, body, at)
    }
    pub fn workshop_root_participation_exists(&self, workshop: &str, task: &str) -> PResult<bool> {
        self.database.workshop_root_participation_exists(workshop, task)
    }
    pub fn workshop_activity_rows(
        &self,
        workshop: &str,
        after: i64,
        peer: &str,
    ) -> PResult<Vec<ant3_storage::repositories::workshop::WorkshopActivityRow>> {
        self.database.workshop_activity_rows(workshop, after, peer)
    }
    pub fn import_workshop_activity(
        &self,
        workshop: &str,
        peer: &str,
        root: &str,
        seq: i64,
        at: i64,
        body: &str,
    ) -> PResult<bool> {
        self.database
            .import_workshop_activity(workshop, peer, root, seq, at, body)
    }
    pub fn record_remote_tool_completion(
        &self,
        run: &str,
        worker: &str,
        name: &str,
        call_id: &str,
        body: Value,
    ) -> PResult<()> {
        self.board_transaction(|tx| {
            ant3_storage::Database::record_remote_tool_completion_tx(
                tx, run, worker, name, call_id, body,
            )
        })
    }
    pub fn clear_remote_worker_connection(&self, token: &str) -> PResult<()> {
        self.database.clear_remote_worker_connection(token)
    }
    pub fn has_active_runs(&self) -> PResult<bool> {
        self.database.has_active_runs()
    }
    pub fn pending_root_tasks(
        &self,
        self_select: bool,
        at: i64,
        preset_name: &str,
        preset_version: &str,
    ) -> PResult<Vec<String>> {
        self.database
            .pending_root_tasks(self_select, at, preset_name, preset_version)
    }
    pub fn preset_available(&self, name: &str, version: &str) -> PResult<bool> {
        self.database.preset_available(name, version)
    }
    pub fn active_board_members(&self, root: &str) -> PResult<usize> {
        self.database.active_board_members(root)
    }
    pub fn board_routing_status_from_storage(&self) -> PResult<Vec<Value>> {
        self.database.board_routing_status()
    }
    pub fn memory() -> PResult<Self> {
        Self::open(Path::new(":memory:"))
    }
    pub(crate) fn lock(&self) -> PResult<MutexGuard<'_, Connection>> {
        self.database.lock()
    }

    pub(crate) fn board_registry(&self) -> &ant3_storage::registry::board::BoardRegistry {
        &self.board_registry
    }

    pub(crate) fn database(&self) -> &ant3_storage::Database {
        &self.database
    }
    /// Bind the execution's Store and tool clones to its dispatch lease.
    pub fn for_execution(&self, lease: RunLease) -> Self {
        let mut store = self.clone();
        store.execution_lease = Some(Arc::new(lease));
        store
    }

    fn execution_transaction<T>(
        &self,
        tx: &Transaction<'_>,
        f: impl FnOnce(&Transaction<'_>) -> PResult<T>,
    ) -> PResult<T> {
        if let Some(lease) = &self.execution_lease {
            require_dispatched_lease(tx, lease)?;
            let value = f(tx)?;
            require_dispatched_lease(tx, lease)?;
            Ok(value)
        } else {
            f(tx)
        }
    }

    pub fn transaction<T>(&self, f: impl FnOnce(&Transaction<'_>) -> PResult<T>) -> PResult<T> {
        self.database.transaction(|tx| self.execution_transaction(tx, f))
    }
    pub(crate) fn board_transaction<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> PResult<T>,
    ) -> PResult<T> {
        self.database.immediate_transaction(|tx| self.execution_transaction(tx, f))
    }

    pub fn list(&self, table: &str) -> PResult<Vec<Value>> {
        self.database.list_collection(table)
    }
    pub fn events(&self, after: i64) -> PResult<Vec<Value>> {
        self.database.events_after(after)
    }
    pub fn latest_events(&self, limit: i64) -> PResult<Vec<Value>> {
        self.database.latest_events(limit)
    }
    pub fn record(&self, kind: &str, subject: &str, body: Value) -> PResult<()> {
        // Acquire the writer before reading the worker lease. A deferred
        // transaction cannot upgrade a stale WAL snapshot after another commit.
        self.board_transaction(|tx| event(tx, kind, subject, body))
    }
}
pub(crate) fn event(tx: &Transaction<'_>, kind: &str, subject: &str, body: Value) -> PResult<()> {
    ant3_storage::repositories::events::append_tx(tx, kind, subject, &body, now())
}

pub(crate) fn ledger_event(
    tx: &Transaction<'_>, kind: &str, root: &str, run: Option<&str>, body: Value, at: i64,
) -> PResult<bool> {
    ant3_storage::repositories::events::append_ledger_tx(tx, kind, root, run, &body, at)
}

#[async_trait::async_trait]
impl SessionStore for Store {
    async fn load(&self, id: &str) -> HResult<Session> {
        self.database.load(id).await
    }
    async fn save(&self, id: &str, expected_revision: u64, session: &Session) -> HResult<()> {
        self.board_transaction(|tx| {
            ant3_storage::Database::save_session(tx, id, expected_revision, session)
                .map_err(|error| fault(409, &error.code))
        })
        .map_err(session_error)
    }
}

pub(crate) fn session_error(error: Fault) -> ant3::Error {
    ant3::Error::new(if error.0 == 409 { error.1.as_str() } else { "session_storage" })
}
