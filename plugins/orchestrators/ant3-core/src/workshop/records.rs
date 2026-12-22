//! Workshop replicated record ordering and validated local mutation plans.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
pub struct Record {
    pub generation: i64,
    pub author: String,
    pub value: Value,
}

pub type Records = HashMap<String, Record>;

pub fn local_changes(
    stored: &Records,
    mut local: HashMap<String, Value>,
    defaults: &Value,
    device: &str,
) -> Records {
    for key in stored.keys() {
        if key.starts_with("doc/") || key.starts_with("pref/") || key.starts_with("project/") {
            local.entry(key.clone()).or_insert(Value::Null);
        }
    }
    local
        .into_iter()
        .filter_map(|(key, value)| {
            let old = stored.get(&key);
            if old.map_or(value.is_null(), |r| r.value == value) {
                return None;
            }
            let generation = old.map_or_else(
                || {
                    if key
                        .strip_prefix("policy/")
                        .is_some_and(|section| defaults[section] == value)
                    {
                        0
                    } else {
                        1
                    }
                },
                |record| record.generation.saturating_add(1),
            );
            Some((
                key,
                Record {
                    generation,
                    author: device.into(),
                    value,
                },
            ))
        })
        .collect()
}

pub enum Mutation<'a> {
    Policy(&'a str),
    DeleteDocument(&'a str),
    SaveDocument {
        id: &'a str,
        name: &'a str,
        text: &'a str,
    },
    DeleteMemory {
        id: &'a str,
        user: bool,
        scope: &'a str,
    },
    SaveMemory {
        id: &'a str,
        kind: &'a str,
        scope: &'a str,
        name: &'a str,
        text: &'a str,
        observed: i64,
        expires: Option<i64>,
        corrected: i64,
    },
    Preset {
        preset: &'a str,
        body: &'a str,
    },
    Tombstone,
}

pub fn incoming<'a>(
    key: &'a str,
    record: &'a Record,
    old: Option<&Record>,
) -> Option<Mutation<'a>> {
    let v = &record.value;
    if let Some(project) = key.strip_prefix("project/") {
        let (scope, _) = project.split_once('/')?;
        if scope.is_empty()
            || scope == "*"
            || (!v.is_null()
                && (!matches!(v["kind"].as_str(), Some("procedure" | "failure"))
                    || v["scope"]
                        .as_str()
                        .is_none_or(|s| s.to_lowercase() != scope)
                    || v["text"].as_str().is_none_or(|s| s.contains('/'))))
        {
            return None;
        }
    }
    fn rank(record: &Record) -> (i64, bool, bool, &str) {
        (
            record.generation,
            record.value.is_null(),
            record.value["corrected"] == 1,
            &record.author,
        )
    }
    if old.is_some_and(|old| rank(old) >= rank(record)) {
        return None;
    }
    let name = v["name"].as_str().unwrap_or_default();
    let text = v["text"].as_str().unwrap_or_default();
    if let Some(section) = key.strip_prefix("policy/") {
        Some(Mutation::Policy(section))
    } else if let Some(id) = key.strip_prefix("doc/") {
        if id != "legacy" && Uuid::parse_str(id).is_err() {
            return None;
        }
        if v.is_null() {
            Some(Mutation::DeleteDocument(id))
        } else if !name.is_empty() && name.len() <= 160 && text.len() <= 8192 {
            Some(Mutation::SaveDocument { id, name, text })
        } else {
            None
        }
    } else if let Some(id) = key
        .strip_prefix("pref/")
        .or_else(|| key.strip_prefix("project/")?.split_once('/').map(|x| x.1))
    {
        let kind = if key.starts_with("pref/") {
            "user"
        } else {
            v["kind"].as_str().unwrap_or("")
        };
        if !id.starts_with("learned-") {
            return None;
        }
        if v.is_null() {
            if old.is_none() {
                Some(Mutation::Tombstone)
            } else {
                Some(Mutation::DeleteMemory {
                    id,
                    user: kind == "user",
                    scope: key.split('/').nth(1).unwrap_or_default(),
                })
            }
        } else {
            if name.is_empty()
                || text.len() > 8192
                || !matches!(kind, "user" | "procedure" | "failure")
            {
                return None;
            }
            Some(Mutation::SaveMemory {
                id,
                kind,
                scope: v["scope"].as_str()?,
                name,
                text,
                observed: v["observed"].as_i64()?,
                expires: v["expires"].as_i64(),
                corrected: v["corrected"].as_i64().unwrap_or(0),
            })
        }
    } else if let Some(preset) = key.strip_prefix("preset-configuration:") {
        if !v.is_null() && v.as_str().is_none_or(|s| s.len() > 8192) {
            return None;
        }
        Some(Mutation::Preset {
            preset,
            body: v.as_str().unwrap_or_default(),
        })
    } else {
        None
    }
}
