//! Host capabilities required by the Worker runtime.
//!
//! The contract lives with Worker because Platform owns its implementation.
//! Keeping the boundary here lets Platform assemble and invoke Worker without
//! making the execution crate depend on the control-plane crate.

use ant3::{
    session::{OperatorInput, Session, SessionCheckpoint, SessionStore},
    skills::Skill,
};
use ant3_models::{Models, Protocol, Provider};
use ant3_plugin_api::tool::{PublicPage, ToolEffectPolicy};
use ant3_plugin_api::{
    Plugin,
    execution::Configuration,
    lease::{ClaimedRun, RunLease},
    permissions::{ApprovalMode, ExecutionPermissions},
    workspace::{PublishInput, WriteInput},
};
use ant3_storage::{error::PResult, registry::board::AttachmentSource};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone)]
pub struct LearningJob {
    pub provider: Arc<ant3_models::Provider>,
    pub run: String,
    pub request: String,
    pub report: Value,
}

#[derive(Clone)]
pub struct Host(Arc<dyn WorkerHost>);

impl Host {
    pub fn new(host: Arc<dyn WorkerHost>) -> Self {
        Self(host)
    }
}

impl std::ops::Deref for Host {
    type Target = dyn WorkerHost;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

pub type WorkspaceReader<'a> = dyn FnMut(&str, &str) -> PResult<(std::fs::File, u64)> + 'a;
pub type OperatorInputFiles = (OperatorInput, Vec<(usize, std::ops::Range<usize>)>);

#[derive(Clone, Debug)]
pub struct ExecutionSettings {
    pub collaboration: bool,
    pub collaboration_guidance: String,
    pub core_enabled: bool,
    pub unknown_energy_cost: i64,
    pub context: ant3_plugin_api::model::ContextSettings,
    pub budgets: ant3_plugin_api::model::RunBudgetSettings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunUsage {
    pub rounds: u64,
    pub tool_calls: u64,
    pub tokens: u64,
    pub started_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct WorkerTitle {
    pub task: String,
    pub initial_title: String,
    pub request: String,
    pub attachments: Vec<String>,
}

pub struct ToolEffectStart<'a> {
    pub attempt_id: &'a str,
    pub call_id: &'a str,
    pub tool: &'a str,
    pub effect_policy: ToolEffectPolicy,
    pub effect_key: Option<&'a str>,
    pub args_digest: &'a str,
}

pub struct ToolEffectFinish<'a> {
    pub attempt_id: &'a str,
    pub call_id: &'a str,
    pub status: &'a str,
    pub result_digest: Option<&'a str>,
}

pub trait ExecutionHost: Send + Sync {
    fn session_store(&self) -> Arc<dyn SessionStore>;
    fn execution_settings(&self) -> PResult<ExecutionSettings>;
    fn ensure_run_config(&self, run: &str, snapshot: &Value) -> PResult<()>;
    fn check_execution_tool(&self, name: &str) -> PResult<()>;
    fn configured_models(&self, defaults: &Models) -> (u64, Models);
    fn configured_preset_provider(
        &self,
        configuration: &Configuration,
        models: &Models,
        name: &str,
        version: &str,
        protocol: &Protocol,
    ) -> PResult<Arc<Provider>>;
    fn workshop_permissions(&self, kind: ExecutionRole) -> PResult<ExecutionPermissions>;
    fn max_concurrent_runs(&self) -> PResult<usize>;
    fn shell_cwd(&self) -> Option<PathBuf>;
    fn execution_prompt(&self, task: &Value) -> PResult<String>;
    fn user_skills(&self, configuration: &Configuration) -> PResult<Vec<Arc<dyn Skill>>>;
    fn core_plugin_for_run(&self, run: &str) -> PResult<Arc<dyn Plugin>>;
    fn manage_skill(&self, run: &str, name: &str, args: Value) -> PResult<Value>;
    fn execute_automation(&self, run: &str, name: &str, args: Value) -> PResult<Value>;
    fn contribution_active(&self, kind: &str, id: &str) -> PResult<bool>;
    fn queue_memory_learning(&self, job: LearningJob) -> PResult<bool>;
    fn default_acp_model(&self, executor: &str) -> Option<String>;
    fn prompt_cache_namespace(&self) -> PResult<String>;
    fn active_sessions(&self) -> PResult<Vec<String>>;
    fn resuming_user_answer(&self, agent: &str) -> PResult<bool>;
    fn run_should_stop(&self, run: &str) -> PResult<bool>;
    fn run_usage(&self, run: &str) -> PResult<RunUsage>;
    fn record_run_round(&self, run: &str) -> PResult<RunUsage>;
    fn record_run_tool_call(&self, run: &str) -> PResult<RunUsage>;
    fn record_run_tokens(&self, run: &str, tokens: u64) -> PResult<RunUsage>;
    fn check_stalled_runs(&self, timeout_ms: i64) -> PResult<usize>;
    fn begin_tool_effect(&self, effect: ToolEffectStart<'_>) -> PResult<()>;
    fn finish_tool_effect(&self, effect: ToolEffectFinish<'_>) -> PResult<()>;
    fn tool_effect_statuses(
        &self,
        attempt_id: &str,
    ) -> PResult<BTreeMap<String, String>>;
    fn core_enabled(&self) -> PResult<bool>;
    fn plugin_states(&self) -> PResult<BTreeMap<String, bool>>;
    fn enabled_mcp_connections(
        &self,
    ) -> PResult<Vec<ant3_storage::repositories::mcp_connections::McpConnectionRecord>>;
    fn mcp_catalog(&self) -> Arc<crate::mcp_connections::McpCatalog>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionRole {
    Queen,
    Worker,
    Soldier,
}

pub struct ContributionPlan {
    pub split: Value,
    pub requirements: Vec<(usize, Vec<String>)>,
}

#[derive(Clone, Copy)]
pub struct CollaborationTools<'a> {
    pub audit: bool,
    pub board: bool,
    pub solo: bool,
    pub queen: bool,
    pub root: bool,
    pub phase: &'a str,
    pub can_recruit: bool,
}

/// The host owns orchestration policy. Worker uses the decisions to run models
/// and tools, without depending on a particular orchestrator.
pub trait OrchestrationHost: Send + Sync {
    fn preset_role(&self, name: &str, version: &str) -> Option<ExecutionRole>;
    fn retired_preset(&self, name: &str, version: &str) -> bool;
    fn turn_energy_cost(&self, input: u64, output: u64, cached_input: Option<u64>) -> i64;
    fn execution_phase(&self, task: Option<&Value>, audit: bool, handoff: bool) -> &'static str;
    fn stage_guidance(&self, phase: &str) -> (&'static str, bool);
    fn board_guidance(&self) -> &'static str;
    fn audit_evidence_limit(&self) -> usize;
    fn board_context(&self, view: Value, phase: &str) -> (String, Value);
    fn research_checkpoint(&self, history: &[ant3::Turn], can_coordinate: bool) -> Option<Value>;
    fn plan_contributions(&self, text: &str, capacity: usize) -> Option<ContributionPlan>;
    fn portable_tools(&self, required: &[String]) -> bool;
    fn collaboration_tool_allowed(
        &self, context: CollaborationTools<'_>, name: &str, permitted: &dyn Fn(&str) -> bool,
    ) -> bool;
}

pub trait WorkspaceHost: Send + Sync {
    fn workspace_root(&self) -> PResult<PathBuf>;
    fn workspace_instance_for_run(&self, run: &str) -> PResult<String>;
    fn workspace_owner(&self, instance: &str) -> PResult<Option<(String, Vec<String>)>>;
    fn instance_exists(&self, instance: &str) -> PResult<bool>;
    fn workspace_write_version(
        &self,
        run: &str,
        input: &WriteInput,
        key: &str,
        expected: Option<&str>,
        write_file: &mut dyn FnMut(&str) -> PResult<()>,
    ) -> PResult<Value>;
    fn import_workspace_artifact(
        &self,
        run: &str,
        path: &str,
        key: &str,
        artifact: &str,
        create: &mut dyn FnMut(&str, &[u8]) -> PResult<()>,
    ) -> PResult<Value>;
    fn publish_workspace_reader<'a>(
        &self,
        run: &str,
        input: &PublishInput,
        key: &str,
        read_file: &mut WorkspaceReader<'a>,
    ) -> PResult<Value>;
    fn record_workspace_change(
        &self,
        run: &str,
        path: &str,
        previous: Option<&[u8]>,
        next: Option<&str>,
    ) -> PResult<()>;
    fn run_workspace_artifacts(&self, run: &str) -> PResult<Value>;
    fn read_workspace_artifact(&self, run: &str, id: &str) -> PResult<Value>;
}

pub trait BoardHost: Send + Sync {
    fn board_attachment_sources(
        &self,
        run: &str,
    ) -> PResult<Option<(String, Vec<AttachmentSource>)>>;
    fn board_run(&self, run: &str) -> PResult<Option<Value>>;
    fn read_board(&self, run: &str) -> PResult<Value>;
    fn board_audit_job(&self, run: &str) -> PResult<Option<Value>>;
    fn board_task(&self, id: &str) -> PResult<Value>;
    fn board_task_execution_prompt(&self, task: &Value) -> PResult<String>;
    fn board_conversation_prompt(&self, root: &str) -> PResult<String>;
    fn board_conversation_has_reference(&self, root: &str) -> PResult<bool>;
    fn read_board_view(
        &self,
        run: &str,
        offset: usize,
        limit: usize,
        include_private: bool,
    ) -> PResult<Value>;
    fn agent_board_view(
        &self,
        run: &str,
        offset: usize,
        limit: usize,
        include_private: bool,
    ) -> PResult<Value>;
    fn board_audit_evidence(&self, run: &str, offset: usize, limit: usize) -> PResult<Value>;
    fn submit_board_audit(&self, run: &str, verdict: &Value) -> PResult<Value>;
    fn compose_sections(&self, run: &str, sections: &Value) -> PResult<String>;
    fn claim_board_task(&self, run: &str, task: &str) -> PResult<()>;
    fn enable_operator_input(&self, run: &str) -> PResult<()>;
    fn dispatch_workshop_background_task(
        &self,
        run: &str,
        title: Option<&str>,
        instructions: &str,
        key: &str,
    ) -> PResult<Value>;
    #[allow(clippy::type_complexity)]
    fn workshop_chat_context(&self) -> PResult<(String, Vec<(String, String, String)>)>;
    fn operator_input_for_run(&self, run: &str) -> PResult<OperatorInput>;
    fn operator_input_with_files(&self, run: &str) -> PResult<OperatorInputFiles>;
    fn checkpoint_operator_input(
        &self,
        run: &str,
        agent: &str,
        revision: u64,
        checkpoint: &SessionCheckpoint,
        cursor: i64,
        closed: bool,
    ) -> ant3::Result<bool>;
    fn evidence_sources(&self) -> PResult<Vec<Value>>;
    fn transfer_answered_lookup(&self, run: &str, models: &Models) -> PResult<bool>;
    fn split_contributions(
        &self,
        run: &str,
        plan: &ContributionPlan,
    ) -> PResult<Value>;
    fn split_runtime_observations(
        &self,
        run: &str,
        fields: &[String],
        sources: &[String],
    ) -> PResult<Value>;
}

pub trait MemoryHost: Send + Sync {
    fn peer_changes(&self, run: &str, after: i64) -> PResult<Option<Value>>;
    fn research_demand(&self, run: &str) -> PResult<Vec<Value>>;
    fn collect_run_context(
        &self,
        request: &ant3_plugin_api::context::RunContextRequest,
    ) -> PResult<ant3_plugin_api::context::ContextContribution>;
    fn search_memories_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        query: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
        limit: usize,
    ) -> PResult<Value>;
    fn read_memory_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: &str,
    ) -> PResult<Value>;
    fn save_memory_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: Option<&str>,
        title: &str,
        text: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
    ) -> PResult<Value>;
    fn learning_prior_labels(&self, query: &str) -> PResult<Vec<String>>;
    fn learning_requests(&self, run: &str, request: &str) -> PResult<Vec<String>>;
    fn learn_private(
        &self,
        run: &str,
        at: i64,
        evidence: &ant3_plugin_api::learning::Evidence,
        candidates: &[Value],
    ) -> PResult<usize>;
    fn has_imported_history(&self) -> PResult<bool>;
    fn lookup_imported_history(
        &self,
        run: &str,
        lookup: ant3_plugin_api::history::Lookup,
    ) -> PResult<Value>;
    fn workshop_history(&self, run: &str, query: &str, offset: u32) -> PResult<Value>;
}

