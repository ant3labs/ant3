//! Published artifact and work catalogues across Workshop members.
use super::{dispatch::digest, mirrors::MirrorView};
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub enum Library {
    Files,
    Work,
}
impl Library {
    pub fn field(self) -> &'static str {
        match self {
            Self::Files => "artifacts",
            Self::Work => "completed_work",
        }
    }
    fn timestamp(self) -> &'static str {
        match self {
            Self::Files => "created_at",
            Self::Work => "finished_at",
        }
    }
}

fn cursor(item: &Value) -> i64 {
    -1 - i64::from_str_radix(&digest(&item["id"])[..13], 16).unwrap()
}
pub fn catalogue(
    mut result: Vec<Value>,
    device: &str,
    library: Library,
    peers: &[MirrorView<'_>],
) -> Vec<Value> {
    let mut seen = HashSet::new();
    for item in &mut result {
        item["source_device"] = json!(device);
        item["source_online"] = json!(true);
        seen.insert(item["id"].clone());
    }
    for peer in peers {
        let online = peer.online;
        let Some(items) = peer.board[library.field()].as_array() else {
            continue;
        };
        for item in items {
            if !seen.insert(item["id"].clone()) {
                continue;
            }
            let mut item = item.clone();
            item["source_device"] = json!(peer.id);
            item["source_name"] = json!(peer.name);
            item["source_online"] = json!(online);
            result.push(item);
        }
    }
    let time = library.timestamp();
    result.sort_by(|a, b| {
        b[time]
            .as_i64()
            .cmp(&a[time].as_i64())
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    result
}
pub fn page(mut items: Vec<Value>, before: Option<i64>) -> PResult<Value> {
    if let Some(before) = before {
        let i = items
            .iter()
            .position(|row| cursor(row) == before)
            .ok_or_else(|| fault(409, "workshop_delivery_cursor_expired"))?;
        items.drain(..=i);
    }
    let next = (items.len() > 50).then(|| cursor(&items[49]));
    items.truncate(50);
    Ok(json!({"items":items,"next_before":next}))
}
