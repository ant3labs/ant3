//! Worker owns tool selection and assembly for each approved Run.
//! The Plugin Host supplies registration, lifecycle and capability authorization.
mod context;
mod factories;
mod grants;
mod hosts;
mod interaction;
mod local;

pub use context::STDIO_FLAG;
pub(crate) use context::{ContextHost, ContextTools};
pub(crate) use grants::RunToolPolicy;
pub(crate) use hosts::{ToolHost, workdir};
pub(crate) use interaction::Frames;
pub use interaction::file_runtime_available;
pub use local::TemporaryWorkspace;
pub(crate) use local::local_tools;

use crate::{Host, recovery::core_error};
use ant3::session::SessionStore;
use ant3::{
    CancellationToken, Context, Error, Observation, Registry, Result, Tool, ToolOutput, ToolProgress, ToolSpec,
};
use ant3_plugin_api::{Plugin, tool::{ToolEffect, ToolEffectPolicy, ToolRetry}};
use ant3_plugin_host::PluginHost;
use ant3_storage::error::PResult;
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

const WORKSHOP_BACKGROUND_TASK_TOOL: &str = "workshop.background_task";
const WORKSHOP_HISTORY_TOOL: &str = "workshop.history";
const PLAN_UPDATE_TOOL: &str = "session.plan.update";

const INITIAL_WORK_TOOLS: &[&str] = &[
    "file.read",
    "file.write",
    "file.edit",
    "shell.run",
    "file.find",
    "file.grep",
    WORKSHOP_BACKGROUND_TASK_TOOL,
    WORKSHOP_HISTORY_TOOL,
];

/// Inspect the same plugin factories as native Run assembly. No capability is
/// started or authorized here; routing and settings consume their descriptions.
pub fn native_work_tool_specs(store: &Host) -> PResult<Vec<ant3::ToolSpec>> {
    let states = store.plugin_states()?;
    let run = "tool-catalog";
    let mut plugins: Vec<Arc<dyn Plugin>> = Vec::new();
    if states.get("ant3-workspace").copied().unwrap_or(true) {
        plugins.push(factories::run_plugin("ant3-workspace", store, run)?);
    }
    if let Ok(root) = store.workspace_root() {
        let research = ant3_search::RunResearch::default();
        if states.get("ant3-search").copied().unwrap_or(true) {
            plugins.push(Arc::new(factories::search_plugin(store, run, &research)));
        }
        plugins.extend(
            factories::local_plugins(store, run, root.clone(), None, &states)?
                .into_iter()
                .map(|plugin| Arc::new(plugin) as Arc<dyn Plugin>),
        );
        plugins.extend(
            factories::interaction_plugins(Frames::default(), store, run, root, research, &states)?
                .into_iter()
                .map(|plugin| Arc::new(plugin) as Arc<dyn Plugin>),
        );
    }
    let selection = ContextTools::for_run(store, true, true, false, false, |_| true);
    plugins.extend(
        factories::context_plugins(store, run, selection)
            .into_iter()
            .map(|plugin| Arc::new(plugin) as Arc<dyn Plugin>),
    );
    for plugin in ["ant3-automation", "ant3-skill-management"] {
        if states.get(plugin).copied().unwrap_or(true) {
            plugins.push(factories::run_plugin(plugin, store, run)?);
        }
    }
    let mut specs = plugins
        .into_iter()
        .flat_map(|plugin| plugin.capabilities())
        .map(grants::tool)
        .map(|tool| tool.spec())
        .collect::<Vec<_>>();
    if store.workspace_root().is_ok() {
        specs.push(
            SessionPlanUpdateTool {
                host: ToolHost {
                    store: store.clone(),
                    run: run.into(),
                },
            }
            .spec(),
        );
    }
    specs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(specs)
}

pub(crate) struct RunToolAssembly<'a> {
    pub store: &'a Host,
    pub run: &'a str,
    pub session_id: &'a str,
    pub policy: RunToolPolicy<'a>,
    pub context: ContextTools,
    pub workspace: Option<PathBuf>,
    pub frames: Frames,
    pub mcp_plugins: Vec<Arc<dyn Plugin>>,
}

