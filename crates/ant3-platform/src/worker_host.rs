//! Platform implementation of the Worker execution host contract.

use crate::core_host::{limits, protocol, roles::AntKind};
use ant3_worker::host::{CollaborationTools, ContributionPlan, ExecutionRole};
use crate::store::Store;
use ant3::{
    session::{OperatorInput, SessionStore},
    skills::Skill,
};
use ant3_models::{Models, Protocol, Provider};
use ant3_plugin_api::tool::PublicPage;
use ant3_plugin_api::{
    Plugin,
    execution::Configuration,
    lease::{ClaimedRun, RunLease},
    permissions::{ApprovalMode, ExecutionPermissions},
    workspace::{PublishInput, WriteInput},
};
use ant3_storage::{error::{PResult, fault}, registry::board::AttachmentSource};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

impl ant3_worker::host::ExecutionHost for Store {
    fn session_store(&self) -> Arc<dyn SessionStore> {
        Arc::new(self.clone())
    }
    fn execution_settings(&self) -> PResult<ant3_worker::host::ExecutionSettings> {
        if let Some(snapshot) = self.execution_run_config()
            && let Some(settings) = snapshot.get("settings")
        {
            let settings: crate::settings::Settings = serde_json::from_value(settings.clone())
                .map_err(|_| fault(500, "run_config_invalid"))?;
            return Ok(settings.execution_settings());
        }
        Ok(self.settings_config()?.execution_settings())
    }
    fn ensure_run_config(&self, run: &str, snapshot: &Value) -> PResult<()> {
        self.capture_run_config(run, snapshot)
    }
    fn check_execution_tool(&self, name: &str) -> PResult<()> {
        let Some(run) = self.execution_run_id() else {
            return Ok(());
        };
        let Some(snapshot) = self.database().run_config_snapshot(&run)? else {
            return Ok(());
        };
        let configuration: Configuration = serde_json::from_value(snapshot["configuration"].clone())
            .map_err(|_| fault(500, "run_config_invalid"))?;
        let role = snapshot["role"].as_str().unwrap_or("worker");
        let kind = match role {
            "queen" => AntKind::Queen,
            "soldier" => AntKind::Soldier,
            _ => AntKind::Worker,
        };
        let live = <Self as ant3_worker::host::ExecutionHost>::workshop_permissions(
            self,
            match kind {
                AntKind::Queen => ExecutionRole::Queen,
                AntKind::Worker => ExecutionRole::Worker,
                AntKind::Soldier => ExecutionRole::Soldier,
            },
        )?;
        let permissions = snapshot["permissions"]
            .get(role)
            .cloned()
            .map(serde_json::from_value::<ExecutionPermissions>)
            .transpose()
            .map_err(|_| fault(500, "run_config_invalid"))?
            .map_or(live, |stored| stored.intersect(live));
        if !configuration.allows_tool(role == "queen", permissions, name) {
            return Err(fault(403, "tool_permission_denied"));
        }
        if self.contribution_owner("tool", name)?.is_some()
            && !self.contribution_active("tool", name)?
        {
            return Err(fault(409, "plugin_disabled"));
        }
        Ok(())
    }
    fn configured_models(&self, defaults: &Models) -> (u64, Models) {
        self.configured_models(defaults)
    }
    fn configured_preset_provider(
        &self,
        c: &Configuration,
        m: &Models,
        n: &str,
        v: &str,
        p: &Protocol,
    ) -> PResult<Arc<Provider>> {
        self.configured_preset_provider(c, m, n, v, p)
    }
    fn workshop_permissions(&self, kind: ExecutionRole) -> PResult<ExecutionPermissions> {
        let kind = match kind {
            ExecutionRole::Queen => AntKind::Queen,
            ExecutionRole::Worker => AntKind::Worker,
            ExecutionRole::Soldier => AntKind::Soldier,
        };
        let live = self.workshop_permissions(kind)?;
        let role = match kind {
            AntKind::Queen => "queen",
            AntKind::Worker => "worker",
            AntKind::Soldier => "soldier",
        };
        if let Some(snapshot) = self.execution_run_config()
            && let Some(stored) = snapshot.get("permissions").and_then(|value| value.get(role))
            && let Ok(stored) = serde_json::from_value::<ExecutionPermissions>(stored.clone())
        {
            return Ok(stored.intersect(live));
        }
        Ok(live)
    }
    fn max_concurrent_runs(&self) -> PResult<usize> {
        self.max_concurrent_runs()
    }
    fn shell_cwd(&self) -> Option<PathBuf> {
        self.shell_cwd().map(PathBuf::from)
    }
    fn execution_prompt(&self, task: &Value) -> PResult<String> {
        self.execution_prompt(task)
    }
    fn user_skills(&self, configuration: &Configuration) -> PResult<Vec<Arc<dyn Skill>>> {
        self.user_skills(configuration)
    }
    fn core_plugin_for_run(&self, run: &str) -> PResult<Arc<dyn Plugin>> {
        self.core_plugin_for_run(run)
    }
    fn manage_skill(&self, run: &str, name: &str, args: Value) -> PResult<Value> {
        self.manage_skill(run, name, args)
    }
    fn execute_automation(&self, run: &str, name: &str, args: Value) -> PResult<Value> {
        self.execute_automation(run, name, args)
    }
    fn contribution_active(&self, kind: &str, id: &str) -> PResult<bool> {
        self.contribution_active(kind, id)
    }
    fn queue_memory_learning(
        &self,
        job: ant3_worker::host::LearningJob,
    ) -> PResult<bool> {
        self.queue_memory_learning(job)
    }
    fn default_acp_model(&self, executor: &str) -> Option<String> {
        self.settings_config()
            .ok()?
            .acp_default_models
            .get(executor)
            .cloned()
    }
    fn prompt_cache_namespace(&self) -> PResult<String> {
        self.prompt_cache_namespace()
    }
    fn active_sessions(&self) -> PResult<Vec<String>> {
        self.active_sessions()
    }
    fn resuming_user_answer(&self, agent: &str) -> PResult<bool> {
        self.resuming_user_answer(agent)
    }
    fn run_should_stop(&self, run: &str) -> PResult<bool> {
        self.run_should_stop(run)
    }
    fn run_usage(&self, run: &str) -> PResult<ant3_worker::host::RunUsage> {
        let usage = self.database().run_usage(run)?;
        Ok(to_worker_usage(usage))
    }
    fn record_run_round(&self, run: &str) -> PResult<ant3_worker::host::RunUsage> {
        let usage = self.database().bump_run_round(run, ant3_storage::now())?;
        self.note_budget_soft(run, usage)?;
        Ok(to_worker_usage(usage))
    }
    fn record_run_tool_call(&self, run: &str) -> PResult<ant3_worker::host::RunUsage> {
        let usage = self.database().bump_run_tool_call(run, ant3_storage::now())?;
        self.note_budget_soft(run, usage)?;
        Ok(to_worker_usage(usage))
    }
    fn record_run_tokens(&self, run: &str, tokens: u64) -> PResult<ant3_worker::host::RunUsage> {
        let usage = self.database().bump_run_tokens(run, tokens, ant3_storage::now())?;
        self.note_budget_soft(run, usage)?;
        Ok(to_worker_usage(usage))
    }
    fn check_stalled_runs(&self, timeout_ms: i64) -> PResult<usize> {
        self.database().mark_stalled_runs(ant3_storage::now(), timeout_ms)
    }
    fn begin_tool_effect(
        &self,
        effect: ant3_worker::host::ToolEffectStart<'_>,
    ) -> PResult<()> {
        self.database().begin_tool_effect(
            effect.attempt_id,
            effect.call_id,
            effect.tool,
            effect.effect_policy.as_str(),
            effect.effect_key,
            effect.args_digest,
            ant3_storage::now(),
        )
    }
    fn finish_tool_effect(
        &self,
        effect: ant3_worker::host::ToolEffectFinish<'_>,
    ) -> PResult<()> {
        self.database().finish_tool_effect(
            effect.attempt_id,
            effect.call_id,
            effect.status,
            effect.result_digest,
            ant3_storage::now(),
        )
    }
    fn tool_effect_statuses(
        &self,
        attempt_id: &str,
    ) -> PResult<BTreeMap<String, String>> {
        self.database().tool_effect_statuses(attempt_id)
    }
    fn core_enabled(&self) -> PResult<bool> {
        self.core_enabled()
    }
    fn plugin_states(&self) -> PResult<BTreeMap<String, bool>> {
        let live = self.builtin_plugin_states()?;
        let Some(snapshot) = self.execution_run_config() else {
            return Ok(live);
        };
        let Some(stored) = snapshot.get("plugin_states").and_then(Value::as_object) else {
            return Ok(live);
        };
        Ok(live
            .into_iter()
            .map(|(id, enabled)| {
                let captured = stored
                    .get(&id)
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                (id, enabled && captured)
            })
            .collect())
    }
    fn enabled_mcp_connections(
        &self,
    ) -> PResult<Vec<ant3_storage::repositories::mcp_connections::McpConnectionRecord>> {
        self.mcp_connections_for_execution()
    }
    fn mcp_catalog(&self) -> Arc<ant3_worker::mcp_connections::McpCatalog> {
        self.mcp_catalog()
    }
}

