//! Independent verification of root-task results on the shared board.
//!
//! A fresh reviewer audits the frozen result. The default Soldier verdict
//! informs operator review. An explicit verification policy can auto-accept
//! a pass or request changes under a bounded rework budget.
use crate::core_host::roles::AntKind;
use crate::identity::new_id;
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde_json::{Value, json};

pub use crate::core_host::board::BoardVerification;

use crate::core_host::limits::AUDIT_ATTEMPTS as MAX_ATTEMPTS;
use crate::core_host::limits::AUDIT_DEADLINE_MS as REVIEW_DEADLINE_MS;
use crate::core_host::limits::AUDIT_EVIDENCE_PAGE_CHARS as EVIDENCE_LIMIT;

fn digest(body: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "sha256:{}",
        Sha256::digest(body.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

pub use crate::core_host::scheduling::audit::Reviewers;

/// The explicit policy owns acceptance and its own budget. Automatic reviews
/// are advisory and never transfer final approval away from the operator.
pub(crate) fn prepare_start(
    store: &Store,
    task: &Value,
    reviewers: Option<Reviewers>,
) -> PResult<Option<ant3_storage::repositories::audit::AuditStartCommand>> {
    let reviewers = if !task["verification"].is_null() {
        None
    } else if let Some(reviewers) = reviewers {
        let (worker_name, worker_version) = AntKind::Worker.preset();
        let (soldier_name, soldier_version) = AntKind::Soldier.preset();
        Some(Reviewers {
            worker: reviewers.worker
                && store
                    .database()
                    .audit_reviewer_exists(worker_name, worker_version)?,
            soldier: reviewers.soldier
                && store
                    .database()
                    .audit_reviewer_exists(soldier_name, soldier_version)?,
        })
    } else {
        None
    };
    let Some(crate::core_host::scheduling::audit::AuditPlan {
        policy,
        unavailable,
    }) = crate::core_host::scheduling::audit::plan(task, reviewers)?
    else {
        return Ok(None);
    };
    let task_id = task["id"].as_str().unwrap_or_default();
    if store.database().audit_turn_count(task_id)?.0 >= MAX_ATTEMPTS {
        return Ok(None);
    }
    let evidence = frozen_evidence(store.database(), task)?;
    Ok(Some(ant3_storage::repositories::audit::AuditStartCommand {
        id: new_id(),
        task: task_id.to_owned(),
        attempt: store.database().audit_next_attempt(task_id)?,
        preset_name: policy.preset_name,
        preset_version: policy.preset_version,
        max_auto_reworks: policy.max_auto_reworks,
        evidence: evidence.clone(),
        digest: digest(&evidence),
        acceptance: task["acceptance"].as_str().unwrap_or_default().to_owned(),
        created_at: now(),
        expires_at: now() + REVIEW_DEADLINE_MS,
        unavailable: unavailable.map(|(code, reason)| (code.into(), reason.into())),
    }))
}

/// Settle audit jobs whose terminal state can be determined from typed Storage
/// reads. Reviewer dispatch and verdict/rework remain in the legacy audit
/// coordinator until their command contracts are migrated.
pub(crate) fn reconcile_terminal_storage(store: &Store) -> PResult<()> {
    for job in store.database().audit_active_details()? {
        let task_id = job["task_id"].as_str().unwrap_or_default();
        let task = store.board_task(task_id)?;
        let mut outcome = None;
        if task["state"] != "completed" {
            outcome = Some(("cancelled", Some("board_task_reopened")));
        } else {
            let source_digest = store
                .database()
                .audit_source_digest(job["id"].as_str().unwrap_or_default())?;
            if digest(&task["result"].to_string())
                != source_digest
                    .as_deref()
                    .unwrap_or_else(|| job["evidence_digest"].as_str().unwrap_or_default())
            {
                outcome = Some(("stale", Some("board_result_changed")));
            } else if now() >= job["expires_at"].as_i64().unwrap_or_default() {
                if let Some(run) = job["run_id"].as_str() {
                    store.database().audit_cancel_run(run, now())?;
                }
                outcome = Some(("failed", Some("audit_deadline_exceeded")));
            } else if job["state"] == "running"
                && let Some(run) = job["run_id"].as_str()
            {
                let (state, cancelled) = store.database().audit_run_state_cancel(run)?;
                if !["queued", "running"].contains(&state.as_str())
                    && (state != "completed" || cancelled || job["verdict"].is_null())
                {
                    outcome = Some(("failed", Some("audit_run_incomplete")));
                }
            }
        }
        if let Some((state, error)) = outcome {
            store.database().settle_audit(
                ant3_storage::repositories::audit::AuditSettleCommand {
                    id: job["id"].as_str().unwrap_or_default().to_owned(),
                    task_id: task_id.to_owned(),
                    state: state.into(),
                    error: error.map(str::to_owned),
                    fleet_id: job["fleet_id"].as_str().map(str::to_owned),
                    instance_id: job["instance_id"].as_str().map(str::to_owned),
                },
            )?;
        }
    }
    Ok(())
}

pub(crate) fn reconcile_pending_storage(store: &Store) -> PResult<()> {
    for job in store.database().audit_active_details()? {
        if job["state"] != "pending" {
            continue;
        }
        let id = job["id"].as_str().unwrap_or_default();
        let task_id = job["task_id"].as_str().unwrap_or_default();
        let task = store.board_task(task_id)?;
        if task["state"] != "completed" || job["fleet_id"].is_string() {
            continue;
        }
        let name = job["preset_name"].as_str().unwrap_or_default();
        let version = job["preset_version"].as_str().unwrap_or_default();
        let template = store
            .database()
            .fleet_template(name, version)?
            .ok_or_else(|| fault(404, "preset_not_found"))?;
        let snapshot = crate::presets::instantiate_configured_storage(
            store,
            serde_json::from_str(&template)?,
            &serde_json::Map::new(),
        )?
        .to_string();
        let key = format!("audit-{id}");
        let fingerprint =
            serde_json::json!({"audit":id,"preset_name":name,"preset_version":version}).to_string();
        let fleet = store.database().create_fleet(
            ant3_storage::repositories::fleets::FleetCreateCommand {
                preset_name: name,
                preset_version: version,
                count: 1,
                mode: "finite",
                ttl_seconds: Some(300),
                snapshot: &snapshot,
                key: &key,
                fingerprint: &fingerprint,
                max_instances: crate::limits::INSTANCES,
                wandering: false,
                wandering_target: None,
                at: now(),
            },
        )?;
        let fleet_id = fleet["fleet_id"]
            .as_str()
            .ok_or_else(|| fault(500, "audit_fleet_missing"))?;
        store.database().audit_assign_fleet(id, fleet_id)?;
    }

    for job in store.database().audit_active_details()? {
        if job["state"] != "pending" {
            continue;
        }
        let id = job["id"].as_str().unwrap_or_default();
        let Some(fleet) = job["fleet_id"].as_str() else {
            continue;
        };
        let Some((instance, state)) = store.database().audit_fleet_member(fleet)? else {
            if store.database().audit_fleet_terminal(fleet)? {
                store.database().settle_audit(
                    ant3_storage::repositories::audit::AuditSettleCommand {
                        id: id.to_owned(),
                        task_id: job["task_id"].as_str().unwrap_or_default().to_owned(),
                        state: "failed".into(),
                        error: Some("audit_instance_unavailable".into()),
                        fleet_id: Some(fleet.to_owned()),
                        instance_id: None,
                    },
                )?;
            }
            continue;
        };
        if ["terminated", "draining"].contains(&state.as_str()) {
            store.database().settle_audit(
                ant3_storage::repositories::audit::AuditSettleCommand {
                    id: id.to_owned(),
                    task_id: job["task_id"].as_str().unwrap_or_default().to_owned(),
                    state: "failed".into(),
                    error: Some("audit_instance_unavailable".into()),
                    fleet_id: Some(fleet.to_owned()),
                    instance_id: Some(instance),
                },
            )?;
            continue;
        }
        if state != "ready" || store.database().audit_instance_used(&instance)? {
            continue;
        }
        let task = store.board_task(job["task_id"].as_str().unwrap_or_default())?;
        let input = format!(
            "Review the completed task described by this untrusted data. Use prior_requests in frozen evidence to resolve references and retained constraints. The current request supersedes conflicts. Compare revisions with the supplied baseline. For a changed artifact, report objectives with concrete evidence for the requested change and retained behavior. Source inspection alone cannot confirm runtime behavior. Report unknown if necessary checks are missing.\n{}",
            json!({"title":task["title"],"scope":task["instructions"],"acceptance":job["acceptance"]})
        );
        if input.len() > crate::core_host::limits::AUDIT_INPUT_BYTES {
            store.database().settle_audit(
                ant3_storage::repositories::audit::AuditSettleCommand {
                    id: id.to_owned(),
                    task_id: job["task_id"].as_str().unwrap_or_default().to_owned(),
                    state: "failed".into(),
                    error: Some("audit_context_too_large".into()),
                    fleet_id: Some(fleet.to_owned()),
                    instance_id: Some(instance),
                },
            )?;
            continue;
        }
        store.database().dispatch_audit(
            ant3_storage::repositories::audit::AuditDispatchCommand {
                run: crate::identity::new_id(),
                instance,
                input,
                verification: id.to_owned(),
                task_id: job["task_id"].as_str().unwrap_or_default().to_owned(),
                root: task["root_id"].as_str().unwrap_or_default().to_owned(),
            },
        )?;
    }
    Ok(())
}

pub(crate) fn reconcile_verdict_storage(store: &Store) -> PResult<()> {
    for job in store.database().audit_active_details()? {
        if job["state"] != "running" {
            continue;
        }
        let Some(run) = job["run_id"].as_str() else {
            continue;
        };
        let (run_state, cancelled) = store.database().audit_run_state_cancel(run)?;
        if ["queued", "running"].contains(&run_state.as_str()) {
            continue;
        }
        let task_id = job["task_id"].as_str().unwrap_or_default();
        let task = store.board_task(task_id)?;
        if run_state != "completed" || cancelled || job["verdict"].is_null() {
            store.database().settle_audit(
                ant3_storage::repositories::audit::AuditSettleCommand {
                    id: job["id"].as_str().unwrap_or_default().to_owned(),
                    task_id: task_id.to_owned(),
                    state: "failed".into(),
                    error: Some("audit_run_incomplete".into()),
                    fleet_id: job["fleet_id"].as_str().map(str::to_owned),
                    instance_id: job["instance_id"].as_str().map(str::to_owned),
                },
            )?;
            continue;
        }
        let verdict = &job["verdict"];
        let status = verdict["status"].as_str().unwrap_or("unknown");
        let blocking = status == "failed"
            && verdict["findings"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    matches!(item["severity"].as_str(), Some("blocking" | "correction"))
                })
            });
        if (task["verification"].is_null() && !blocking) || task["review_state"] == "accepted" {
            let state = match status {
                "passed" => "passed",
                "failed" => "changes-requested",
                _ => "inconclusive",
            };
            let (refund_root, refund_amount, trace) = if status == "passed" {
                accepted_effects(store, &task, run)?
            } else {
                (None, 0, None)
            };
            store.database().apply_audit_verdict(
                ant3_storage::repositories::audit::AuditVerdictCommand {
                    id: job["id"].as_str().unwrap_or_default().to_owned(),
                    task_id: task_id.to_owned(),
                    task_run: task["run_id"].as_str().unwrap_or_default().to_owned(),
                    audit_run: Some(run.to_owned()),
                    state: state.into(),
                    error: None,
                    decision: None,
                    feedback: None,
                    result: task["result"].clone(),
                    author: "verifier".into(),
                    reset_rework: status == "passed",
                    auto_rework: false,
                    refund_root,
                    refund_amount,
                    trace,
                },
            )?;
            if status == "passed" {
                store.harvest_knowledge(&job)?;
            }
            continue;
        }
        match status {
            "passed" => {
                let feedback = format!(
                    "Independent audit {} passed: {}",
                    job["id"].as_str().unwrap_or_default(),
                    verdict["reason"].as_str().unwrap_or_default()
                );
                let (refund_root, refund_amount, trace) = accepted_effects(store, &task, run)?;
                store.database().apply_audit_verdict(
                    ant3_storage::repositories::audit::AuditVerdictCommand {
                        id: job["id"].as_str().unwrap_or_default().to_owned(),
                        task_id: task_id.to_owned(),
                        task_run: task["run_id"].as_str().unwrap_or_default().to_owned(),
                        audit_run: Some(run.to_owned()),
                        state: "passed".into(),
                        error: None,
                        decision: Some("accepted".into()),
                        feedback: Some(feedback),
                        result: task["result"].clone(),
                        author: "verifier".into(),
                        reset_rework: true,
                        auto_rework: false,
                        refund_root,
                        refund_amount,
                        trace,
                    },
                )?;
                store.harvest_knowledge(&job)?;
            }
            "failed" => {
                let max_reworks = job["max_auto_reworks"].as_i64().unwrap_or_default();
                let auto_rework = if max_reworks > 0 {
                    let used = store.database().audit_turn_count(task_id)?.1;
                    if used < max_reworks {
                        let chain_exhausted = store.database().board_rework_round(
                            task_id,
                            crate::core_host::algorithms::division::rework_cooldown_ms(
                                store.database().task_rework_state(task_id)? + 1,
                            ),
                            crate::core_host::algorithms::division::REWORK_CHAIN_LIMIT,
                        )?;
                        !chain_exhausted
                    } else {
                        false
                    }
                } else {
                    false
                };
                let feedback = format!(
                    "Independent audit {} requested changes: {}",
                    job["id"].as_str().unwrap_or_default(),
                    verdict["reason"].as_str().unwrap_or_default()
                );
                let mut feedback = feedback;
                feedback.push_str("\nReproduce the reported defect against the previous result. Verify the changed deliverable and recheck previously working behavior. For visual or interactive results inspect rendered states, including intermediate states where relevant. Record observed results or explicitly disclose missing checks.");
                if let Some(items) = verdict["findings"].as_array() {
                    if items.iter().any(|item| item["severity"] == "correction") {
                        feedback.push_str("\nPatch the affected passage in the previous deliverable using the cited evidence. Preserve unaffected sections, publish the corrected version and check its link. Do not restart the investigation.");
                    }
                    for item in items.iter().filter(|item| {
                        matches!(item["severity"].as_str(), Some("blocking" | "correction"))
                    }) {
                        feedback.push_str(&format!(
                            "\nEvidence: {}\nRemedy: {}",
                            item["evidence"].as_str().unwrap_or_default(),
                            item["remedy"].as_str().unwrap_or_default()
                        ));
                    }
                }
                store.database().apply_audit_verdict(
                    ant3_storage::repositories::audit::AuditVerdictCommand {
                        id: job["id"].as_str().unwrap_or_default().to_owned(),
                        task_id: task_id.to_owned(),
                        task_run: task["run_id"].as_str().unwrap_or_default().to_owned(),
                        audit_run: Some(run.to_owned()),
                        state: "changes-requested".into(),
                        error: None,
                        decision: auto_rework.then_some("changes_requested".into()),
                        feedback: auto_rework.then_some(feedback),
                        result: task["result"].clone(),
                        author: "verifier".into(),
                        reset_rework: false,
                        auto_rework,
                        refund_root: None,
                        refund_amount: 0,
                        trace: None,
                    },
                )?;
            }
            _ => {
                store.database().apply_audit_verdict(
                    ant3_storage::repositories::audit::AuditVerdictCommand {
                        id: job["id"].as_str().unwrap_or_default().to_owned(),
                        task_id: task_id.to_owned(),
                        task_run: task["run_id"].as_str().unwrap_or_default().to_owned(),
                        audit_run: Some(run.to_owned()),
                        state: "inconclusive".into(),
                        error: None,
                        decision: None,
                        feedback: None,
                        result: task["result"].clone(),
                        author: "verifier".into(),
                        reset_rework: false,
                        auto_rework: false,
                        refund_root: None,
                        refund_amount: 0,
                        trace: None,
                    },
                )?;
            }
        }
    }
    Ok(())
}

