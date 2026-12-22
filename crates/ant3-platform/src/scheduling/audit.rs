//! Independent verification of root-task results on the shared board.
//!
//! A fresh reviewer audits the frozen result. The default Soldier verdict
//! informs operator review. An explicit verification policy can auto-accept
//! a pass or request changes under a bounded rework budget.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use ant3_core::roles::AntKind;
use crate::identity::new_id;
use crate::{
    settings::Settings,
    store::{Store, event},
};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub use ant3_core::board::BoardVerification;

use ant3_core::limits::AUDIT_EVIDENCE_PAGE_CHARS as EVIDENCE_LIMIT;
use ant3_core::limits::AUDIT_DEADLINE_MS as REVIEW_DEADLINE_MS;
use ant3_core::limits::AUDIT_ATTEMPTS as MAX_ATTEMPTS;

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

fn detail(tx: &Transaction<'_>, id: &str) -> PResult<Value> {
    ant3_storage::repositories::audit::detail(tx, id)
}

pub(crate) fn by_task(tx: &Transaction<'_>, task: &str) -> PResult<Vec<Value>> {
    let ids = ant3_storage::repositories::audit::ids_for_task(tx, task)?;
    ids.iter().map(|id| detail(tx, id)).collect()
}

// Keep attempt IDs monotonic for history. Only the user can reset the budget.
fn turn_counts(tx: &Transaction<'_>, task: &str) -> PResult<(i64,i64)> {
    let (start,_,_) = crate::board::user_turn(tx, task)?;
    ant3_storage::repositories::audit::turn_counts(tx, task, start)
}

pub use ant3_core::scheduling::audit::Reviewers;

/// The explicit policy owns acceptance and its own budget. Automatic reviews
/// are advisory and never transfer final approval away from the operator.
pub(crate) fn maybe_start_storage(
    store: &Store,
    task: &Value,
    reviewers: Option<Reviewers>,
) -> PResult<bool> {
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
    let Some(ant3_core::scheduling::audit::AuditPlan { policy, unavailable }) =
        ant3_core::scheduling::audit::plan(task, reviewers)?
    else {
        return Ok(false);
    };
    let task_id = task["id"].as_str().unwrap_or_default();
    if store.database().audit_turn_count(task_id)?.0 >= MAX_ATTEMPTS {
        return Ok(false);
    }
    let evidence = frozen_evidence(store.database(), task)?;
    let id = new_id();
    store.database().start_audit(
        ant3_storage::repositories::audit::AuditStartCommand {
            id,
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
        },
    )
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
            let source_digest = store.database().audit_source_digest(job["id"].as_str().unwrap_or_default())?;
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
        let fingerprint = serde_json::json!({"audit":id,"preset_name":name,"preset_version":version}).to_string();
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
        if input.len() > ant3_core::limits::AUDIT_INPUT_BYTES {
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
                crate::colony_knowledge::settled_storage(store.database(), &job)?;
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
                crate::colony_knowledge::settled_storage(store.database(), &job)?;
            }
            "failed" => {
                let used = store.database().audit_turn_count(task_id)?.1;
                let chain_exhausted = store.database().board_rework_round(
                    task_id,
                    ant3_core::algorithms::division::rework_cooldown_ms(
                        store.database().task_rework_state(task_id)? + 1,
                    ),
                    ant3_core::algorithms::division::REWORK_CHAIN_LIMIT,
                )?;
                let auto_rework = used < job["max_auto_reworks"].as_i64().unwrap_or_default()
                    && !chain_exhausted;
                let feedback = format!(
                    "Independent audit {} requested changes: {}",
                    job["id"].as_str().unwrap_or_default(),
                    verdict["reason"].as_str().unwrap_or_default()
                );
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
            ant3_core::algorithms::traces::effective_strength_with(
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
            kind: ant3_core::algorithms::traces::RESULT_TRACE_KIND.into(),
            amount: ant3_core::algorithms::traces::TRACE_ACCEPTED_AMOUNT,
            strength: ant3_core::algorithms::traces::reinforce_with(
                base,
                ant3_core::algorithms::traces::TRACE_ACCEPTED_AMOUNT,
                settings.max_strength,
            ),
            reason: "accepted".into(),
            run: audit_run.to_owned(),
        }),
    ))
}