impl ant3_worker::host::OrchestrationHost for Store {
    fn preset_role(&self, name: &str, version: &str) -> Option<ExecutionRole> {
        AntKind::from_preset(name, version).map(|role| match role {
            AntKind::Queen => ExecutionRole::Queen,
            AntKind::Worker => ExecutionRole::Worker,
            AntKind::Soldier => ExecutionRole::Soldier,
        })
    }
    fn retired_preset(&self, name: &str, version: &str) -> bool {
        (name, version) == AntKind::LEGACY_DEFAULT
    }
    fn turn_energy_cost(&self, input: u64, output: u64, cached_input: Option<u64>) -> i64 {
        crate::core_host::algorithms::energy::usage_cost(input, output, cached_input)
    }
    fn execution_phase(&self, task: Option<&Value>, audit: bool, handoff: bool) -> &'static str {
        protocol::execution::phase(task, audit, handoff)
    }
    fn stage_guidance(&self, phase: &str) -> (&'static str, bool) {
        (protocol::execution::stage_guidance(phase), protocol::execution::is_work_phase(phase))
    }
    fn board_guidance(&self) -> &'static str {
        protocol::BOARD_PROMPT
    }
    fn audit_evidence_limit(&self) -> usize {
        limits::AUDIT_EVIDENCE_BYTES
    }
    fn board_context(&self, mut view: Value, phase: &str) -> (String, Value) {
        let brief = protocol::execution::shared_brief(&mut view);
        (brief, protocol::execution::initial_board(view, phase))
    }
    fn research_checkpoint(&self, history: &[ant3::Turn], can_coordinate: bool) -> Option<Value> {
        crate::core_host::research::checkpoint(history, can_coordinate)
    }
    fn plan_contributions(&self, text: &str, capacity: usize) -> Option<ContributionPlan> {
        let plan = protocol::execution::plan_contributions(text, capacity)?;
        Some(ContributionPlan { split: serde_json::to_value(plan.split).ok()?, requirements: plan.requirements })
    }
    fn portable_tools(&self, required: &[String]) -> bool {
        protocol::board::portable_tools(required)
    }
    fn collaboration_tool_allowed(
        &self, context: CollaborationTools<'_>, name: &str, permitted: &dyn Fn(&str) -> bool,
    ) -> bool {
        crate::core_host::tools::RunTools {
            audit: context.audit,
            board: context.board,
            solo: context.solo,
            queen: context.queen,
            root: context.root,
            phase: context.phase,
            can_recruit: context.can_recruit,
        }.allows(name, permitted)
    }
}

