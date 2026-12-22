use crate::protocol::board::SwarmAction;
use ant3_domain::{board::SplitInput, notes::NoteInput, traces::TraceInput};
use ant3_plugin_api::{
    Capability,
    tool::{Result, Tool},
};
use serde_json::Value;
use std::sync::Arc;

mod access;
mod board;
pub use access::{RunTools, remote_allowed};
mod audit;
mod messaging;
mod notes;
pub use messaging::package as messaging_package;

pub enum Command {
    BoardView {
        offset: usize,
        limit: usize,
        neighborhood: bool,
    },
    Claim {
        task_id: String,
    },
    Split {
        input: SplitInput,
        key: String,
        portable: Vec<usize>,
        sources: Vec<(usize, String)>,
        requirements: Vec<(usize, Vec<String>)>,
    },
    Progress {
        message: String,
        key: String,
    },
    Traces {
        minimum: Option<f64>,
    },
    Trace {
        input: TraceInput,
        key: String,
    },
    Delivery {
        receipt: Value,
    },
    Swarm {
        action: SwarmAction,
        key: String,
    },
    ResultPage {
        task_id: String,
        offset: usize,
        limit: usize,
        full_report: bool,
    },
    Note {
        input: NoteInput,
        key: String,
    },
    Notes,
    AuditReport {
        verdict: Value,
    },
    AuditEvidence {
        offset: usize,
        limit: usize,
    },
    Message {
        recipient: String,
        text: String,
        key: String,
    },
}

pub trait CoreHost: Send + Sync {
    fn execute(&self, command: Command) -> Result<Value>;
}

/// All collaboration capabilities share one Core plugin identity.
pub(crate) fn capabilities(host: Arc<dyn CoreHost>, memory_schema: Value) -> Vec<Capability> {
    let mut tools: Vec<Arc<dyn Tool>> = board::tools(host.clone());
    tools.extend(notes::tools(host.clone()));
    tools.extend(audit::tools(host.clone(), memory_schema));
    tools.push(messaging::tool(host));
    tools.into_iter().map(Capability::from_tool).collect()
}
