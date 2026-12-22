//! Merge and delta projection for authenticated Workshop snapshots.
use super::{dispatch::digest, projection::number_members};
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};
use std::collections::HashMap;

pub struct MirrorView<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub online: bool,
    pub version: i64,
    pub capabilities: &'a Value,
    pub board: &'a Value,
}

pub fn task_hashes(board: &Value) -> HashMap<String, String> {
    board["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|task| Some((task["id"].as_str()?.to_owned(), digest(task))))
        .collect()
}

pub fn compress(board: &mut Value, hashes: &HashMap<String, String>) {
    if let Some(tasks) = board["tasks"].as_array_mut() {
        for task in tasks {
            if let Some(obj) = task.as_object_mut() {
                obj.remove("trace");
            }
            let hash = digest(task);
            if hashes.get(task["id"].as_str().unwrap_or("")) == Some(&hash) {
                *task = json!({"cached":task["id"]});
            }
        }
    }
}

pub fn expand(board: &mut Value, cached: &Value) -> PResult<()> {
    if let Some(tasks) = board["tasks"].as_array_mut() {
        let cached: HashMap<_, _> = cached["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|task| Some((task["id"].as_str()?, task)))
            .collect();
        for task in tasks {
            if let Some(id) = task["cached"].as_str() {
                *task = (*cached
                    .get(id)
                    .ok_or_else(|| fault(409, "unknown_workshop_delta"))?)
                .clone();
            }
        }
    }
    Ok(())
}

pub fn pool(workshop: &str, device: &str, mut local: Value, peers: &[MirrorView<'_>]) -> Value {
    let mut ants = std::collections::BTreeMap::new();
    let mut missing = Vec::new();
    let mut add = |pool: &Value, host: &str, online: bool| {
        let Some(rows) = pool["peers"].as_array() else {
            missing.push(host.to_owned());
            return;
        };
        for row in rows {
            let Some(agent) = row["agent_id"]
                .as_str()
                .or_else(|| row["instance_id"].as_str())
            else {
                continue;
            };
            let mut item = row.clone();
            item["agent_id"] = json!(agent);
            item["runtime"] = json!(host);
            item["online"] = json!(online);
            item["available"] = json!(online && pool["enabled"] == true && row["state"] == "ready");
            let rank = (online, row["state"] == "busy", host.to_owned());
            let entry = ants
                .entry(agent.to_owned())
                .or_insert_with(|| (rank.clone(), item.clone()));
            if entry.0 < rank {
                *entry = (rank, item);
            }
        }
    };
    add(&local, device, true);
    for peer in peers {
        add(&peer.board["swarm_pool"], peer.id, peer.online);
    }
    let mut items = ants.into_values().map(|(_, v)| v).collect::<Vec<_>>();
    number_members(&mut items);
    local["workshop_id"] = json!(workshop);
    local["available"] = json!(items.iter().filter(|a| a["available"] == true).count());
    local["missing_rosters"] = json!(missing);
    local["peers"] = Value::Array(items);
    local
}

pub fn merge(workshop: &str, device: &str, board: &mut Value, peers: &[MirrorView<'_>]) {
    let mut devices = vec![];
    let mut seen = std::collections::HashSet::new();
    if let Some(tasks) = board["tasks"].as_array_mut() {
        for t in tasks {
            t["source_device"] = json!(device);
            seen.insert(t["id"].clone());
        }
    }
    for peer in peers {
        devices.push(json!({"id":peer.id,"name":peer.name,"online":peer.online,"version":peer.version,"capabilities":peer.capabilities}));
        if let (Some(all), Some(tasks)) = (
            board["tasks"].as_array_mut(),
            peer.board["tasks"].as_array(),
        ) {
            for task in tasks {
                if !seen.insert(task["id"].clone()) {
                    continue;
                }
                let mut task = task.clone();
                task["source_device"] = json!(peer.id);
                all.push(task);
            }
        }
        if let (Some(all), Some(agents)) = (
            board["agents"].as_array_mut(),
            peer.board["agents"].as_array(),
        ) {
            all.extend_from_slice(agents)
        }
        for key in ["roots_total", "roots_included"] {
            board[key] =
                json!(board[key].as_u64().unwrap_or(0) + peer.board[key].as_u64().unwrap_or(0));
        }
        if peer.board["history_truncated"] == true {
            board["history_truncated"] = json!(true)
        }
    }
    if let Some(tasks) = board["tasks"].as_array_mut() {
        tasks.sort_by_key(|t| std::cmp::Reverse(t["created_at"].as_i64()));
    }
    if let Some(agents) = board["agents"].as_array_mut() {
        number_members(agents);
    }
    board["workshop_protocol"] = json!(2);
    board["attachment_routing"] = json!(true);
    board["workshop_id"] = json!(workshop);
    board["device_id"] = json!(device);
    board["peers"] = json!(devices);
}
