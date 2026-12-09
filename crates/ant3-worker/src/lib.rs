use ant3::{session::SessionStore, *};
use ant3_models::Models;
use ant3_platform::{domain::*, store::Store};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;

pub type Cancellations = Arc<Mutex<HashMap<String, CancellationToken>>>;

#[cfg(feature = "test-support")]
#[path = "../tests/support/model.rs"]
mod fixture;
mod acp;
mod codex;
mod colony_memory;
mod local;
mod recovery;
mod runner;
mod scheduler;
mod self_check;
#[cfg(feature = "test-support")]
use fixture::DemoModel;
pub use recovery::{recover, recover_with_models};
pub use codex::find_local_codex;
pub use acp::AcpExecutors;
pub use colony_memory::{STDIO_FLAG as COLONY_ENVIRONMENT_MCP_FLAG, stdio_bridge as colony_environment_mcp};
pub use scheduler::{worker_loop, worker_loop_with_acp, worker_loop_with_plugins, worker_loop_with_router};
pub use scheduler::{WorkGate, worker_loop_with_work_gate};
pub use self_check::check_harness;

/// Whether the offline regression model is compiled in (development tests only).
pub const fn test_model_enabled() -> bool {
    cfg!(feature = "test-support")
}
