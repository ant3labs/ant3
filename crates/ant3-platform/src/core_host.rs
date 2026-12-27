//! Host service adapter for the Core collaboration plugin.
use crate::store::Store;
use ant3_core::tools::{Command, CoreHost};
use ant3_plugin_api::orchestrator::{Orchestrator, PresetRouter};
use ant3_plugin_api::{
    Plugin,
    tool::{Error, Result, ToolRetry},
};
use ant3_plugin_host::{PluginGrant, PluginHost};
use ant3_storage::error::{PResult, fault};
use ant3_storage::repositories::plugin_state;
use serde_json::Value;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

// The built-in Core implementation is wired here once. Other Platform
// modules consume the host boundary instead of importing Core directly.
pub(crate) use ant3_core::tools;
pub(crate) use ant3_core::{
    algorithms, board, collaboration, energy, limits, messaging, notes, protocol, research, roles,
    scheduling, traces, workshop,
};

struct BoardHost {
    store: Store,
    run: String,
}

impl CoreHost for BoardHost {
    fn execute(&self, command: Command) -> Result<Value> {
        let store = &self.store;
        let run = &self.run;
        match command {
            Command::BoardView {
                offset,
                limit,
                neighborhood,
            } => store.agent_board_view(run, offset, limit, neighborhood),
            Command::Claim { task_id } => store.claim_board_task(run, &task_id),
            Command::Split {
                input,
                key,
                portable,
                sources,
                requirements,
            } => store.split_with_sources(run, &input, &key, &portable, &sources, &requirements),
            Command::Progress { message, key } => store.update_board_progress(run, &message, &key),
            Command::Traces { minimum } => store.read_board_traces(run, minimum),
            Command::Trace { input, key } => store.deposit_board_trace(run, &input, &key),
            Command::Delivery { receipt } => crate::board::delivery::preflight(store, run, receipt),
            Command::Swarm { action, key } => store.swarm_action(run, &action, &key),
            Command::ResultPage {
                task_id,
                offset,
                limit,
                full_report,
            } => store.result_page(run, &task_id, offset, limit, full_report),
            Command::Note { input, key } => {
                return store
                    .write_board_note(run, &input, &key)
                    .map_err(|fault| {
                        let error = Error::new(fault.1);
                        match error.code.as_str() {
                            // Includes validation after appending resolved source links.
                            "invalid_board_note" | "invalid_trace_reference" => {
                                error.before_execution(ToolRetry::CorrectArguments)
                            }
                            _ => error,
                        }
                    });
            }
            Command::Notes => store.read_board_notes(run),
            Command::AuditReport { verdict } => {
                return store.submit_board_audit(run, &verdict).map_err(|fault| {
                    let error = Error::new(fault.1);
                    match error.code.as_str() {
                        "audit_run_not_authorized" | "audit_verdict_immutable" => {
                            error.before_execution(ToolRetry::DoNotRetry)
                        }
                        "invalid_audit_verdict"
                        | "audit_objectives_required"
                        | "audit_revision_review_required"
                        | "audit_source_review_required" => {
                            error.before_execution(ToolRetry::CorrectArguments)
                        }
                        "audit_coverage_unresolved" | "audit_evidence_incomplete" => {
                            error.before_execution(ToolRetry::SafeAfterRefresh)
                        }
                        _ => error,
                    }
                });
            }
            Command::AuditEvidence { offset, limit } => {
                store.board_audit_evidence(run, offset, limit)
            }
            Command::Message {
                recipient,
                text,
                key,
            } => store.send_message(
                crate::messaging::Sender::AgentRun(run),
                &recipient,
                &crate::messaging::MessageInput {
                    text,
                    correlation_id: None,
                    causation_id: None,
                },
                &key,
            ),
        }
        .map_err(|error| Error::new(error.1))
    }
}

const CORE_ID: &str = "ant3-core";

/// Registered once for the daemon; run-local tools bind to its admitted work.
pub(crate) struct CoreRuntime {
    host: Mutex<PluginHost>,
    operations: AtomicUsize,
}

/// An admitted non-Run collaboration operation keeps the plugin ready until it returns.
pub struct CoreOperation(Arc<CoreRuntime>);

impl Drop for CoreOperation {
    fn drop(&mut self) {
        self.0.operations.fetch_sub(1, Ordering::AcqRel);
    }
}

