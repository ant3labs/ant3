//! Apply Run policy, authorize plugin manifests, and enforce invocation guards.
use crate::*;
use ant3_plugin_api::{Capability, Plugin, StaticPlugin, execution::Configuration};
use ant3_plugin_host::{AuthorizedRegistry, PluginGrant, PluginHost};

pub(super) fn register_run_tools(
    host: &mut PluginHost,
    run: &str,
    store: &Host,
    id: &str,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    register_plugin_tools(
        host,
        run,
        super::factories::run_plugin(id, store, run)?,
        allows,
    )
}

pub(super) fn tool(capability: Capability) -> Arc<dyn Tool> {
    Arc::new(HarnessTool(capability))
}

/// Register one run-scoped tool plugin and return its authorized capabilities.
pub(super) fn register_tools(
    host: &mut PluginHost,
    run: &str,
    plugin: StaticPlugin,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    register_plugin_tools(host, run, Arc::new(plugin), allows)
}

pub(super) fn register_plugin_tools(
    host: &mut PluginHost,
    run: &str,
    plugin: Arc<dyn Plugin>,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    let id = plugin.manifest().id.clone();
    let names: Vec<_> = plugin
        .manifest()
        .capabilities
        .iter()
        .filter(|name| allows(name))
        .cloned()
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    host.register(plugin).map_err(|error| fault(500, &error))?;
    host.start(&id).map_err(|error| fault(500, &error))?;
    let mut grant = PluginGrant::for_run(run).plugin(id);
    for name in names {
        grant = grant.capability(name);
    }
    let authorized = host.authorize(&grant).map_err(|error| fault(403, &error))?;
    Ok(authorized.iter().cloned().map(tool).collect())
}

struct HarnessTool(Capability);

#[async_trait::async_trait]
impl Tool for HarnessTool {
    fn completion(&self, receipt: &ant3::Observation) -> Option<String> {
        self.0.completion(receipt)
    }
    fn spec(&self) -> ToolSpec {
        let spec = self.0.spec();
        ToolSpec {
            name: spec.name.clone(),
            description: spec.description.clone(),
            parameters: spec.parameters.clone(),
            mutates: spec.mutates,
        }
    }

    fn parallel_safe(&self) -> bool {
        self.0.spec().parallel_safe
    }
    fn effect_policy(&self) -> ant3_plugin_api::tool::ToolEffectPolicy {
        self.0.effect_policy()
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
        let browser = self.0.spec().name == "browser";
        // Listing tabs only reads the browser state. Page observations can
        // process pending navigation and must preserve uncertainty.
        let lists_tabs = browser && arguments["action"] == "tabs";
        let output = self.0.invoke_tool(context, arguments, cancel, progress).await.map_err(|error| {
            if browser && error.rejected.is_none() && matches!(error.code.as_str(), "browser_busy_timeout" | "public_http_or_https_url_required" | "browser_https_required_for_input") {
                let retry = if error.code == "browser_busy_timeout" {
                    ToolRetry::SafeAfterRefresh
                } else {
                    ToolRetry::CorrectArguments
                };
                return error.before_execution(retry);
            }
            if lists_tabs && matches!(error.code.as_str(),
                "browser_timeout_outcome_unknown" | "browser_stopped_outcome_unknown" | "browser_cancelled_outcome_unknown")
            {
                let mut failure = Error::new("browser_observation_interrupted");
                failure.effect = Some(ant3_plugin_api::tool::ToolEffect::None);
                return failure;
            }
            error
        })?;
        // These checks run on the browser thread before any tab is changed.
        if self.0.spec().name == "browser"
            && let Some(code @ ("unknown_tab" | "tab_limit")) = output.content["error"].as_str()
        {
            return Err(Error::new(code)
                .explain(output.content["message"].as_str().unwrap_or_default(), output.content["details"].clone())
                .before_execution(ToolRetry::CorrectArguments));
        }
        Ok(output)
    }
}