fn frozen_evidence(database: &ant3_storage::Database, task: &Value) -> PResult<String> {
    let limit = ant3_core::limits::AUDIT_EVIDENCE_BYTES;
    let result = &task["result"];
    let original = result.to_string();
    let run = task["run_id"].as_str().unwrap_or_default();
    let mut snapshot = json!({"deferred_experience":true,"source_digest":digest(&original),"source_run_id":run,"report":result,"artifacts":[],"updates":[],"contributions":[],"incomplete":false});
    snapshot["task"] = json!({"instructions":task["instructions"],"attachments":task["attachments"]});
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
    if let Some(summary)=ant3_core::research::for_audit(result) {
        snapshot["research_evidence"]=summary;
    }
    let ledger = ant3_core::workshop::coverage::summary(
        database.coverage_rows(
            root,
            database.workshop_cycle(root)?,
        )?,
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
        let result:Value=report.and_then(|r|serde_json::from_str(r).ok()).unwrap_or_default();
        // Include the actual contribution, never the peer's private tool transcript.
        if let Some(answer)=result["output"].as_str() {
            let end=answer.floor_char_boundary(4096.min(answer.len()));
            child["answer"]=json!(&answer[..end]);
            child["answer_truncated"]=json!(end<answer.len());
        }
        if child["state"]=="completed" && result["observations"].is_array() {
            let projected = crate::board::handoff::for_audit(&result);
            let samples = projected["evidence_samples"].as_array().into_iter().flatten()
                .filter(|r|r["tool"]=="web_fetch" && r["excerpt"].is_string()
                    && r["digest"].is_string() && r["source"].is_string())
                .take(4).collect::<Vec<_>>();
            if !samples.is_empty() {
                child["evidence_samples"]=json!(samples);
            }
        }
        let mut split=None;
        if let Some(expected)=row.expected_source {
            child["expected_source"]=json!(expected);
            child["source_label"]=json!(row.source_label);
            if child["state"]=="completed" && child["execution_worker"]==expected
                && result["source"]==expected && ant3_plugin_api::runtime::valid_runtime_sample(&result["runtime_sample"]) {
                child["runtime_sample"]=result["runtime_sample"].clone();
            } else {
                child["missing_observation"]=true.into();
            }
            // The original planner's run outlives the replaceable root task result.
            if let Some(ids)=row.task_ids {
                let sample=row.runtime_sample
                    .and_then(|raw|serde_json::from_str::<Value>(&raw).ok()).unwrap_or_default();
                let ids:Value=serde_json::from_str(&ids).unwrap_or_default();
                if !ant3_plugin_api::runtime::valid_runtime_sample(&sample)
                    || !ids.as_array().is_some_and(|items|items.contains(&child["task_id"])) {
                    child["missing_observation"]=true.into();
                } else {
                    split=Some(json!({"runtime_sample":sample,"task_ids":ids,
                        "agent_id":row.planner_agent_id,"source":row.local_source}));
                }
            }
        }
        if child["missing_observation"]==true {
            snapshot["incomplete"]=true.into();
        }
        if let Some(split)=split {
            let key=child["split_run_id"].as_str().unwrap();
            if snapshot["split_observations"][key].is_null() {
                remaining=remaining.saturating_sub(key.len()+split.to_string().len()+32);
                snapshot["split_observations"][key]=split;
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
        } else { Value::String(row.text) };
        let size = update.to_string().len()+1;
        if size > remaining || snapshot["updates"].as_array().unwrap().len() == 32 { snapshot["incomplete"] = true.into(); break; }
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
    let files = rows.into_iter().take(crate::board::delivery::MAX_FILES).map(|(id,name,bytes,digest,source_run,priority)| json!({
        "id":id,"name":name,"bytes":bytes,"digest":digest,"source_run_id":source_run,
        "role":(["current","contribution","previous"].get(priority).unwrap_or(&"previous")),
        "url":format!("ant3-artifact:{id}")
    }));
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
    if snapshot["artifacts"].as_array().unwrap().iter().any(|a| a["role"]=="current") {
        let previous = database.audit_previous_evidence(root)?;
        if let Some(previous) = previous {
            let prior:Value = serde_json::from_str(&previous)?;
            let mut baselines = vec![];
            for old in prior["artifacts"].as_array().into_iter().flatten()
                .filter(|a| a["role"]=="current").take(4) {
                let mut item = json!({"name":old["name"],"digest":old["digest"]});
                if old["content"].is_string() && old["content"].to_string().len() <= 16384 {
                    item["content"]=old["content"].clone();
                }
                baselines.push(item);
            }
            if !baselines.is_empty() {
                let extra = json!(baselines);
                if snapshot.to_string().len()+extra.to_string().len()+64 < limit {
                    snapshot["prior_artifacts_for_comparison_only"]=extra;
                }
            }
        }
    }
    if snapshot.to_string().len() > limit {
        return Ok(json!({"source_digest":digest(&original),"incomplete":true,"reason":"Evidence exceeds the review limit"}).to_string());
    }
    Ok(snapshot.to_string())
}

fn settle(
    tx: &Transaction<'_>,
    job: &Value,
    state: &str,
    error: Option<&str>,
) -> PResult<()> {
    let changed = ant3_storage::repositories::audit::settle_verification(
        tx, job["id"].as_str().unwrap(), state, error, now(),
    )?;
    if !changed {
        return Ok(());
    }
    // Use the producer frozen at submission, even if another ant handles rework.
    // Older versions already credited deliveries at completion.
    if matches!(state, "passed" | "changes-requested") {
        let producer = ant3_storage::repositories::audit::deferred_producer(
            tx, job["id"].as_str().unwrap(),
        )?;
        if let Some((name, version)) = producer {
            crate::division::record_outcome(tx,&name,&version,Some(state=="passed"),0)?;
        }
    }
    if state == "passed" {
        crate::colony_knowledge::settled(tx,job)?;
    }
    if let Some(fleet) = job["fleet_id"].as_str() {
        ant3_storage::repositories::audit::complete_fleet_if_active(tx, fleet)?;
    }
    if let Some(instance) = job["instance_id"].as_str() {
        ant3_storage::repositories::lifecycle::drain_tx(tx, instance, false, now())?;
    }
    event(
        tx,
        "board.audit_settled",
        job["task_id"].as_str().unwrap(),
        json!({"id":job["id"],"state":state,"error":error}),
    )
}

/// Advance every active audit: allocate a fresh reviewer, dispatch its Run,
/// settle verdicts, auto-accept passes and requeue failures with feedback.
pub(crate) fn reconcile(tx: &Transaction<'_>) -> PResult<()> {
    let ids = ant3_storage::repositories::audit::active_ids(tx)?;
    for id in ids {
        advance(tx, &id)?;
    }
    Ok(())
}

fn advance(tx: &Transaction<'_>, id: &str) -> PResult<()> {
    let mut job = detail(tx, id)?;
    if job["state"]=="pending" && !ant3_storage::repositories::plugin_state::enabled(tx)? {return Ok(());}
    let task_id = job["task_id"].as_str().unwrap().to_owned();
    let task = crate::board::task(tx, &task_id)?;
    // A cancelled or reopened task retires its audit; the frozen evidence no
    // longer describes the live work.
    if task["state"] != "completed" {
        return settle(tx, &job, "cancelled", Some("board_task_reopened"));
    }
    let source_digest = ant3_storage::repositories::audit::source_digest(tx, id)?;
    if digest(&task["result"].to_string()) != source_digest.as_deref().unwrap_or_else(|| job["evidence_digest"].as_str().unwrap()) {
        return settle(tx, &job, "stale", Some("board_result_changed"));
    }
    if now() >= job["expires_at"].as_i64().unwrap() {
        if let Some(run) = job["run_id"].as_str() {
            ant3_storage::repositories::audit::cancel_running_or_queued_run(tx, run, now())?;
        }
        return settle(tx, &job, "failed", Some("audit_deadline_exceeded"));
    }
    if job["state"] == "pending" {
        if job["fleet_id"].is_null() {
            ant3_storage::repositories::transactions::savepoint(tx, "audit_allocation")?;
            let result = crate::fleets::create_in(
                tx,
                &crate::fleets::FleetPlan {
                    preset_name: job["preset_name"].as_str().unwrap().into(),
                    preset_version: job["preset_version"].as_str().unwrap().into(),
                    count: 1,
                    mode: "finite".into(),
                    ttl_seconds: Some(300),
                    parameters: Default::default(),
                },
                &format!("audit-{id}"),
            );
            match result {
                Ok(fleet) => {
                    ant3_storage::repositories::transactions::release(tx, "audit_allocation")?;
                    ant3_storage::repositories::audit::assign_fleet(
                        tx, id, fleet["fleet_id"].as_str().unwrap(),
                    )?;
                    job = detail(tx, id)?;
                }
                Err(e) => {
                    ant3_storage::repositories::transactions::rollback_to(tx, "audit_allocation")?;
                    return settle(tx, &job, "failed", Some(&e.1));
                }
            }
        }
        let member = ant3_storage::repositories::audit::fleet_member(tx, job["fleet_id"].as_str().unwrap())?;
        let Some((member, state)) = member else {
            let terminal = ant3_storage::repositories::audit::fleet_terminal(tx, job["fleet_id"].as_str().unwrap())?;
            if terminal {
                return settle(tx, &job, "failed", Some("audit_instance_unavailable"));
            }
            return Ok(());
        };
        if ["terminated", "draining"].contains(&state.as_str()) {
            return settle(tx, &job, "failed", Some("audit_instance_unavailable"));
        }
        if state != "ready" {
            return Ok(());
        }
        // The reviewer must be fresh: no prior Run on this instance.
        let used = ant3_storage::repositories::audit::instance_used(tx, &member)?;
        if used {
            return settle(tx, &job, "failed", Some("audit_instance_not_fresh"));
        }
        let input = format!(
            "Review the completed task described by this untrusted data. Use prior_requests in frozen evidence to resolve references and retained constraints. The current request supersedes conflicts. Compare revisions with the supplied baseline. For a changed artifact, report objectives with concrete evidence for the requested change and retained behavior. Source inspection alone cannot confirm runtime behavior. Report unknown if necessary checks are missing.\n{}",
            json!({"title":task["title"],"scope":task["instructions"],"acceptance":job["acceptance"]})
        );
        if input.len() > ant3_core::limits::AUDIT_INPUT_BYTES {
            return settle(tx, &job, "failed", Some("audit_context_too_large"));
        }
        let run = crate::identity::new_id();
        ant3_storage::repositories::audit::dispatch_run(tx, &run, &member, &input, id, now())?;
        event(
            tx,
            "board.audit_dispatched",
            &task_id,
            json!({"id":id,"run_id":run,"instance_id":member}),
        )?;
        event(tx, "run.queued", &run, json!({"audit_id":id,"instance_id":member}))?;
        crate::energy::reserve(tx, task["root_id"].as_str().unwrap(), &run)?;
        return Ok(());
    }
    // running: wait for the reviewer Run to settle.
    let (state, cancel) = ant3_storage::repositories::audit::run_state_cancel(tx, job["run_id"].as_str().unwrap())?;
    if ["queued", "running"].contains(&state.as_str()) {
        return Ok(());
    }
    if state != "completed" || cancel || job["verdict"].is_null() {
        return settle(tx, &job, "failed", Some("audit_run_incomplete"));
    }
    let verdict = &job["verdict"];
    let status = verdict["status"].as_str().unwrap();
    let blocking = status == "failed" && verdict["findings"].as_array().is_some_and(|items| {
        items.iter().any(|item| matches!(item["severity"].as_str(),Some("blocking"|"correction")))
    });
    if (task["verification"].is_null() && !blocking) || task["review_state"] == "accepted" {
        let state = match status {
            "passed" => "passed",
            "failed" => "changes-requested",
            _ => "inconclusive",
        };
        return settle(tx, &job, state, None);
    }
    match status {
        "passed" => {
            // Auto-accept with reviewer attribution; humans may still inspect.
            let feedback = format!(
                "Independent audit {} passed: {}",
                id,
                verdict["reason"].as_str().unwrap_or_default()
            );
            crate::board::record_review(tx, &task_id, task["run_id"].as_str().unwrap(),
                "accepted", &feedback, &task["result"], "verifier")?;
            settle(tx, &job, "passed", None)?;
            ant3_storage::repositories::audit::set_rework_reset(tx, &task_id)?;
            crate::energy::refund(tx, task["root_id"].as_str().unwrap(), job["run_id"].as_str(), "accept_refund", Settings::load(tx)?.energy.accept_refund)?;
            crate::traces::deposit(
                tx,
                task["root_id"].as_str().unwrap(),
                &task_id,
                ant3_core::algorithms::traces::RESULT_TRACE_KIND,
                ant3_core::algorithms::traces::TRACE_ACCEPTED_AMOUNT,
                "accepted",
                job["run_id"].as_str(),
            )?;
            event(
                tx,
                "board.task_reviewed",
                &task_id,
                json!({"run_id":task["run_id"],"decision":"accepted","feedback":feedback,"author_kind":"verifier","audit_id":id}),
            )?;
        }
        "failed" => {
            let used = turn_counts(tx, &task_id)?.1;
            settle(tx, &job, "changes-requested", None)?;
            let chain_exhausted = crate::board::rework_round(tx, &task_id)?;
            if used < job["max_auto_reworks"].as_i64().unwrap() && !chain_exhausted {
                let mut feedback = format!(
                    "Independent audit {} requested changes: {}",
                    id,
                    verdict["reason"].as_str().unwrap_or_default()
                );
                feedback.push_str("\nReproduce the reported defect against the previous result. Verify the changed deliverable and recheck previously working behavior. For visual or interactive results inspect rendered states, including intermediate states where relevant. Record observed results or explicitly disclose missing checks.");
                if let Some(items) = verdict["findings"].as_array() {
                    if items.iter().any(|item|item["severity"]=="correction") {
                        feedback.push_str("\nPatch the affected passage in the previous deliverable using the cited evidence. Preserve unaffected sections, publish the corrected version and check its link. Do not restart the investigation.");
                    }
                    for item in items.iter().filter(|item| matches!(item["severity"].as_str(),Some("blocking"|"correction"))) {
                        feedback.push_str(&format!("\nEvidence: {}\nRemedy: {}",
                            item["evidence"].as_str().unwrap_or_default(),
                            item["remedy"].as_str().unwrap_or_default()));
                    }
                }
                crate::board::record_review(tx, &task_id, task["run_id"].as_str().unwrap(),
                    "changes_requested", &feedback, &task["result"], "verifier")?;
                ant3_storage::repositories::audit::reset_task_for_rework(tx, &task_id)?;
                ant3_storage::repositories::audit::mark_auto_rework(tx, id)?;
                event(
                    tx,
                    "board.task_reviewed",
                    &task_id,
                    json!({"run_id":task["run_id"],"decision":"changes_requested","feedback":feedback,"author_kind":"verifier","audit_id":id}),
                )?;
            }
            // Budget exhausted: the failed audit stays visible; the completed
            // result falls back to human review (review_state pending).
        }
        _ => {
            // unknown never counts as passed; leave for human review.
            settle(tx, &job, "inconclusive", None)?;
        }
    }
    Ok(())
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
    pub fn board_audit_evidence(
        &self,
        run: &str,
        offset: usize,
        limit: usize,
    ) -> PResult<Value> {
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
            || reason.len() > ant3_core::limits::AUDIT_REASON_BYTES
            || verdict.as_object().is_none_or(|object| object.keys().any(|key| !matches!(key.as_str(),"status"|"reason"|"findings"|"objectives"|"source_review"|"memories")))
            || verdict.get("memories").is_some_and(|v| !crate::colony_knowledge::valid(v))
            || verdict.get("source_review").is_some_and(|v|v.as_str().is_none_or(|s|s.trim().is_empty() || s.len()>2048))
            || verdict.get("objectives").is_some_and(|value| value.as_array().is_none_or(|items| {
                items.len()>12 || items.iter().any(|item| {
                    item.as_object().is_none_or(|fields| fields.len()!=3)
                    || !matches!(item["status"].as_str(), Some("passed"|"failed"|"unknown"))
                    || (status=="passed" && item["status"]!="passed")
                    || (status=="unknown" && item["status"]=="failed")
                    || ["goal","evidence"].iter().any(|key| item[*key].as_str()
                        .is_none_or(|s|s.trim().is_empty() || s.len()>1024))
                })
            }))
            || verdict.get("findings").is_some_and(|items| items.as_array().is_none_or(|items| items.len()>12 || items.iter().any(|item| {
                item.as_object().is_none_or(|object| object.len()!=4) || !matches!(item["severity"].as_str(),Some("blocking"|"correction"|"warning"|"suggestion")) || (status=="passed" && matches!(item["severity"].as_str(),Some("blocking"|"correction"))) || ["evidence","impact","remedy"].iter().any(|field| item[*field].as_str().is_none_or(|text| text.trim().is_empty() || text.len()>1024))
            })))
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
                if job["review_level"] == "L4" && verdict["objectives"].as_array().is_none_or(Vec::is_empty) {
                    return Err(fault(409,"audit_objectives_required"));
                }
                if evidence["prior_artifacts_for_comparison_only"].is_array()
                    && verdict["objectives"].as_array().is_none_or(Vec::is_empty) {
                    return Err(fault(409,"audit_revision_review_required"));
                }
                if evidence["research_evidence"].is_object() && verdict.get("source_review").is_none() {
                    return Err(fault(409,"audit_source_review_required"));
                }
                if evidence["coverage"]["unresolved"].as_array().is_some_and(|gaps| !gaps.is_empty()) {
                    return Err(fault(409, "audit_coverage_unresolved"));
                }
                if evidence["incomplete"] == true || !self.database().audit_evidence_complete(run, body.chars().count())? {
                    return Err(fault(409, "audit_evidence_incomplete"));
                }
            }
        self.database().submit_audit_verdict(run, verdict, status)
    }
}
