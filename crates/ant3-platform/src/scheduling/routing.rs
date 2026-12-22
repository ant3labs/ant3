//! Preset selection is a control-plane decision; it grants no Agent authority.
use ant3_storage::error::{Fault, PResult, fault};
use ant3_storage::now;
use ant3_core::roles::AntKind;
use ant3_models::Protocol;
use crate::{
    models::{Models, Provider},
    store::{Store, event},
};
use ant3::{CancellationToken, LiveOutput, Model};
use ant3_plugin_api::orchestrator::{ExecutionRequest, Orchestrator, RoutePlan};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const PARALLEL_ROUTING_DECISIONS: usize = 8;

#[derive(Clone)]
pub struct Router {
    model: Option<Arc<dyn Model>>,
    acp_executors: std::collections::BTreeSet<String>,
}
impl Router {
    pub fn from_env(models: &Models) -> PResult<Self> {
        let explicit = std::env::var("ANT3_ROUTER_PROTOCOL").ok();
        let configured = ["MODEL", "BASE_URL", "API_KEY"]
            .iter()
            .any(|key| std::env::var(format!("ANT3_ROUTER_{key}")).is_ok());
        if explicit.is_none() && configured {
            return Err(fault(400, "router_protocol_required"));
        }
        if let Some(protocol) = explicit {
            if protocol == "bailian-decision" {
                let base = std::env::var("ANT3_ROUTER_BASE_URL")
                    .map_err(|_| fault(400, "router_base_url_required"))?;
                let model = std::env::var("ANT3_ROUTER_MODEL")
                    .unwrap_or_else(|_| "decision-model-preview".into());
                let key = std::env::var("ANT3_ROUTER_API_KEY")
                    .or_else(|_| std::env::var("DASHSCOPE_API_KEY"))
                    .map_err(|_| fault(400, "router_api_key_required"))?;
                let confidence = std::env::var("ANT3_ROUTER_MIN_CONFIDENCE")
                    .unwrap_or_else(|_| "0".into())
                    .parse()
                    .map_err(|_| fault(400, "invalid_router_confidence"))?;
                return Self::with_model(Arc::new(crate::decision::DecisionProvider::new(
                    base, model, key, confidence,
                )?));
            }
            let protocol: Protocol = serde_json::from_value(json!(protocol))
                .map_err(|_| fault(400, "invalid_router_protocol"))?;
            if matches!(protocol, Protocol::Demo | Protocol::CodexCli) {
                return Err(fault(400, "invalid_router_protocol"));
            }
            let model = std::env::var("ANT3_ROUTER_MODEL")
                .map_err(|_| fault(400, "router_model_required"))?;
            let base = std::env::var("ANT3_ROUTER_BASE_URL")
                .map_err(|_| fault(400, "router_base_url_required"))?;
            let key = std::env::var("ANT3_ROUTER_API_KEY").unwrap_or_default();
            return Self::with_model(Arc::new(Provider::new(protocol, model, base, key)?));
        }
        match models.default_provider() {
            Some(model) => Self::with_model(model),
            None => Ok(Self { acp_executors:Default::default(),model:None }),
        }
    }
    pub fn describe(&self) -> Value {
        let mode = if self.model.is_some() {
            "model"
        } else {
            "unconfigured"
        };
        json!({
            "mode": mode,
            "model": self.model.as_ref().map(|m| m.metadata()),
            "parallel_decisions": PARALLEL_ROUTING_DECISIONS,
        })
    }
    pub fn with_model(model: Arc<dyn Model>) -> PResult<Self> {
        let hosted = ant3_plugin_host::HostedModel::new(ant3_models::plugin(model), "preset-router")
            .map_err(|error| fault(500,&error))?;
        Ok(Self {model:Some(Arc::new(hosted)),acp_executors:Default::default()})
    }