impl ant3_worker::host::WorkspaceHost for Store {
    fn workspace_root(&self) -> PResult<PathBuf> {
        self.workspace_root()
    }
    fn workspace_instance_for_run(&self, run: &str) -> PResult<String> {
        self.workspace_instance_for_run(run)
    }
    fn workspace_owner(&self, instance: &str) -> PResult<Option<(String, Vec<String>)>> {
        self.workspace_owner(instance)
    }
    fn instance_exists(&self, instance: &str) -> PResult<bool> {
        self.instance_exists(instance)
    }
    fn workspace_write_version(
        &self,
        run: &str,
        input: &WriteInput,
        key: &str,
        expected: Option<&str>,
        write: &mut dyn FnMut(&str) -> PResult<()>,
    ) -> PResult<Value> {
        self.workspace_write_version(run, input, key, expected, |instance| write(instance))
    }
    fn import_workspace_artifact(
        &self,
        run: &str,
        path: &str,
        key: &str,
        artifact: &str,
        create: &mut dyn FnMut(&str, &[u8]) -> PResult<()>,
    ) -> PResult<Value> {
        self.import_workspace_artifact(run, path, key, artifact, |instance, bytes| {
            create(instance, bytes)
        })
    }
    fn publish_workspace_reader<'a>(
        &self,
        run: &str,
        input: &PublishInput,
        key: &str,
        read: &mut ant3_worker::host::WorkspaceReader<'a>,
    ) -> PResult<Value> {
        self.publish_workspace_reader(run, input, key, |instance, path| read(instance, path))
    }
    fn record_workspace_change(
        &self,
        run: &str,
        path: &str,
        previous: Option<&[u8]>,
        next: Option<&str>,
    ) -> PResult<()> {
        self.record_workspace_change(run, path, previous, next)
    }
    fn run_workspace_artifacts(&self, run: &str) -> PResult<Value> {
        self.run_workspace_artifacts(run)
    }
    fn read_workspace_artifact(&self, run: &str, id: &str) -> PResult<Value> {
        self.read_workspace_artifact(run, id)
    }
}

