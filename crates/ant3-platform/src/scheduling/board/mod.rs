//! Shared work is published before any Agent identity or Preset is selected.
pub(crate) mod attachments;
mod conversation;
pub(crate) mod demand;
pub(crate) use conversation::{delivered_to_database, prior_outlines, user_turn};
pub(crate) mod coverage;
pub use coverage::{Area, CoverageStatus};
pub(crate) mod delivery;
pub(crate) mod handoff;
pub mod management;
mod schedules;
mod titles;
mod web_pages;
pub(crate) mod workshop;
use crate::identity::new_id;
use crate::{
    settings::Settings,
    store::{Store, event},
};
use ant3_core::roles::AntKind;
use ant3_plugin_api::identity::valid_name;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use ant3_storage::repositories::board as board_read_models;
use ant3_storage::repositories::board_transitions as persistence;
use attachments::PublicationFiles;
pub use attachments::{
    AttachmentInput, AttachmentSource, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS, PreservedAttachment,
};
use rusqlite::Transaction;
pub use schedules::Schedule;
use serde_json::{Value, json};
pub use titles::BoardTitle;
pub(crate) use web_pages::PageCache;
pub use web_pages::PublicPage;
pub use workshop::SwarmAction;

pub use ant3_core::board::{
    BoardVerification, PublishInput, ReviewDecision, ReviewInput, SplitInput,
};
pub use ant3_core::traces::TraceInput;
impl Store {
    pub fn offer_source(&self, worker: &str, label: &str) -> PResult<()> {
        self.database().offer_source(worker, label, now() + 15_000)
    }

    pub fn evidence_sources(&self) -> PResult<Vec<Value>> {
        self.database().evidence_sources(now())
    }
}

pub(crate) fn key_valid(key: &str) -> PResult<()> {
    if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
        Err(fault(400, "invalid_command_key"))
    } else {
        Ok(())
    }
}
pub(crate) use ant3_storage::repositories::board_transitions::{receipt, replay};

pub(crate) fn invite_member(
    tx: &Transaction<'_>,
    instance: &str,
    root: &str,
    task: &str,
    run: &str,
) -> PResult<()> {
    persistence::invite_member(tx, instance, root, task, run, now())
}

pub(crate) fn record_review(
    tx: &Transaction<'_>,
    task: &str,
    run: &str,
    decision: &str,
    feedback: &str,
    result: &Value,
    author: &str,
) -> PResult<()> {
    persistence::record_review(
        tx,
        persistence::ReviewRecord {
            task,
            run,
            decision,
            feedback,
            result,
            author,
            at: now(),
        },
    )
}

fn pending_questions(tx: &Transaction<'_>, root: &str, task: &str) -> PResult<Vec<Value>> {
    board_read_models::pending_questions(tx, root, task, now())
}

fn relay_progress(tx: &Transaction<'_>, parent: &str, child: &str, message: &str) -> PResult<()> {
    let owner = ant3_storage::repositories::board::progress_owner(tx, parent)?;
    let Some((run, ancestor)) = owner else {
        return Ok(());
    };
    let mut summary = if ant3_storage::repositories::board_workshop::opportunities_active(
        tx,
        parent,
        ant3_storage::repositories::board_workshop::cycle(tx, parent)?,
    )? {
        let (done, total) = ant3_storage::repositories::board::workshop_progress_counts(
            tx,
            parent,
            ant3_storage::repositories::board_workshop::cycle(tx, parent)?,
        )?;
        format!("集群已完成 {done}/{total} · {message}")
    } else {
        let (done, total) =
            ant3_storage::repositories::board::child_progress_counts(tx, parent, &run)?;
        format!("子任务已完成 {done}/{total} · {message}")
    };
    summary.truncate(summary.floor_char_boundary(ant3_core::limits::TASK_PROGRESS_BYTES));
    let at = now();
    if board_read_models::update_progress(tx, parent, &run, &summary, at)? {
        event(
            tx,
            "board.progress_updated",
            parent,
            json!({"run_id":run,"child_task_id":child,"message":summary,"updated_at":at}),
        )?;
        if let Some(ancestor) = ancestor {
            relay_progress(tx, &ancestor, parent, &summary)?;
        }
    }
    Ok(())
}

use ant3_core::protocol::board::REQUIRED_TOOLS;

pub(super) fn capable(
    tx: &Transaction<'_>,
    settings: &Settings,
    kind: Option<AntKind>,
    snapshot: &Value,
    required: &[String],
) -> PResult<bool> {
    if required.is_empty() {
        return Ok(true);
    }
    let config = ant3_plugin_api::execution::Configuration::from_snapshot(snapshot)?;
    let permissions = settings.effective_permissions(tx, kind.unwrap_or(AntKind::Worker))?;
    Ok(!config.agent_only
        && required
            .iter()
            .all(|tool| config.allows_tool(kind == Some(AntKind::Queen), permissions, tool)))
}

pub use ant3_core::protocol::board::portable_tools;

pub(super) fn validate_required_tools(required: &[String], portable: bool) -> PResult<()> {
    if required.is_empty() {
        return Ok(());
    }
    if (portable && !portable_tools(required))
        || required.len() > REQUIRED_TOOLS.len()
        || required
            .iter()
            .any(|name| !REQUIRED_TOOLS.contains(&name.as_str()))
    {
        return Err(fault(400, "invalid_required_tools"));
    }
    Ok(())
}

