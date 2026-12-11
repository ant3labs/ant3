use super::*;
use ant3_link::WORKER_ID_HEADER;
use ant3_platform::scheduling::leases::RunLease;

const LEASE_DURATION: std::time::Duration = std::time::Duration::from_secs(30);
pub(crate) const OUTPUT_BYTES: usize = 256 * 1024;

#[derive(serde::Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Claim,
    Start {
        lease: RunLease,
    },
    Renew {
        lease: RunLease,
    },
    Progress {
        lease: RunLease,
        message: String,
        key: String,
    },
    Finish {
        lease: RunLease,
        outcome: Outcome,
    },
}

#[derive(serde::Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Answer { text: String },
    Failed,
    Cancelled,
}

#[derive(serde::Serialize, Deserialize)]
pub struct Assignment {
    pub lease: RunLease,
    pub task: String,
    pub instructions: String,
}

pub(super) async fn service(
    State(app): State<App>,
    shutdown: Option<axum::Extension<ant3::CancellationToken>>,
    work_gate: Option<axum::Extension<ant3_worker::WorkGate>>,
    headers: HeaderMap,
    Json(mut operation): Json<Operation>,
) -> PResult<Json<Value>> {
    let worker = headers
        .get(WORKER_ID_HEADER)
        .and_then(|id| id.to_str().ok())
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        .ok_or_else(|| fault(403, "worker_pairing_required"))?;
    let store = &app.store;
    let lease = match &mut operation {
        Operation::Claim => None,
        Operation::Start { lease }
        | Operation::Renew { lease }
        | Operation::Progress { lease, .. }
        | Operation::Finish { lease, .. } => Some(lease),
    };
    if let Some(lease) = lease {
        if !lease.belongs_to(worker) {
            return Err(fault(403, "worker_lease_mismatch"));
        }
        lease.run_id = store.canonical_id(
            ant3_platform::storage::ids::ResourceId::Run,
            std::mem::take(&mut lease.run_id),
        )?;
    }
    let result = match operation {
        Operation::Claim => {
            let _gate = if let Some(gate) = work_gate.as_deref() {
                Some(
                    gate.try_read()
                        .map_err(|_| fault(503, "worker_unavailable"))?,
                )
            } else {
                None
            };
            if shutdown.is_some_and(|token| token.is_cancelled()) {
                return Err(fault(503, "worker_unavailable"));
            }
            let Some(claim) = store.claim_remote_run(worker, LEASE_DURATION)? else {
                return Ok(Json(Value::Null));
            };
            let snapshot = &claim.payload["snapshot"];
            let preset = ant3_platform::presets::runtime_preset(snapshot)?;
            let instructions = format!(
                "{}\nPurpose: {}\nObjective: {}",
                preset.instructions, preset.purpose, preset.objective
            );
            json!(Assignment {
                lease: claim.lease,
                task: claim.payload["input"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                instructions,
            })
        }
        Operation::Start { lease } => {
            store.begin_remote_dispatch(&lease)?;
            json!({})
        }
        Operation::Renew { lease } => {
            store.renew_run_lease(&lease, LEASE_DURATION)?;
            json!({
                "stop":store.run_should_stop(&lease.run_id)?,
                "draining":shutdown.is_some_and(|token| token.is_cancelled())
            })
        }
        Operation::Progress {
            lease,
            message,
            key,
        } => store.for_execution(lease.clone()).update_board_progress(
            &lease.run_id,
            &message,
            &key,
        )?,
        Operation::Finish { lease, outcome } => {
            let (state, report) = match outcome {
                Outcome::Answer { text }
                    if !text.trim().is_empty() && text.len() <= OUTPUT_BYTES =>
                {
                    ("completed", json!({"output":text}))
                }
                Outcome::Answer { .. } => return Err(fault(400, "invalid_worker_output")),
                Outcome::Failed => ("failed", json!({"error":{"code":"remote_worker_failed"}})),
                Outcome::Cancelled => ("cancelled", json!({"error":{"code":"cancelled"}})),
            };
            store.finish_remote_dispatch(&lease, state, report)?;
            json!({})
        }
    };
    Ok(Json(result))
}