impl ant3_worker::host::BoardHost for Store {
    fn board_attachment_sources(
        &self,
        run: &str,
    ) -> PResult<Option<(String, Vec<AttachmentSource>)>> {
        self.board_attachment_sources(run)
    }
    fn board_run(&self, run: &str) -> PResult<Option<Value>> {
        self.board_run(run)
    }
    fn read_board(&self, run: &str) -> PResult<Value> {
        self.read_board(run)
    }
    fn board_audit_job(&self, run: &str) -> PResult<Option<Value>> {
        self.board_audit_job(run)
    }
    fn board_task(&self, id: &str) -> PResult<Value> {
        self.board_task(id)
    }
    fn board_task_execution_prompt(&self, task: &Value) -> PResult<String> {
        self.execution_prompt(task)
    }
    fn board_conversation_prompt(&self, root: &str) -> PResult<String> {
        Ok(self.board_conversation_context(root)?.prompt(limits::CONVERSATION_PROMPT_BYTES))
    }
    fn board_conversation_has_reference(&self, root: &str) -> PResult<bool> {
        Ok(self.board_conversation_context(root)?.has_reference())
    }
    fn read_board_view(
        &self,
        run: &str,
        offset: usize,
        limit: usize,
        include_private: bool,
    ) -> PResult<Value> {
        self.read_board_view(run, offset, limit, include_private)
    }
    fn agent_board_view(
        &self,
        run: &str,
        offset: usize,
        limit: usize,
        include_private: bool,
    ) -> PResult<Value> {
        self.agent_board_view(run, offset, limit, include_private)
    }
    fn board_audit_evidence(&self, run: &str, offset: usize, limit: usize) -> PResult<Value> {
        self.board_audit_evidence(run, offset, limit)
    }
    fn submit_board_audit(&self, run: &str, verdict: &Value) -> PResult<Value> {
        self.submit_board_audit(run, verdict)
    }
    fn compose_sections(&self, run: &str, sections: &Value) -> PResult<String> {
        self.compose_sections(run, sections)
    }
    fn claim_board_task(&self, run: &str, task: &str) -> PResult<()> {
        self.claim_board_task(run, task).map(|_| ())
    }
    fn enable_operator_input(&self, run: &str) -> PResult<()> {
        self.enable_operator_input(run)
    }
    fn dispatch_workshop_background_task(
        &self,
        run: &str,
        title: Option<&str>,
        instructions: &str,
        key: &str,
    ) -> PResult<Value> {
        self.dispatch_workshop_background_task(run, title, instructions, key)
    }
    fn workshop_chat_context(&self) -> PResult<(String, Vec<(String, String, String)>)> {
        let preset = self.settings_config()?.workshop_preset;
        let mut active = Vec::new();
        if let Ok(conv) = self.channel_conversation(None)
            && let Some(tasks) = conv["tasks"].as_array()
        {
            for task in tasks {
                let state = task["state"].as_str().unwrap_or_default();
                if matches!(
                    state,
                    "queued" | "running" | "waiting" | "paused" | "needs_input"
                ) {
                    let id = task["id"].as_str().unwrap_or_default().to_owned();
                    let title = task["title"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect::<String>();
                    if !id.is_empty() {
                        active.push((id, title, state.to_owned()));
                    }
                    if active.len() >= 5 {
                        break;
                    }
                }
            }
        }
        Ok((preset, active))
    }
    fn operator_input_for_run(&self, run: &str) -> PResult<OperatorInput> {
        self.operator_input(run)
    }
    fn operator_input_with_files(
        &self,
        run: &str,
    ) -> PResult<(OperatorInput, Vec<(usize, std::ops::Range<usize>)>)> {
        self.operator_input_with_files(run)
    }
    fn checkpoint_operator_input(
        &self,
        run: &str,
        agent: &str,
        revision: u64,
        checkpoint: &ant3::session::SessionCheckpoint,
        cursor: i64,
        closed: bool,
    ) -> ant3::Result<bool> {
        self.checkpoint_operator_input(run, agent, revision, checkpoint, cursor, closed)
    }
    fn evidence_sources(&self) -> PResult<Vec<Value>> {
        self.evidence_sources()
    }
    fn transfer_answered_lookup(&self, run: &str, models: &Models) -> PResult<bool> {
        self.transfer_answered_lookup(run, models)
    }
    fn split_contributions(
        &self,
        run: &str,
        plan: &ContributionPlan,
    ) -> PResult<Value> {
        let split = serde_json::from_value(plan.split.clone())?;
        self.split_contributions(run, &split, &plan.requirements)
    }
    fn split_runtime_observations(
        &self,
        run: &str,
        fields: &[String],
        sources: &[String],
    ) -> PResult<Value> {
        self.split_runtime_observations(run, fields, sources)
    }
}

impl ant3_worker::host::MemoryHost for Store {
    fn peer_changes(&self, run: &str, after: i64) -> PResult<Option<Value>> {
        self.peer_changes(run, after)
    }
    fn research_demand(&self, run: &str) -> PResult<Vec<Value>> {
        self.research_demand(run)
    }
    fn collect_run_context(
        &self,
        request: &ant3_plugin_api::context::RunContextRequest,
    ) -> PResult<ant3_plugin_api::context::ContextContribution> {
        self.collect_run_context(request)
    }
    fn search_memories_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        query: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
        limit: usize,
    ) -> PResult<Value> {
        self.search_memories_for_run(run, mode, query, scope, limit)
    }
    fn read_memory_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: &str,
    ) -> PResult<Value> {
        self.read_memory_for_run(run, mode, id)
    }
    fn save_memory_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: Option<&str>,
        title: &str,
        text: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
    ) -> PResult<Value> {
        self.save_memory_for_run(run, mode, id, title, text, scope)
    }
    fn learning_prior_labels(&self, query: &str) -> PResult<Vec<String>> {
        self.learning_prior_labels(query)
    }
    fn learning_requests(&self, run: &str, request: &str) -> PResult<Vec<String>> {
        self.learning_requests(run, request)
    }
    fn learn_private(
        &self,
        run: &str,
        at: i64,
        evidence: &ant3_plugin_api::learning::Evidence,
        candidates: &[Value],
    ) -> PResult<usize> {
        self.learn_private(run, at, evidence, candidates)
    }
    fn has_imported_history(&self) -> PResult<bool> {
        self.has_imported_history()
    }
    fn lookup_imported_history(
        &self,
        run: &str,
        lookup: ant3_plugin_api::history::Lookup,
    ) -> PResult<Value> {
        self.lookup_imported_history(run, lookup)
    }
    fn workshop_history(&self, run: &str, query: &str, offset: u32) -> PResult<Value> {
        self.workshop_history(run, query, offset)
    }
}