    pub fn with_acp_executors<'a>(mut self, executors: impl Iterator<Item = &'a str>) -> Self {
        self.acp_executors = executors.map(str::to_owned).collect();
        self
    }

    pub fn catalog(&self, store: &Store, models: &Models) -> PResult<Vec<Value>> {
        let mut result = Vec::new();
        let permissions = store.settings_config()?.ant_permissions;
        for row in store.list("presets")? {
            let Ok(snapshot) = store.transaction(|tx| {
                crate::presets::instantiate_configured(
                    tx,
                    row["definition"].clone(),
                    &Default::default(),
                )
            }) else {
                continue;
            };
            let preset = crate::presets::runtime_preset(&snapshot)?;
            let identity = (preset.name.as_str(), preset.version.as_str());
            let kind = AntKind::from_preset(identity.0, identity.1);
            let configuration = ant3_plugin_api::execution::Configuration::from_snapshot(&snapshot)?;
            let agent = kind.is_none_or(|kind| permissions.for_kind(kind).allows_external())
                && configuration.agent.as_ref().is_some_and(|agent| {
                    self.acp_executors.contains(&agent.executor)
                });
            let harness = store.configured_preset_provider(&configuration, models, &preset).is_ok();
            let use_external_agent = configuration.use_external_agent(harness, agent);
            if (configuration.agent_only || !harness) && !use_external_agent {
                continue;
            }
            let execution = store.workshop_permissions(kind.unwrap_or(AntKind::Worker))?;
            let allows = |name: &str| !use_external_agent && configuration.allows_tool(kind == Some(AntKind::Queen), execution, name);
            let mut capabilities = Vec::new();
            let ordinary_tools=ant3_core::scheduling::routing::ordinary_tools();
            capabilities.extend(
                ordinary_tools.into_iter().filter(|tool| {
                    tool["name"].as_str().is_some_and(allows)
                }),
            );
            if store.workspace_root().is_ok() {
                for (name, description) in [
                    ("read", "Read workspace files"),
                    ("write", "Write workspace files"),
                    ("edit", "Edit workspace files"),
                    ("apply_patch", "Apply exact context hunks atomically to a workspace file"),
                    ("web_fetch", "Fetch public HTTPS text"),
                    ("web_search", "Search the public web with built-in providers, DeepSeek Search or a library search template"),
                    ("information_sources","Look up the quality source library and observed availability"),
                    ("information_source_record","Add useful sources from this run to the library"),
                    ("browser", "Render, search and interact with web pages in an isolated Obscura session"),
                    #[cfg(target_os = "macos")]
                    ("computer_use", "Observe and control an authorized macOS window using CUA"),
                    ("find", "Find workspace files by name, size, type and time"),
                    ("grep", "Search workspace file contents"),
                    ("update_plan", "Maintain a user-visible work plan"),
                    ("exec_command", "Start a command session in the workspace"),
                    ("write_stdin", "Continue or cancel a command session"),
                    (
                        "bash",
                        "Execute local shell commands and installed CLI clients",
                    ),
                ]
                .into_iter()
                .filter(|(name, _)| allows(name)) {
                    capabilities.push(json!({"name":name,"description":description}));
                }
            }
            for package in crate::organization::system_packages() {
                for tool in package["tools"].as_array().into_iter().flatten() {
                    if tool["name"].as_str().is_some_and(allows) {
                        capabilities
                            .push(json!({"name":tool["name"],"description":tool["description"]}));
                    }
                }
            }
            result.push(
                json!({"preset_name":preset.name,"preset_version":preset.version,
                "purpose":preset.purpose,"objective":preset.objective,"instructions":preset.instructions,"protocol":preset.protocol,
                "ant_kind":kind,"agent_only":use_external_agent,"capabilities":capabilities}),
            );
        }
        result.sort_by_key(|p| format!("{}@{}", p["preset_name"], p["preset_version"]));
        // Response-threshold evidence: experienced presets carry lower
        // thresholds and respond to weaker stimuli. Statistics only — the
        // selector still decides suitability.
        for entry in &mut result {
            let name = entry["preset_name"].as_str().unwrap().to_owned();
            let version = entry["preset_version"].as_str().unwrap().to_owned();
            entry["experience"] =
                store.transaction(|tx| crate::division::evidence(tx, &name, &version))?;
        }
        Ok(result)
    }
    async fn select(
        &self,
        orchestrator: &dyn Orchestrator,
        task: &Value,
        catalog: &[Value],
        cancel: CancellationToken,
    ) -> PResult<ExecutionRequest> {
        let input = match orchestrator.plan_preset(task, catalog, self.model.is_some())
            .map_err(|error| fault(error.status, &error.code))? {
            RoutePlan::Execute(request) => return Ok(request),
            RoutePlan::Classify(input) => input,
        };
        let model = self.model.as_ref().ok_or_else(|| fault(400, "model_not_configured"))?;
        let child = cancel.child_token();
        let output = LiveOutput::internal();
        let result = tokio::select! {
            _ = cancel.cancelled() => Err(fault(409, "routing_cancelled")),
            reply = model.complete(input, &output, child.clone()) => {
                reply.map_err(|error| fault(502, &error.code))
                    .and_then(|reply| orchestrator.resolve_preset(task["id"].as_str().unwrap(), reply, catalog)
                        .map_err(|error| fault(error.status, &error.code)))
            }
        };
        child.cancel();
        result
    }
    pub fn dispatch_roots(&self, store: &Store, models: &Models) -> PResult<()> {
        if !store.core_enabled()? { return Ok(()); }
        let settings = store.settings_config()?;
        let role = settings.default_work_kind()?;
        let (name, version) = role.preset();
        let tasks = store.pending_root_tasks(settings.self_select.enabled, now(), name, version)?;
        if tasks.is_empty() {
            return Ok(());
        }
        let catalog = self.catalog(store, models)?;
        for id in tasks {
            self.dispatch_default(store, &id, role, &catalog)?;
        }
        Ok(())
    }

    fn dispatch_default(
        &self,
        store: &Store,
        id: &str,
        role: AntKind,
        catalog: &[Value],
    ) -> PResult<()> {
        let (name, version) = role.preset();
        let route = json!({"mode":"direct","preset_name":name,"preset_version":version});
        let Some(attempt) = store.begin_board_route(id, &route)? else {
            return Ok(());
        };
        let result = store.core_orchestrator(id)
            .and_then(|core|core.default_execution(id, name, version, catalog, self.model.is_some()).map_err(|error|fault(error.status,&error.code)))
            .and_then(|request| store.submit_core_execution(request));
        store.finish_board_route(id, attempt, result.err().as_ref())
    }

    pub async fn route_pending(
        &self,
        store: &Store,
        models: &Models,
        cancel: CancellationToken,
    ) -> PResult<()> {
        if !store.core_enabled()? { return Ok(()); }
        let settings = store.settings_config()?;
        let pending = store.routing_pending(!settings.self_select.enabled)?;
        if pending.is_empty() {
            return Ok(());
        }
        let role = settings.default_work_kind()?;
        let (name, version) = role.preset();
        let default_available = store.preset_available(name, version)?;
        let catalog = self.catalog(store, models)?;
        let mut decisions = tokio::task::JoinSet::new();
        for mut task in pending {
            if decisions.len() >= PARALLEL_ROUTING_DECISIONS || cancel.is_cancelled() {
                break;
            }
            let id = task["id"].as_str().unwrap();
            if ant3_core::scheduling::board::default_route(&task,default_available) {
                self.dispatch_default(store, id, role, &catalog)?;
                continue;
            }
            let Some(attempt) = store.begin_board_route(id, &self.describe())? else {
                continue;
            };
            if task["collaboration"] == true {
                let mut context = Vec::new();
                let mut parent = task["parent_id"].as_str().map(str::to_owned);
                while let Some(id) = parent {
                    let ancestor = store.board_task(&id)?;
                    context.push(json!({"title":ancestor["title"],"instructions":ancestor["instructions"],"acceptance":ancestor["acceptance"]}));
                    parent = ancestor["parent_id"].as_str().map(str::to_owned);
                    if context.len() >= ant3_core::limits::BOARD_SPLIT_DEPTH {
                        break;
                    }
                }
                task["routing_context"] = json!(context);
                // Pheromone evidence: the strongest trails on this root, so the
                // selector can prefer Presets aligned with proven paths. Trails
                // are untrusted data and never grant authority. Each trail carries
                // its crowding-diluted stimulus (workers already on this root).
                let root_id = task["root_id"].as_str().unwrap();
                let crowd = store.active_board_members(root_id)?;
                let trails = store.board_traces(root_id)?["traces"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .take(8)
                    .map(|trail| {
                        let mut t = trail.clone();
                        t["stimulus"] = json!(crate::division::stimulus(
                            trail["strength"].as_f64().unwrap_or(0.0),
                            crowd,
                        ));
                        t
                    })
                    .collect::<Vec<_>>();
                task["trails"] = json!(trails);
                task["crowd"] = json!(crowd);
            }
            let router = self.clone();
            let store = store.clone();
            let mut catalog = catalog.clone();
            ant3_core::scheduling::routing::filter_catalog(&task, &mut catalog);
            let cancel = cancel.clone();
            decisions.spawn(async move {
                let id = task["id"].as_str().unwrap();
                let orchestrator = match store.core_orchestrator(id) {
                    Ok(core)=>core,
                    Err(error)=>return store.finish_board_route(id,attempt,Some(&error)),
                };
                let selection = router.select(orchestrator.as_ref(), &task, &catalog, cancel);
                tokio::pin!(selection);
                let choice = loop {
                    tokio::select! {
                        result = &mut selection => break result,
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {
                            if !store.renew_board_route(id, attempt)? {
                                return Ok(());
                            }
                        }
                    }
                };
                let result = match choice {
                    Ok(request) => store.submit_core_execution(request).map(|_| ()),
                    Err(error) => Err(error),
                };
                store.finish_board_route(id, attempt, result.err().as_ref())
            });
        }
        while let Some(result) = decisions.join_next().await {
            result.map_err(|_| fault(500, "routing_worker_failed"))??;
        }
        Ok(())
    }
}
impl Store {
    fn begin_board_route(&self, task: &str, model: &Value) -> PResult<Option<u32>> {
        self.board_transaction(|tx| {
            if !ant3_storage::repositories::plugin_state::enabled(tx)? {return Ok(None);}
            let Some(retry) = ant3_storage::repositories::routing::pending_route_tx(tx, task)? else {
                return Ok(None);
            };
            if retry.is_some_and(|at|at>now()) {return Ok(None);}
            // Oscillation cooldown: reworked tasks wait before re-routing.
            if !crate::board::cooled(tx,task)? {return Ok(None);}
            let active = ant3_storage::repositories::routing::active_runs_tx(tx)?;
            let routing = ant3_storage::repositories::routing::routing_inflight_tx(tx, now())?;
            if active+routing>=crate::limits::WORKERS || crate::fleets::quota_used(tx)?+routing>=crate::limits::INSTANCES {return Ok(None);}
            let attempt = ant3_storage::repositories::routing::begin_tx(tx, task, model, now() + 35000)?;
            event(tx,"board.routing_started",task,model.clone())?;
            Ok(Some(attempt))
        })
    }
    fn renew_board_route(&self, task: &str, attempt: u32) -> PResult<bool> {
        self.transaction(|tx| {
            ant3_storage::repositories::routing::renew_tx(tx, task, attempt, now() + 35000)
        })
    }
    fn finish_board_route(&self, task: &str, attempt: u32, error: Option<&Fault>) -> PResult<()> {
        let detail = error.map(|e| e.1.as_str());
        let (code,reason) = match detail {
            Some("routing_reason_empty" | "routing_reason_too_long") => (Some("routing_selection_not_allowed"),detail),
            Some("routing_selection_not_allowed") => (detail,Some("preset_not_in_catalog")),
            _ => (detail,None),
        };
        self.transaction(|tx| {
            let delay = if error.is_some() {
                (5000_i64 * 2_i64.pow(attempt.saturating_sub(1).min(4))).min(60000)
            } else {
                0
            };
            let updated = ant3_storage::repositories::routing::finish_tx(
                tx,
                task,
                attempt,
                if error.is_some() { "waiting" } else { "routed" },
                code,
                now() + delay,
            )?;
            if updated && let Some(code) = code {
                event(
                    tx,
                    "board.routing_deferred",
                    task,
                    json!({"error":code,"reason":reason,"retry_after_ms":delay}),
                )?;
            }
            Ok(())
        })
    }
    pub fn board_routing_status(&self) -> PResult<Vec<Value>> {
        self.board_routing_status_from_storage()
    }
}