/// The final catalog for the Harness profile and its execution event.
/// Ask/wait are runtime transitions and are tracked separately from ordinary tools.
pub(crate) struct ToolSet {
    pub names: Vec<String>,
    pub initial: Vec<String>,
    pub skills: Vec<String>,
    pub interactive: bool,
    pub available: Vec<String>,
    pub effective: Value,
}

impl RunToolAssembly<'_> {
    pub(crate) fn register(
        self,
        host: &mut PluginHost,
        registry: &mut Registry,
    ) -> PResult<ToolSet> {
        let Self {
            store,
            run,
            session_id,
            policy,
            context,
            workspace,
            frames,
            mcp_plugins,
        } = self;
        let states: BTreeMap<String, bool> = store.plugin_states()?;
        let enabled = |id: &str| states.get(id).copied().unwrap_or(true);
        let allows = |name: &str| policy.allows(name);
        let core_tools = if policy.direct() {
            Vec::new()
        } else {
            grants::register_run_tools(host, run, store, "ant3-core", |name| {
                policy.core_allows(store, name)
            })?
        };
        let interactive = policy.interactive();
        let mut names = Vec::new();
        if policy.audit {
            for tool in core_tools {
                register_tool(registry, &mut names, store, tool)?;
            }
        } else {
            let guard = |tool, allow_handoff, require_claim| {
                policy.guard(store, run, context, tool, allow_handoff, require_claim)
            };
            let scope = |tool, allow_handoff| guard(tool, allow_handoff, policy.board);
            let work = |tool| scope(tool, false);
            for tool in context.native_tools(host, store, run)? {
                register_tool(registry, &mut names, store, work(tool))?;
            }
            if workspace.is_some() && allows(PLAN_UPDATE_TOOL) {
                let tool: Arc<dyn Tool> = Arc::new(SessionPlanUpdateTool {
                    host: ToolHost {
                        store: store.clone(),
                        run: run.to_owned(),
                    },
                });
                register_tool(registry, &mut names, store, work(tool))?;
            }
            if let Some(root) = workspace {
                for tool in interaction::tools(host, store, run, root.clone(), frames, allows)? {
                    register_tool(registry, &mut names, store, work(tool))?;
                }
                for plugin in mcp_plugins {
                    for tool in grants::register_plugin_tools(host, run, plugin, allows)? {
                        register_tool(registry, &mut names, store, work(tool))?;
                    }
                }
                for tool in local::local_tools(
                    host,
                    store,
                    run,
                    root,
                    store
                        .shell_cwd()
                        .as_deref()
                        .map(std::path::Path::to_path_buf),
                    allows,
                )? {
                    let name = tool.spec().name;
                    let allow_handoff = policy.queen()
                        && matches!(name.as_str(), "file.read" | "file.write" | "file.edit");
                    register_tool(registry, &mut names, store, scope(tool, allow_handoff))?;
                }
            }
            for tool in core_tools {
                let tool = if tool.spec().name == "ant3.message.send" {
                    guard(tool, false, false)
                } else {
                    tool
                };
                register_tool(registry, &mut names, store, tool)?;
            }
            if (policy.root || policy.workshop_turn) && enabled("ant3-automation") {
                for tool in
                    grants::register_run_tools(host, run, store, "ant3-automation", |name| {
                        policy.automation_allows(name)
                    })?
                {
                    register_tool(registry, &mut names, store, work(tool))?;
                }
            }
            if (policy.root || policy.workshop_turn) && enabled("ant3-skill-management") {
                for tool in grants::register_run_tools(
                    host, run, store, "ant3-skill-management", allows,
                )? {
                    register_tool(registry, &mut names, store, work(tool))?;
                }
            }
            for skill in store.user_skills(policy.configuration)? {
                registry.skill(skill).map_err(core_error)?;
            }
            if enabled("ant3-workspace") {
                for tool in grants::register_run_tools(host, run, store, "ant3-workspace", allows)?
                {
                    register_tool(registry, &mut names, store, guard(tool, false, false))?;
                }
            }
            if policy.workshop_turn {
                let tool: Arc<dyn Tool> = Arc::new(WorkshopBackgroundTaskTool {
                    store: store.clone(),
                    run: run.to_owned(),
                    session_id: session_id.to_owned(),
                });
                register_tool(registry, &mut names, store, tool)?;
            }
            let history_tool: Arc<dyn Tool> = Arc::new(WorkshopHistoryTool {
                store: store.clone(),
            });
            register_tool(registry, &mut names, store, history_tool)?;
        }
        if !policy.audit {
            // Present general execution and read-only discovery first.
            // Preserve registration order for the remaining capabilities.
            names.sort_by_key(|name| {
                INITIAL_WORK_TOOLS
                    .iter()
                    .position(|entry| *entry == name.as_str())
                    .unwrap_or(INITIAL_WORK_TOOLS.len())
            });
        }
        crate::harness::register(
            registry,
            policy.configuration,
            policy.kind,
            policy.board && !policy.solo && !policy.queen(),
            policy.audit,
            &states,
        )
        .map_err(core_error)?;
        let skills = registry.skill_names();
        // Start ordinary work with authorized general-purpose tools.
        // Specialized capabilities remain available through gradual loading.
        let initial = names
            .iter()
            .filter(|name| {
                policy.audit
                    || INITIAL_WORK_TOOLS.contains(&name.as_str())
                    || policy.board
                        && !policy.solo
                        && matches!(
                            name.as_str(),
                            "ant3.board.list"
                                | "ant3.board.result"
                                | "ant3.board.split"
                                | "ant3.swarm.manage"
                        )
            })
            .cloned()
            .collect();
        let mut available = names.clone();
        if !names.is_empty() {
            available.push("tool_load".into());
        }
        if !skills.is_empty() {
            available.push("skill_load".into());
        }
        if interactive {
            available.extend([
                ant3::ASK_TOOL.into(),
                ant3::WAIT_TOOL.into(),
            ]);
        }
        let effective = grants::effective_permissions(&names, policy.permissions.approval_mode());
        Ok(ToolSet {
            names,
            initial,
            skills,
            interactive,
            available,
            effective,
        })
    }
}