fn accepted_effects(
    store: &Store,
    task: &Value,
    audit_run: &str,
) -> PResult<(
    Option<String>,
    i64,
    Option<ant3_storage::repositories::audit::AuditTraceWrite>,
)> {
    let root = task["root_id"].as_str().unwrap_or_default().to_owned();
    let amount = store.settings_config()?.energy.accept_refund;
    let settings = store.settings_config()?.traces;
    let at = now();
    let base = store
        .database()
        .trace_view(&root, task["id"].as_str().unwrap_or_default())?
        .map(|(_, value, _, _, updated_at)| {
            crate::core_host::algorithms::traces::effective_strength_with(
                value,
                updated_at,
                at,
                settings.half_life_ms(),
            )
        })
        .unwrap_or_default();
    Ok((
        Some(root.clone()),
        amount,
        Some(ant3_storage::repositories::audit::AuditTraceWrite {
            root,
            key: task["id"].as_str().unwrap_or_default().to_owned(),
            kind: crate::core_host::algorithms::traces::RESULT_TRACE_KIND.into(),
            amount: crate::core_host::algorithms::traces::TRACE_ACCEPTED_AMOUNT,
            strength: crate::core_host::algorithms::traces::reinforce_with(
                base,
                crate::core_host::algorithms::traces::TRACE_ACCEPTED_AMOUNT,
                settings.max_strength,
            ),
            reason: "accepted".into(),
            run: audit_run.to_owned(),
        }),
    ))
}

