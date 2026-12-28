use super::*;
use crate::link::WORKER_ID_HEADER;
use ant3_plugin_api::lease::RunLease;
use ant3_plugin_api::tool::{ToolEffect, ToolExecution, ToolOutcome, ToolOutput, ToolProgress, ToolReceipt};

const LEASE_DURATION: std::time::Duration = std::time::Duration::from_secs(30);
pub(crate) const OUTPUT_BYTES: usize = ant3_platform::worker_runtime::REMOTE_OUTPUT_BYTES;
pub(crate) use ant3_platform::worker_runtime::{Assignment, Operation, Outcome, WORKER_PROTOCOL_VERSION};

pub(super) async fn service(
    State(app): State<App>,
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
    work_gate: Option<axum::Extension<ant3_plugin_api::runtime::WorkGate>>,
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
        Operation::Claim { .. } | Operation::Offer { .. } | Operation::OfferTemporaryWorkspace { .. } => None,
        Operation::ToolPermit { lease, .. }
        | Operation::ToolReceipt { lease, .. }
        | Operation::PublishFile { lease, .. }
        | Operation::Board { lease, .. }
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
        Operation::Claim { protocol_version } | Operation::Offer { protocol_version }
        | Operation::OfferTemporaryWorkspace { protocol_version, .. } => {
            if protocol_version != WORKER_PROTOCOL_VERSION {
                return Err(fault(409, "worker_protocol_unsupported"));
            }
            let temporary_workspace = if let Operation::OfferTemporaryWorkspace { tools, .. } = &operation {
                if !ant3_platform::worker_runtime::supports_temporary_workspace(tools) {
                    return Err(fault(409, "worker_tool_catalog_mismatch"));
                }
                ant3_platform::worker_runtime::temporary_workspace_enabled(&app.worker_host)
            } else { false };
            if matches!(operation, Operation::Offer { .. } | Operation::OfferTemporaryWorkspace { .. }) {
                let peer = member
                    .as_ref()
                    .ok_or_else(|| fault(403, "workshop_required"))?;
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
            let claim = if temporary_workspace {
                store.claim_temporary_workspace_run(worker, LEASE_DURATION)?
            } else if member.is_some() {
                store.claim_workshop_run(worker, LEASE_DURATION, store.max_concurrent_runs()?)?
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
            let tools: Vec<ant3_plugin_api::tool::ToolSpec> = if member.is_some() {
                let (_host, tools) =
                    ant3_platform::worker_runtime::workshop_tools(store, &claim.lease)?;
                tools
                    .iter()
                    .map(|cap| {
                        let spec = cap.spec();
                        ant3_plugin_api::tool::ToolSpec {
                            name: spec.name.clone(),
                            description: spec.description.clone(),
                            parameters: spec.parameters.clone(),
                            mutates: spec.mutates,
                        }
                    })
                    .collect()
            } else {
                vec![]
            };
            let temporary_workspace_publish = member.is_some()
                && ant3_platform::worker_runtime::workshop_temporary_workspace_publish(
                    store,
                    &claim.lease,
                )?;
            let required_tools: Vec<String> =
                serde_json::from_value(claim.payload["required_tools"].clone()).unwrap_or_default();
            let mut visible = tools
                .iter()
                .map(|tool| tool.name.clone())
                .collect::<Vec<_>>();
            visible.extend(required_tools.iter().cloned());
            if temporary_workspace_publish {
                visible.push("workspace.temporary.publish".into());
            }
            visible.sort();
            store.for_execution(claim.lease.clone()).record("execution.profile", &claim.lease.run_id, json!({
                "executor":"remote","worker_id":worker,"preset":preset.name,"version":preset.version,"worker_protocol_version":protocol_version,
                "tools":visible,"required_tools":required_tools,"interactive":false,"temporary_workspace":!required_tools.is_empty(),
            }))?;
            json!(Assignment {
                protocol_version,
                temporary_workspace_publish,
                required_tools,
                tools,
                checkpoint: claim.payload["checkpoint"]
                    .as_object()
                    .map(|_| claim.payload["checkpoint"].clone()),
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
        Operation::ToolPermit {
            lease,
            name,
            id,
            digest,
        } => {
            if member.is_none() {
                return Err(fault(403, "workshop_required"));
            }
            store.remote_tool_permit(&lease, &name, &id, &digest)?;
            json!({})
        }
        Operation::ToolReceipt { lease, name, id, receipt, digest } => {
            if member.is_none() {
                return Err(fault(403, "workshop_required"));
            }
            record_tool(store, &lease, worker, &name, &id, *receipt, json!({"digest":digest}))?;
            json!({})
        }
        Operation::PublishFile {
            lease,
            id,
            name,
            data,
            digest,
        } => {
            use ant3_platform::workspaces;
            use base64::{Engine as _, engine::general_purpose::STANDARD};
            if member.is_none() {
                return Err(fault(403, "workshop_required"));
            }
            if name.is_empty()
                || name.len() > 200
                || name.contains(['/', '\\'])
                || name.chars().any(char::is_control)
                || matches!(name.as_str(), "." | "..")
            {
                return Err(fault(400, "invalid_workspace_publication"));
            }
            let bytes = STANDARD
                .decode(data)
                .map_err(|_| fault(400, "invalid_artifact"))?;
            if bytes.len() > ant3_platform::worker_runtime::TEMPORARY_WORKSPACE_FILE_LIMIT
                || workspaces::digest(&bytes) != digest
            {
                return Err(fault(400, "invalid_artifact"));
            }
            let publication_key = workspaces::digest(serde_json::to_vec(&(&name, &digest))?);
            store.remote_tool_permit(&lease, "workspace.temporary.publish", &id, &digest)?;
            let input = ant3_plugin_api::workspace::PublishInput {
                name: name.clone(),
                path: Some(name),
                value: None,
            };
            let receipt = store
                .for_execution(lease.clone())
                .publish_workspace_artifact(&lease.run_id, &input, &publication_key, |_, _| Ok(bytes))?;
            let content = json!({"digest":digest,"artifact_id":receipt["id"]});
            let tool_receipt = ToolReceipt::from_output(
                &ToolOutput { content: content.clone(), changed: true },
                ToolExecution::Dispatched, true, &ToolProgress::default(), None,
            );
            record_tool(store, &lease, worker, "workspace.temporary.publish", &id, tool_receipt, content)?;
            receipt
        }
        Operation::Board { lease, call } => {
            if member.is_none() {
                return Err(fault(403, "workshop_required"));
            }
            let (_host, tools) = ant3_platform::worker_runtime::workshop_tools(store, &lease)?;
            let tool = tools
                .get(&call.name)
                .ok_or_else(|| fault(403, "workshop_tool_denied"))?;
            if store.run_should_stop(&lease.run_id)? {
                return Err(fault(409, "run_stopping"));
            }
            let ctx = ant3_plugin_api::tool::Context {
                run_id: lease.run_id.clone(),
                source: "workshop".into(),
                event_id: lease.run_id.clone(),
                call_id: call.id,
                task: String::new(),
                original_text: String::new(),
                metadata: Value::Null,
            };
            let progress = ToolProgress::default();
            let result = tool.invoke_tool(
                &ctx, call.arguments, ant3_plugin_api::CancellationToken::new(), &progress,
            ).await;
            let (output, receipt) = ToolReceipt::from_result(result, ToolExecution::Dispatched, tool.spec().mutates, &progress);
            let mut result = serde_json::to_value(output)?;
            result["receipt"] = serde_json::to_value(receipt)?;
            result
        }
        Operation::Changes { lease, after } => {
            if member.is_none() {
                return Err(fault(403, "workshop_required"));
            }
            store
                .for_execution(lease.clone())
                .peer_changes(&lease.run_id, after)?
                .unwrap_or(Value::Null)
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
            let (state, mut report, usage) = match outcome {
                Outcome::Observation { text, facts, usage } => {
                    if member.is_none()
                        || text.trim().is_empty()
                        || text.len() > OUTPUT_BYTES
                        || !ant3_plugin_api::runtime::valid_runtime_sample(&facts)
                    {
                        return Err(fault(400, "invalid_worker_observation"));
                    }
                    (
                        "completed",
                        json!({"output":text,"runtime_sample":facts,"source":worker}),
                        usage,
                    )
                }
                Outcome::Answer { text, usage }
                    if !text.trim().is_empty() && text.len() <= OUTPUT_BYTES =>
                {
                    ("completed", json!({"output":text}), usage)
                }
                Outcome::Answer { .. } => return Err(fault(400, "invalid_worker_output")),
                Outcome::Failed { usage } => (
                    "failed",
                    json!({"error":{"code":"remote_worker_failed"}}),
                    usage,
                ),
                Outcome::Cancelled { usage } => (
                    "cancelled",
                    json!({"error":{"code":"cancelled"}}),
                    usage,
                ),
            };
            if let Some(usage) = usage.as_ref() {
                store.record_external_run_usage(
                    &lease.run_id,
                    usage.input,
                    usage.output,
                    usage.cached_input,
                )?;
                report["usage"] = json!(usage);
            } else {
                store.for_execution(lease.clone()).record(
                    "execution.usage_unknown",
                    &lease.run_id,
                    json!({"executor":"remote","worker_id":worker,"reason":"executor_did_not_report_usage"}),
                )?;
            }
            ant3_plugin_host::record_external_model_usage(
                ant3_plugin_api::model::ModelPurpose::Execution,
                usage.as_ref(),
            );
            store.finish_remote_dispatch(&lease, state, report)?;
            json!({})
        }
    };
    Ok(Json(result))
}

// Return bounded evidence to the task timeline, never raw command arguments or stdout.
fn record_tool(
    store: &ant3_platform::store::Store,
    lease: &RunLease,
    worker: &str,
    name: &str,
    id: &str,
    receipt: ToolReceipt,
    mut content: Value,
) -> ant3_storage::error::PResult<()> {
    let run = &lease.run_id;
    let key = ant3_platform::workspaces::digest(serde_json::to_vec(&(run, id))?);
    let receipt = receipt.remote_summary();
    content["success"] = json!(matches!(receipt.outcome, ToolOutcome::Returned | ToolOutcome::Running));
    content["exit_code"] = json!(receipt.exit_code);
    if let Some(error) = &receipt.error {
        content["error"] = json!(error.code);
    }
    let digest = content["digest"].as_str().unwrap_or_default();
    if digest.len() != 71
        || !digest.starts_with("sha256:")
        || !digest[7..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(ant3_storage::error::fault(400, "invalid_digest"));
    }
    let body = json!({"worker_id":worker,"data":{"call":{"id":key,"name":name},"receipt":receipt,
        "output":{"content":content,"changed":receipt.effect==ToolEffect::Committed}}});
    store
        .for_execution(lease.clone())
        .record_remote_tool_completion(run, worker, name, &key, body)
}
