//! Shared work is published before any Agent identity or Preset is selected.
pub(crate) mod attachments;
mod conversation;
pub(crate) mod demand;
pub(crate) use conversation::{delivered_to_database, user_turn};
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

use ant3_core::protocol::board::REQUIRED_TOOLS;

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

pub use ant3_core::protocol::execution::{requires_public_lookup, task_prompt};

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
        if reply_to.is_some() && reply_route.is_none() {
            return Err(fault(400, "invalid_reply_target"));
        }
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
        let reference = ant3_core::board::task_reference(&input.instructions).map(|(id, _)| id);
        let context = if let Some(route) = &reply_route {
            route.context.clone()
        } else if let Some(reference) = reference {
            self.database().schedule_context(
                &simple_id,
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
        self.database().publish_simple_board_task(
            ant3_storage::repositories::board_publish::PublishSimpleBoardTaskCommand {
                key,
                fingerprint: &fingerprint,
                id: &simple_id,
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
        )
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
        let previous = self.board_task(id)?;
            let mut context = self.database().schedule_context(
                id,
                Some(id),
                ant3_core::limits::CONVERSATION_RECENT_TURNS,
                ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
            )?;
            let route_storage = if let Some(instance) = reply_to {
                let (source, _) = ant3_core::board::task_reference(&input.instructions)
                    .ok_or_else(|| fault(400, "invalid_reply_target"))?;
                let instance = self
                    .database()
                    .resolve_resource(
                        ant3_storage::registry::resources::ResourceKind::Instance,
                        instance,
                    )?
                    .ok_or_else(|| fault(400, "invalid_reply_target"))?;
                let reply = self.database().reply_context(
                    id,
                    source,
                    &instance,
                    ant3_core::limits::CONVERSATION_RECENT_TURNS,
                    ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
                )?;
                context = reply.context;
                let body = self
                    .database()
                    .active_definition(&reply.preset_name, &reply.preset_version)?
                    .ok_or_else(|| fault(404, "preset_not_found"))?;
                let target = crate::presets::instantiate_configured_storage(
                    self,
                    serde_json::from_str(&body)?,
                    &serde_json::Map::new(),
                )?;
                let snapshot = target.to_string();
                let prompt = ant3_core::protocol::execution::task_prompt(&json!({
                    "instructions":request.instructions,
                    "acceptance":request.acceptance,
                    "result":Value::Null,
                    "previous_result":Value::Null,
                    "review_state":Value::Null,
                    "workshop":Value::Null
                }));
                Some((reply.preset_name, reply.preset_version, snapshot, prompt))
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
            let attachments = files.iter().map(|file| {
                ant3_storage::repositories::board_publish::InlineAttachment {
                    name: &file.name,
                    media_type: &file.media_type,
                    content: &file.content,
                }
            }).collect::<Vec<_>>();
        self.database().continue_board_task(
                ant3_storage::repositories::board_continuation::ContinueBoardTaskCommand {
                    key,
                    fingerprint: &fingerprint,
                    task: id,
                    title: &request.title,
                    instructions: &input.instructions,
                    acceptance: &input.acceptance,
                    context: context.as_deref(),
                    route,
                    previous: &previous,
                    attachments: &attachments,
                    max_attachments: MAX_ATTACHMENTS,
                    max_attachment_bytes: MAX_ATTACHMENT_BYTES,
                    at: now(),
                    max_active_roots: ant3_core::limits::BOARD_ACTIVE_ROOTS,
                    recent_reviews: ant3_core::limits::BOARD_RECENT_REVIEWS,
                    notes_limit: ant3_core::limits::BOARD_NOTES_PER_ROOT,
                },
        )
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

    fn reconcile_trace(
        &self,
        settings: &Settings,
        root: &str,
        key: &str,
        amount: f64,
        reason: &str,
        run: Option<&str>,
    ) -> PResult<ant3_storage::repositories::board_reconcile::BoardMutation> {
        let at = now();
        let base = self
            .database()
            .trace_view(root, key)?
            .map(|(_, value, _, _, updated_at)| {
                ant3_core::algorithms::traces::effective_strength_with(
                    value,
                    updated_at,
                    at,
                    settings.traces.half_life_ms(),
                )
            })
            .unwrap_or_default();
        let strength = if amount < 0.0 {
            ant3_core::algorithms::traces::penalize(base, -amount)
        } else {
            ant3_core::algorithms::traces::reinforce_with(
                base,
                amount,
                settings.traces.max_strength,
            )
        };
        Ok(ant3_storage::repositories::board_reconcile::BoardMutation::Trace {
            root: root.to_owned(),
            key: key.to_owned(),
            kind: if reason == "recruitment" {
                "recruitment".into()
            } else {
                ant3_core::algorithms::traces::RESULT_TRACE_KIND.into()
            },
            amount,
            strength,
            reason: reason.to_owned(),
            run: run.map(str::to_owned),
        })
    }

    fn park_mutations(
        &self,
        root: &str,
        run: &str,
    ) -> PResult<Option<Vec<ant3_storage::repositories::board_reconcile::BoardMutation>>> {
        let cycle = self.database().workshop_cycle(root)?;
        let items = self.database().board_gap_views(root, cycle)?;
        let settled = items.len() - ant3_core::workshop::swarm::settled_count(&items);
        let open = items.len() - settled;
        if open == 0 {
            let ledger = ant3_core::workshop::coverage::summary(
                self.database().coverage_rows(root, cycle)?,
            );
            let retried = self.database().board_coverage_retried(root, cycle)?;
            if !ant3_core::workshop::swarm::should_retry_coverage(
                &ledger,
                self.database().energy_available(root)?,
                retried,
            ) {
                return Ok(None);
            }
            return Ok(Some(vec![
                ant3_storage::repositories::board_reconcile::BoardMutation::ResumeParent {
                    parent: root.to_owned(),
                    completed_children: settled,
                },
                ant3_storage::repositories::board_reconcile::BoardMutation::Event {
                    kind: "board.coverage_retry".into(),
                    subject: root.to_owned(),
                    body: json!({"source_run_id":run,"unresolved":ledger["unresolved"]}),
                },
            ]));
        }
        Ok(Some(vec![
            ant3_storage::repositories::board_reconcile::BoardMutation::ParkParent {
                root: root.to_owned(),
                run: run.to_owned(),
                settled,
            },
        ]))
    }

    fn wake_mutations(
        &self,
        root: &str,
    ) -> PResult<Option<Vec<ant3_storage::repositories::board_reconcile::BoardMutation>>> {
        let cycle = self.database().workshop_cycle(root)?;
        if !self.database().board_opportunities_active(root, cycle)? {
            return Ok(None);
        }
        let (seq, previous) = self.database().board_swarm_wait(root)?;
        let items = self.database().board_gap_views(root, cycle)?;
        let done = ant3_core::workshop::swarm::settled_count(&items);
        let changed = self.database().board_workshop_changed(root, seq)?;
        if !ant3_core::workshop::swarm::should_wake(
            done,
            items.len(),
            previous,
            self.database().board_workshop_closing(root, cycle)?,
            changed,
        ) {
            return Ok(Some(Vec::new()));
        }
        Ok(Some(vec![
            ant3_storage::repositories::board_reconcile::BoardMutation::ResumeParent {
                parent: root.to_owned(),
                completed_children: done,
            },
            ant3_storage::repositories::board_reconcile::BoardMutation::Event {
                kind: "board.swarm_ready".into(),
                subject: root.to_owned(),
                body: json!({"settled":done,"open":items.len().saturating_sub(done)}),
            },
        ]))
    }

    fn reconcile_with_policy(&self, reviewers: Option<crate::audit::Reviewers>) -> PResult<()> {
        use ant3_core::scheduling::settlement::InvitationAction;
        use ant3_storage::repositories::board_reconcile::BoardMutation;

        let activity = self.database().core_activity(now())?;
        if !activity.enabled && activity.executions == 0 {
            return Ok(());
        }
        let settings = self.settings_config()?;
        let self_select = activity.enabled;
        for member in self.database().board_unprocessed_members()? {
            let report_value = member
                .report
                .as_deref()
                .and_then(|body| serde_json::from_str::<Value>(body).ok());
            let disposition = self
                .core_orchestrator(&member.run)?
                .settle_run(&member.state, report_value.as_ref());
            let mut mutations = Vec::new();
            let mut relay = None;
            let mut audit_task = None;
            let mut outcome = None;

            if let Some(claimed) = &member.claimed {
                let task = self.board_task(claimed)?;
                if task["state"] == "running" && task["run_id"] == member.run {
                    mutations.push(BoardMutation::SetResult {
                        task: claimed.clone(),
                        report: member.report.clone(),
                    });
                    if member.state == "completed" {
                        let cost = self
                            .database()
                            .board_settled_cost(&member.run)?
                            .unwrap_or(settings.energy.unknown_cost);
                        if task["collaboration"] == true {
                            mutations.push(
                                self.reconcile_trace(
                                    &settings,
                                    task["root_id"].as_str().unwrap_or_default(),
                                    claimed,
                                    ant3_core::algorithms::traces::TRACE_COMPLETION_AMOUNT,
                                    "completion",
                                    Some(&member.run),
                                )?,
                            );
                            for key in self.database().board_trace_agent_keys(&member.run)? {
                                mutations.push(self.reconcile_trace(
                                    &settings,
                                    task["root_id"].as_str().unwrap_or_default(),
                                    &key,
                                    ant3_core::algorithms::traces::TRACE_RECRUITMENT_AMOUNT,
                                    "recruitment",
                                    Some(&member.run),
                                )?);
                            }
                        }
                        if self.database().board_staged_count(&member.run)? > 0 {
                            mutations.push(BoardMutation::ActivateChildren {
                                task: claimed.clone(),
                                run: member.run.clone(),
                            });
                        } else {
                            let parked = if task["parent_id"].is_null() {
                                self.park_mutations(claimed, &member.run)?
                            } else {
                                None
                            };
                            if let Some(parked) = parked {
                                mutations.extend(parked);
                            } else {
                                if task["parent_id"].is_null()
                                    && let Some(report) = report_value.as_ref()
                                {
                                    let (artifacts, children) = self
                                        .database()
                                        .board_delivery_facts(claimed, &member.run)?;
                                    if let Some(kind) =
                                        ant3_core::scheduling::settlement::completion_kind(
                                            &task, report, artifacts, children,
                                        )
                                    {
                                        mutations.push(BoardMutation::SetCompletionKind {
                                            task: claimed.clone(),
                                            kind: kind.into(),
                                        });
                                    }
                                }
                                mutations.push(BoardMutation::Settle {
                                    task: claimed.clone(),
                                    state: "completed".into(),
                                    error: None,
                                });
                                if let Some(parent) = task["parent_id"].as_str() {
                                    let title = task["title"].as_str().unwrap_or_default();
                                    let answer = member
                                        .report
                                        .as_deref()
                                        .and_then(|body| serde_json::from_str::<Value>(body).ok());
                                    let excerpt = answer
                                        .as_ref()
                                        .and_then(|value| value["output"].as_str())
                                        .unwrap_or_default()
                                        .chars()
                                        .take(320)
                                        .collect::<String>();
                                    mutations.push(BoardMutation::WorkshopSignal {
                                        root: task["root_id"].as_str().unwrap_or_default().into(),
                                        run: member.run.clone(),
                                        kind: "result".into(),
                                        data: json!({"task_id":claimed,"title":title,"excerpt":excerpt}),
                                    });
                                    relay = Some((
                                        parent.to_owned(),
                                        claimed.clone(),
                                        format!("已收到「{title}」的结果。"),
                                    ));
                                }
                                mutations.push(BoardMutation::RefundEnergy {
                                    root: task["root_id"].as_str().unwrap_or_default().into(),
                                    run: member.run.clone(),
                                    kind: "complete_refund".into(),
                                    amount: settings.energy.complete_refund,
                                });
                                if task["parent_id"].is_null()
                                    && task["collaboration"] == true
                                    && task["completion_kind"] != "reply"
                                {
                                    audit_task = Some(claimed.clone());
                                }
                            }
                        }
                        // The audit decision can be known only after the task writes commit.
                        // Record a provisional success for parked and ordinary completions.
                        outcome = Some((
                            member.preset_name.clone(),
                            member.preset_version.clone(),
                            cost,
                        ));
                    } else {
                        let failed_state = disposition.state;
                        let error = disposition.error.as_str();
                        let root = task["root_id"].as_str().unwrap_or_default();
                        if failed_state == "failed" && !disposition.session_failure {
                            let cost = self
                                .database()
                                .board_settled_cost(&member.run)?
                                .unwrap_or(settings.energy.unknown_cost);
                            mutations.push(BoardMutation::RecordOutcome {
                                preset_name: member.preset_name.clone(),
                                preset_version: member.preset_version.clone(),
                                success: (!disposition.provider_unavailable).then_some(false),
                                energy: cost,
                            });
                            if task["collaboration"] == true && !disposition.provider_unavailable {
                                mutations.push(self.reconcile_trace(
                                    &settings,
                                    root,
                                    claimed,
                                    -ant3_core::algorithms::traces::TRACE_FAILURE_PENALTY,
                                    "failure",
                                    Some(&member.run),
                                )?);
                            }
                        }
                        if ant3_core::scheduling::settlement::retry_claimed(&disposition, &task) {
                            mutations.push(BoardMutation::RequeueFailed {
                                task: claimed.clone(),
                                run: member.run.clone(),
                                reason: error.into(),
                            });
                        } else {
                            if root == claimed
                                && self.database().board_opportunities_active(
                                    root,
                                    self.database().workshop_cycle(root)?,
                                )?
                            {
                                mutations.push(BoardMutation::CancelDescendants {
                                    root: root.into(),
                                    reason: "goal_owner_stopped".into(),
                                    unknown_cost: settings.energy.unknown_cost,
                                });
                            }
                            if claimed != root && task["workshop"]["mode"] == "swarm" {
                                mutations.push(BoardMutation::WorkshopSignal {
                                    root: root.into(),
                                    run: member.run.clone(),
                                    kind: "unresolved".into(),
                                    data: json!({"task_id":claimed,"error":error}),
                                });
                            }
                            mutations.push(BoardMutation::Settle {
                                task: claimed.clone(),
                                state: if failed_state == "interrupted" {
                                    "failed".into()
                                } else {
                                    failed_state.into()
                                },
                                error: Some(error.into()),
                            });
                        }
                        mutations.push(BoardMutation::CancelStaged {
                            run: member.run.clone(),
                        });
                    }
                }
            }

            let target_task = self.board_task(&member.task)?;
            let latest = self
                .database()
                .board_latest_invitation(&member.task, &member.run)?;
            match ant3_core::scheduling::settlement::invitation_action(
                &disposition,
                &member.state,
                &target_task,
                latest,
                member.claimed.is_some(),
            ) {
                InvitationAction::Ignore => {}
                InvitationAction::Release => mutations.push(BoardMutation::ReleaseInvitation {
                    task: member.task.clone(),
                }),
                InvitationAction::Fail(error) => mutations.push(BoardMutation::Settle {
                    task: member.task.clone(),
                    state: "failed".into(),
                    error: Some(error.into()),
                }),
                InvitationAction::Retry => mutations.push(BoardMutation::RetryInvitation {
                    task: member.task.clone(),
                    run: member.run.clone(),
                }),
            }
            mutations.push(BoardMutation::DrainInstance {
                agent: member.instance.clone(),
            });
            mutations.push(BoardMutation::FinishMember {
                agent: member.instance.clone(),
                run: member.run.clone(),
            });
            self.database().board_reconcile_mutations(mutations)?;
            if let Some((parent, child, message)) = relay {
                self.database().relay_board_progress(
                    &parent,
                    &child,
                    &message,
                    ant3_core::limits::TASK_PROGRESS_BYTES,
                    now(),
                )?;
            }
            let awaiting_review = if let Some(task_id) = audit_task {
                let fresh = self.board_task(&task_id)?;
                if fresh["completion_kind"] != "reply"
                    && let Some(reviewers) = reviewers
                {
                    // Audit allocation still uses the legacy transactional service. It is
                    // isolated from Board settlement and is the next migration slice.
                    crate::audit::maybe_start_storage(self, &fresh, Some(reviewers))?
                } else {
                    false
                }
            } else {
                false
            };
            if let Some((preset_name, preset_version, energy)) = outcome {
                self.database().board_reconcile_mutations(vec![
                    BoardMutation::RecordOutcome {
                        preset_name,
                        preset_version,
                        success: (!awaiting_review).then_some(true),
                        energy,
                    },
                ])?;
            }
        }

        for parent in self.database().board_waiting_parents()? {
            if let Some(wake) = self.wake_mutations(&parent)?
                && !wake.is_empty()
            {
                self.database().board_reconcile_mutations(wake)?;
                continue;
            }
            let (count, done, failed) = self.database().board_child_counts(&parent)?;
            match ant3_core::scheduling::settlement::parent_action(count, done, failed) {
                ant3_core::scheduling::settlement::ParentAction::Block => {
                    self.database().board_reconcile_mutations(vec![
                        BoardMutation::Settle {
                            task: parent.clone(),
                            state: "blocked".into(),
                            error: Some("board_child_failed".into()),
                        },
                        BoardMutation::CancelDescendants {
                            root: parent,
                            reason: "board_ancestor_blocked".into(),
                            unknown_cost: settings.energy.unknown_cost,
                        },
                    ])?;
                }
                ant3_core::scheduling::settlement::ParentAction::Resume => {
                    self.database().board_reconcile_mutations(vec![
                        BoardMutation::ResumeParent {
                            parent,
                            completed_children: done,
                        },
                    ])?;
                }
                ant3_core::scheduling::settlement::ParentAction::Wait => {}
            }
        }

        // Audit execution remains isolated until its repository-specific allocation
        // command is migrated. Lifecycle reconciliation is already Storage-owned.
        crate::audit::reconcile_terminal_storage(self)?;
        crate::audit::reconcile_pending_storage(self)?;
        crate::audit::reconcile_verdict_storage(self)?;
        self.board_transaction(crate::audit::reconcile)?;
        self.database()
            .reconcile_lifecycle(now(), settings.energy.unknown_cost)?;
        if self_select {
            self.self_select_sweep(true)?;
        }
        Ok(())
    }

}
