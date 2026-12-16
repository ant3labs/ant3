use super::*;
use ant3_link::WORKER_ID_HEADER;
use ant3_platform::scheduling::leases::RunLease;

const LEASE_DURATION: std::time::Duration = std::time::Duration::from_secs(30);
pub(crate) const OUTPUT_BYTES: usize = 256 * 1024;

#[derive(serde::Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Claim,
    Offer,
    Board {
        lease: RunLease,
        call: ant3::Call,
    },
    Changes { lease: RunLease, after: i64 },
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
    Observation { text: String, facts: Value },
    Failed,
    Cancelled,
}

#[derive(serde::Serialize, Deserialize)]
pub struct Assignment {
    pub lease: RunLease,
    pub task: String,
    pub instructions: String,
    #[serde(default)]
    pub checkpoint: Option<Value>,
    #[serde(default)]
    pub tools: Vec<ant3::ToolSpec>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub root_id: Option<String>,
}

pub(super) async fn service(
    State(app): State<App>,
    shutdown: Option<axum::Extension<ant3::CancellationToken>>,
    work_gate: Option<axum::Extension<ant3_worker::WorkGate>>,
    member: Option<axum::Extension<std::sync::Arc<super::workshop::Member>>>,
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
        Operation::Claim | Operation::Offer => None,
        Operation::Board { lease, .. }
        | Operation::Changes { lease, .. }
        | Operation::Start { lease }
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
        Operation::Claim | Operation::Offer => {
            if matches!(operation, Operation::Offer) {
                let peer = member.as_ref().ok_or_else(|| fault(403, "workshop_required"))?;
                store.offer_source(worker, &peer.name)?;
            }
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
            let claim = if member.is_some() {
                store.claim_workshop_run(worker, LEASE_DURATION, ant3_platform::limits::WORKERS)?
            } else {
                store.claim_remote_run(worker, LEASE_DURATION)?
            };
            let Some(claim) = claim else {
                return Ok(Json(Value::Null));
            };
            let snapshot = &claim.payload["snapshot"];
            let preset = ant3_platform::presets::runtime_preset(snapshot)?;
            let instructions = format!(
                "{}\nPurpose: {}\nObjective: {}",
                preset.instructions, preset.purpose, preset.objective
            );
            let tools = if member.is_some() {
                workshop_tools(store, &claim.lease)
                    .into_iter()
                    .map(|t| t.spec())
                    .collect()
            } else {
                vec![]
            };
            json!(Assignment {
                tools,
                checkpoint: claim.payload["checkpoint"].as_object().map(|_| claim.payload["checkpoint"].clone()),
                lease: claim.lease,
                agent_id: claim.payload["agent_id"].as_str().map(str::to_owned),
                task_id: claim.payload["task_id"].as_str().map(str::to_owned),
                root_id: claim.payload["root_id"].as_str().map(str::to_owned),
                task: claim.payload["input"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                instructions,
            })
        }
        Operation::Board { lease, call } => {
            if member.is_none() {
                return Err(fault(403, "workshop_required"));
            }
            let tool = workshop_tools(store, &lease)
                .into_iter()
                .find(|t| t.spec().name == call.name)
                .ok_or_else(|| fault(403, "workshop_tool_denied"))?;
            if store.run_should_stop(&lease.run_id)? {
                return Err(fault(409, "run_stopping"));
            }
            let ctx = ant3::Context {
                run_id: lease.run_id.clone(),
                source: "workshop".into(),
                event_id: call.id,
                task: String::new(),
                original_text: String::new(),
                metadata: Value::Null,
            };
            let output = tool
                .execute(&ctx, call.arguments, ant3::CancellationToken::new())
                .await
                .map_err(|_| fault(409, "workshop_tool_failed"))?;
            json!(output)
        }
        Operation::Changes { lease, after } => {
            if member.is_none() {return Err(fault(403,"workshop_required"));}
            store.for_execution(lease.clone()).peer_changes(&lease.run_id,after)?.unwrap_or(Value::Null)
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
                Outcome::Observation { text, facts } => {
                    if member.is_none() || text.trim().is_empty() || text.len() > OUTPUT_BYTES
                        || !facts.is_object() || facts.to_string().len() > 512
                        || !facts["sampled_at"].is_string() {
                        return Err(fault(400, "invalid_worker_observation"));
                    }
                    ("completed", json!({"output":text,"runtime_sample":facts,"source":worker}))
                }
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

// Expose only root-scoped board operations under the live execution lease.
// This transport never conveys ambient file, shell or approval authority.
fn workshop_tools(
    store: &ant3_platform::store::Store,
    lease: &RunLease,
) -> Vec<std::sync::Arc<dyn ant3::Tool>> {
    ant3_platform::board::tools(store.for_execution(lease.clone()), &lease.run_id)
        .into_iter()
        .chain(ant3_platform::notes::tools(store.for_execution(lease.clone()), &lease.run_id))
        .filter(|t| {
            matches!(
                t.spec().name.as_str(),
                "platform.board.notes"
                    | "platform.board.note"
                    | "platform.board.read"
                    | "platform.board.result"
                    | "platform.board.traces"
                    | "platform.board.trace"
                    | "platform.board.progress"
            )
        })
        .collect()
}
