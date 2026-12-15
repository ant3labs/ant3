//! Workshop catalogues contain published metadata only. File bytes stay on the owner.
use super::*;
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(in crate::api) enum Library {
    Files,
    Work,
}
impl Library {
    fn field(self) -> &'static str {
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
    pub(super) fn local(self, store: &Store) -> PResult<Vec<Value>> {
        let mut all = vec![];
        let mut before = None;
        loop {
            let mut page = match self {
                Self::Files => store.published_files(before)?,
                Self::Work => store.completed_work(before)?,
            };
            if let Some(rows) = page["items"].as_array_mut() {
                all.append(rows)
            }
            before = page["next_before"].as_i64();
            if before.is_none() {
                return Ok(all);
            }
        }
    }
}

// Source rowids overlap across kernels. Bind the cursor to a stable item, so
// newer arrivals do not shift the next page. Stay within JSON's safe integers.
fn cursor(item: &Value) -> i64 {
    -1 - i64::from_str_radix(&digest(&item["id"])[..13], 16).unwrap()
}
impl Group {
    fn catalogue(&self, store: &Store, library: Library) -> PResult<Vec<Value>> {
        let mut result = library.local(store)?;
        let mut seen = HashSet::new();
        for item in &mut result {
            item["source_device"] = json!(self.device);
            item["source_online"] = json!(true);
            seen.insert(item["id"].clone());
        }
        for peer in &self.peers {
            let online = peer.online();
            let mirror = peer.mirror.read().unwrap();
            let Some(items) = mirror.board[library.field()].as_array() else {
                continue;
            };
            for item in items {
                if !seen.insert(item["id"].clone()) {
                    continue;
                }
                let mut item = item.clone();
                item["source_device"] = json!(peer.member.id);
                item["source_name"] = json!(peer.member.name);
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
        Ok(result)
    }
    pub(in crate::api) fn artifacts(&self, store: &Store) -> PResult<Value> {
        let mut artifacts = self.catalogue(store, Library::Files)?;
        artifacts.truncate(200);
        Ok(json!({"artifacts":artifacts}))
    }
    pub(in crate::api) fn deliveries(
        &self,
        store: &Store,
        library: Library,
        before: Option<i64>,
    ) -> PResult<Value> {
        let mut items = self.catalogue(store, library)?;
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
}