fn register_tool(
    registry: &mut Registry,
    names: &mut Vec<String>,
    store: &Host,
    tool: Arc<dyn Tool>,
) -> PResult<()> {
    let tool: Arc<dyn Tool> = Arc::new(EffectTrackedTool {
        inner: tool,
        store: store.clone(),
    });
    names.push(tool.spec().name);
    registry.tool(tool).map_err(core_error)
}

fn output_committed(output: &ToolOutput) -> bool {
    let content = &output.content;
    content.get("error").is_none_or(Value::is_null)
        && content.get("success").and_then(Value::as_bool) != Some(false)
        && content.get("running").and_then(Value::as_bool) != Some(true)
        && content.get("cancelled").and_then(Value::as_bool) != Some(true)
        && content.get("outcome_unknown").and_then(Value::as_bool) != Some(true)
        && content
            .get("exit_code")
            .and_then(Value::as_i64)
            .is_none_or(|code| code == 0)
}

struct EffectTrackedTool {
    inner: Arc<dyn Tool>,
    store: Host,
}

#[async_trait::async_trait]
impl Tool for EffectTrackedTool {
    fn spec(&self) -> ToolSpec {
        self.inner.spec()
    }
    fn completion(&self, receipt: &Observation) -> Option<String> {
        self.inner.completion(receipt)
    }
    fn parallel_safe(&self) -> bool {
        self.inner.parallel_safe()
    }
    fn effect_policy(&self) -> ToolEffectPolicy {
        self.inner.effect_policy()
    }
    async fn execute(
        &self,
        context: &Context,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        self.execute_with_progress(context, arguments, cancel, &ToolProgress::default())
            .await
    }
    async fn execute_with_progress(
        &self,
        context: &Context,
        arguments: Value,
        cancel: CancellationToken,
        progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        let run = context
            .event_id
            .split(":resume:")
            .next()
            .unwrap_or(&context.event_id);
        let name = self.inner.spec().name;
        self.store
            .check_execution_tool(&name)
            .map_err(|error| Error::new(error.1).before_execution(ToolRetry::DoNotRetry))?;
        let usage = self
            .store
            .record_run_tool_call(run)
            .map_err(|error| Error::new(error.1))?;
        let budgets = self
            .store
            .execution_settings()
            .map_err(|error| Error::new(error.1))?
            .budgets;
        if budgets.max_tool_calls > 0 && usage.tool_calls > budgets.max_tool_calls as u64 {
            return Err(Error::new("budget_exceeded").explain(
                "This Run reached its tool call budget. Extend the limit or start a new task.",
                serde_json::json!({"tool_calls":usage.tool_calls,"max_tool_calls":budgets.max_tool_calls}),
            ));
        }
        let policy = self.inner.effect_policy();
        if policy == ToolEffectPolicy::ReadOnly {
            return self.inner.execute_with_progress(context, arguments, cancel, progress).await;
        }
        let args_digest = ant3_plugin_api::workspace::digest(arguments.to_string());
        let effect_key = (policy == ToolEffectPolicy::Idempotent)
            .then(|| context.operation_key(&name));
        if let Err(error) = self.store.begin_tool_effect(crate::host::ToolEffectStart {
            attempt_id: &context.run_id,
            call_id: &context.call_id,
            tool: &name,
            effect_policy: policy,
            effect_key: effect_key.as_deref(),
            args_digest: &args_digest,
        }) {
            return Err(Error::new(error.1));
        }
        let result = self
            .inner
            .execute_with_progress(context, arguments, cancel, progress)
            .await;
        let (status, result_digest) = match &result {
            Ok(output) if output_committed(output) => (
                "committed",
                Some(ant3_plugin_api::workspace::digest(output.content.to_string())),
            ),
            Ok(_) => ("unknown", None),
            Err(error) if error.rejected.is_some() => ("not_started", None),
            Err(error) if error.effect == Some(ToolEffect::Committed) => ("committed", None),
            Err(_) => ("unknown", None),
        };
        if let Err(error) = self.store.finish_tool_effect(crate::host::ToolEffectFinish {
            attempt_id: &context.run_id,
            call_id: &context.call_id,
            status,
            result_digest: result_digest.as_deref(),
        }) {
            let _ = self.store.record(
                "tool.effect_ledger_failed",
                &context.run_id,
                serde_json::json!({"call_id": context.call_id, "error": error.1}),
            );
        }
        result
    }
}