impl CoreRuntime {
    pub(crate) fn new() -> PResult<Self> {
        let mut host = PluginHost::default();
        host.register(ant3_core::orchestrator_plugin())
            .map_err(|error| fault(500, &error))?;
        Ok(Self {
            host: Mutex::new(host),
            operations: AtomicUsize::new(0),
        })
    }

    fn sync(&self, activity: &plugin_state::Activity) -> PResult<Value> {
        let mut host = self
            .host
            .lock()
            .map_err(|_| fault(500, "core_host_poisoned"))?;
        let operations = self.operations.load(Ordering::Acquire);
        let draining = !activity.enabled
            && (activity.executions > 0 || activity.routing > 0 || operations > 0);
        if activity.enabled || draining {
            host.start(CORE_ID)
        } else {
            host.stop(CORE_ID)
        }
        .map_err(|error| fault(500, &error))?;
        let descriptor = host
            .descriptors()
            .into_iter()
            .next()
            .ok_or_else(|| fault(500, "core_plugin_missing"))?;
        Ok(serde_json::json!({
            "id":CORE_ID,"enabled":activity.enabled,
            "state":if activity.enabled {"ready"} else if draining {"draining"} else {"stopped"},
            "plugin":descriptor,"active_executions":activity.executions,"active_routing":activity.routing,
            "pending_tasks":activity.pending_tasks,"active_operations":operations,
        }))
    }

    fn orchestrator(&self, scope: &str) -> PResult<Arc<dyn Orchestrator>> {
        self.host
            .lock()
            .map_err(|_| fault(500, "core_host_poisoned"))?
            .authorize_orchestrator(&PluginGrant::for_run(scope).plugin(CORE_ID), CORE_ID)
            .map_err(|error| fault(409, &error))
    }

    fn preset_router(&self, scope: &str) -> PResult<Arc<dyn PresetRouter>> {
        self.host
            .lock()
            .map_err(|_| fault(500, "core_host_poisoned"))?
            .authorize_preset_router(&PluginGrant::for_run(scope).plugin(CORE_ID), CORE_ID)
            .map_err(|error| fault(409, &error))
    }
}

impl Store {
    pub fn core_enabled(&self) -> PResult<bool> {
        self.database().core_enabled()
    }

    pub fn core_status(&self) -> PResult<Value> {
        self.core_runtime
            .sync(&self.database().core_activity(ant3_storage::now())?)
    }

    pub fn begin_core_operation(&self) -> PResult<Option<CoreOperation>> {
        if !self.database().core_enabled()? {
            return Ok(None);
        }
        self.core_runtime
            .host
            .lock()
            .map_err(|_| fault(500, "core_host_poisoned"))?
            .start(CORE_ID)
            .map_err(|error| fault(500, &error))?;
        self.core_runtime.operations.fetch_add(1, Ordering::AcqRel);
        Ok(Some(CoreOperation(self.core_runtime.clone())))
    }

    pub fn require_core_operation(&self) -> PResult<CoreOperation> {
        self.begin_core_operation()?
            .ok_or_else(|| fault(409, "core_plugin_disabled"))
    }

    pub fn core_orchestrator(&self, scope: &str) -> PResult<Arc<dyn Orchestrator>> {
        self.core_runtime.orchestrator(scope)
    }

    pub fn core_preset_router(&self, scope: &str) -> PResult<Arc<dyn PresetRouter>> {
        self.core_runtime.preset_router(scope)
    }

    pub fn core_plugin_for_run(&self, run: &str) -> PResult<Arc<dyn Plugin>> {
        self.core_orchestrator(run)?;
        let memory_schema = if self.contribution_active("action", "knowledge.harvest")? {
            crate::colony_knowledge::schema()
        } else {
            serde_json::json!({"type":"array","maxItems":0})
        };
        Ok(ant3_core::plugin(
            Arc::new(BoardHost {
                store: self.clone(),
                run: run.into(),
            }),
            memory_schema,
        ))
    }
}

impl Store {
    pub(crate) fn submit_core_execution(
        &self,
        request: ant3_plugin_api::orchestrator::ExecutionRequest,
    ) -> ant3_storage::error::PResult<Value> {
        let selection = request.selection;
        if !selection.evidence.is_null() {
            self.record(
                "board.routing_decided",
                &request.task_id,
                selection.evidence,
            )?;
        }
        self.provision_board_task(
            &request.task_id,
            &selection.preset_name,
            &selection.preset_version,
            &selection.reason,
        )
    }
}