struct ClaimedTool {
    inner: Arc<dyn Tool>,
    supports_workdir: bool,
    store: Host,
    run: String,
    allow_handoff: bool,
    mode: Option<permissions::ApprovalMode>,
    compose: bool,
    require_claim: bool,
}
#[async_trait::async_trait]
impl Tool for ClaimedTool {
    fn spec(&self) -> ToolSpec {
        let mut spec = self.inner.spec();
        if self.compose {
            spec.description.push(' ');
            spec.description
                .push_str(crate::prompts::COMPOSE_SECTIONS.text);
            spec.parameters["required"] = json!(["path"]);
            spec.parameters["properties"]["sections"] = json!({"type":"array","minItems":1,"maxItems":64,
                "items":{"anyOf":[{"type":"string"},{"type":"object","additionalProperties":false,
                "properties":{"key":{"type":"string"},"revision":{"type":"integer","minimum":1}},"required":["key","revision"]}]}});
        }
        if self.supports_workdir {
            spec.parameters["properties"]["workdir"] = json!({
                "type":"string",
                "description":"Absolute registered workspace folder or existing subdirectory for this call. File paths are relative to it. Omit for the default workspace."
            });
        }
        spec
    }
    fn parallel_safe(&self) -> bool {
        self.inner.parallel_safe()
    }
    fn effect_policy(&self) -> ant3_plugin_api::tool::ToolEffectPolicy {
        self.inner.effect_policy()
    }
    async fn execute(
        &self,
        context: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        self.execute_with_progress(context, args, cancel, &ToolProgress::default())
            .await
    }
    async fn execute_with_progress(
        &self,
        context: &Context,
        args: Value,
        cancel: CancellationToken,
        progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        if self.require_claim {
            let board = self
                .store
                .read_board(&self.run)
                .map_err(|e| Error::new(e.1))?;
            let scope = &board["scope"];
            if scope["claimed_task_id"].as_str().is_none()
                && !(self.allow_handoff && scope["handoff"] == true)
            {
                return Err(Error::new("board_claim_required").before_execution(ToolRetry::DoNotRetry));
            }
        }
        let name = self.inner.spec().name;
        let mut args = args;
        if name == "web.read" {
            if args.get("url").is_none() && args.get("link_ref").is_none()
                && let Some(reference) = args["source_ref"].as_str()
            {
                let (url, _) = self.store.web_snapshot_reference(&self.run, reference, false)
                    .map_err(|e| Error::new(e.1))?
                    .ok_or_else(|| Error::new("invalid_source_reference")
                        .before_execution(ToolRetry::CorrectArguments))?;
                args["url"] = Value::String(url);
            }
            ant3_search::web::resolve_link(&mut args, |reference| {
                self.store.search_result_url(&self.run, reference).map_err(|e| Error::new(e.1))
            })?;
        }
        if self
            .mode
            .is_some_and(|mode| mode.asks_for_action(&name, args["action"].as_str()))
        {
            let detail = [
                "command", "path", "url", "query", "executor", "patch", "input",
            ]
            .iter()
            .find_map(|key| args[*key].as_str())
            .unwrap_or_default();
            let prompt = if matches!(name.as_str(), "schedule.change" | "skill.save" | "source.manage") {
                format!("{name} · {args}")
            } else if matches!(name.as_str(), "computer_use" | "browser") {
                super::interaction::approval(&name, &args)
            } else if name == "web.search" {
                let hosts = ant3_search::web::approval(
                    &super::hosts::ToolHost {
                        store: self.store.clone(),
                        run: self.run.clone(),
                    },
                    &args,
                )?;
                let prompt = format!("{name} · {} · {detail}", hosts.join(", "));
                args["_approved_hosts"] = json!(hosts);
                prompt
            } else if let Some(dir) = args["workdir"].as_str() {
                format!("{name} · {dir} · {detail}")
            } else {
                format!("{name} · {detail}")
            };
            let approved = tokio::select! {
                _ = cancel.cancelled() => false,
                allowed = crate::acp_host::approve(&self.store, &self.run, &prompt, self.mode) => allowed,
            };
            if !approved || cancel.is_cancelled() {
                return Err(Error::new("approval_denied").before_execution(ToolRetry::DoNotRetry));
            }
        }
        let mut merged = Vec::new();
        if name == "file.write" && args.get("sections").is_some() {
            let path = args["path"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !self.compose
                || args.get("content").is_some()
                || !(path.ends_with(".md") || path.ends_with(".txt"))
            {
                return Err(Error::new("invalid_document_sections").before_execution(ToolRetry::CorrectArguments));
            }
            let sections = args.as_object_mut().unwrap().remove("sections").unwrap();
            let text = self.store.compose_sections(&self.run,&sections).map_err(|e| {
                if e.1 == "section_revision_changed" {
                    Error::new(e.1).explain("Read the latest active notes and review changed sections before retrying. No file was written.",Value::Null)
                } else { Error::new(e.1) }
            })?;
            merged.extend(
                sections
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|v| v.is_object())
                    .cloned(),
            );
            args["content"] = Value::String(text);
        }
        let mut export = None;
        if args.get("workdir").is_none()
            && (self.supports_workdir || name == "browser")
            && ["path", "output", "compare"]
                .iter()
                .any(|k| args[*k].is_string())
            && let Ok(root) = self.store.workspace_root()
        {
            let instance = self
                .store
                .workspace_instance_for_run(&self.run)
                .map_err(|e| Error::new(e.1))?;
            for key in ["path", "compare", "output"] {
                if let Some(path) = args[key].as_str() {
                    crate::workspaces::check_scope(&self.store, &instance, path)
                        .map_err(|e| Error::new(e.1))?;
                }
            }
            let target = match name.as_str() {
                "document.export" | "media.export" | "image.create" => args["output"].as_str(),
                "browser" if args["action"] == "download" => args["path"].as_str(),
                _ => None,
            };
            if let Some(path) = target {
                let file = crate::workspaces::resolved(&root, path).map_err(|e| Error::new(e.1))?;
                export = crate::workspaces::changes::FileChange::start(
                    &self.store,
                    &self.run,
                    &root,
                    path,
                    None,
                )
                .map_err(|e| Error::new(e.1))?
                .map(|change| (change, file));
            }
        }
        let mut output = self
            .inner
            .execute_with_progress(context, args, cancel, progress)
            .await?;
        if let Some((change, file)) = export {
            if output.changed { progress.effect_committed(); }
            let bytes = std::fs::read(file).map_err(|_| Error::new("workspace_io_error"))?;
            change
                .finish(&ant3_plugin_api::workspace::digest(bytes))
                .map_err(|e| Error::new(e.1))?;
        }
        if !merged.is_empty() {
            output.content["merged_sections"] = json!(merged);
            output.content["untrusted_peer_content"] = json!(true);
        }
        Ok(output)
    }
}

