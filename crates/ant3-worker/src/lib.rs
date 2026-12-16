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
#[cfg(test)]
#[path = "../tests/support/core_loop.rs"]
mod core_loop;
mod limits;
mod acp;
mod colony_memory;
mod learning;
pub mod colony_index;
mod local;
pub use local::Scratch;
mod process;
mod harness;
mod actions;
mod interaction;
pub use interaction::file_runtime_available;
mod plugins;
mod recovery;
mod runner;
mod observations;
mod scheduler;
mod titles;
mod self_check;
pub mod workspaces;
#[cfg(feature = "test-support")]
use fixture::DemoModel;
pub use recovery::{recover, recover_with_executors, recover_with_models};
pub use acp::{AcpExecutors, AcpSource};
pub use colony_memory::STDIO_FLAG as COLONY_ENVIRONMENT_MCP_FLAG;
pub use ant3_plugins::mcp::stdio_bridge as colony_environment_mcp;
#[cfg(feature = "test-support")]
pub use scheduler::{worker_loop, worker_loop_with_acp, worker_loop_with_router};
pub use scheduler::{WorkGate, worker_loop_with_work_gate};
pub use self_check::check_harness;
pub use titles::generate_board_titles;

/// Whether the offline regression model is compiled in (development tests only).
pub const fn test_model_enabled() -> bool {
    cfg!(feature = "test-support")
}