impl ant3_worker::host::WebHost for Store {
    fn deepseek_search_api_key(&self) -> PResult<Option<String>> {
        self.deepseek_search_api_key()
    }
    fn search_runtime_config(&self) -> PResult<Value> {
        self.database().search_runtime_config()
    }
    fn load_browser_profile_cookies(&self) -> PResult<Option<String>> {
        self.database().default_browser_profile_cookies()
    }
    fn save_browser_profile_cookies(&self, cookies_json: &str) -> PResult<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        self.database()
            .save_default_browser_profile_cookies(cookies_json, now)
    }
    fn workshop_history_query(&self, args: &Value) -> PResult<Value> {
        self.database().workshop_history_query(args)
    }
    fn search_api_setting(&self, key: &str) -> PResult<Option<String>> {
        self.search_api_setting(key)
    }
    fn search_api_enabled(&self, key: &str) -> PResult<bool> {
        self.search_api_enabled(key)
    }
    fn list_sources(&self, args: &Value) -> PResult<Value> {
        self.list_sources(args)
    }
    fn change_source(&self, change: ant3_plugin_api::source::Change, key: &str) -> PResult<Value> {
        self.change_source(change, key)
    }
    fn source_candidates(&self, task: &str) -> PResult<Vec<Value>> {
        self.source_candidates(task)
    }
    fn observe_site(&self, host: &str, outcome: &str, kind: Option<&str>) -> PResult<()> {
        self.observe_site(host, outcome, kind)
    }
    fn mark_useful_site(&self, host: &str, kind: Option<&str>, topics: &[&str]) -> PResult<()> {
        self.mark_useful_site(host, kind, topics)
    }
    fn public_page(&self, run: &str, url: &str) -> Option<(i64, Arc<PublicPage>, bool)> {
        self.public_page(run, url)
    }
    fn remember_public_page(&self, run: &str, page: PublicPage) {
        self.remember_public_page(run, page)
    }
    fn search_result_url(&self, run: &str, reference: &str) -> PResult<Option<String>> {
        self.database().search_result_url(run, reference)
    }
    fn web_snapshot_reference(
        &self,
        run: &str,
        reference: &str,
        searching: bool,
    ) -> PResult<Option<(String, String)>> {
        self.database()
            .web_snapshot_reference(run, reference, searching)
    }
    fn peer_web_receipt(&self, run: &str, url: &str) -> PResult<Option<Value>> {
        self.peer_web_receipt(run, url)
    }
}

