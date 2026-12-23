//! Control-plane owned entry points for starting execution runtimes.
//!
//! The functions only assemble existing Worker loops. Execution behavior
//! remains in `ant3-worker`, while daemon lifecycle ownership stays in Platform.

use ant3_models::Models;
use ant3_plugin_api::runtime::WorkGate;
use ant3_worker::{AcpSource, Cancellations, Host};
use ant3::CancellationToken;

pub fn spawn_worker(
    host: Host,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    acp: impl Into<AcpSource> + Send + 'static,
    work_gate: WorkGate,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(ant3_worker::worker_loop_with_work_gate(
        host,
        models,
        cancellations,
        shutdown,
        acp,
        work_gate,
    ))
}

pub fn spawn_colony_indexer(host: Host, shutdown: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(ant3_worker::colony_index::index_colony_folders(host, shutdown))
}

pub fn spawn_title_generator(host: Host, models: Models, shutdown: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(ant3_worker::generate_board_titles(host, models, shutdown))
}

