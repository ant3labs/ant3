//! One board offer. Each member pulls it, admits one local run and records
//! one reply on its own ledger. No fan-out POST, no coordinator polling runs.
use super::*;
use ant3_domain::board::PublishInput;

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
            let (root,members,input,expires) = (row.root, row.members, row.input, row.expires);
            let mut payload:Value=serde_json::from_str(&input)?;
            if let Some(briefs)=payload.get_mut("assignments"){
                let Some(brief)=briefs.get_mut(receiver) else{continue;};
                payload=brief.take();
            }
            result.push(Offer{root,author:g.device.clone(),participants:serde_json::from_str(&members)?,task:serde_json::from_value(payload)?,expires});
    }
    Ok(result)
}

pub(super) fn claim(store: &Store, g: &Group, peer: &Member, offer: &Offer) -> ServerResult<()> {
    if offer.author != peer.id
        || offer.expires <= now()
        || !offer.participants.contains(&g.device)
        || !offer.participants.contains(&peer.id)
        || ant3_domain::id_suffix(&offer.root, "").is_none()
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
        .map(|record| {
            (
                record.task,
                (record.root, record.members, record.expires),
            )
        })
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
    let Some(tasks) = board["tasks"].as_array_mut() else {
        return;
    };
    let mut collapsed = 0;
    let mut owners = HashMap::new();
    let roots = tasks
        .iter()
        .filter(|t| t["id"] == t["participation_root"])
        .map(|t| t["id"].clone())
        .collect::<std::collections::HashSet<_>>();
    let mut joined = HashMap::<String, Vec<Value>>::new();
    for task in tasks.iter_mut() {
        let Some(root) = task["participation_root"].as_str().map(str::to_owned) else {
            continue;
        };
        let name = g
            .peers
            .iter()
            .find(|p| p.member.id == task["source_device"])
            .map_or("本机", |p| p.member.name.as_str());
        joined.entry(root.clone()).or_default().push(json!({"device_name":name,"questions":task["questions"],"finished_at":task["finished_at"],"device_id":task["source_device"],"instance_id":task["instance_id"],"run_id":task["run_id"],"task_id":task["id"],"state":task["state"],"output":task["result"]["output"],"error":task["error"]}));
        if task["id"] != root && roots.contains(&task["participation_root"]) {
            owners.insert(task["id"].clone(), json!(root));
            collapsed += 1;
            task["parent_id"] = json!(root);
            task["root_id"] = json!(root);
            task["depth"] = json!(1);
        }
    }
    for task in tasks {
        if let Some(root) = owners.get(&task["root_id"]) {
            task["root_id"] = root.clone();
            if let Some(depth) = task["depth"].as_u64() {
                task["depth"] = json!(depth + 1);
            }
        }
        let Some(mut parts) = task["id"].as_str().and_then(|id| joined.remove(id)) else {
            continue;
        };
        parts.sort_by(|a, b| a["device_id"].as_str().cmp(&b["device_id"].as_str()));
        let Some(members) = task["participants"].as_array() else {
            continue;
        };
        parts.retain(|p| members.contains(&p["device_id"]));
        parts.dedup_by(|a, b| a["device_id"] == b["device_id"]);
        let expected = members.len();
        let complete = parts.iter().filter(|p| p["state"] == "completed").count();
        let failed = parts.iter().any(|p| {
            matches!(
                p["state"].as_str(),
                Some("failed" | "cancelled" | "interrupted")
            )
        });
        task["participation_state"] = json!(if complete == expected {
            "completed"
        } else if task["participation_expires"]
            .as_i64()
            .is_some_and(|t| t <= now())
        {
            "expired"
        } else if failed {
            "partial_failure"
        } else {
            "waiting"
        });
        if expected > 1 {
            // Build a public view only. Never overwrite the execution ledger
            // or feed the combined output back into the next sync snapshot.
            let mut questions = Vec::new();
            for part in &parts {
                for q in part["questions"].as_array().into_iter().flatten() {
                    let mut question = q.clone();
                    if part["task_id"] != task["id"] {
                        if q["kind"] != "approval" {
                            continue;
                        }
                        question["id"] = json!(format!(
                            "member/{}/{}",
                            part["task_id"].as_str().unwrap_or_default(),
                            q["id"].as_str().unwrap_or_default()
                        ));
                        question["can_allow_task"] = json!(false);
                    }
                    question["prompt"] = json!(format!(
                        "{} · {}",
                        part["device_name"].as_str().unwrap_or_default(),
                        q["prompt"].as_str().unwrap_or_default()
                    ));
                    questions.push(question);
                }
            }
            task["questions"] = json!(questions);
            task["can_continue"] = json!(false);
            if complete == expected {
                let output = parts
                    .iter()
                    .map(|p| {
                        format!(
                            "**{}**\n\n{}",
                            p["device_name"].as_str().unwrap_or_default(),
                            p["output"].as_str().unwrap_or("（无文本结果）")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                task["result"] = json!({"output":output,"output_characters":output.chars().count(),"output_truncated":false,"is_document":false});
                task["finished_at"] =
                    json!(parts.iter().filter_map(|p| p["finished_at"].as_i64()).max());
            } else if task["state"] == "completed" {
                let all_terminal = parts.len() == expected
                    && parts.iter().all(|p| {
                        matches!(
                            p["state"].as_str(),
                            Some("completed" | "failed" | "cancelled" | "interrupted")
                        )
                    });
                if all_terminal || task["participation_state"] == "expired" {
                    task["state"] = json!("failed");
                    task["error"] = json!(format!("工作坊任务未全部完成（{complete}/{expected}）"));
                } else {
                    task["state"] = json!("waiting");
                    task["finished_at"] = Value::Null;
                }
                task["result"] = Value::Null;
                task["review_state"] = Value::Null;
            }
        }
        task["responses"] = Value::Array(parts);
    }
    // Auxiliary runs retain their own task and run IDs for controls, but
    // belong to the same conversation as all other members of this request.
    for agent in board["agents"].as_array_mut().into_iter().flatten() {
        if let Some(root) = owners.get(&agent["root_id"]) {
            agent["root_id"] = root.clone();
        }
    }
    for key in ["roots_total", "roots_included"] {
        if let Some(n) = board[key].as_u64() {
            board[key] = json!(n.saturating_sub(collapsed));
        }
    }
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
    if !store.workshop_root_participation_exists(&g.workshop, id)? {return Ok(None);}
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
    if ant3_domain::id_suffix(child, "").is_none() {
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
            let mut a=Activity{seq:row.seq,at:row.at,root:row.root,task_id:row.task,run_id:row.run,instance_id:row.instance,preset_name:row.preset,kind:row.kind,data:Value::Null};
            let raw = row.body;
            let body:Value=serde_json::from_str(&raw)?;
            let d=&body["data"];
            a.data=match a.kind.as_str(){
                "execution.tool_started"=>json!({"name":d["name"],"id":d["id"]}),
                "execution.tool_completed"=>json!({"name":d["call"]["name"],"id":d["call"]["id"],"exit_code":d["output"]["content"]["exit_code"]}),
                "execution.model_started"=>json!({"round":d["round"]}),
                _=>json!({"run_id":a.run_id,"state":body["state"],"message":body["message"],"title":body["title"]}),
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
) -> ant3_platform::domain::PResult<()> {
    for a in rows {
        if !milestone(&a.kind) || !a.data.is_object() {
            continue;
        }
        let mut body = serde_json::to_value(a)?;
        body["source_device"] = json!(peer);
        let fresh = store.import_workshop_activity(&g.workshop, peer, &a.root, a.seq, a.at, &body.to_string())?;
        if !fresh {
            continue;
        }
    }
    Ok(())
}
