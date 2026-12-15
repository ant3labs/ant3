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

pub(super) fn publish(
    app: &App,
    g: &Group,
    headers: &HeaderMap,
    task: Value,
    targets: Option<Vec<String>>,
) -> PResult<Response> {
    let key = handlers::key(headers)?;
    let input: handlers::BoardPublication =
        serde_json::from_value(task).map_err(|_| fault(400, "invalid_task_input"))?;
    if input.continue_task_id.is_some()
        || input.reply_to_instance_id.is_some()
        || ant3_platform::board::Schedule::from_message(&input.task.instructions)?.is_some()
    {
        return Err(fault(400, "invalid_execution_device"));
    }
    let mut participants = std::iter::once(g.device.clone())
        .chain(g.peers.iter().map(|p| p.member.id.clone()))
        .collect::<Vec<_>>();
    if let Some(targets) = targets {
        if !targets.contains(&g.device) || targets.iter().any(|id| !participants.contains(id)) {
            return Err(fault(400, "invalid_execution_device"));
        }
        participants.retain(|id| targets.contains(id));
    }
    participants.sort();
    let mut task = input.task;
    let text = task
        .instructions
        .trim()
        .strip_prefix("/all ")
        .unwrap_or(&task.instructions);
    task.instructions = format!(
        "工作坊共同任务。你是当前设备自主认领的成员，只执行本机这一份。无需分派其他成员，禁止 SSH 或代替其他设备作答。直接返回本机证据和结果，不能执行时说明原因。\n{text}"
    );
    task.validate()?;
    let mut receipt =
        app.store
            .publish_participation(&task, key, &g.workshop, &g.device, None, &participants)?;
    receipt["participants"] = json!(participants);
    Ok((StatusCode::CREATED, Json(receipt)).into_response())
}

pub(super) fn offers(store: &Store, g: &Group) -> PResult<Vec<Offer>> {
    Ok(store.transaction(|tx|{
        let mut stmt=tx.prepare("SELECT p.root,p.members,p.input,p.expires FROM workshop_participation p JOIN board_tasks t ON p.task=t.id WHERE p.workshop=? AND p.root=p.task AND p.expires>? AND t.state NOT IN ('cancelled','failed','interrupted')")?;
        let rows=stmt.query_map(params![g.workshop,now()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?)))?;
        let mut result=vec![];
        for row in rows{
            let (root,members,input,expires)=row?;
            result.push(Offer{root,author:g.device.clone(),participants:serde_json::from_str(&members)?,task:serde_json::from_str(&input)?,expires});
        }
        Ok(result)
    })?)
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
    let taken = store.transaction(|tx| {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_participation WHERE workshop=? AND root=?)",
            params![g.workshop, offer.root],
            |r| r.get::<_, bool>(0),
        )?)
    })?;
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
    let links = store.transaction(|tx| {
        let mut q = tx.prepare(
            "SELECT task,root,members,expires FROM workshop_participation WHERE workshop=?",
        )?;
        let rows = q.query_map([&g.workshop], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ),
            ))
        })?;
        Ok(rows.collect::<Result<HashMap<_, _>, _>>()?)
    })?;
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
        } else if failed {
            "partial_failure"
        } else if task["participation_expires"]
            .as_i64()
            .is_some_and(|t| t < now())
        {
            "expired"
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
    store.transaction(|tx|{
        let mut stmt=tx.prepare("SELECT p.root,t.id,t.instance_id,t.run_id,t.state,json_extract(t.result,'$.output'),t.title FROM workshop_participation p JOIN board_tasks t ON t.id=p.task WHERE p.workshop=? AND p.sent=0 AND t.state IN ('completed','cancelled','failed','interrupted')")?;
        let rows=stmt.query_map([&g.workshop],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,String>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,String>(6)?)))?.collect::<Result<Vec<_>,_>>()?;
        drop(stmt);
        for (root,id,instance,run,state,output,title) in rows{
            let text=output.filter(|s|!s.trim().is_empty()).unwrap_or_else(||format!("任务状态 · {state}"));
            let text=text.chars().take(12000).collect::<String>();
            let model:Option<String>=tx.query_row("SELECT json_extract(body,'$.data.model') FROM events WHERE kind='execution.model_started' AND subject=? ORDER BY seq DESC LIMIT 1",[&run],|row|row.get(0)).optional()?.flatten();
            let agent:Option<String>=tx.query_row("SELECT agent FROM workshop_lineage WHERE workshop=? AND task=?",params![g.workshop,id],|r|r.get(0)).optional()?;
            let body=json!({"agent_id":agent.or(instance.clone()),"model":model,"text":text,"quote":title,"source_device":g.device,"instance_id":instance,"run_id":run,"task_id":id,"participation_root":root,"state":state});
            tx.execute("INSERT INTO events(kind,subject,body,at) VALUES('chat.message',?,?,?)",params![format!("participant:{root}:{}",g.device),body.to_string(),now()])?;
            tx.execute("UPDATE workshop_participation SET sent=1 WHERE workshop=? AND root=?",params![g.workshop,root])?;
        }
        Ok(())
    })?;
    Ok(())
}

pub(in crate::api) fn root_view(store: &Store, g: &Group, id: &str) -> PResult<Option<Value>> {
    if !store.transaction(|tx|Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM workshop_participation WHERE workshop=? AND task=? AND root=task)",params![g.workshop,id],|r|r.get::<_,bool>(0))?))? {return Ok(None);}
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