pub trait WebHost: Send + Sync {
    fn deepseek_search_api_key(&self) -> PResult<Option<String>>;
    fn search_runtime_config(&self) -> PResult<Value> {
        Ok(serde_json::json!({
            "host_concurrency": 1,
            "host_min_interval_ms": 300,
            "accept_language": "zh-CN,zh;q=0.9,en;q=0.8"
        }))
    }
    fn load_browser_profile_cookies(&self) -> PResult<Option<String>> {
        Ok(None)
    }
    fn save_browser_profile_cookies(&self, _cookies_json: &str) -> PResult<()> {
        Ok(())
    }
    fn workshop_history_query(&self, _args: &Value) -> PResult<Value> {
        Ok(serde_json::json!({"mode": "stats", "total_messages": 0}))
    }
    fn search_api_setting(&self, _key: &str) -> PResult<Option<String>> {
        Ok(None)
    }
    fn search_api_enabled(&self, _key: &str) -> PResult<bool> {
        Ok(true)
    }
    fn list_sources(&self, args: &Value) -> PResult<Value>;
    fn change_source(&self, change: ant3_plugin_api::source::Change, key: &str) -> PResult<Value>;
    fn source_candidates(&self, task: &str) -> PResult<Vec<Value>>;
    fn observe_site(&self, host: &str, outcome: &str, kind: Option<&str>) -> PResult<()>;
    fn mark_useful_site(&self, host: &str, kind: Option<&str>, topics: &[&str]) -> PResult<()>;
    fn public_page(&self, run: &str, url: &str) -> Option<(i64, Arc<PublicPage>, bool)>;
    fn remember_public_page(&self, run: &str, page: PublicPage);
    fn peer_web_receipt(&self, run: &str, url: &str) -> PResult<Option<Value>>;
    fn search_result_url(&self, _run: &str, _reference: &str) -> PResult<Option<String>> {
        Ok(None)
    }
    fn web_snapshot_reference(
        &self,
        run: &str,
        reference: &str,
        searching: bool,
    ) -> PResult<Option<(String, String)>>;
}