impl ant3_worker::host::ApprovalHost for Store {
    fn request_approval_in_mode(
        &self,
        run: &str,
        prompt: &str,
        mode: ApprovalMode,
    ) -> PResult<String> {
        self.request_approval_in_mode(run, prompt, mode)
    }
    fn approval_decision(&self, run: &str, id: &str) -> PResult<Option<bool>> {
        self.approval_decision(run, id)
    }
}

impl ant3_worker::host::LeaseHost for Store {
    fn claim_run_lease(&self, worker_id: &str, duration: Duration) -> PResult<Option<ClaimedRun>> {
        self.claim_run_lease(worker_id, duration)
    }
    fn renew_run_lease(&self, lease: &RunLease, duration: Duration) -> PResult<()> {
        self.renew_run_lease(lease, duration)
    }
    fn begin_run_dispatch(&self, lease: &RunLease) -> PResult<()> {
        self.begin_run_dispatch(lease)
    }
    fn finish_run_lease(&self, lease: &RunLease, state: &str, report: Value) -> PResult<bool> {
        self.finish_run_lease(lease, state, report)
    }
    fn for_execution(&self, lease: RunLease) -> ant3_worker::Host {
        ant3_worker::Host::new(Arc::new(self.for_execution(lease)))
    }
    fn record(&self, kind: &str, subject: &str, body: Value) -> PResult<()> {
        self.record(kind, subject, body)
    }
    fn charge_turn(&self, root: &str, run: &str, cost: i64) -> PResult<()> {
        self.charge_turn(root, run, cost)
    }
    fn run_energy_root(&self, run: &str) -> PResult<Option<String>> {
        self.run_energy_root(run)
    }
    fn energy_available(&self, root: &str) -> PResult<i64> {
        self.energy_available(root)
    }
}

impl ant3_worker::host::TitleHost for Store {
    fn next_board_title(&self) -> PResult<Option<ant3_worker::host::WorkerTitle>> {
        Ok(self.next_board_title()?.map(|job| {
            let initial_title = job.publication.title.clone();
            let request = job.publication.request_text();
            let request = request[..request.floor_char_boundary(limits::TITLE_GENERATION_INPUT_BYTES)].to_owned();
            ant3_worker::host::WorkerTitle {
                task: job.task,
                initial_title,
                request,
                attachments: job.attachments,
            }
        }))
    }
    fn finish_board_title(
        &self,
        job: ant3_worker::host::WorkerTitle,
        generated: Option<&str>,
    ) -> PResult<()> {
        let title = generated
            .filter(|value| !value.trim().is_empty())
            .map(str::trim)
            .unwrap_or(&job.initial_title);
        self.storage_finish_board_title(&job.task, &job.initial_title, title)
    }
}