struct WorkshopHistoryTool {
    store: Host,
}

#[async_trait::async_trait]
impl Tool for WorkshopHistoryTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: WORKSHOP_HISTORY_TOOL.into(),
            description: "Read-only query of local Workshop chat history, message timestamps, daily/hourly/weekday distributions, and background task statistics. Use directly in Workshop chat to answer analytics or history questions and render OpenUI charts without dispatching a background task.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["stats", "messages", "tasks"],
                        "description": "Query mode: 'stats' (default, returns totals, time range, by_date, by_hour, by_weekday, tasks_by_state), 'messages' (recent user messages with timestamps), or 'tasks' (recent background tasks)."
                    },
                    "timezone_offset_minutes": {
                        "type": "integer",
                        "description": "UTC offset in minutes for local time bucketing (defaults to 480 for UTC+8)."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum rows to return in 'messages' or 'tasks' mode (default 30, max 200)."
                    }
                },
                "additionalProperties": false
            }),
            mutates: false,
        }
    }

    fn effect_policy(&self) -> ToolEffectPolicy {
        ToolEffectPolicy::ReadOnly
    }

    async fn execute(
        &self,
        _context: &Context,
        arguments: Value,
        _cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let data = self
            .store
            .workshop_history_query(&arguments)
            .map_err(|e| Error::new(e.1))?;
        Ok(ToolOutput {
            content: data,
            changed: false,
        })
    }
}

struct WorkshopBackgroundTaskTool {
    store: Host,
    run: String,
    session_id: String,
}

