//! Workshop membership and dispatch policy over host-supplied snapshots.
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::orchestrator::DeviceCandidate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub(crate) fn digest(value: &Value) -> String {
    Sha256::digest(value.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Proposal {
    pub workshop: String,
    pub members: String,
    pub key: String,
    pub fingerprint: String,
    pub device: String,
    pub requirements: Value,
    pub task: Value,
}

pub fn roster(members: &[String]) -> String {
    let mut ids = members.to_vec();
    ids.sort();
    digest(&json!(ids))
}

pub fn eligible(c: &Value, requirements: &Value) -> bool {
    if c["model"] != true {
        return false;
    }
    if let Some(os) = requirements["os"].as_str()
        && c["os"] != os
    {
        return false;
    }
    if let Some(arch) = requirements["arch"].as_str()
        && c["arch"] != arch
    {
        return false;
    }
    for tool in ["shell", "workspace_write", "external"] {
        if requirements[tool] == true && c["effective"][tool] != true {
            return false;
        }
    }
    if let Some(required) = requirements["required_tools"].as_array()
        && !required.iter().all(|name| {
            c["tools"]
                .as_array()
                .is_some_and(|tools| tools.contains(name))
        })
    {
        return false;
    }
    if let Some(limit) = requirements["max_cost"].as_u64()
        && c["cost"].as_u64().is_none_or(|cost| cost > limit)
    {
        return false;
    }
    if requirements["xcode"] == true && c["xcode"] != true {
        return false;
    }
    if let Some(root) = requirements["folder"].as_str() {
        let hash = digest(&json!(root.to_lowercase()));
        if !c["folders"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x == &hash))
        {
            return false;
        }
    }
    true
}

pub fn select_device(
    candidates: &[DeviceCandidate],
    requirements: &Value,
    key: &str,
) -> Option<String> {
    candidates
        .iter()
        .filter(|candidate| eligible(&candidate.capabilities, requirements))
        .max_by_key(|candidate| {
            let id = &candidate.device_id;
            let cap = &candidate.capabilities;
            let free = cap["free"].as_u64().unwrap_or(0);
            let affinity = requirements["data_device"].as_str() == Some(id.as_str());
            let cost = cap["cost"].as_u64().unwrap_or(1).max(1);
            (
                free > 0,
                affinity,
                free.saturating_mul(1000) / cost,
                digest(&json!([key, id])),
            )
        })
        .map(|candidate| candidate.device_id.clone())
}

pub fn validate_proposal(p: &Proposal, workshop: &str, members: &[String]) -> PResult<()> {
    if p.requirements["target"]
        .as_str()
        .is_some_and(|id| id != p.device)
        || p.workshop != workshop
        || p.members != roster(members)
        || p.key.is_empty()
        || p.key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES
        || !members.iter().any(|id| id == &p.device)
        || p.fingerprint != digest(&json!([p.task, p.requirements]))
    {
        return Err(fault(409, "workshop_membership_changed"));
    }
    Ok(())
}

pub struct Votes {
    counts: HashMap<String, usize>,
    quorum: usize,
}

impl Votes {
    pub fn new(peer_count: usize, own: String) -> Self {
        Self {
            counts: HashMap::from([(own, 1)]),
            quorum: peer_count.div_ceil(2) + 1,
        }
    }
    pub fn record(&mut self, owner: &str) -> bool {
        let count = self.counts.entry(owner.into()).or_default();
        *count += 1;
        *count >= self.quorum
    }
    pub fn has_quorum(&self, owner: &str) -> bool {
        self.counts.get(owner).copied().unwrap_or(0) >= self.quorum
    }
}

/// Validate structured workshop requirements without guessing from prose.
pub fn requirements(req: Value) -> PResult<Value> {
    if !req.is_null() {
        let map = req
            .as_object()
            .ok_or_else(|| fault(400, "invalid_workshop_requirements"))?;
        for (key, value) in map {
            let valid = match key.as_str() {
                "arch" | "os" | "folder" | "data_device" => {
                    value.as_str().is_some_and(|s| !s.trim().is_empty())
                }
                "xcode" | "shell" | "workspace_write" | "external" => value.is_boolean(),
                "max_cost" => value.as_u64().is_some(),
                "required_tools" => serde_json::from_value::<Vec<String>>(value.clone())
                    .is_ok_and(|names| crate::protocol::board::required_tools_valid(&names)),
                _ => false,
            };
            if !valid {
                return Err(fault(400, "invalid_workshop_requirements"));
            }
        }
    }
    Ok(req)
}