impl ant3_worker::host::ColonyHost for Store {
    fn colony_folders(&self) -> PResult<Vec<ant3_plugin_api::environment::Folder>> {
        self.colony_folders()
    }
    fn register_colony_folders(
        &self,
        paths: Vec<String>,
    ) -> PResult<Vec<ant3_plugin_api::environment::Folder>> {
        self.register_colony_folders(paths)
    }
    fn take_colony_scan(&self) -> PResult<Option<ant3_plugin_api::environment::ScanJob>> {
        self.take_colony_scan()
    }
    fn colony_folder_known_files(
        &self,
        folder_id: &str,
    ) -> PResult<ant3_plugin_api::environment::KnownFiles> {
        self.colony_folder_known_files(folder_id)
    }
    fn finish_colony_scan(
        &self,
        job: ant3_plugin_api::environment::ScanJob,
        result: Result<ant3_plugin_api::environment::Scan, &'static str>,
    ) -> PResult<()> {
        self.finish_colony_scan(job, result)
    }
    fn authorize_colony_environment_run(&self, run: &str) -> PResult<()> {
        self.authorize_colony_environment_run(run)
    }
    fn search_knowledge_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        search: &ant3_plugin_api::environment::Search,
    ) -> PResult<Value> {
        self.search_knowledge_for_run(run, mode, search)
    }
    fn read_knowledge_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: &str,
    ) -> PResult<Value> {
        self.read_knowledge_for_run(run, mode, id)
    }
    fn save_knowledge_for_run(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: Option<&str>,
        title: &str,
        text: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
        aliases: Vec<String>,
    ) -> PResult<Value> {
        self.save_knowledge_for_run(run, mode, id, title, text, scope, aliases)
    }
}


fn to_worker_usage(usage: ant3_storage::repositories::budgets::RunUsage) -> ant3_worker::host::RunUsage {
    ant3_worker::host::RunUsage {
        rounds: usage.rounds,
        tool_calls: usage.tool_calls,
        tokens: usage.tokens,
        started_at: usage.started_at,
    }
}

impl Store {
    fn note_budget_soft(
        &self,
        run: &str,
        usage: ant3_storage::repositories::budgets::RunUsage,
    ) -> PResult<()> {
        if usage.soft_notified {
            return Ok(());
        }
        let budgets = self
            .database()
            .run_config_snapshot(run)?
            .and_then(|snapshot| snapshot.get("settings").cloned())
            .and_then(|value| serde_json::from_value::<crate::settings::Settings>(value).ok())
            .map_or_else(
                || self.settings_config().map(|config| config.budgets),
                |settings| Ok(settings.budgets),
            )?;
        let percent = budgets.soft_percent as u64;
        let now = ant3_storage::now();
        let elapsed_ms = usage
            .started_at
            .map_or(0, |started| now.saturating_sub(started).max(0) as u64);
        let reached = |value: u64, limit: i64| limit > 0 && value.saturating_mul(100) >= (limit as u64).saturating_mul(percent);
        let wall_ms = budgets.wall_clock_seconds.saturating_mul(1000).max(0) as u64;
        if reached(usage.rounds, budgets.max_rounds)
            || reached(usage.tool_calls, budgets.max_tool_calls)
            || reached(usage.tokens, budgets.max_tokens)
            || (budgets.wall_clock_seconds > 0 && elapsed_ms.saturating_mul(100) >= wall_ms.saturating_mul(percent))
        {
            let first = self.database().mark_run_soft_notified(run, now, true)?;
            if first {
                self.record(
                    "run.budget_soft",
                    run,
                    serde_json::json!({
                        "rounds": usage.rounds,
                        "tool_calls": usage.tool_calls,
                        "tokens": usage.tokens,
                        "elapsed_ms": elapsed_ms,
                        "paused": true,
                        "pause_reason": "budget_soft",
                    }),
                )?;
            }
        }
        Ok(())
    }
}
