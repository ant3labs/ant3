//! Host service adapter for the Core collaboration plugin.
use crate::store::Store;
use ant3_core::tools::{Command, CoreHost};
use ant3_plugin_api::{
    Plugin,
    tool::{Error, Result},
};
use serde_json::Value;
use std::sync::Arc;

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
            Command::Note { input, key } => store.write_board_note(run, &input, &key),
            Command::Notes => store.read_board_notes(run),
            Command::AuditReport { verdict } => store.submit_board_audit(run, &verdict),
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

pub fn plugin(store: Store, run: &str) -> Arc<dyn Plugin> {
    ant3_core::plugin(
        Arc::new(BoardHost {
            store,
            run: run.into(),
        }),
        crate::colony_knowledge::schema(),
    )
}

pub(crate) fn orchestrator(
    scope: &str,
) -> crate::domain::PResult<Arc<dyn ant3_plugin_api::orchestrator::Orchestrator>> {
    ant3_plugin_host::PluginHost::default()
        .activate_orchestrator(ant3_core::orchestrator_plugin(), scope)
        .map_err(|error| crate::domain::fault(500, &error))
}

impl Store {
    pub(crate) fn submit_core_execution(
        &self,
        request: ant3_plugin_api::orchestrator::ExecutionRequest,
    ) -> crate::domain::PResult<Value> {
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