// Derive effective capabilities after role, preset and host filtering. The
// ceiling in the trace alone cannot tell which tools this run registered.
pub(super) fn effective_permissions(tools: &[String], mode: permissions::ApprovalMode) -> Value {
    let has = |name: &str| tools.iter().any(|tool| tool == name);
    let checks: Vec<_> = tools.iter().filter(|name| mode.asks_for(name)).collect();
    json!({
        "mode": mode,
        "approval_checks": checks,
        "workspace_write": has("file.write") || has("file.edit") || has("file.patch") || has("workspace.file.write") || has("workspace.artifact.import"),
        "publish": has("workspace.artifact.publish"),
        "shell": has("shell.run"),
        "browser": has("browser"),
        "computer_use": has("computer_use"),
    })
}

/// The context in which Worker chooses tools for one native Run.
pub(crate) struct RunToolPolicy<'a> {
    pub configuration: &'a Configuration,
    pub permissions: permissions::ExecutionPermissions,
    pub kind: Option<ExecutionRole>,
    pub board: bool,
    pub audit: bool,
    pub solo: bool,
    pub root: bool,
    pub phase: &'a str,
    pub handoff: bool,
    pub can_recruit: bool,
    pub core_enabled: bool,
    pub workshop_turn: bool,
}

impl RunToolPolicy<'_> {
    pub(super) fn queen(&self) -> bool {
        self.kind == Some(ExecutionRole::Queen)
    }

    pub(super) fn direct(&self) -> bool {
        !self.board && !self.audit
    }

    pub(super) fn allows(&self, name: &str) -> bool {
        (name != "source.manage" || self.root || self.direct())
            && self.configuration
            .allows_tool(self.queen(), self.permissions, name)
    }

    pub(super) fn core_allows(&self, store: &Host, name: &str) -> bool {
        let access = crate::host::CollaborationTools {
            audit: self.audit,
            board: self.board,
            solo: self.solo,
            queen: self.queen(),
            root: self.root,
            phase: self.phase,
            can_recruit: self.can_recruit,
        };
        store.collaboration_tool_allowed(access, name, &|name| self.allows(name))
    }

    pub(super) fn interactive(&self) -> bool {
        self.board && !self.handoff && !self.audit
    }

    pub(super) fn automation_allows(&self, name: &str) -> bool {
        (((self.core_enabled && !self.direct()) || self.workshop_turn)
            || !matches!(name, "schedule.list" | "schedule.change"))
            && self.allows(name)
    }

    pub(super) fn guard(
        &self,
        store: &Host,
        run: &str,
        context: super::context::ContextTools,
        inner: Arc<dyn Tool>,
        allow_handoff: bool,
        require_claim: bool,
    ) -> Arc<dyn Tool> {
        let name = inner.spec().name;
        let mode = Some(self.permissions.approval_mode());
        let supports_workdir = context.has_folders
            && matches!(
                name.as_str(),
                "file.read"
                    | "file.write"
                    | "file.edit"
                    | "file.patch"
                    | "shell.run"
                    | "file.find"
                    | "file.grep"
                    | "image.inspect"
                    | "document.preview"
                    | "document.read"
                    | "document.export"
                    | "data.analyze"
                    | "media.inspect"
                    | "media.export"
                    | "image.create"
                    | "workspace.file.list"
                    | "workspace.file.read"
                    | "workspace.file.write"
                    | "workspace.artifact.publish"
            );
        if name == "web.read" || supports_workdir || require_claim || mode.is_some_and(|mode| mode.asks_for(&name)) {
            Arc::new(ClaimedTool {
                inner,
                supports_workdir,
                compose: name == "file.write" && require_claim && !self.solo && !self.queen(),
                store: store.clone(),
                run: run.into(),
                allow_handoff,
                require_claim,
                mode,
            })
        } else {
            inner
        }
    }
}

/// Context plugins are selected by the enclosing Run and expose all their
/// read-only capabilities, using the same grant for native and MCP.
pub(super) fn authorize_context(
    host: &mut PluginHost,
    run: &str,
    plugins: Vec<StaticPlugin>,
) -> PResult<AuthorizedRegistry> {
    let mut grant = PluginGrant::for_run(run);
    for plugin in plugins {
        let id = plugin.manifest().id.clone();
        host.register(Arc::new(plugin))
            .map_err(|error| fault(500, &error))?;
        host.start(&id).map_err(|error| fault(500, &error))?;
        grant = grant.plugin(id);
    }
    host.authorize(&grant).map_err(|error| fault(403, &error))
}