pub trait ApprovalHost: Send + Sync {
    fn request_approval_in_mode(
        &self,
        run: &str,
        prompt: &str,
        mode: ApprovalMode,
    ) -> PResult<String>;
    fn approval_decision(&self, run: &str, id: &str) -> PResult<Option<bool>>;
}

pub trait LeaseHost: Send + Sync {
    fn claim_run_lease(&self, worker_id: &str, duration: Duration) -> PResult<Option<ClaimedRun>>;
    fn renew_run_lease(&self, lease: &RunLease, duration: Duration) -> PResult<()>;
    fn begin_run_dispatch(&self, lease: &RunLease) -> PResult<()>;
    fn finish_run_lease(&self, lease: &RunLease, state: &str, report: Value) -> PResult<bool>;
    fn for_execution(&self, lease: RunLease) -> Host;
    fn record(&self, kind: &str, subject: &str, body: Value) -> PResult<()>;
    fn charge_turn(&self, root: &str, run: &str, cost: i64) -> PResult<()>;
    fn run_energy_root(&self, run: &str) -> PResult<Option<String>>;
    fn energy_available(&self, root: &str) -> PResult<i64>;
}

pub trait TitleHost: Send + Sync {
    fn next_board_title(&self) -> PResult<Option<WorkerTitle>>;
    fn finish_board_title(&self, job: WorkerTitle, generated: Option<&str>) -> PResult<()>;
}

