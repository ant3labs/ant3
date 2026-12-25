//! One board offer. Each member pulls it, admits one local run and records
//! one reply on its own ledger. No fan-out POST, no coordinator polling runs.
use super::*;
use ant3_platform::collaboration::workshop::board::PublishInput;

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Offer {
    pub root: String,
    author: String,
    pub(super) participants: Vec<String>,
    task: PublishInput,
    expires: i64,
}

// Compatibility only. New work uses native board members and execution leases.
pub(super) fn offers(store: &Store, g: &Group, receiver: &str) -> PResult<Vec<Offer>> {
    let mut result = Vec::new();
    for row in store.workshop_offers(&g.workshop, now())? {
        let (root, members, input, expires) = (row.root, row.members, row.input, row.expires);
        let mut payload: Value = serde_json::from_str(&input)?;
        if let Some(briefs) = payload.get_mut("assignments") {
            let Some(brief) = briefs.get_mut(receiver) else {
                continue;
            };
            payload = brief.take();
        }
        result.push(Offer {
            root,
            author: g.device.clone(),
            participants: serde_json::from_str(&members)?,
            task: serde_json::from_value(payload)?,
            expires,
        });
    }
    Ok(result)
}

pub(super) fn claim(store: &Store, g: &Group, peer: &Member, offer: &Offer) -> ServerResult<()> {
    if offer.author != peer.id
        || offer.expires <= now()
        || !offer.participants.contains(&g.device)
        || !offer.participants.contains(&peer.id)
        || ant3_plugin_api::identity::id_suffix(&offer.root, "").is_none()
    {
        return Ok(());
    }
    let taken = store.workshop_participation_exists(&g.workshop, &offer.root)?;
    if !taken {
        let key = digest(&json!(["accept", g.workshop, offer.root, g.device]));
        store.publish_participation(
            &offer.task,
            &key,
            &g.workshop,
            &g.device,
            Some(&offer.root),
            &offer.participants,
        )?;
    }
    Ok(())
}

pub(in crate::api) fn annotate(store: &Store, g: &Group, board: &mut Value) -> PResult<()> {
    checkpoints::annotate(store, g, board)?;
    let links = store
        .workshop_participation_records(&g.workshop)?
        .into_iter()
        .map(|record| (record.task, (record.root, record.members, record.expires)))
        .collect::<HashMap<_, _>>();
    if let Some(tasks) = board["tasks"].as_array_mut() {
        for task in tasks {
            let Some((root, members, expires)) = task["id"].as_str().and_then(|id| links.get(id))
            else {
                continue;
            };
            task["participation_root"] = json!(root);
            task["participation_expires"] = json!(expires);
            task["participants"] = serde_json::from_str(members)?;
        }
    }
    Ok(())
}

pub(super) fn project(g: &Group, board: &mut Value) {
    let members = g
        .peers
        .iter()
        .map(|p| (p.member.id.as_str(), p.member.name.as_str()))
        .collect::<Vec<_>>();
    ant3_platform::collaboration::workshop::projection::project(&members, board, now());
}

// Commit the outbox event and completion marker atomically. Unsent replies are
// discovered again after a restart. Each peer's chat cursor handles redelivery.
pub(super) fn settle(store: &Store, g: &Group) -> ServerResult<()> {
    for row in store.workshop_settlement_rows(&g.workshop)? {
        let text = row
            .output
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("任务状态 · {}", row.state));
        let text = text.chars().take(12000).collect::<String>();
        let model = row
            .run
            .as_deref()
            .map(|run| store.workshop_model_started(run))
            .transpose()?
            .flatten();
        let agent = store.workshop_lineage_agent(&g.workshop, &row.task)?;
        let body = json!({"agent_id":agent.or(row.instance.clone()),"model":model,"text":text,"quote":row.title,"source_device":g.device,"instance_id":row.instance,"run_id":row.run,"task_id":row.task,"participation_root":row.root,"state":row.state});
        store.record_workshop_settlement(
            &g.workshop,
            &row.root,
            &format!("participant:{}:{}", row.root, g.device),
            &body.to_string(),
            now(),
        )?;
    }
    Ok(())
}

pub(in crate::api) fn root_view(store: &Store, g: &Group, id: &str) -> PResult<Option<Value>> {
    if !store.workshop_root_participation_exists(&g.workshop, id)? {
        return Ok(None);
    }
    let mut board = json!({"tasks":[store.board_task(id)?]});
    annotate(store, g, &mut board)?;
    if board["tasks"][0]["participation_root"] != id {
        return Ok(None);
    }
    g.merge(&mut board);
    Ok(board["tasks"]
        .as_array_mut()
        .and_then(|ts| ts.iter_mut().find(|t| t["id"] == id))
        .map(Value::take))
}

