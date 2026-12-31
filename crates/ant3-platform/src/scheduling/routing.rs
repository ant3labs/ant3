//! Preset selection is a control-plane decision; it grants no Agent authority.
use crate::core_host::roles::AntKind;
use crate::{
    models::{Models, Provider},
    store::Store,
};
use ant3::{CancellationToken, LiveOutput, Model};
use ant3_models::Protocol;
use ant3_plugin_api::orchestrator::{ExecutionRequest, PresetRouter, RoutePlan};
use ant3_storage::error::{Fault, PResult, fault};
use ant3_storage::now;
use ant3_storage::repositories::routing::RouteAttempt;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::task::JoinSet;

pub(crate) const PARALLEL_ROUTING_DECISIONS: usize = 8;

pub(crate) struct RoutingDecision {
    task: String,
    attempt: RouteAttempt,
    choice: PResult<ExecutionRequest>,
}

impl RoutingDecision {
    pub(crate) fn finish(self, store: &Store, shutdown: &CancellationToken) -> PResult<()> {
        let result = if shutdown.is_cancelled() {
            Err(fault(409, "routing_cancelled"))
        } else {
            self.choice.and_then(|request| {
                store
                    .submit_core_execution(&self.task, request, self.attempt)
                    .map(|_| ())
            })
        };
        if let Err(error) = result {
            store.defer_board_route(&self.task, self.attempt, &error)?;
        }
        Ok(())
    }
}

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
            None => Ok(Self {
                acp_executors: Default::default(),
                model: None,
            }),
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
        let hosted = ant3_plugin_host::HostedModel::new_for(
            ant3_models::plugin(model),
            "preset-router",
            ant3_plugin_host::ModelCall {
                purpose: ant3_plugin_api::model::ModelPurpose::Routing,
                ..Default::default()
            },
        )
        .map_err(|error| fault(500, &error))?;
        Ok(Self {
            model: Some(Arc::new(hosted)),
            acp_executors: Default::default(),
        })
    }

    pub fn with_acp_executors<'a>(mut self, executors: impl Iterator<Item = &'a str>) -> Self {
        self.acp_executors = executors.map(str::to_owned).collect();
        self
    }

    pub fn catalog(&self, store: &Store, models: &Models) -> PResult<Vec<Value>> {
        let mut result = Vec::new();
        let core_tools = store.core_plugin_for_run("catalog")?.capabilities();
        let workspace_tools = store.native_work_tool_specs()?;
        let plugin_states = store.builtin_plugin_states()?;
        let acp_enabled = plugin_states.get("ant3-acp").copied().unwrap_or(false);
        for row in store.list("presets")? {
            let Ok(snapshot) = crate::presets::instantiate_configured_storage(
                store,
                row["definition"].clone(),
                &Default::default(),
            ) else {
                continue;
            };
            let preset = crate::presets::runtime_preset(&snapshot)?;
            let identity = (preset.name.as_str(), preset.version.as_str());
            let kind = AntKind::from_preset(identity.0, identity.1);
            let configuration =
                ant3_plugin_api::execution::Configuration::from_snapshot(&snapshot)?;
            let execution = store.workshop_permissions(kind.unwrap_or(AntKind::Worker))?;
            let agent = acp_enabled
                && execution.allows_external()
                && configuration
                    .agent
                    .as_ref()
                    .is_some_and(|agent| self.acp_executors.contains(&agent.executor));
            let harness = !acp_enabled
                && store
                    .configured_preset_provider(
                        &configuration,
                        models,
                        &preset.name,
                        &preset.version,
                        &preset.protocol,
                    )
                    .is_ok();
            let use_external_agent = configuration.use_external_agent(harness, agent);
            if (configuration.agent_only || !harness) && !use_external_agent {
                continue;
            }
            let allows = |name: &str| {
                !use_external_agent
                    && configuration.allows_tool(kind == Some(AntKind::Queen), execution, name)
            };
            let mut capabilities = Vec::new();
            let core_policy = crate::core_host::tools::RunTools {
                audit: false,
                board: true,
                solo: false,
                queen: kind == Some(AntKind::Queen),
                root: true,
                phase: "execute",
                can_recruit: true,
            };
            capabilities.extend(
                core_tools
                    .iter()
                    .map(|tool| tool.spec())
                    .filter(|spec| core_policy.allows(&spec.name, allows))
                    .map(|spec| json!({"name":spec.name,"description":spec.description})),
            );
            capabilities.extend(
                workspace_tools
                    .iter()
                    .filter(|tool| allows(&tool.name))
                    .map(|tool| json!({"name":tool.name,"description":tool.description})),
            );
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
            entry["experience"] = store.preset_evidence(&name, &version)?;
        }
        Ok(result)
    }
    async fn select(
        &self,
        store: &Store,
        orchestrator: &dyn PresetRouter,
        task: &Value,
        catalog: &[Value],
        cancel: CancellationToken,
    ) -> PResult<ExecutionRequest> {
        let input = match orchestrator
            .plan_preset(task, catalog, self.model.is_some())
            .map_err(|error| fault(error.status, &error.code))?
        {
            RoutePlan::Execute(request) => return Ok(request),
            RoutePlan::Classify(input) => input,
        };
        let model = self
            .model
            .as_ref()
            .ok_or_else(|| fault(400, "model_not_configured"))?;
        let child = cancel.child_token();
        let _cancel_request = child.clone().drop_guard();
        let output =
            LiveOutput::internal().with_purpose(ant3_plugin_api::model::ModelPurpose::Routing);
        let result = tokio::select! {
            _ = cancel.cancelled() => Err(ant3::Error::new("routing_cancelled")),
            reply = model.complete(input, &output, child.clone()) => reply,
        };
        child.cancel();
        let task_id = task["id"].as_str().unwrap();
        if let Some(attempt) = output.attempt_record(
            &uuid::Uuid::new_v4().to_string(),
            &model.metadata(),
            output.take_admission(),
            &result,
        ) {
            let _ = store.record("execution.model_attempt", task_id, attempt);
        }
        result
            .map_err(|error| {
                fault(
                    if error.code == "routing_cancelled" {
                        409
                    } else {
                        502
                    },
                    &error.code,
                )
            })
            .and_then(|reply| {
                orchestrator
                    .resolve_preset(task_id, reply, catalog)
                    .map_err(|error| fault(error.status, &error.code))
            })
    }
    pub fn dispatch_roots(&self, store: &Store, models: &Models) -> PResult<()> {
        if !store.core_enabled()? {
            return Ok(());
        }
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
        let Some(attempt) = store.begin_board_route(id, &route, None)? else {
            return Ok(());
        };
        let result = store
            .core_preset_router(id)
            .and_then(|core| {
                core.default_execution(id, name, version, catalog, self.model.is_some())
                    .map_err(|error| fault(error.status, &error.code))
            })
            .and_then(|request| store.submit_core_execution(id, request, attempt));
        if let Err(error) = result {
            store.defer_board_route(id, attempt, &error)?;
        }
        Ok(())
    }

    pub(crate) fn start_pending(
        &self,
        store: &Store,
        models: &Models,
        cancel: &CancellationToken,
        decisions: &mut JoinSet<Option<RoutingDecision>>,
    ) -> PResult<()> {
        if decisions.len() >= PARALLEL_ROUTING_DECISIONS || !store.core_enabled()? {
            return Ok(());
        }
        let settings = store.settings_config()?;
        let pending = store.routing_pending(!settings.self_select.enabled, Some(now()))?;
        if pending.is_empty() {
            return Ok(());
        }
        let role = settings.default_work_kind()?;
        let (name, version) = role.preset();
        let default_available = store.preset_available(name, version)?;
        let catalog = self.catalog(store, models)?;
        let orchestrator = store.core_preset_router("routing")?;
        for mut task in pending {
            if decisions.len() >= PARALLEL_ROUTING_DECISIONS || cancel.is_cancelled() {
                break;
            }
            let id = task["id"].as_str().unwrap().to_owned();
            if orchestrator.default_route(&task, default_available) {
                self.dispatch_default(store, &id, role, &catalog)?;
                continue;
            }
            if task["collaboration"] == true {
                let mut context = Vec::new();
                let mut parent = task["parent_id"].as_str().map(str::to_owned);
                while let Some(id) = parent {
                    let ancestor = store.board_task(&id)?;
                    context.push(json!({"title":ancestor["title"],"instructions":ancestor["instructions"],"acceptance":ancestor["acceptance"]}));
                    parent = ancestor["parent_id"].as_str().map(str::to_owned);
                    if context.len() >= crate::core_host::limits::BOARD_SPLIT_DEPTH {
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
            orchestrator.filter_catalog(&task, &mut catalog);
            let created_at = task["created_at"]
                .as_i64()
                .ok_or_else(|| fault(500, "invalid_board_task"))?;
            let Some(attempt) = store.begin_board_route(&id, &self.describe(), Some(created_at))?
            else {
                continue;
            };
            let route_router = store.core_preset_router(&id);
            let cancel = cancel.clone();
            decisions.spawn(async move {
                let selection = async {
                    router
                        .select(&store, route_router?.as_ref(), &task, &catalog, cancel)
                        .await
                };
                tokio::pin!(selection);
                let choice = loop {
                    tokio::select! {
                        result = &mut selection => break result,
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {
                            match store.database().renew_board_route(&id, attempt, now()) {
                                Ok(true) => {},
                                Ok(false) => return None,
                                Err(error) => break Err(error),
                            }
                        }
                    }
                };
                Some(RoutingDecision {
                    task: id,
                    attempt,
                    choice,
                })
            });
        }
        Ok(())
    }
}
impl Store {
    fn begin_board_route(
        &self,
        task: &str,
        model: &Value,
        expected_created_at: Option<i64>,
    ) -> PResult<Option<RouteAttempt>> {
        self.database().begin_board_route(
            task,
            model,
            expected_created_at,
            now(),
            self.max_concurrent_runs()?,
            crate::limits::INSTANCES,
        )
    }
    fn defer_board_route(&self, task: &str, attempt: RouteAttempt, error: &Fault) -> PResult<()> {
        let detail = error.1.as_str();
        let (code, reason) = match detail {
            "routing_reason_empty" | "routing_reason_too_long" => {
                ("routing_selection_not_allowed", Some(detail))
            }
            "routing_selection_not_allowed" => (detail, Some("preset_not_in_catalog")),
            _ => (detail, None),
        };
        let delay = if detail == "ant_pool_busy" {
            2000
        } else {
            (5000_i64 * 2_i64.pow(attempt.number.saturating_sub(1).min(4))).min(60000)
        };
        self.database()
            .defer_board_route(task, attempt, code, reason, delay, now())
    }
    pub fn board_routing_status(&self) -> PResult<Vec<Value>> {
        self.board_routing_status_from_storage()
    }
}