#[async_trait::async_trait]
impl Tool for WorkshopBackgroundTaskTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: WORKSHOP_BACKGROUND_TASK_TOOL.into(),
            description: "Dispatch long-running work in the background once per Workshop turn. Include the entire goal and all parallel assignments in one call. The background task owns any subdivision and the combined result. After dispatch, briefly confirm the handoff and end the turn immediately without repeating the work.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Short task title summarizing the background work."
                    },
                    "instructions": {
                        "type": "string",
                        "description": "Complete, self-contained instructions, target paths, constraints, and expected deliverables for the background worker."
                    }
                },
                "required": ["instructions"],
                "additionalProperties": false
            }),
            mutates: true,
        }
    }

    fn effect_policy(&self) -> ToolEffectPolicy {
        ToolEffectPolicy::Idempotent
    }

    async fn execute(
        &self,
        context: &Context,
        arguments: Value,
        _cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        // The Harness checkpoints the full assistant reply before dispatch. Use
        // that same batch on replay, preserving every provider call and receipt.
        let session = self.store.load(&self.session_id).await?;
        let calls = session
            .turns
            .iter()
            .rev()
            .find_map(|turn| match turn {
                ant3::Turn::Assistant(reply) => Some(&reply.calls),
                _ => None,
            })
            .ok_or_else(|| Error::new("missing_workshop_dispatch"))?;
        let batch: Vec<_> = calls
            .iter()
            .filter(|call| call.name == WORKSHOP_BACKGROUND_TASK_TOOL)
            .collect();
        if !batch
            .iter()
            .any(|call| call.id == context.call_id && call.arguments == arguments)
        {
            return Err(Error::new("invalid_workshop_dispatch"));
        }
        let mut parts = Vec::new();
        for call in &batch {
            let instructions = call.arguments["instructions"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::new("invalid_arguments"))?;
            let title = call.arguments["title"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if !parts.contains(&(title, instructions)) {
                parts.push((title, instructions));
            }
        }
        let (title, instructions) = match parts.as_slice() {
            [] => return Err(Error::new("missing_workshop_dispatch")),
            [(title, text)] => (title.map(str::to_owned), text.to_string()),
            _ => {
                let mut titles = Vec::new();
                let mut body = "请在同一任务内完成以下分工，按需拆分子任务并汇总结果。".to_owned();
                for (title, text) in parts {
                    body.push_str("\n\n");
                    if let Some(title) = title {
                        titles.push(title);
                        body.push_str(title);
                        body.push('\n');
                    }
                    body.push_str(text);
                }
                (Some(titles.join("、")), body)
            }
        };
        let key = format!("workshop-bg-{}-{}", self.run, batch[0].id);
        let task = self
            .store
            .dispatch_workshop_background_task(&self.run, title.as_deref(), &instructions, &key)
            .map_err(|fault| Error::new(fault.1))?;
        Ok(ToolOutput {
            content: serde_json::json!({
                "dispatched": true,
                "task_id": task["id"],
                "title": task["title"],
                "state": task["state"],
                "next_action": "Reply briefly confirming the task is running in the background and end this Workshop turn now. Do not execute the dispatched work in this turn.",
            }),
            changed: true,
        })
    }
}

struct SessionPlanUpdateTool {
    host: ToolHost,
}

#[async_trait::async_trait]
impl Tool for SessionPlanUpdateTool {
    fn spec(&self) -> ToolSpec {
        let string = serde_json::json!({"type":"string","minLength":1});
        ToolSpec {
            name: PLAN_UPDATE_TOOL.into(),
            description: "Replace the visible task plan at meaningful milestones. At most one step in progress.".into(),
            mutates: true,
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 12,
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": string,
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}
                            },
                            "required": ["content", "status"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["steps"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(
        &self,
        _: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let invalid = || Error::new("invalid_arguments").before_execution(ToolRetry::CorrectArguments);
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let steps = args["steps"].as_array().ok_or_else(invalid)?;
        if !(1..=12).contains(&steps.len())
            || steps
                .iter()
                .filter(|step| step["status"] == "in_progress")
                .count()
                > 1
            || steps.iter().any(|step| {
                step["content"]
                    .as_str()
                    .is_none_or(|text| text.trim().is_empty() || text.len() > 512)
                    || !matches!(
                        step["status"].as_str(),
                        Some("pending" | "in_progress" | "completed")
                    )
            })
        {
            return Err(invalid());
        }
        self.host.record_plan(steps)?;
        Ok(ToolOutput {
            content: serde_json::json!({"updated": true}),
            changed: true,
        })
    }
}