pub trait ColonyHost: Send + Sync {
    fn colony_folders(&self) -> PResult<Vec<ant3_plugin_api::environment::Folder>>;
    fn register_colony_folders(
        &self,
        paths: Vec<String>,
    ) -> PResult<Vec<ant3_plugin_api::environment::Folder>>;
    fn take_colony_scan(&self) -> PResult<Option<ant3_plugin_api::environment::ScanJob>>;
    fn colony_folder_known_files(
        &self,
        folder_id: &str,
    ) -> PResult<ant3_plugin_api::environment::KnownFiles>;
    fn finish_colony_scan(
        &self,
        job: ant3_plugin_api::environment::ScanJob,
        result: Result<ant3_plugin_api::environment::Scan, &'static str>,
    ) -> PResult<()>;
    fn authorize_colony_environment_run(&self, run: &str) -> PResult<()>;
    fn search_knowledge_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        search: &ant3_plugin_api::environment::Search,
    ) -> PResult<Value>;
    fn read_knowledge_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: &str,
    ) -> PResult<Value>;
    fn save_knowledge_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: Option<&str>,
        title: &str,
        text: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
        aliases: Vec<String>,
    ) -> PResult<Value>;
}

pub trait WorkerHost:
    ExecutionHost
    + OrchestrationHost
    + WorkspaceHost
    + BoardHost
    + MemoryHost
    + WebHost
    + ApprovalHost
    + LeaseHost
    + TitleHost
    + ColonyHost
{
}

impl<T> WorkerHost for T where
    T: ExecutionHost
        + OrchestrationHost
        + WorkspaceHost
        + BoardHost
        + MemoryHost
        + WebHost
        + ApprovalHost
        + LeaseHost
        + TitleHost
        + ColonyHost
{
}

#[async_trait::async_trait]
impl SessionStore for Host {
    async fn load(&self, id: &str) -> ant3::Result<Session> {
        self.0.session_store().load(id).await
    }
    async fn save(
        &self,
        id: &str,
        revision: u64,
        checkpoint: &ant3::session::SessionCheckpoint,
    ) -> ant3::Result<()> {
        self.0.session_store().save(id, revision, checkpoint).await
    }
}