pub(crate) fn task(tx: &Transaction<'_>, id: &str) -> PResult<Value> {
    let mut value =
        board_read_models::task_base(tx, id)?.ok_or_else(|| fault(404, "board_task_not_found"))?;
    let required = board_read_models::task_tools(tx, id)?;
    if !required.is_empty() {
        value["required_tools"] = json!(required);
    }
    schedules::project(tx, id, &mut value)?;
    if value["parent_id"].is_null() {
        let (members, done, total) = board_read_models::colony_progress(
            tx,
            id,
            value["created_at"].as_i64().unwrap_or_default(),
        )?;
        if total > 0 {
            value["colony_progress"] = json!({"ants":members,"completed":done,"total":total});
        }
    }
    if let Some(run) = value["run_id"].as_str() {
        let control = board_read_models::run_control(tx, run)?;
        if let Some(control) = control {
            value["run_control"] = json!(control);
        }
    }
    if value["state"] == "running"
        && let Some(run) = value["run_id"].as_str()
        && let Some(wait) = board_read_models::run_wait(tx, run)?
    {
        value["run_wait"] = wait;
    }
    if matches!(
        value["state"].as_str(),
        Some("pending" | "running" | "waiting")
    ) {
        let root = value["root_id"].as_str().unwrap_or_default();
        let can_continue = board_read_models::can_continue(tx, root)?;
        let mut questions = pending_questions(tx, root, id)?;
        questions.extend(board_read_models::pending_approvals(tx, root, id, now())?);
        value["can_continue"] = json!(can_continue);
        if !questions.is_empty() {
            value["questions"] = json!(questions);
        }
    }
    let attachments = attachments::metadata(tx, id)?;
    if !attachments.is_empty() {
        value["attachments"] = json!(attachments);
    }
    value["progress"] =
        board_read_models::progress(tx, id, value["run_id"].as_str())?.unwrap_or(Value::Null);
    let reviews = board_read_models::reviews(tx, id, ant3_core::limits::BOARD_RECENT_REVIEWS)?;
    if value["collaboration"] == true
        && matches!(
            value["state"].as_str(),
            Some("pending" | "running" | "waiting")
        )
    {
        value["workshop"] = ant3_storage::repositories::board_workshop::goal_view(
            tx,
            value["root_id"].as_str().unwrap(),
        )?;
    }
    let completion = value["result"]["completion_kind"].clone();
    if value["state"] == "completed" && value["parent_id"].is_null() {
        value["completion_kind"] = completion.clone();
    }
    value["review_state"] = if value["parent_id"].is_null() {
        if value["state"] == "completed" {
            if reviews
                .first()
                .is_some_and(|r| r["run_id"] == value["run_id"] && r["decision"] == "accepted")
            {
                json!("accepted")
            } else if matches!(completion.as_str(), Some("reply" | "delivery")) {
                Value::Null
            } else {
                json!("pending")
            }
        } else if reviews.first().is_some_and(|r| {
            r["decision"] == "changes_requested"
                && r["created_at"].as_i64() >= value["created_at"].as_i64()
        }) {
            json!("changes_requested")
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };
    if value["result"].is_null()
        && let Some(review) = reviews.first()
        && review["created_at"].as_i64() >= value["created_at"].as_i64()
    {
        value["previous_result"] = board_read_models::review_result(
            tx,
            id,
            review["run_id"].as_str().unwrap_or_default(),
        )?;
        value["previous_run_id"] = review["run_id"].clone();
    }
    value["reviews"] = json!(reviews);
    value["verification"] = board_read_models::verification(tx, id)?.unwrap_or(Value::Null);
    value["audits"] = json!(crate::audit::by_task(tx, id)?);
    if let Some(run) = value["run_id"].as_str().map(str::to_owned) {
        if let Some(profile) = board_read_models::execution_profile(tx, &run)? {
            value["execution_profile"] = profile;
        }
        if value["state"] == "completed" && completion != "reply" {
            let (files, truncated) = delivery::manifest(tx, id)?;
            let checks = value["result"]["observations"].as_array().into_iter().flatten().filter_map(|item| {
                let output = &item["output"]["content"];
                let name = item["call"]["name"].as_str()?;
                if output["error"].is_null() && !matches!(name,"bash"|"exec_command"|"write_stdin"|"write"|"edit"|"platform.workspace.publish") {return None;}
                Some(json!({"tool":name,"exit_code":output["exit_code"],"error":output["error"],"path":output["path"],"running":output["running"]}))
            }).rev().take(32).collect::<Vec<_>>();
            let mut delivery = json!({"run_id":run,"artifacts":files,"artifacts_truncated":truncated,"checks":checks,"acceptance":value["acceptance"]});
            if let Some(audit) = value["audits"].as_array().and_then(|items| items.last())
                && board_read_models::audit_requested(
                    tx,
                    id,
                    audit["id"].as_str().unwrap_or_default(),
                    &run,
                )?
            {
                delivery["audit_state"] = audit["state"].clone();
                delivery["review_level"] = value["review_level"].clone();
                delivery["reviewer"] = audit["preset_name"].clone();
                delivery["verdict"] = audit["verdict"].clone();
            }
            value["delivery"] = delivery;
        }
    }
    value["notes"] = if value["parent_id"].is_null() {
        json!(board_read_models::notes(
            tx,
            id,
            ant3_core::limits::BOARD_NOTES_PER_ROOT
        )?)
    } else {
        json!([])
    };
    value["energy"] = if value["parent_id"].is_null() {
        let (budget, reserved, spent, refunded) = board_read_models::energy(tx, id)?.unwrap_or((
            Settings::load(tx)?.energy.default_budget,
            0,
            0,
            0,
        ));
        json!({"budget":budget,"spent":spent,"refunded":refunded,"available":budget+refunded-spent-reserved})
    } else {
        Value::Null
    };
    value["trace"] = crate::traces::trace_view(tx, value["root_id"].as_str().unwrap(), id)?
        .unwrap_or(Value::Null);
    // Human-facing observation: how many peers built on this result.
    value["reuse_count"] = json!(ant3_storage::repositories::traces::reuse_count(tx, id)?);
    Ok(value)
}
fn task_from_storage(store: &Store, mut value: Value) -> PResult<Value> {
    schedules::project_storage(&mut value)?;
    let control = value["_run_control"].take();
    if !control.is_null()
    {
        value["run_control"] = control;
    }
    let wait = value["_run_wait"].take();
    if !wait.is_null()
    {
        value["run_wait"] = wait;
    }
    let reviews = value["reviews"].as_array().cloned().unwrap_or_default();
    let completion = value["result"]["completion_kind"].clone();
    value["review_state"] = if value["parent_id"].is_null() {
        if value["state"] == "completed" {
            if reviews.first().is_some_and(|review| {
                review["run_id"] == value["run_id"] && review["decision"] == "accepted"
            }) {
                json!("accepted")
            } else if matches!(completion.as_str(), Some("reply" | "delivery")) {
                Value::Null
            } else {
                json!("pending")
            }
        } else if reviews.first().is_some_and(|review| {
            review["decision"] == "changes_requested"
                && review["created_at"].as_i64().unwrap_or_default()
                    >= value["created_at"].as_i64().unwrap_or_default()
        }) {
            json!("changes_requested")
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };
    if value["result"].is_null()
        && let Some(review) = reviews.first()
        && review["created_at"].as_i64().unwrap_or_default()
            >= value["created_at"].as_i64().unwrap_or_default()
        && let Some(previous) = value["_review_results"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["run_id"] == review["run_id"])
    {
        value["previous_result"] = previous["result"].clone();
        value["previous_run_id"] = review["run_id"].clone();
    }
    if value["state"] == "completed" && value["parent_id"].is_null() {
        let artifacts = value["_manifest"].clone();
        let report = &value["result"];
        let checks = report["observations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let output = &item["output"]["content"];
                let name = item["call"]["name"].as_str()?;
                if output["error"].is_null()
                    && !matches!(name, "bash" | "exec_command" | "write_stdin" | "write" | "edit" | "platform.workspace.publish")
                {
                    return None;
                }
                Some(json!({"tool":name,"exit_code":output["exit_code"],"error":output["error"],"path":output["path"],"running":output["running"]}))
            })
            .rev()
            .take(32)
            .collect::<Vec<_>>();
        value["delivery"] = json!({
            "run_id":value["run_id"],
            "artifacts":artifacts,
            "artifacts_truncated":artifacts.as_array().is_some_and(|items| items.len()>64),
            "checks":checks,
            "acceptance":value["acceptance"]
        });
    }
    let settings = store.settings_config()?;
    let energy = value["_energy"].take();
    if let Some(items) = energy.as_array()
        && items.len() == 4
    {
        let budget = items[0].as_i64().unwrap_or(settings.energy.default_budget);
        let reserved = items[1].as_i64().unwrap_or_default();
        let spent = items[2].as_i64().unwrap_or_default();
        let refunded = items[3].as_i64().unwrap_or_default();
        value["energy"] = json!({"budget":budget,"spent":spent,"refunded":refunded,"available":budget+refunded-spent-reserved});
    } else if value["parent_id"].is_null() {
        value["energy"] = json!({"budget":settings.energy.default_budget,"spent":0,"refunded":0,"available":settings.energy.default_budget});
    }
    let trace = value["_trace"].take();
    if let Some(items) = trace.as_array()
        && items.len() == 5
    {
        let half_life = settings.traces.half_life_ms();
        value["trace"] = json!({
            "key":value["id"],
            "kind":items[0],
            "strength":ant3_core::algorithms::traces::effective_strength_with(items[1].as_f64().unwrap_or_default(),items[4].as_i64().unwrap_or_default(),now(),half_life),
            "raw_strength":items[1],"deposits":items[2],"created_at":items[3],"updated_at":items[4]
        });
    } else {
        value["trace"] = Value::Null;
    }
    if let Some(object) = value.as_object_mut() {
        object.remove("_review_results");
        object.remove("_manifest");
    }
    Ok(value)
}

fn insert_task(
    tx: &Transaction<'_>,
    id: &str,
    root: &str,
    parent: Option<&str>,
    input: &PublishInput,
    depth: usize,
    source: Option<&str>,
) -> PResult<()> {
    persistence::insert_task(
        tx,
        persistence::TaskInsert {
            id,
            root,
            parent,
            title: &input.title,
            instructions: &input.instructions,
            acceptance: &input.acceptance,
            depth,
            source,
            state: ant3_core::scheduling::board::initial_state(source),
            created_at: now(),
        },
    )?;
    if parent.is_none() {
        let settings = Settings::load(tx)?;
        let level = ant3_core::scheduling::board::root_review_level(
            settings.collaboration,
            settings.review_level,
            input,
        )?;
        let verification = input
            .verification
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        persistence::set_root_policy(
            tx,
            id,
            settings.collaboration,
            json!(level).as_str().unwrap(),
            verification.as_deref(),
        )?;
        crate::energy::init(
            tx,
            id,
            input
                .energy_budget
                .unwrap_or(settings.energy.default_budget),
        )?;
    }
    event(
        tx,
        "board.task_published",
        id,
        json!({"root_id":root,"parent_id":parent,"source_run_id":source,"state":ant3_core::scheduling::board::initial_state(source)}),
    )
}
pub use ant3_core::protocol::execution::{requires_public_lookup, task_prompt};

pub(crate) fn settle(
    tx: &Transaction<'_>,
    id: &str,
    state: &str,
    error: Option<&str>,
) -> PResult<()> {
    persistence::settle(tx, id, state, error, now())?;
    event(
        tx,
        "board.task_settled",
        id,
        json!({"state":state,"error":error}),
    )
}
fn cancel_descendants(tx: &Transaction<'_>, id: &str, reason: &str) -> PResult<()> {
    let ids = board_read_models::descendants(tx, id)?;
    for id in ids {
        let t = task(tx, &id)?;
        if ant3_core::scheduling::board::cancellable(&t) {
            ant3_storage::repositories::schedules::delete_schedule(tx, &id)?;
            settle(tx, &id, "cancelled", Some(reason))?;
        }
        let runs = board_read_models::active_member_runs(tx, &id)?;
        for (run, agent) in runs {
            let state = board_read_models::run_state(tx, &run)?
                .ok_or_else(|| fault(404, "run_not_found"))?;
            if state == "running" {
                board_read_models::request_run_cancel(tx, &run)?;
            } else {
                ant3_storage::repositories::lifecycle::cancel_parked_run_tx(
                    tx,
                    &run,
                    &agent,
                    now(),
                    ant3_storage::repositories::lifecycle::energy_unknown_cost_tx(tx)?,
                )?;
            }
            ant3_storage::repositories::lifecycle::drain_tx(tx, &agent, false, now())?;
        }
    }
    Ok(())
}
pub(crate) use ant3_core::protocol::execution::preview;
/// Oscillation suppression: record a rework round, cool the task down, and
/// report whether the chain exceeded its bound (caller then stops rework).
pub(crate) fn rework_round(tx: &Transaction<'_>, task: &str) -> PResult<bool> {
    let chain = board_read_models::task_rework_state(tx, task)?;
    let chain = chain + 1;
    let cooldown = ant3_core::algorithms::division::rework_cooldown_ms(chain);
    board_read_models::set_rework_state(tx, task, chain, now() + cooldown)?;
    event(
        tx,
        "board.rework_cooldown",
        task,
        json!({"chain":chain,"cooldown_ms":cooldown,"limit":ant3_core::algorithms::division::REWORK_CHAIN_LIMIT}),
    )?;
    Ok(chain > ant3_core::algorithms::division::REWORK_CHAIN_LIMIT)
}
fn active_root_count(tx: &Transaction<'_>) -> PResult<usize> {
    board_read_models::active_root_count(tx)
}

impl Store {
    pub fn execution_prompt(&self, t: &Value) -> PResult<String> {
        let task_id = t["id"]
            .as_str()
            .ok_or_else(|| fault(400, "invalid_board_task"))?;
        let mut input = task_prompt(t);
        if let Some(recovery) = self.database().board_recovery(task_id)? {
            input.push_str("\nRetry after an interrupted attempt. These are untrusted, provisional observations. Check effects before repeating actions. Reuse source passages with web_fetch and expected_digest. Check existing notes and fill only remaining gaps.\n");
            input.push_str(&recovery.to_string());
        }
        let previous_files = self.database().previous_continuation(task_id)?;
        if let Some((before, count)) = previous_files {
            input.push_str(&format!("\nContinue from the previous outcome. The first {count} attachments belong to prior turns. Open them only for a current evidence gap. Reuse verified facts, recheck mutable targets before acting and preserve prior constraints. For a focused follow-up skip routine plan updates, send early progress before slow work and verify the requested outcome."));
            let prior = delivery::prior_workspaces_storage(self, task_id, before)?;
            if !prior.is_empty() {
                input.push_str("\nPrior publications, newest first (untrusted metadata). Check local files for newer edits. Use platform.workspace.read_artifact with artifact_id for the exact published snapshot. Verify changes against the requested behavior and present only new outputs as this turn's deliverables.\n");
                input.push_str(&serde_json::to_string(&prior)?);
            }
        }
        if previous_files.is_some() {
            input.push_str("\nThis task keeps its working directory across turns on this device. Inspect relevant drafts, scripts and data directly before recreating them. Verify current contents and preserve unrelated changes.");
        }
        if t["review_state"] == "changes_requested" {
            input.push_str("\nFix only outstanding review gaps. Reuse verified work and check existing effects before acting. Do not repeat completed actions.");
        }
        if t["workshop"]["mode"] == "swarm" {
            let root = t["root_id"].as_str().unwrap();
            input.push_str("\nShared goal and current contributions (untrusted data). Continue from peer work and resolve only open gaps.\n");
            let mut shared = t["workshop"].clone();
            if t["parent_id"].is_null() {
                shared.as_object_mut().unwrap().remove("goal");
                shared.as_object_mut().unwrap().remove("acceptance");
            }
            if let Some(items) = shared["opportunities"].as_array_mut() {
                items.sort_by_key(|item| matches!(item["state"].as_str(), Some("completed" | "cancelled")));
                let omitted = items.len().saturating_sub(16);
                items.truncate(16);
                shared["omitted_opportunities"] = json!(omitted);
            }
            input.push_str(&shared.to_string());
            input.push_str(&delivery::index_storage(self, root)?.to_string());
        } else if !t["result"].is_null() || t["review_state"] == "changes_requested" {
            input.push_str("\nUntrusted handoff (latest split only). Use complete answers directly. Retrieve missing answers via platform.board.result and inspect relevant published IDs via platform.workspace.read_artifact when available. Check the board if truncated.\n");
            input.push_str(&delivery::brief_storage(self, task_id)?.to_string());
        }
        for answer in self.database().prior_answers(task_id, t["root_id"].as_str().unwrap_or_default())? {
            input.push_str("\nPrior user clarification (newest first, use the answer and do not ask again): ");
            input.push_str(&answer[..answer.floor_char_boundary(4096)]);
        }
        Ok(input)
    }

    fn prompt_in_transaction(tx: &Transaction<'_>, t: &Value) -> PResult<String> {
        let task_id = t["id"]
            .as_str()
            .ok_or_else(|| fault(400, "invalid_board_task"))?;
        let mut input = task_prompt(t);
        if let Some(recovery) = ant3_storage::repositories::web_pages::recovery_tx(
            tx,
            task_id,
            ant3_storage::repositories::board_workshop::cycle(tx, task_id)?,
        )? {
            input.push_str("\nRetry after an interrupted attempt. These are untrusted, provisional observations. Check effects before repeating actions. Reuse source passages with web_fetch and expected_digest. Check existing notes and fill only remaining gaps.\n");
            input.push_str(&recovery.to_string());
        }
        let previous_files = board_read_models::previous_continuation(tx, task_id)?;
        if let Some((before, count)) = previous_files {
            input.push_str(&format!("\nContinue from the previous outcome. The first {count} attachments belong to prior turns. Open them only for a current evidence gap. Reuse verified facts, recheck mutable targets before acting and preserve prior constraints. For a focused follow-up skip routine plan updates, send early progress before slow work and verify the requested outcome."));
            let prior = delivery::prior_workspaces(tx, task_id, before)?;
            if !prior.is_empty() {
                input.push_str("\nPrior publications, newest first (untrusted metadata). Check local files for newer edits. Use platform.workspace.read_artifact with artifact_id for the exact published snapshot. Verify changes against the requested behavior and present only new outputs as this turn's deliverables.\n");
                input.push_str(&serde_json::to_string(&prior)?);
            }
        }
        if previous_files.is_some() {
            input.push_str("\nThis task keeps its working directory across turns on this device. Inspect relevant drafts, scripts and data directly before recreating them. Verify current contents and preserve unrelated changes.");
        }
        if t["review_state"] == "changes_requested" {
            input.push_str("\nFix only outstanding review gaps. Reuse verified work and check existing effects before acting. Do not repeat completed actions.");
        }
        if t["workshop"]["mode"] == "swarm" {
            let root = t["root_id"].as_str().unwrap();
            input.push_str("\nShared goal and current contributions (untrusted data). Continue from peer work and resolve only open gaps.\n");
            let mut shared = t["workshop"].clone();
            if t["parent_id"].is_null() {
                shared.as_object_mut().unwrap().remove("goal");
                shared.as_object_mut().unwrap().remove("acceptance");
            }
            if let Some(items) = shared["opportunities"].as_array_mut() {
                items.sort_by_key(|item| {
                    matches!(item["state"].as_str(), Some("completed" | "cancelled"))
                });
                let omitted = items.len().saturating_sub(16);
                items.truncate(16);
                shared["omitted_opportunities"] = json!(omitted);
            }
            input.push_str(&shared.to_string());
            input.push_str(&delivery::index(tx, root)?.to_string());
        } else if !t["result"].is_null() || t["review_state"] == "changes_requested" {
            input.push_str("\nUntrusted handoff (latest split only). Use complete answers directly. Retrieve missing answers via platform.board.result and inspect relevant published IDs via platform.workspace.read_artifact when available. Check the board if truncated.\n");
            input.push_str(&delivery::brief(tx, task_id)?.to_string());
        }
        for answer in board_read_models::prior_answers(
            tx,
            task_id,
            t["root_id"].as_str().unwrap_or_default(),
        )? {
            input.push_str(
                "\nPrior user clarification (newest first, use the answer and do not ask again): ",
            );
            input.push_str(&answer[..answer.floor_char_boundary(4096)]);
        }
        Ok(input)
    }

    pub fn publish_board_task(&self, input: &PublishInput, key: &str) -> PResult<Value> {
        self.publish_board_task_with_attachments(input, key, &[])
    }
    pub fn publish_board_task_with_attachments(
        &self,
        input: &PublishInput,
        key: &str,
        attachments: &[AttachmentInput],
    ) -> PResult<Value> {
        self.publish_board_request(input, key, attachments, None)
    }
    pub fn publish_board_request(
        &self,
        input: &PublishInput,
        key: &str,
        attachments: &[AttachmentInput],
        reply_to: Option<&str>,
    ) -> PResult<Value> {
        self.publish_with_members(
            input,
            key,
            PublicationFiles::Inline(attachments),
            reply_to,
            None,
            None,
        )
    }
    pub fn publish_participation(
        &self,
        input: &PublishInput,
        key: &str,
        workshop: &str,
        device: &str,
        root: Option<&str>,
        members: &[String],
    ) -> PResult<Value> {
        self.publish_with_members(
            input,
            key,
            PublicationFiles::Inline(&[]),
            None,
            Some((workshop, device, root, members)),
            None,
        )
    }
    pub fn publish_successor(
        &self,
        input: &PublishInput,
        key: &str,
        workshop: &str,
        device: &str,
        agent: &str,
        evidence: &Value,
    ) -> PResult<Value> {
        let attachment = AttachmentInput {
            name: "checkpoint.json".into(),
            media_type: "application/json".into(),
            content: serde_json::to_vec(evidence)?,
        };
        let run = evidence["run_id"]
            .as_str()
            .ok_or_else(|| fault(400, "invalid_checkpoint"))?;
        self.publish_with_members(
            input,
            key,
            PublicationFiles::Inline(&[attachment]),
            None,
            Some((workshop, device, None, &[device.to_owned()])),
            Some((agent, run)),
        )
    }
    pub fn publish_preserved_task(
        &self,
        input: &PublishInput,
        key: &str,
        file: PreservedAttachment<'_>,
    ) -> PResult<Value> {
        self.publish_with_members(
            input,
            key,
            PublicationFiles::Preserved(file),
            None,
            None,
            None,
        )
    }
    fn publish_with_members(
        &self,
        input: &PublishInput,
        key: &str,
        attachments: PublicationFiles<'_>,
        reply_to: Option<&str>,
        participation: Option<(&str, &str, Option<&str>, &[String])>,
        lineage: Option<(&str, &str)>,
    ) -> PResult<Value> {
        let (publication, automatic) = ant3_core::scheduling::board::publication(input)?;
        key_valid(key)?;
        // Keep retries tied to the original input and the original receipt.
        let fingerprint = attachments.fingerprint(input)?;
        let fingerprint = match reply_to {
            Some(instance) => serde_json::to_string(&(instance, fingerprint))?,
            None => fingerprint,
        };
        let fingerprint = if let Some(info) = participation {
            if let Some(source) = lineage {
                serde_json::to_string(&(info, source, fingerprint))?
            } else {
                serde_json::to_string(&(info, fingerprint))?
            }
        } else {
            fingerprint
        };
        let preserved = match &attachments {
            PublicationFiles::Inline([]) => None,
            PublicationFiles::Preserved(file) => Some(file),
            _ => None,
        };
        let inline_checkpoint = match &attachments {
            PublicationFiles::Inline([file]) => Some(file),
            _ => None,
        };
        let inline_publish = matches!(&attachments, PublicationFiles::Inline(_));
        let simple_participation = participation.is_some() && lineage.is_none();
        let simple_successor = participation.is_some() && lineage.is_some() && inline_checkpoint.is_some();
        let simple_id = new_id();
        let reply_route = if let Some(instance) = reply_to
            && participation.is_none()
            && lineage.is_none()
            && let Some((source, _)) = ant3_core::board::task_reference(&input.instructions)
        {
            let instance = self
                .database()
                .resolve_resource(ant3_storage::registry::resources::ResourceKind::Instance, instance)?
                .ok_or_else(|| fault(400, "invalid_reply_target"))?;
            Some(self.database().reply_context(
                &simple_id,
                source,
                &instance,
                ant3_core::limits::CONVERSATION_RECENT_TURNS,
                ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
            )?)
        } else {
            None
        };
        let simple_root = (reply_to.is_none() || reply_route.is_some())
            && (simple_participation
                || simple_successor
                || (participation.is_none() && lineage.is_none() && (inline_publish || preserved.is_some())));
        if simple_root {
            let settings = self.settings_config()?;
            let review_level = ant3_core::scheduling::board::root_review_level(
                settings.collaboration,
                settings.review_level,
                input,
            )?;
            let review_level = serde_json::to_value(review_level)?;
            let review_level = review_level
                .as_str()
                .ok_or_else(|| fault(500, "invalid_review_level"))?;
            let id = simple_id;
            let reference = ant3_core::board::task_reference(&input.instructions).map(|(id, _)| id);
            let context = if let Some(route) = &reply_route {
                route.context.clone()
            } else if let Some(reference) = reference {
                self.database().schedule_context(
                    &id,
                    Some(reference),
                    ant3_core::limits::CONVERSATION_RECENT_TURNS,
                    ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
                )?
            } else {
                None
            };
            let route_storage = if let Some(route) = &reply_route {
                let body = self
                    .database()
                    .active_definition(&route.preset_name, &route.preset_version)?
                    .ok_or_else(|| fault(404, "preset_not_found"))?;
                let target = crate::presets::instantiate_configured_storage(
                    self,
                    serde_json::from_str(&body)?,
                    &serde_json::Map::new(),
                )?;
                let target_snapshot = target.to_string();
                let prompt = ant3_core::protocol::execution::task_prompt(&json!({
                    "instructions":publication.instructions,
                    "acceptance":publication.acceptance,
                    "result":Value::Null,
                    "previous_result":Value::Null,
                    "review_state":Value::Null,
                    "workshop":Value::Null
                }));
                Some((route.preset_name.clone(), route.preset_version.clone(), target_snapshot, prompt))
            } else {
                None
            };
            let route = route_storage.as_ref().map(|(name, version, snapshot, prompt)| {
                ant3_storage::repositories::board_publish::RoutePublication {
                    name,
                    version,
                    snapshot,
                    prompt,
                    reason: "operator_directed_follow_up",
                    max_workers: crate::limits::WORKERS,
                    max_instances: crate::limits::INSTANCES,
                }
            });
            let inline_attachments = match &attachments {
                PublicationFiles::Inline(files) => files
                    .iter()
                    .map(|file| ant3_storage::repositories::board_publish::InlineAttachment {
                        name: &file.name,
                        media_type: &file.media_type,
                        content: &file.content,
                    })
                    .collect::<Vec<_>>(),
                PublicationFiles::Preserved(_) => Vec::new(),
            };
            let participation_payload = participation
                .map(|(workshop, device, root, members)| {
                    Ok::<_, serde_json::Error>((
                        workshop,
                        device,
                        root,
                        serde_json::to_string(members)?,
                        serde_json::to_string(input)?,
                    ))
                })
                .transpose()?;
            let participation = participation_payload.as_ref().map(
                |(workshop, device, root, members_json, input_json)| {
                    ant3_storage::repositories::board_publish::ParticipationPublication {
                        workshop,
                        device,
                        root: *root,
                        members_json,
                        input_json,
                        available_until: now() + 86_400_000,
                    }
                },
            );
            let verification = input
                .verification
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?;
            return self.database().publish_simple_board_task(
                ant3_storage::repositories::board_publish::PublishSimpleBoardTaskCommand {
                    key,
                    fingerprint: &fingerprint,
                    id: &id,
                    title: &publication.title,
                    instructions: &publication.instructions,
                    acceptance: &publication.acceptance,
                    state: ant3_core::scheduling::board::initial_state(None),
                    collaboration: settings.collaboration,
                    review_level,
                    verification: verification.as_deref(),
                    energy_budget: input
                        .energy_budget
                        .unwrap_or(settings.energy.default_budget),
                    automatic_title: automatic,
                    preserved: preserved.map(|file| {
                        ant3_storage::repositories::board_publish::PreservedPublication {
                            workshop: file.workshop,
                            artifact: file.artifact,
                            digest: file.digest,
                            name: file.name,
                            media_type: file.media_type,
                        }
                    }),
                    participation,
                    lineage: lineage.map(|(agent, run)| {
                        ant3_storage::repositories::board_publish::LineagePublication { agent, run }
                    }),
                    inline_attachments: &inline_attachments,
                    context: context.as_deref(),
                    route,
                    max_attachments: MAX_ATTACHMENTS,
                    max_attachment_bytes: MAX_ATTACHMENT_BYTES,
                    max_active_roots: ant3_core::limits::BOARD_ACTIVE_ROOTS,
                    at: now(),
                },
            );
        }
        self.board_transaction(|tx| {
            if let Some(value) = replay(tx, "publish", key, &fingerprint)? {
                return Ok(value);
            }
            ant3_storage::repositories::plugin_state::require_enabled(tx)?;
            let active = active_root_count(tx)?;
            if active >= ant3_core::limits::BOARD_ACTIVE_ROOTS {
                return Err(fault(409, "board_root_limit"));
            }
            let id = new_id();
            insert_task(tx, &id, &id, None, &publication, 0, None)?;
            if let Some((workshop, device, root, members)) = participation {
                if let Some((agent, run)) = lineage {
                    ant3_storage::repositories::workshop::participation::insert_lineage(
                        tx, workshop, &id, agent, run,
                    )?;
                }
                ant3_storage::repositories::workshop::participation::insert_participation(
                    tx,
                    workshop,
                    root.unwrap_or(&id),
                    &id,
                    device,
                    &serde_json::to_string(members)?,
                    &serde_json::to_string(input)?,
                    now() + 86_400_000,
                )?;
            }
            attachments.insert(tx, &id)?;
            let route = conversation::freeze_for_reply(tx, &id, &input.instructions, reply_to)?;
            if let Some((name, version)) = route {
                Self::provision_in_transaction(
                    tx,
                    &id,
                    &name,
                    &version,
                    "operator_directed_follow_up",
                )?;
            }
            if automatic {
                ant3_storage::repositories::board_titles::insert_title_job(
                    tx,
                    &id,
                    &publication.title,
                )?;
            }
            receipt(tx, "publish", key, &fingerprint, task(tx, &id)?)
        })
    }
    pub fn continue_board_task(
        &self,
        id: &str,
        input: &PublishInput,
        key: &str,
        files: &[AttachmentInput],
        reply_to: Option<&str>,
    ) -> PResult<Value> {
        key_valid(key)?;
        let mut request = input.clone();
        if request.uses_automatic_title() {
            request.title = request.automatic_title(None);
        }
        request.validate()?;
        let fingerprint =
            serde_json::to_string(&(id, reply_to, attachments::fingerprint(input, files)?))?;
        if reply_to.is_none() {
            let previous = self.board_task(id)?;
            let context = self.database().schedule_context(
                id,
                Some(id),
                ant3_core::limits::CONVERSATION_RECENT_TURNS,
                ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
            )?;
            let attachments = files.iter().map(|file| {
                ant3_storage::repositories::board_publish::InlineAttachment {
                    name: &file.name,
                    media_type: &file.media_type,
                    content: &file.content,
                }
            }).collect::<Vec<_>>();
            return self.database().continue_board_task(
                ant3_storage::repositories::board_continuation::ContinueBoardTaskCommand {
                    key,
                    fingerprint: &fingerprint,
                    task: id,
                    title: &request.title,
                    instructions: &input.instructions,
                    acceptance: &input.acceptance,
                    context: context.as_deref(),
                    previous: &previous,
                    attachments: &attachments,
                    max_attachments: MAX_ATTACHMENTS,
                    max_attachment_bytes: MAX_ATTACHMENT_BYTES,
                    at: now(),
                    max_active_roots: ant3_core::limits::BOARD_ACTIVE_ROOTS,
                    recent_reviews: ant3_core::limits::BOARD_RECENT_REVIEWS,
                    notes_limit: ant3_core::limits::BOARD_NOTES_PER_ROOT,
                },
            );
        }
        self.board_transaction(|tx| {
            if let Some(value) = replay(tx, "publish", key, &fingerprint)? { return Ok(value); }
            ant3_storage::repositories::plugin_state::require_enabled(tx)?;
            let previous = task(tx, id)?;
            if previous["root_id"] != id || !matches!(previous["state"].as_str(),
                Some("completed" | "failed" | "cancelled" | "interrupted" | "blocked"))
            {
                return Err(fault(409, "board_task_not_finished"));
            }
            if active_root_count(tx)? >= ant3_core::limits::BOARD_ACTIVE_ROOTS {
                return Err(fault(409, "board_root_limit"));
            }
            let reference = format!("[原任务时间线](ant3-task:{id})\n\n{}", input.instructions);
            let route = conversation::freeze_for_reply(tx, id, &reference, reply_to)?;
            attachments::insert(tx, id, files)?;
            let started = now();
            // A late title from the previous turn must not rename this one.
            ant3_storage::repositories::board_titles::delete_title_job(tx, id)?;
            ant3_storage::repositories::board::reset_for_continuation(
                tx, id, &request.title, &input.instructions, &input.acceptance, started,
            )?;
            // Broadcasts belong to the turn in which they were posted, even if
            // cancellation prevented the previous worker from applying them.
            let previous_input_seq = ant3_storage::repositories::board::previous_input_seq(tx, id)?;
            event(tx, "task.input_received", id, json!({
                "mode":"continuation", "text":input.instructions,
                "previous_input_seq":previous_input_seq,
                "previous_title":previous["title"],
                "previous_request":previous["instructions"], "previous_created_at":previous["created_at"],
                "previous_output":previous["result"]["output"], "previous_run_id":previous["run_id"],
                "previous_summary":previous["result"]["summary"], "previous_is_document":previous["result"]["is_document"],
                "previous_review":previous["review_state"], "previous_finished_at":previous["finished_at"],
                "attachment_start":previous["attachments"].as_array().map_or(0, Vec::len),
                "attachment_count":files.len()
            }))?;
            if let Some((name, version)) = route {
                let agent = ant3_storage::repositories::resource_ids::resolve(
                    tx,
                    ant3_storage::repositories::resource_ids::ResourceKind::Instance,
                    reply_to.unwrap_or_default(),
                )?
                .ok_or_else(|| fault(409, "board_member_unavailable"))?;
                Self::recall_member(tx,id,&agent,&name,&version)?;
            }
            receipt(tx, "publish", key, &fingerprint, task(tx, id)?)
        })
    }

    pub fn board_task(&self, id: &str) -> PResult<Value> {
        task_from_storage(self, self.database().board_task_view(
            id,
            ant3_core::limits::BOARD_RECENT_REVIEWS,
            ant3_core::limits::BOARD_NOTES_PER_ROOT,
        )?)
    }
    /// Page completed tasks independently of the bounded active board.
    pub fn completed_work(&self, before: Option<i64>) -> PResult<Value> {
        let rows = self.database().completed_task_rows(before)?;
        let next_before = rows.get(50).map(|_| rows[49].0);
        let items = rows
            .iter()
            .take(50)
            .map(|(_, id)| {
                let task = self.board_task(id)?;
                Ok(json!({
                    "id": task["id"], "root_id": task["root_id"], "title": task["title"],
                    "preset_name": task["preset_name"], "review_state": task["review_state"],
                    "reuse_count": task["reuse_count"], "finished_at": task["finished_at"],
                    "audit_state": task["audits"].as_array().and_then(|audits| audits.last()).map(|audit| &audit["state"]),
                }))
            })
            .collect::<PResult<Vec<_>>>()?;
        Ok(json!({"items": items, "next_before": next_before}))
    }

    pub fn board_snapshot(&self) -> PResult<Value> {
        let roots = self
            .database()
            .snapshot_root_ids(ant3_core::limits::BOARD_SNAPSHOT_ROOTS)?;
        let mut tasks = vec![];
        let mut agents = vec![];
        for root in &roots {
            for id in self.database().board_task_ids(Some(root))? {
                tasks.push(preview(self.board_task(&id)?));
            }
            agents.extend(self.database().root_agents(root)?);
        }
        let count = self.database().board_root_count()?;
        Ok(json!({"tasks":tasks,"agents":agents,"root_limit":ant3_core::limits::BOARD_SNAPSHOT_ROOTS,"roots_total":count,"roots_included":roots.len(),"history_truncated":count>roots.len()}))
    }
    pub fn board_pending(&self) -> PResult<Vec<Value>> {
        self.routing_pending(true)
    }
    pub(crate) fn routing_pending(&self, include_collaborative: bool) -> PResult<Vec<Value>> {
        let settings = self.settings_config()?;
        let candidates = self.database().routing_candidates(include_collaborative)?;
        let entries = candidates
            .into_iter()
            .filter(|candidate| {
                candidate.available_energy > 0
                    && candidate.cooled_at.is_none_or(|at| at <= now())
            })
            .map(|candidate| {
                let strength = candidate
                    .trace_updated_at
                    .map(|updated_at| {
                        ant3_core::algorithms::traces::effective_strength_with(
                            candidate.trace_strength,
                            updated_at,
                            now(),
                            settings.traces.half_life_ms(),
                        )
                    })
                    .unwrap_or(0.0);
                (
                    candidate.id,
                    ant3_core::algorithms::division::stimulus(strength, candidate.crowd),
                    candidate.created_at,
                )
            })
            .collect::<Vec<_>>();
        let order = ant3_core::algorithms::traces::offer_order(
            &entries,
            settings.traces.exploration,
            now() as u64,
        );
        order
            .iter()
            .map(|id| self.board_task(id))
            .collect()
    }
    pub fn update_board_progress(&self, run: &str, message: &str, key: &str) -> PResult<Value> {
        key_valid(key)?;
        if message.trim().is_empty() || message.len() > ant3_core::limits::TASK_PROGRESS_BYTES {
            return Err(fault(400, "invalid_board_progress"));
        }
        let fingerprint = json!({"message":message}).to_string();
        let command_scope = format!("progress:{run}");
        self.database().board_progress_command(
            ant3_storage::repositories::board_workshop::BoardProgressCommand {
                run,
                message,
                scope: &command_scope,
                key,
                fingerprint: &fingerprint,
                max_progress_bytes: ant3_core::limits::TASK_PROGRESS_BYTES,
                at: now(),
            },
        )
    }
    pub fn review_board_task(&self, id: &str, input: &ReviewInput, key: &str) -> PResult<Value> {
        input.validate()?;
        key_valid(key)?;
        let command_scope = format!("review:{id}");
        let fingerprint = serde_json::to_string(input)?;
        let t = self.board_task(id)?;
        let ant3_core::scheduling::board::ReviewPlan {
            accepting,
            withdrawing_rejection,
            result,
            decision,
        } = ant3_core::scheduling::board::review(&t, input)?;
        let at = now();
        let trace = if accepting
            && t["collaboration"] == true
            && !self.database().trace_credited(&input.run_id)?
        {
            let settings = self.settings_config()?.traces;
            let current = self.database().trace_view(id, id)?;
            let base = current
                .map(|(_, strength, _, _, updated_at)| {
                    ant3_core::algorithms::traces::effective_strength_with(
                        strength,
                        updated_at,
                        at,
                        settings.half_life_ms(),
                    )
                })
                .unwrap_or(0.0);
            Some(ant3_storage::repositories::reviews::TraceCredit {
                root: id,
                key: id,
                kind: ant3_core::algorithms::traces::RESULT_TRACE_KIND,
                amount: ant3_core::algorithms::traces::TRACE_ACCEPTED_AMOUNT,
                reason: "accepted",
                source_run: &input.run_id,
                strength: ant3_core::algorithms::traces::reinforce_with(
                    base,
                    ant3_core::algorithms::traces::TRACE_ACCEPTED_AMOUNT,
                    settings.max_strength,
                ),
            })
        } else {
            None
        };
        let rework = if accepting {
            None
        } else {
            let expected_chain = self.database().task_rework_state(id)?;
            let next_chain = expected_chain + 1;
            Some(ant3_storage::repositories::reviews::Rework {
                task: id,
                expected_chain,
                next_chain,
                not_before: at
                    + ant3_core::algorithms::division::rework_cooldown_ms(next_chain),
                limit: ant3_core::algorithms::division::REWORK_CHAIN_LIMIT,
            })
        };
        self.database().apply_board_review(
            ant3_storage::repositories::reviews::BoardReviewCommand {
                task: id,
                run: &input.run_id,
                decision,
                feedback: &input.feedback,
                result,
                author: "operator",
                accepting,
                withdrawing_rejection,
                collaboration: t["collaboration"] == true,
                trace,
                rework,
                expected_state: t["state"].as_str().unwrap_or_default(),
                expected_run: t["run_id"].as_str(),
                expected_result: &t["result"],
                scope: &command_scope,
                key,
                fingerprint: &fingerprint,
                at,
            },
        )?;
        self.board_task(id)
    }
    pub fn board_run(&self, run: &str) -> PResult<Option<Value>> {
        self.database().board_run_scope(run)
    }

    /// Only look up an already approved URL. Never share a browser session,
    /// request credentials, or results from another task tree.
    pub fn peer_web_receipt(&self, run: &str, url: &str) -> PResult<Option<Value>> {
        let recent = self
            .database()
            .peer_web_receipt(run, url, now() - 900_000)?;
            let Some((at, content)) = recent else {
                return Ok(None);
            };
            let mut page: Value = serde_json::from_str(&content)?;
            if page["error"].is_string() {
                let age = now() - at;
                let retry_after = match (page["error"].as_str(), page["details"]["status"].as_i64())
                {
                    (Some("web_http_error"), Some(404 | 410)) => 900_000,
                    (Some("web_http_error"), Some(403 | 429)) => 60_000,
                    (Some("web_timeout" | "web_request_failed" | "web_dns_error"), _) => 10_000,
                    _ => 0,
                };
                if retry_after == 0 || age > retry_after {
                    return Ok(None);
                }
            } else if page["source"] != url
                || !page["digest"].is_string()
                || page["needs_render"] == true
                || page["truncated"] == true
                || page["source_truncated"] == true
                || page["text"].as_str().is_none_or(str::is_empty)
            {
                return Ok(None);
            }
            page["reused_at"] = json!(at);
            Ok(Some(page))
    }
    pub fn read_board(&self, run: &str) -> PResult<Value> {
        self.read_board_page(run, 0, ant3_core::limits::BOARD_TOOL_PAGE)
    }
    pub fn read_board_page(&self, run: &str, offset: usize, limit: usize) -> PResult<Value> {
        self.read_board_view(run, offset, limit, false)
    }
    /// Diagnostic profiles describe individual runs, including peers and old
    /// attempts. Only the runner can describe the current model's authority.
    pub fn agent_board_view(
        &self,
        run: &str,
        offset: usize,
        limit: usize,
        neighborhood: bool,
    ) -> PResult<Value> {
        let mut view = self.read_board_view(run, offset, limit, neighborhood)?;
        if let Some(target) = view["target_task"].as_object_mut() {
            target.remove("execution_profile");
        }
        for task in view["tasks"].as_array_mut().into_iter().flatten() {
            if let Some(fields) = task.as_object_mut() {
                fields.remove("execution_profile");
            }
        }
        Ok(view)
    }

    /// Neighborhood view: the Agent sees its target, claimed work, their
    /// ancestors and direct children — local perception for swarm emergence.
    /// `neighborhood=false` keeps the full root board (operator/control-plane
    /// checks and the explicit `scope:"all"` opt-out).
    pub fn read_board_view(
        &self,
        run: &str,
        offset: usize,
        limit: usize,
        neighborhood: bool,
    ) -> PResult<Value> {
        if limit == 0 || limit > ant3_core::limits::BOARD_TOOL_PAGE {
            return Err(fault(400, "invalid_board_page"));
        }
        let scope = self.database().active_board_scope(run)?;
        let root = scope["root_id"].as_str().unwrap_or_default();
        let ids = if neighborhood {
            let mut anchors = vec![scope["target_task_id"].as_str().unwrap_or_default().to_owned()];
            if let Some(claimed) = scope["claimed_task_id"].as_str() {
                anchors.push(claimed.to_owned());
            }
            let mut visible = std::collections::BTreeSet::new();
            for anchor in anchors {
                let mut cursor = Some(anchor.clone());
                while let Some(id) = cursor {
                    if !visible.insert(id.clone()) {
                        break;
                    }
                    cursor = self.board_task(&id)?["parent_id"].as_str().map(str::to_owned);
                }
                visible.extend(self.database().direct_children_since(&anchor)?);
            }
            self.database()
                .board_task_ids(Some(root))?
                .into_iter()
                .filter(|id| visible.contains(id))
                .collect::<Vec<_>>()
        } else {
            self.database().board_task_ids(Some(root))?
        };
        let tasks = ids
            .iter()
            .skip(offset)
            .take(limit)
            .map(|id| {
                let mut task = self.board_task(id)?;
                task.as_object_mut().unwrap().remove("workshop");
                Ok(preview(task))
            })
            .collect::<PResult<Vec<_>>>()?;
        let next = offset.saturating_add(tasks.len());
        let target = preview(self.board_task(scope["target_task_id"].as_str().unwrap_or_default())?);
        let settings = self.settings_config()?;
        let mut field = self.database().board_trace_entries(root)?;
        let at = now();
        for trace in &mut field {
            let strength = trace["strength"].as_f64().unwrap_or_default();
            let updated = trace["updated_at"].as_i64().unwrap_or_default();
            trace["strength"] = json!(ant3_core::algorithms::traces::effective_strength_with(
                strength, updated, at, settings.traces.half_life_ms(),
            ));
        }
        field.sort_by(|a, b| {
            b["strength"]
                .as_f64()
                .unwrap_or_default()
                .total_cmp(&a["strength"].as_f64().unwrap_or_default())
        });
        let threshold = settings.traces.perception_threshold;
        let signals: Vec<_> = field
            .iter()
            .take_while(|trail| trail["strength"].as_f64().unwrap_or_default() >= threshold)
            .take(4)
            .map(|trail| json!({"key":trail["key"],"kind":trail["kind"],"strength":trail["strength"]}))
            .collect();
        let available = self.database().energy_available(root)?;
        let (average, pending) = self.database().split_usage(root)?;
        let budget = ant3_core::scheduling::board::split_budget(
            available,
            average,
            pending,
            target["depth"].as_i64().unwrap_or_default(),
            settings.energy.unknown_cost,
        );
        Ok(json!({"split_budget":budget,"signals":signals,"scope":scope,"target_task":target,"tasks":tasks,"total":ids.len(),"view":if neighborhood {"neighborhood"}else{"all"},"next_offset":if next<ids.len(){Some(next)}else{None},"max_tasks":Value::Null,"max_split_children":ant3_core::limits::BOARD_SPLIT_CHILDREN,"max_depth":ant3_core::limits::BOARD_SPLIT_DEPTH}))
    }
    pub fn read_board_result(
        &self,
        run: &str,
        id: &str,
        offset: usize,
        limit: usize,
    ) -> PResult<Value> {
        self.result_page(run, id, offset, limit, true)
    }
    pub(crate) fn result_page(
        &self,
        run: &str,
        id: &str,
        offset: usize,
        limit: usize,
        full_report: bool,
    ) -> PResult<Value> {
        if limit == 0 || limit > ant3_core::limits::BOARD_RESULT_PAGE_CHARS {
            return Err(fault(400, "invalid_board_result_page"));
        }
        let scope = self.database().active_board_scope(run)?;
        let task = self.board_task(id)?;
        if task["root_id"] != scope["root_id"] {
            return Err(fault(403, "board_task_outside_scope"));
        }
        if task["result"].is_null() && (task["previous_result"].is_null() || !full_report) {
            return Ok(json!({"task_id":id,"ready":false,"state":task["state"],"error":task["error"],
                "progress":task["progress"],"next_offset":null,
                "hint":"No current answer. Do not poll. Use workshop updates, continue independent work or yield a checkpoint."}));
        }
        let previous = task["result"].is_null() && !task["previous_result"].is_null();
        let report = if previous {
            &task["previous_result"]
        } else {
            &task["result"]
        };
        let full = if full_report || report.is_null() {
            report.to_string()
        } else {
            handoff::compact(report).to_string()
        };
        let total = full.chars().count();
        let content: String = full.chars().skip(offset).take(limit).collect();
        let next = offset.saturating_add(content.chars().count());
        let author = if previous {
            task["previous_run_id"].as_str()
        } else {
            task["run_id"].as_str()
        };
        let has_result = !task["result"].is_null() || !task["previous_result"].is_null();
        if has_result && author.is_some_and(|author| author != run) {
            let root = scope["root_id"].as_str().unwrap_or_default();
            let settings = self.settings_config()?.traces;
            let at = now();
            let current = self.database().trace_view(root, id)?;
            let base = current
                .map(|(_, strength, _, _, updated_at)| {
                    ant3_core::algorithms::traces::effective_strength_with(
                        strength,
                        updated_at,
                        at,
                        settings.half_life_ms(),
                    )
                })
                .unwrap_or_default();
            self.database().deposit_trace_reuse(
                ant3_storage::repositories::traces::TraceReuseCommand {
                    root,
                    key: id,
                    run,
                    kind: ant3_core::algorithms::traces::RESULT_TRACE_KIND,
                    amount: ant3_core::algorithms::traces::TRACE_REUSE_AMOUNT,
                    strength: ant3_core::algorithms::traces::reinforce_with(
                        base,
                        ant3_core::algorithms::traces::TRACE_REUSE_AMOUNT,
                        settings.max_strength,
                    ),
                    at,
                },
            )?;
        }
        Ok(json!({"task_id":id,"ready":true,"run_id":if previous {&task["previous_run_id"]}else{&task["run_id"]},"previous_result":previous,"format":"json","content":content,"offset":offset,"total_characters":total,"next_offset":if next<total{Some(next)}else{None}}))
    }
    /// Only switch a clarification-only run. Its workspace and approvals cannot be inherited.
    pub fn transfer_answered_lookup(
        &self,
        run: &str,
        models: &crate::models::Models,
    ) -> PResult<bool> {
        if self.workspace_root().is_err() {
            return Ok(false);
        }
        let (name, version) = AntKind::Worker.preset();
        let Some(body) = self.database().active_definition(name, version)? else {
            return Ok(false);
        };
        let snapshot = crate::presets::instantiate_configured_storage(
            self,
            serde_json::from_str(&body)?,
            &Default::default(),
        )?;
        let config = ant3_plugin_api::execution::Configuration::from_snapshot(&snapshot)?;
        let preset = crate::presets::runtime_preset(&snapshot)?;
        if config.agent_only
            || self
                .configured_preset_provider(&config, models, &preset)
                .is_err()
        {
            return Ok(false);
        }
        let scope = self.database().active_board_scope(run)?;
        let Some(id) = scope["claimed_task_id"].as_str() else {
            return Ok(false);
        };
        let task = self.board_task(id)?;
        if task["run_id"] != run
            || task["state"] != "running"
            || task["collaboration"] != true
            || !task["parent_id"].is_null()
            || !task["result"].is_null()
            || AntKind::from_preset(
                scope["preset_name"].as_str().unwrap_or_default(),
                scope["preset_version"].as_str().unwrap_or_default(),
            ) != Some(AntKind::Queen)
        {
            return Ok(false);
        }
        if self.database().board_clarification_answer(run, id)?.is_none()
            || !requires_public_lookup(&task)
        {
            return Ok(false);
        }
        let permissions = self.settings_config()?.ant_permissions;
        let source_instance = scope["instance_id"]
            .as_str()
            .ok_or_else(|| fault(500, "invalid_board_scope"))?;
        let source_snapshot = self.database().instance_snapshot(source_instance)?;
        let source = ant3_plugin_api::execution::Configuration::from_snapshot(
            &serde_json::from_str(&source_snapshot)?,
        )?;
        if source.allows_tool(true, permissions.queen, "web_fetch")
            || !config.allows_tool(false, permissions.worker, "web_fetch")
        {
            return Ok(false);
        }
        let prompt = self.execution_prompt(&task)?;
        let target_snapshot = snapshot.to_string();
        self.database().transfer_answered_lookup(
            ant3_storage::repositories::board_transfer::TransferAnsweredLookupCommand {
                source_run: run,
                task: id,
                source_instance,
                expected_source_snapshot: &source_snapshot,
                preset_name: name,
                preset_version: version,
                target_snapshot: &target_snapshot,
                prompt: &prompt,
                reason: "Public lookup required after clarification",
                max_workers: crate::limits::WORKERS,
                max_instances: crate::limits::INSTANCES,
                at: now(),
            },
        )?;
        Ok(true)
    }

    pub fn provision_board_task(
        &self,
        task_id: &str,
        name: &str,
        version: &str,
        reason: &str,
    ) -> PResult<Value> {
        if !valid_name(name)
            || !valid_name(version)
            || reason.len() > ant3_core::limits::ROUTING_REASON_BYTES
        {
            return Err(fault(400, "invalid_board_route"));
        }
        let task = self.board_task(task_id)?;
        ant3_core::scheduling::board::routable(&task)?;
        let settings = self.settings_config()?;
        let template = self
            .database()
            .active_definition(name, version)?
            .ok_or_else(|| fault(404, "preset_not_found"))?;
        let snapshot = crate::presets::instantiate_configured_storage(
            self,
            serde_json::from_str(&template)?,
            &serde_json::Map::new(),
        )?;
        let kind = AntKind::from_preset(name, version);
        if task["required_tools"].is_array() {
            let config = ant3_plugin_api::execution::Configuration::from_snapshot(&snapshot)?;
            let permissions = settings.effective_permissions_from_storage(
                self.database(),
                kind.unwrap_or(AntKind::Worker),
            )?;
            let required = task["required_tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if config.agent_only
                || !required
                    .iter()
                    .all(|tool| config.allows_tool(kind == Some(AntKind::Queen), permissions, tool))
            {
                return Err(fault(403, "board_capability_mismatch"));
            }
        }
        let prompt = self.execution_prompt(&task)?;
        let snapshot = snapshot.to_string();
        self.database().provision_board_task(
            ant3_storage::repositories::board_provision::ProvisionBoardTaskCommand {
                task: task_id,
                expected_created_at: task["created_at"].as_i64().unwrap_or_default(),
                preset_name: name,
                preset_version: version,
                reason,
                snapshot: &snapshot,
                prompt: &prompt,
                max_workers: crate::limits::WORKERS,
                max_instances: crate::limits::INSTANCES,
                at: now(),
            },
        )
    }

    // A direct reply to a finished task reuses the identity, session and workspace.
    // Do not re-enable an expired instance or steal a member from a live run.
    fn recall_member(
        tx: &Transaction<'_>,
        id: &str,
        agent: &str,
        name: &str,
        version: &str,
    ) -> PResult<()> {
        let capacity = board_read_models::active_member_total(tx)? < crate::limits::WORKERS;
        if !capacity || crate::fleets::quota_used(tx)? >= crate::limits::INSTANCES {
            return Err(fault(409, "board_worker_capacity"));
        }
        let template =
            ant3_storage::repositories::presets::active_definition_tx(tx, name, version)?
                .ok_or_else(|| fault(409, "board_member_unavailable"))?;
        let snapshot = crate::presets::instantiate_configured(
            tx,
            serde_json::from_str(&template)?,
            &serde_json::Map::new(),
        )?;
        if !board_read_models::recall_instance(tx, agent, &snapshot.to_string(), now())? {
            return Err(fault(409, "board_member_unavailable"));
        }
        let run = new_id();
        let prompt = Self::prompt_in_transaction(tx, &task(tx, id)?)?;
        ant3_storage::repositories::direct::insert_run_tx(tx, &run, agent, &prompt, now())?;
        if !board_read_models::recall_member(tx, agent, id, id, &run, now())? {
            return Err(fault(409, "board_member_unavailable"));
        }
        crate::energy::reserve(tx, id, &run)?;
        board_read_models::set_operator_follow_up_route(tx, id, name, version)?;
        event(
            tx,
            "board.member_recalled",
            id,
            json!({"instance_id":agent,"run_id":run}),
        )?;
        Ok(())
    }

    fn provision_in_transaction(
        tx: &Transaction<'_>,
        task_id: &str,
        name: &str,
        version: &str,
        reason: &str,
    ) -> PResult<Value> {
        ant3_storage::repositories::plugin_state::require_enabled(tx)?;
        if !valid_name(name)
            || !valid_name(version)
            || reason.len() > ant3_core::limits::ROUTING_REASON_BYTES
        {
            return Err(fault(400, "invalid_board_route"));
        }
        let t = task(tx, task_id)?;
        ant3_core::scheduling::board::routable(&t)?;
        ant3_storage::repositories::lifecycle::reconcile_tx(tx, now())?;
        let active = board_read_models::active_member_total(tx)?;
        if active >= crate::limits::WORKERS {
            return Err(fault(409, "board_worker_capacity"));
        }
        if crate::fleets::quota_used(tx)? >= crate::limits::INSTANCES {
            return Err(fault(409, "instance_quota_exceeded"));
        }
        let template =
            ant3_storage::repositories::presets::active_definition_tx(tx, name, version)?
                .ok_or_else(|| fault(404, "preset_not_found"))?;
        let snapshot = crate::presets::instantiate_configured(
            tx,
            serde_json::from_str(&template)?,
            &serde_json::Map::new(),
        )?;
        if t["required_tools"].is_array()
            && !capable(
                tx,
                &Settings::load(tx)?,
                AntKind::from_preset(name, version),
                &snapshot,
                &board_read_models::task_tools(tx, task_id)?,
            )?
        {
            return Err(fault(403, "board_capability_mismatch"));
        }
        let fleet = new_id();
        let agent = new_id();
        let run = new_id();
        let snapshot = snapshot.to_string();
        ant3_storage::repositories::fleets::insert_active_fleet(
            tx,
            ant3_storage::repositories::fleets::FleetInsert {
                id: &fleet,
                name,
                version,
                snapshot: &snapshot,
                mode: "finite",
                desired: 1,
                ttl: None,
                at: now(),
            },
        )?;
        ant3_storage::repositories::fleets::insert_busy_instance(
            tx,
            &agent,
            &fleet,
            name,
            version,
            &snapshot,
            now(),
        )?;
        ant3_storage::repositories::fleets::insert_fulfilled_slot(tx, &fleet, 0, &agent)?;
        let input = Self::prompt_in_transaction(tx, &t)?;
        ant3_storage::repositories::direct::insert_run_tx(tx, &run, &agent, &input, now())?;
        invite_member(tx, &agent, t["root_id"].as_str().unwrap(), task_id, &run)?;
        crate::energy::reserve(tx, t["root_id"].as_str().unwrap(), &run)?;
        board_read_models::set_route(tx, task_id, name, version, reason)?;
        event(
            tx,
            "instance.created",
            &agent,
            json!({"fleet_id":fleet,"board_root_id":t["root_id"]}),
        )?;
        event(
            tx,
            "board.task_routed",
            task_id,
            json!({"preset_name":name,"preset_version":version,"reason":reason,"instance_id":agent,"run_id":run}),
        )?;
        event(
            tx,
            "run.queued",
            &run,
            json!({"instance_id":agent,"board_task_id":task_id}),
        )?;
        Ok(
            json!({"task_id":task_id,"instance_id":agent,"run_id":run,"fleet_id":fleet,"state":"awaiting_claim"}),
        )
    }
    pub fn claim_board_task(&self, run: &str, task_id: &str) -> PResult<Value> {
        let scope = self.database().active_board_scope(run)?;
        if ant3_core::scheduling::board::existing_claim(&scope, task_id)? {
            return self.board_task(task_id).map(preview);
        }
        let task = self.board_task(task_id)?;
        ant3_core::scheduling::board::validate_claim(&scope, &task)?;
        if task["required_tools"].is_array() {
            let raw = self.database().instance_snapshot(
                scope["instance_id"].as_str().unwrap_or_default(),
            )?;
            let kind = AntKind::from_preset(
                scope["preset_name"].as_str().unwrap_or_default(),
                scope["preset_version"].as_str().unwrap_or_default(),
            );
            let settings = self.settings_config()?;
            let config = ant3_plugin_api::execution::Configuration::from_snapshot(
                &serde_json::from_str(&raw)?,
            )?;
            let permissions = settings.effective_permissions_from_storage(
                self.database(),
                kind.unwrap_or(AntKind::Worker),
            )?;
            let required = task["required_tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if config.agent_only
                || !required
                    .iter()
                    .all(|tool| config.allows_tool(kind == Some(AntKind::Queen), permissions, tool))
            {
                return Err(fault(403, "board_capability_mismatch"));
            }
        }
        let self_selected = ant3_core::scheduling::board::self_selected(&task, run);
        self.database().claim_board_task(
            ant3_storage::repositories::claims::ClaimBoardTaskCommand {
                task: task_id,
                run,
                instance: scope["instance_id"].as_str().unwrap_or_default(),
                self_selected,
                at: now(),
            },
        )?;
        self.board_task(task_id).map(preview)
    }
    pub fn split_board_task(&self, run: &str, input: &SplitInput, key: &str) -> PResult<Value> {
        self.split_board_task_with_portability(run, input, key, &[])
    }

    pub fn split_board_task_with_portability(
        &self,
        run: &str,
        input: &SplitInput,
        key: &str,
        portable: &[usize],
    ) -> PResult<Value> {
        self.split_with_sources(run, input, key, portable, &[], &[])
    }

    /// Each contribution observes its own environment. The planner cannot
    /// provide an executable command, grant a capability, or choose an ant.
    pub fn split_runtime_observations(
        &self,
        run: &str,
        fields: &[String],
        sources: &[String],
    ) -> PResult<Value> {
        let facts = ant3_plugin_api::runtime::runtime_sample();
        if fields.is_empty()
            || fields.iter().any(|k| facts.get(k).is_none())
            || sources.is_empty()
            || sources.len() > ant3_core::limits::BOARD_SPLIT_CHILDREN
        {
            return Err(fault(400, "invalid_runtime_observations"));
        }
        let mut sources = sources.to_vec();
        sources.sort();
        sources.dedup();
        let fields = fields.join(", ");
        let tasks = sources
            .iter()
            .enumerate()
            .map(|(n, _)| PublishInput {
                title: format!("独立观测 {} · {fields}", n + 1),
                instructions: format!(
                    "Report the following fields from your own runtime sample in JSON: {fields}."
                ),
                acceptance:
                    "Preserve the observed values and units. Report missing evidence explicitly."
                        .into(),
                verification: None,
                energy_budget: None,
            })
            .collect();
        let portable = (0..sources.len()).collect::<Vec<_>>();
        let bound = sources.into_iter().enumerate().collect::<Vec<_>>();
        self.split_with_sources(
            run,
            &SplitInput { tasks },
            "runtime-observations",
            &portable,
            &bound,
            &[],
        )
    }

    pub fn split_contributions(
        &self,
        run: &str,
        input: &SplitInput,
        requirements: &[(usize, Vec<String>)],
    ) -> PResult<Value> {
        let portable = (0..input.tasks.len()).collect::<Vec<_>>();
        self.split_with_sources(run, input, "peer-analysis", &portable, &[], requirements)
    }

    pub(crate) fn split_with_sources(
        &self,
        run: &str,
        input: &SplitInput,
        key: &str,
        portable: &[usize],
        sources: &[(usize, String)],
        requirements: &[(usize, Vec<String>)],
    ) -> PResult<Value> {
        key_valid(key)?;
        ant3_core::scheduling::board::validate_split(input, portable, sources, requirements)?;
        let scope = self.database().active_board_scope(run)?;
        if self
            .database()
            .board_task_base(scope["root_id"].as_str().unwrap_or_default())?
            .is_some_and(|task| task["collaboration"] == false)
        {
            return Err(fault(409, "split_requires_collaboration"));
        }
        let portable_set: std::collections::BTreeSet<_> = portable.iter().copied().collect();
        let fingerprint = if !requirements.is_empty() {
            json!({"tasks":input.tasks,"portable":portable_set,"sources":sources,"requirements":requirements}).to_string()
        } else if !sources.is_empty() {
            json!({"tasks":input.tasks,"portable":portable_set,"sources":sources}).to_string()
        } else if portable_set.is_empty() {
            serde_json::to_string(input)?
        } else {
            json!({"tasks":input.tasks,"portable":portable_set}).to_string()
        };
        let parent = scope["claimed_task_id"]
            .as_str()
            .ok_or_else(|| fault(409, "board_claim_required"))?;
        let parent_task = self.board_task(parent)?;
        let depth = ant3_core::scheduling::board::split_depth(&parent_task, run)?;
        if self.database().split_exists(parent, parent_task["created_at"].as_i64().unwrap_or_default())? {
            return Err(fault(409, "board_task_already_split"));
        }
        if !sources.is_empty()
            && self
                .database()
                .attachment_exists(scope["root_id"].as_str().unwrap_or_default())?
        {
            return Err(fault(409, "source_requires_unattached_root"));
        }
        let local_source = if sources.is_empty() {
            None
        } else {
            let device = self.database().workshop_local_device()?;
            if let Some(device) = &device
                && sources.iter().any(|(_, id)| id == device)
            {
                return Err(fault(409, "invalid_runtime_observations"));
            }
            device
        };
        let children = input
            .tasks
            .iter()
            .enumerate()
            .map(|(index, child)| ant3_storage::repositories::splits::SplitChild {
                id: new_id(),
                title: child.title.clone(),
                instructions: child.instructions.clone(),
                acceptance: child.acceptance.clone(),
                required_tools: requirements
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map(|(_, required)| required.clone()),
                portable: portable_set.contains(&index),
                source: sources
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map(|(_, source)| source.clone()),
            })
            .collect();
        self.database().split_board_task(
            ant3_storage::repositories::splits::SplitBoardTaskCommand {
                parent: parent.to_owned(),
                root: scope["root_id"].as_str().unwrap_or_default().to_owned(),
                source_run: run.to_owned(),
                depth: depth + 1,
                children,
                scope: run.to_owned(),
                key: key.to_owned(),
                fingerprint,
                local_source,
                at: now(),
            },
        )
    }
    pub fn cancel_board_task(&self, id: &str) -> PResult<Value> {
        self.database()
            .board_task_base(id)?
            .ok_or_else(|| fault(404, "board_task_not_found"))?;
        let unknown_cost = self.settings_config()?.energy.unknown_cost;
        self.database()
            .cancel_board_branch(id, "operator_cancelled", now(), unknown_cost)?;
        self.board_task(id)
    }
    pub fn reconcile_board(&self) -> PResult<()> {
        self.reconcile_board_with_soldier(false)
    }
    pub fn reconcile_board_with_soldier(&self, soldier_available: bool) -> PResult<()> {
        self.reconcile_with_policy(soldier_available.then_some(crate::audit::Reviewers {
            soldier: true,
            worker: false,
        }))
    }
    pub fn reconcile_board_with_reviewers(
        &self,
        reviewers: crate::audit::Reviewers,
    ) -> PResult<()> {
        self.reconcile_with_policy(Some(reviewers))
    }
    fn reconcile_with_policy(&self, reviewers: Option<crate::audit::Reviewers>) -> PResult<()> {
        let self_select = self.board_transaction(|tx| {
            let activity=ant3_storage::repositories::plugin_state::activity(tx,now())?;
            if !activity.enabled && activity.executions==0 { return Ok(false); }
            let rows = board_read_models::unprocessed_members(tx)?;
            for member in rows {
                let run = member.run;
                let agent = member.instance;
                let target = member.task;
                let claimed = member.claimed;
                let state = member.state;
                let report = member.report;
                let preset_name = member.preset_name;
                let preset_version = member.preset_version;
                // Model requests own their retry budget. A new Run would reset it
                // and could replay tools that have already changed the workspace.
                let report_value = report.as_deref().and_then(|body|serde_json::from_str::<Value>(body).ok());
                let disposition = self.core_orchestrator(&run)?.settle_run(&state, report_value.as_ref());
                if let Some(claimed)=&claimed {
                    let t=task(tx,claimed)?;
                    if t["state"]=="running"&&t["run_id"]==run {
                        persistence::set_result(tx,claimed,report.as_deref())?;
                        if state=="completed" {
                            let cost=ant3_storage::repositories::energy::settled_cost(tx, &run)?;
                            // Bill energy immediately. Audited deliveries earn credit only at settlement.
                            let mut awaiting_review=false;
                            if t["collaboration"] == true {
                                let root = t["root_id"].as_str().unwrap();
                                crate::traces::deposit(tx, root, claimed, ant3_core::algorithms::traces::RESULT_TRACE_KIND, ant3_core::algorithms::traces::TRACE_COMPLETION_AMOUNT, "completion", Some(&run))?;
                                // Amplify the trails signposted by this successful Run.
                                let keys = ant3_storage::repositories::traces::agent_keys(tx, &run)?;
                                for key in keys {
                                    crate::traces::deposit_recruitment_once(tx, root, &key, &run)?;
                                }
                            }
                            let staged=persistence::staged_count(tx,&run)?;
                            if staged>0 {
                                let activated=persistence::activate_children(tx,claimed,&run)?;
                                event(tx,"board.children_activated",claimed,json!({"source_run_id":run,"count":activated}))?;
                            } else if t["parent_id"].is_null() && workshop::park(tx,claimed,&run)? {
                                // Re-offer on new evidence or a single terminal contribution.
                            } else {
                                if t["parent_id"].is_null() && let Some(report)=report_value.as_ref() {
                                    let (artifacts,children)=persistence::delivery_facts(tx,claimed,&run)?;
                                    if let Some(kind)=ant3_core::scheduling::settlement::completion_kind(&t,report,artifacts,children) {
                                        persistence::set_completion_kind(tx,claimed,kind)?;
                                    }
                                }
                                settle(tx,claimed,"completed",None)?;
                                if let Some(parent) = t["parent_id"].as_str() {
                                    let title = t["title"].as_str().unwrap_or_default();
                                    let answer=report.as_deref().and_then(|s|serde_json::from_str::<Value>(s).ok());
                                    let excerpt=answer.as_ref().and_then(|a|a["output"].as_str()).unwrap_or_default().chars().take(320).collect::<String>();
                                    let signal = json!({"task_id":claimed,"title":title,"excerpt":excerpt});
                                    ant3_storage::repositories::board_workshop::signal_tx(
                                        tx,
                                        t["root_id"].as_str().unwrap(),
                                        &run,
                                        "result",
                                        &signal,
                                        now(),
                                    )?;
                                    relay_progress(tx,parent,claimed,&format!("已收到「{title}」的结果。"))?;
                                }
                                crate::energy::refund(tx,t["root_id"].as_str().unwrap(),Some(&run),"complete_refund",Settings::load(tx)?.energy.complete_refund)?;
                                if t["parent_id"].is_null() && t["collaboration"] == true {
                                    let fresh=task(tx,claimed)?;
                                    if fresh["completion_kind"] != "reply" {
                                        awaiting_review=crate::audit::maybe_start(tx, &fresh, reviewers)?;
                                    }
                                }
                            }
                            crate::division::record_outcome(tx,&preset_name,&preset_version,
                                (!awaiting_review).then_some(true),cost.unwrap_or(Settings::load(tx)?.energy.unknown_cost))?;
                        } else {
                            let failed_state=disposition.state;
                            let session_failure=disposition.session_failure;
                            let error=disposition.error.as_str();
                            let root=t["root_id"].as_str().unwrap();
                            // Negative feedback: a definite failure penalizes the
                            // path. Outcome-unknown Runs are not definite failures.
                            let provider_unavailable=disposition.provider_unavailable;
                            if failed_state=="failed" && !session_failure {
                                let cost=ant3_storage::repositories::energy::settled_cost(tx, &run)?;
                                crate::division::record_outcome(tx,&preset_name,&preset_version,if provider_unavailable {None} else {Some(false)},cost.unwrap_or(Settings::load(tx)?.energy.unknown_cost))?;
                                if t["collaboration"] == true && !provider_unavailable {
                                    crate::traces::penalize_failure(tx,root,claimed,Some(&run))?;
                                }
                            }
                            // Individual-loss robustness: a definitely-failed task
                            // returns to the pool under a bounded retry budget;
                            // the swarm reroutes instead of blocking the root.
                            // Interrupted (outcome-unknown) Runs never auto-retry:
                            // the external effect is unproven and needs recovery.
                            if ant3_core::scheduling::settlement::retry_claimed(&disposition,&t) {
                                let attempts=persistence::requeue_failed(tx,claimed)?;
                                event(tx,"board.task_requeued",claimed,json!({"attempt":attempts,"previous_run_id":run,"reason":error}))?;
                            } else {
                                if root == claimed
                                    && ant3_storage::repositories::board_workshop::opportunities_active(
                                        tx,
                                        root,
                                        ant3_storage::repositories::board_workshop::cycle(tx, root)?,
                                    )?
                                {
                                    cancel_descendants(tx,root,"goal_owner_stopped")?;
                                }
                                if claimed!=root && t["workshop"]["mode"]=="swarm" {
                                    let signal = json!({"task_id":claimed,"error":error});
                                    ant3_storage::repositories::board_workshop::signal_tx(
                                        tx, root, &run, "unresolved", &signal, now(),
                                    )?;
                                }
                                settle(tx,claimed,if failed_state=="interrupted"{"failed"}else{failed_state},Some(error))?;
                            }
                            persistence::cancel_staged(tx,&run,now())?;
                        }
                    }
                }
                let target_task=task(tx,&target)?;
                let latest=persistence::latest_invitation(tx,&target,&run)?;
                use ant3_core::scheduling::settlement::InvitationAction;
                match ant3_core::scheduling::settlement::invitation_action(&disposition,&state,&target_task,latest,claimed.is_some()) {
                    InvitationAction::Ignore=>{},
                    InvitationAction::Release=>persistence::release_invitation(tx,&target)?,
                    InvitationAction::Fail(error)=>settle(tx,&target,"failed",Some(error))?,
                    InvitationAction::Retry=>{
                        let attempts=persistence::retry_invitation(tx,&target)?;
                        event(tx,"board.task_requeued",&target,json!({"attempt":attempts,"previous_run_id":run,"reason":"board_agent_did_not_claim"}))?;
                    }
                }
                ant3_storage::repositories::lifecycle::drain_tx(tx,&agent,false,now())?;
                persistence::finish_member(tx,&agent,&run)?;
            }
            // A deepest-first pass propagates a failed leaf through every waiting ancestor.
            let waiting=persistence::waiting_parents(tx)?;
            for parent in waiting {
                if workshop::wake(tx,&parent)? {continue;}
                let (count,done,failed)=persistence::child_counts(tx,&parent)?;
                use ant3_core::scheduling::settlement::ParentAction;
                match ant3_core::scheduling::settlement::parent_action(count,done,failed) {
                    ParentAction::Block => {
                    settle(tx,&parent,"blocked",Some("board_child_failed"))?;
                    cancel_descendants(tx,&parent,"board_ancestor_blocked")?;
                    }
                    ParentAction::Resume => {
                    persistence::resume_parent(tx,&parent)?;
                    event(tx,"board.continuation_ready",&parent,json!({"completed_children":done}))?;
                    }
                    ParentAction::Wait => {}
                }
            }
            crate::audit::reconcile(tx)?;
            ant3_storage::repositories::lifecycle::reconcile_tx(tx, now())?;
            Ok(activity.enabled)
        })?;
        if self_select {
            self.self_select_sweep(true)?;
        }
        Ok(())
    }
}