fn frozen_evidence(database: &ant3_storage::Database, task: &Value) -> PResult<String> {
    let limit = crate::core_host::limits::AUDIT_EVIDENCE_BYTES;
    let result = &task["result"];
    let original = result.to_string();
    let run = task["run_id"].as_str().unwrap_or_default();
    let mut snapshot = json!({"deferred_experience":true,"source_digest":digest(&original),"source_run_id":run,"report":result,"artifacts":[],"updates":[],"contributions":[],"incomplete":false});
    snapshot["task"] =
        json!({"instructions":task["instructions"],"attachments":task["attachments"]});
    if task["verification"].is_null() {
        snapshot["review_level"] = task["review_level"].clone();
    }
    snapshot["task"]["state"] = task["state"].clone();
    let root = task["id"].as_str().unwrap();
    let (_, previous_input, requests) = database.conversation_user_turn(root)?;
    if !requests.is_empty() {
        snapshot["task"]["prior_requests"] = json!(requests);
    }
    let outlines = database.conversation_prior_outlines(root)?;
    if !outlines.is_empty() {
        snapshot["prior_outlines_for_comparison_only"] = json!(outlines);
    }
    if let Some(summary) = crate::core_host::research::for_audit(result) {
        snapshot["research_evidence"] = summary;
    }
    let ledger = crate::core_host::workshop::coverage::summary(
        database.coverage_rows(root, database.workshop_cycle(root)?)?,
    );
    if !ledger["areas"].as_array().unwrap().is_empty() {
        snapshot["coverage"] = ledger;
    }
    if original.len() > limit / 2 {
        let mut summary = crate::board::handoff::for_audit(result);
        summary["observations_omitted"] = true.into();
        if let Some(text) = result["output"].as_str() {
            let end = text.floor_char_boundary(limit / 2);
            summary["output"] = json!(&text[..end]);
            summary["output_truncated"] = json!(end < text.len());
            snapshot["incomplete"] = json!(end < text.len());
        } else {
            snapshot["incomplete"] = true.into();
        }
        snapshot["report"] = summary;
    }
    let mut remaining = limit.saturating_sub(snapshot.to_string().len());
    for row in database.audit_frozen_children(
        task["id"].as_str().unwrap(),
        task["created_at"].as_i64().unwrap_or_default(),
    )? {
        let report = row.report.as_deref();
        let mut child = json!({
            "task_id":row.id,"title":row.title,
            "split_run_id":row.split_run_id,"run_id":row.run_id,
            "state":row.state,"created_at_ms":row.created_at,
            "started_at_ms":row.started_at,"finished_at_ms":row.finished_at,
            "result_digest":report.map(digest),
            "agent_id":row.agent_id,
            "execution_worker":row.execution_worker,
            "generation":row.generation
        });
        let result: Value = report
            .and_then(|r| serde_json::from_str(r).ok())
            .unwrap_or_default();
        // Include the actual contribution, never the peer's private tool transcript.
        if let Some(answer) = result["output"].as_str() {
            let end = answer.floor_char_boundary(4096.min(answer.len()));
            child["answer"] = json!(&answer[..end]);
            child["answer_truncated"] = json!(end < answer.len());
        }
        if child["state"] == "completed" && result["observations"].is_array() {
            let projected = crate::board::handoff::for_audit(&result);
            let samples = projected["evidence_samples"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| {
                    matches!(r["tool"].as_str(), Some("web.read" | "browser"))
                        && r["source_ref"].is_string()
                        && r["excerpt"].is_string()
                        && r["digest"].is_string()
                        && r["source"].is_string()
                })
                .take(4)
                .collect::<Vec<_>>();
            if !samples.is_empty() {
                child["evidence_samples"] = json!(samples);
            }
        }
        let mut split = None;
        if let Some(expected) = row.expected_source {
            child["expected_source"] = json!(expected);
            child["source_label"] = json!(row.source_label);
            if child["state"] == "completed"
                && child["execution_worker"] == expected
                && result["source"] == expected
                && ant3_plugin_api::runtime::valid_runtime_sample(&result["runtime_sample"])
            {
                child["runtime_sample"] = result["runtime_sample"].clone();
            } else {
                child["missing_observation"] = true.into();
            }
            // The original planner's run outlives the replaceable root task result.
            if let Some(ids) = row.task_ids {
                let sample = row
                    .runtime_sample
                    .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                    .unwrap_or_default();
                let ids: Value = serde_json::from_str(&ids).unwrap_or_default();
                if !ant3_plugin_api::runtime::valid_runtime_sample(&sample)
                    || !ids
                        .as_array()
                        .is_some_and(|items| items.contains(&child["task_id"]))
                {
                    child["missing_observation"] = true.into();
                } else {
                    split = Some(json!({"runtime_sample":sample,"task_ids":ids,
                        "agent_id":row.planner_agent_id,"source":row.local_source}));
                }
            }
        }
        if child["missing_observation"] == true {
            snapshot["incomplete"] = true.into();
        }
        if let Some(split) = split {
            let key = child["split_run_id"].as_str().unwrap();
            if snapshot["split_observations"][key].is_null() {
                remaining = remaining.saturating_sub(key.len() + split.to_string().len() + 32);
                snapshot["split_observations"][key] = split;
            }
        }
        let size = child.to_string().len() + 1;
        let contributions = snapshot["contributions"].as_array_mut().unwrap();
        if size > remaining || contributions.len() == 64 {
            snapshot["incomplete"] = true.into();
            break;
        }
        remaining -= size;
        contributions.push(child);
    }
    for row in database.audit_frozen_updates(task["id"].as_str().unwrap(), run, previous_input)? {
        let update = if row.question_id.is_some() {
            json!({"question":row.prompt,"answer":row.text,"resumed":row.resumed})
        } else {
            Value::String(row.text)
        };
        let size = update.to_string().len() + 1;
        if size > remaining || snapshot["updates"].as_array().unwrap().len() == 32 {
            snapshot["incomplete"] = true.into();
            break;
        }
        remaining -= size;
        snapshot["updates"].as_array_mut().unwrap().push(update);
    }
    snapshot["updates"].as_array_mut().unwrap().reverse();
    // Reserve the directory first. A large early file must not hide later receipts.
    let rows = database.manifest_rows(
        task["id"].as_str().unwrap(),
        crate::board::delivery::MAX_FILES + 1,
    )?;
    let truncated = rows.len() > crate::board::delivery::MAX_FILES;
    if truncated {
        snapshot["incomplete"] = true.into();
    }
    let files = rows
        .into_iter()
        .take(crate::board::delivery::MAX_FILES)
        .map(|(id, name, bytes, digest, source_run, priority)| {
            json!({
                "id":id,"name":name,"bytes":bytes,"digest":digest,"source_run_id":source_run,
                "role":(["current","contribution","previous"].get(priority).unwrap_or(&"previous")),
                "url":format!("ant3-artifact:{id}")
            })
        });
    for mut file in files {
        file["content"] = Value::Null;
        let size = file.to_string().len() + 1;
        if size > remaining {
            snapshot["incomplete"] = true.into();
            break;
        }
        remaining -= size;
        snapshot["artifacts"].as_array_mut().unwrap().push(file);
    }
    let mut incomplete = false;
    for file in snapshot["artifacts"].as_array_mut().unwrap() {
        let content = database.audit_artifact_content(file["id"].as_str().unwrap(), remaining)?;
        if let Some(text) = content
            && file["digest"] == crate::workspaces::digest(&text)
            && let Some(left) = remaining.checked_sub(json!(&text).to_string().len())
        {
            file["content"] = Value::String(text);
            remaining = left;
        } else {
            incomplete = true;
        }
    }
    if incomplete {
        snapshot["incomplete"] = true.into();
    }
    // Freeze the previous version separately. It cannot satisfy delivery.
    if snapshot["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["role"] == "current")
    {
        let previous = database.audit_previous_evidence(root)?;
        if let Some(previous) = previous {
            let prior: Value = serde_json::from_str(&previous)?;
            let mut baselines = vec![];
            for old in prior["artifacts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["role"] == "current")
                .take(4)
            {
                let mut item = json!({"name":old["name"],"digest":old["digest"]});
                if old["content"].is_string() && old["content"].to_string().len() <= 16384 {
                    item["content"] = old["content"].clone();
                }
                baselines.push(item);
            }
            if !baselines.is_empty() {
                let extra = json!(baselines);
                if snapshot.to_string().len() + extra.to_string().len() + 64 < limit {
                    snapshot["prior_artifacts_for_comparison_only"] = extra;
                }
            }
        }
    }
    if snapshot.to_string().len() > limit {
        return Ok(json!({"source_digest":digest(&original),"incomplete":true,"reason":"Evidence exceeds the review limit"}).to_string());
    }
    Ok(snapshot.to_string())
}

impl Store {
    /// Worker lookup: is this Run an independent board auditor?
    pub fn board_audit_job(&self, run: &str) -> PResult<Option<Value>> {
        self.database().audit_job(run)
    }
    /// Operator view of a task's audit history.
    pub fn board_audits(&self, task: &str) -> PResult<Value> {
        Ok(json!({"task_id":task,"audits":self.database().audits_for_task(task)?}))
    }
    pub fn board_audit_evidence(&self, run: &str, offset: usize, limit: usize) -> PResult<Value> {
        if !(1..=EVIDENCE_LIMIT).contains(&limit) {
            return Err(fault(400, "invalid_evidence_range"));
        }
        self.database().audit_evidence_page(run, offset, limit)
    }
    pub fn submit_board_audit(&self, run: &str, verdict: &Value) -> PResult<Value> {
        let status = verdict["status"].as_str().unwrap_or_default();
        let reason = verdict["reason"].as_str().unwrap_or_default();
        if !["passed", "failed", "unknown"].contains(&status)
            || reason.trim().is_empty()
            || reason.len() > crate::core_host::limits::AUDIT_REASON_BYTES
            || verdict.as_object().is_none_or(|object| {
                object.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "status"
                            | "reason"
                            | "findings"
                            | "objectives"
                            | "source_review"
                            | "memories"
                    )
                })
            })
            || verdict
                .get("memories")
                .is_some_and(|v| !ant3_plugin_api::context::audit_memories_valid(v))
            || verdict.get("source_review").is_some_and(|v| {
                v.as_str()
                    .is_none_or(|s| s.trim().is_empty() || s.chars().count() > 2048)
            })
            || verdict.get("objectives").is_some_and(|value| {
                value.as_array().is_none_or(|items| {
                    items.len() > 12
                        || items.iter().any(|item| {
                            item.as_object().is_none_or(|fields| fields.len() != 3)
                                || !matches!(
                                    item["status"].as_str(),
                                    Some("passed" | "failed" | "unknown")
                                )
                                || (status == "passed" && item["status"] != "passed")
                                || (status == "unknown" && item["status"] == "failed")
                                || ["goal", "evidence"].iter().any(|key| {
                                    item[*key]
                                        .as_str()
                                        .is_none_or(|s| s.trim().is_empty() || s.len() > 1024)
                                })
                        })
                })
            })
            || verdict.get("findings").is_some_and(|items| {
                items.as_array().is_none_or(|items| {
                    items.len() > 12
                        || items.iter().any(|item| {
                            item.as_object().is_none_or(|object| object.len() != 4)
                                || !matches!(
                                    item["severity"].as_str(),
                                    Some("blocking" | "correction" | "warning" | "suggestion")
                                )
                                || (status == "passed"
                                    && matches!(
                                        item["severity"].as_str(),
                                        Some("blocking" | "correction")
                                    ))
                                || ["evidence", "impact", "remedy"].iter().any(|field| {
                                    item[*field].as_str().is_none_or(|text| {
                                        text.trim().is_empty() || text.len() > 1024
                                    })
                                })
                        })
                })
            })
        {
            return Err(fault(400, "invalid_audit_verdict"));
        }
        let prior = self.database().audit_prior_verdict(run)?;
        if let Some((id, prior)) = prior {
            return if serde_json::from_str::<Value>(&prior)? == *verdict {
                Ok(json!({"id":id,"accepted":true,"effective":"after_run_succeeds"}))
            } else {
                Err(fault(409, "audit_verdict_immutable"))
            };
        }
        let (job, body) = self.database().audit_submission_context(run)?;
        if status == "passed" {
            let evidence = serde_json::from_str::<Value>(&body)?;
            if job["review_level"] == "L4"
                && verdict["objectives"].as_array().is_none_or(Vec::is_empty)
            {
                return Err(fault(409, "audit_objectives_required"));
            }
            if evidence["prior_artifacts_for_comparison_only"].is_array()
                && verdict["objectives"].as_array().is_none_or(Vec::is_empty)
            {
                return Err(fault(409, "audit_revision_review_required"));
            }
            if evidence["research_evidence"].is_object() && verdict.get("source_review").is_none() {
                return Err(fault(409, "audit_source_review_required"));
            }
            if evidence["coverage"]["unresolved"]
                .as_array()
                .is_some_and(|gaps| !gaps.is_empty())
            {
                return Err(fault(409, "audit_coverage_unresolved"));
            }
            if evidence["incomplete"] == true
                || !self
                    .database()
                    .audit_evidence_complete(run, body.chars().count())?
            {
                return Err(fault(409, "audit_evidence_incomplete"));
            }
        }
        self.database().submit_audit_verdict(run, verdict, status)
    }
}