pub(in crate::api) async fn approve(
    app: &App,
    g: &Group,
    root: &str,
    question: &str,
    allow: bool,
    key: &str,
) -> PResult<Json<Value>> {
    let (child, qid) = question
        .strip_prefix("member/")
        .and_then(|v| v.split_once('/'))
        .ok_or_else(|| fault(409, "question_closed"))?;
    let mut task = root_view(&app.store, g, root)?.ok_or_else(|| fault(409, "question_closed"))?;
    let source = task["responses"]
        .as_array()
        .and_then(|ts| {
            ts.iter().find(|t| {
                t["task_id"] == child
                    && t["questions"].as_array().is_some_and(|qs| {
                        qs.iter().any(|q| q["kind"] == "approval" && q["id"] == qid)
                    })
            })
        })
        .ok_or_else(|| fault(409, "question_closed"))?;
    let peer = g
        .peers
        .iter()
        .find(|p| p.member.id == source["device_id"])
        .ok_or_else(|| fault(409, "question_closed"))?;
    if ant3_plugin_api::identity::id_suffix(child, "").is_none() {
        return Err(fault(409, "question_closed"));
    }
    let response = peer
        .request(
            reqwest::Method::POST,
            &format!("/api/v1/board/tasks/{child}/approval"),
        )
        .header("idempotency-key", key)
        .json(&json!({"id":qid,"allow":allow,"allow_task":false}))
        .send()
        .await
        .map_err(|_| fault(503, "workshop_source_unreachable"))?;
    if !response.status().is_success() {
        return Err(fault(response.status().as_u16(), "question_closed"));
    }
    if let Some(questions) = task["questions"].as_array_mut() {
        questions.retain(|q| q["id"] != question);
    }
    Ok(Json(task))
}

// Keep remote milestones on the origin's ordinary history/SSE sequence.
// Never import raw tool arguments, files, model prompts or executable events.
#[derive(Serialize, Deserialize)]
pub(super) struct Activity {
    seq: i64,
    at: i64,
    root: String,
    task_id: String,
    run_id: String,
    instance_id: String,
    preset_name: String,
    kind: String,
    data: Value,
}
fn milestone(kind: &str) -> bool {
    matches!(
        kind,
        "board.task_claimed"
            | "board.task_settled"
            | "board.progress_updated"
            | "execution.tool_started"
            | "execution.tool_completed"
            | "execution.model_started"
            | "run.waiting"
            | "run.resumed"
            | "run.settled"
    )
}
pub(super) fn activity(
    store: &Store,
    g: &Group,
    member: &Member,
    after: i64,
) -> PResult<Vec<Activity>> {
    let mut result = Vec::new();
    for row in store.workshop_activity_rows(&g.workshop, after, &member.id)? {
        let mut a = Activity {
            seq: row.seq,
            at: row.at,
            root: row.root,
            task_id: row.task,
            run_id: row.run,
            instance_id: row.instance,
            preset_name: row.preset,
            kind: row.kind,
            data: Value::Null,
        };
        let raw = row.body;
        let body: Value = serde_json::from_str(&raw)?;
        let d = &body["data"];
        a.data = match a.kind.as_str() {
            "execution.tool_started" => json!({"name":d["call"]["name"],"id":d["call"]["id"]}),
            "execution.tool_completed" => {
                json!({"name":d["call"]["name"],"id":d["call"]["id"],
                    "exit_code":d["receipt"]["exit_code"],"error":d["receipt"]["error"]["code"],
                    "outcome":d["receipt"]["outcome"]})
            }
            "execution.model_started" => json!({"round":d["round"]}),
            "run.waiting" | "run.resumed" => json!({
                "reason":body["reason"],"attempt":body["attempt"],"max_retries":body["max_retries"],
                "error":{"code":body["error"]["code"]},
            }),
            "run.settled" => json!({
                "state":body["state"],"model_recovery_exhausted":body["model_recovery_exhausted"],
                "error":{"code":body["error"]["code"]},
            }),
            _ => {
                json!({"run_id":a.run_id,"state":body["state"],"message":body["message"],"title":body["title"]})
            }
        };
        result.push(a);
    }
    Ok(result)
}

pub(super) fn import_activity(
    store: &Store,
    g: &Group,
    peer: &str,
    rows: &[Activity],
) -> ant3_storage::error::PResult<()> {
    for a in rows {
        if !milestone(&a.kind) || !a.data.is_object() {
            continue;
        }
        let mut body = serde_json::to_value(a)?;
        body["source_device"] = json!(peer);
        let fresh = store.import_workshop_activity(
            &g.workshop,
            peer,
            &a.root,
            a.seq,
            a.at,
            &body.to_string(),
        )?;
        if !fresh {
            continue;
        }
    }
    Ok(())
}
