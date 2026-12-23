use super::dispatch::digest;
use serde_json::{Value, json};
use std::collections::HashMap;
pub fn project(members: &[(&str, &str)], board: &mut Value, at: i64) {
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
        let name = members
            .iter()
            .find(|(id, _)| Some(*id) == task["source_device"].as_str())
            .map_or("local device", |(_, name)| *name);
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
            .is_some_and(|t| t <= at)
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
                            p["output"].as_str().unwrap_or("(no text result)")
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
                    task["error"] = json!(format!(
                        "Workshop task did not complete all participants ({complete}/{expected})."
                    ));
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

// Allocate in canonical order, including offline mirrors. The UUID remains
// authoritative. Keep every non-conflicting legacy number and allocate
// collisions from a separate range so they never displace another member.
pub fn number_members(agents: &mut [Value]) {
    let mut ids: Vec<_> = agents
        .iter()
        .filter_map(|a| {
            a["agent_id"]
                .as_str()
                .or_else(|| a["instance_id"].as_str())
                .map(str::to_owned)
        })
        .collect();
    ids.sort();
    ids.dedup();
    let mut assigned = HashMap::new();
    let mut used = std::collections::HashSet::new();
    for id in ids {
        let tag = digest(&json!(id));
        let mut number = 1 + u32::from_str_radix(&tag[..6], 16).unwrap() % 99999;
        if !used.insert(number) {
            number = 100000 + u32::from_str_radix(&tag[6..14], 16).unwrap() % 900000;
            while !used.insert(number) {
                number += 1;
            }
        }
        assigned.insert(id, number);
    }
    for agent in agents {
        if let Some(n) = agent["agent_id"]
            .as_str()
            .or_else(|| agent["instance_id"].as_str())
            .and_then(|id| assigned.get(id))
        {
            agent["number"] = json!(n);
        }
    }
}
