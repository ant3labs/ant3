//! Shared, evidence-linked workshop memory. Owner documents remain separate.
mod harvest;
mod search;
mod subject;
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
pub(crate) use harvest::{schema, settled_storage, valid};
pub(crate) use search::tokens;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Known,
    Open,
    Review,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Item {
    pub id: String,
    pub topic: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub aliases: Vec<String>,
    pub aspect: String,
    pub text: String,
    pub state: State,
    pub source_task: String,
    pub source_run: String,
    pub source: String,
    pub quote: String,
    pub updated_at: i64,
    pub expires_at: Option<i64>,
    pub revision: i64,
    pub corrected: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        title: String,
        text: String,
    },
    Correct {
        revision: i64,
        title: Option<String>,
        text: String,
    },
    Review {
        revision: i64,
    },
    Forget {
        revision: i64,
    },
}

fn decode(raw: &str) -> PResult<Item> {
    let mut item: Item = serde_json::from_str(raw)?;
    if item.state == State::Known && item.expires_at.is_some_and(|t| t <= now()) {
        item.state = State::Review;
    }
    Ok(item)
}

fn storage_write(
    item: &Item,
    expected_revision: Option<i64>,
) -> PResult<ant3_storage::repositories::knowledge::KnowledgeWrite> {
    let body = serde_json::to_string(item)?;
    let labels = format!(
        "{} {} {}",
        item.topic,
        item.title.as_deref().unwrap_or_default(),
        item.aliases.join(" ")
    );
    Ok(ant3_storage::repositories::knowledge::KnowledgeWrite {
        id: item.id.clone(),
        expected_revision,
        revision: item.revision,
        updated_at: item.updated_at,
        body,
        topic: search::tokens(&labels).join(" "),
        aspect: search::tokens(&item.aspect).join(" "),
        content: search::tokens(&item.text).join(" "),
    })
}

#[derive(Serialize)]
pub struct MemoryEntry {
    #[serde(flatten)]
    pub item: Item,
    pub read_only: bool,
}

impl Store {
    /// Published workshop facts are read-only projections, never local audit records.
    /// Recheck permissions and reconcile conflicts before filtering or paging.
    pub fn colony_memory_entries(&self, q: &str, offset: usize) -> PResult<Vec<MemoryEntry>> {
        self.require_plugin_enabled("ant3-knowledge")?;
        use std::collections::{BTreeMap, HashMap, HashSet};
        let mut shared = BTreeMap::new();
        let mut seen = HashMap::new();
        let mut conflicts = HashSet::new();
        let query = q.trim().to_lowercase();
        for (topic, raw) in self.database().live_workshop_facts(now() - 15_000)? {
            let fact: Value = serde_json::from_str(&raw)?;
            let (Some(aspect), Some(text)) = (fact["aspect"].as_str(), fact["text"].as_str())
            else {
                continue;
            };
            let key = harvest::identity(&topic, aspect);
            let local = self.database().knowledge_body_by_id(&key)?;
            match local {
                Some(None) => continue, // Forgotten locally.
                Some(Some(body)) => {
                    let local = decode(&body)?;
                    if local.text == text {
                        continue;
                    }
                    conflicts.insert(key.clone());
                }
                None => {}
            }
            if let Some(old) = seen.insert(key.clone(), text.to_owned())
                && old != text
            {
                conflicts.insert(key.clone());
            }
            if !query.is_empty()
                && ![topic.as_str(), aspect, text]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
            {
                continue;
            }
            use sha2::{Digest, Sha256};
            let digest: String = Sha256::digest(format!("{key}:{text}"))
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let id = format!("shared-{digest}");
            shared.entry(id.clone()).or_insert((
                key,
                Item {
                    id,
                    topic,
                    title: None,
                    aspect: aspect.to_owned(),
                    text: text.to_owned(),
                    aliases: vec![],
                    state: State::Known,
                    source_task: String::new(),
                    source_run: String::new(),
                    source: String::new(),
                    quote: String::new(),
                    updated_at: fact["as_of_ms"].as_i64().unwrap_or_default(),
                    expires_at: None,
                    revision: 0,
                    corrected: false,
                },
            ));
        }
        // Only read the local window that can contribute to this page.
        let start = if query.is_empty() {
            offset.saturating_sub(shared.len())
        } else {
            0
        };
        let mut items = if query.is_empty() {
            self.database()
                .knowledge_list_bodies(30 + shared.len(), start)?
                .into_iter()
                .map(|raw| decode(&raw))
                .collect::<PResult<Vec<_>>>()?
        } else {
            search::ranked(self.database(), q, false)?
        };
        for item in &mut items {
            if conflicts.contains(&item.id) {
                item.state = State::Review;
            }
        }
        let mut entries: Vec<_> = items
            .into_iter()
            .map(|item| MemoryEntry {
                item,
                read_only: false,
            })
            .collect();
        for (key, mut item) in shared.into_values() {
            if conflicts.contains(&key) {
                item.state = State::Review;
            }
            entries.push(MemoryEntry {
                item,
                read_only: true,
            });
        }
        if query.is_empty() {
            entries.sort_by(|a, b| {
                b.item
                    .updated_at
                    .cmp(&a.item.updated_at)
                    .then(a.item.id.cmp(&b.item.id))
            });
        }
        Ok(entries.into_iter().skip(offset - start).take(30).collect())
    }

    pub fn knowledge(&self, q: &str, offset: usize) -> PResult<Vec<Item>> {
        self.require_plugin_enabled("ant3-knowledge")?;
        if !q.trim().is_empty() {
            return Ok(search::ranked(self.database(), q, false)?
                .into_iter()
                .skip(offset)
                .take(30)
                .collect());
        }
        self.database()
            .knowledge_list_bodies(30, offset)?
            .into_iter()
            .map(|raw| decode(&raw))
            .collect()
    }

    pub fn recall_knowledge(&self, q: &str) -> PResult<Vec<Value>> {
        if !self.plugin_enabled("ant3-knowledge")? {
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        let mut remaining = 4096;
        for item in search::ranked(self.database(), q, true)? {
            let v = json!({"topic":item.topic,"aspect":item.aspect,"text":item.text,"state":item.state,
                    "as_of_ms":item.updated_at,"source":item.source,"task":item.source_task,"owner_correction":item.corrected});
            let bytes = v.to_string().len() + 1;
            if bytes > remaining {
                continue;
            }
            remaining -= bytes;
            result.push(v);
            if result.len() == 6 {
                break;
            }
        }
        Ok(result)
    }

    pub fn change_knowledge(&self, id: &str, change: Change) -> PResult<()> {
        self.require_plugin_enabled("ant3-knowledge")?;
        let validate_title = |title: &str| {
            if title.trim().is_empty() || title.len() > 512 || title.trim().contains(['\n', '\r']) {
                return Err(fault(400, "invalid_knowledge_title"));
            }
            Ok(title.trim().to_owned())
        };
        if let Change::Correct { text, .. } | Change::Create { text, .. } = &change
            && (text.trim().is_empty() || text.len() > 1024)
        {
            return Err(fault(400, "invalid_knowledge_text"));
        }
        if let Change::Create { title, text } = change {
            let title = validate_title(&title)?;
            // Handwritten entries use a separate ID space from harvested facts.
            if uuid::Uuid::parse_str(id).is_err() {
                return Err(fault(400, "invalid_knowledge_id"));
            }
            if self.database().knowledge_body_by_id(id)?.is_some() {
                return Err(fault(409, "knowledge_changed"));
            }
            let item = Item {
                id: id.into(),
                title: Some(title.clone()),
                topic: title,
                aliases: vec![],
                aspect: String::new(),
                text: text.trim().into(),
                state: State::Known,
                source_task: String::new(),
                source_run: String::new(),
                source: String::new(),
                quote: String::new(),
                updated_at: now(),
                expires_at: None,
                revision: 1,
                corrected: true,
            };
            return self.database().save_knowledge(storage_write(&item, None)?);
        }
        let raw = self
            .database()
            .knowledge_body_by_id(id)?
            .flatten()
            .ok_or_else(|| fault(404, "knowledge_not_found"))?;
        let mut i = decode(&raw)?;
        let expected_revision = i.revision;
        match change {
            Change::Create { .. } => unreachable!(),
            Change::Correct { revision, .. }
            | Change::Review { revision }
            | Change::Forget { revision }
                if revision != expected_revision =>
            {
                return Err(fault(409, "knowledge_changed"));
            }
            Change::Forget { .. } => {
                // A hash-only tombstone prevents late or repeated audits from resurrecting this key.
                return self
                    .database()
                    .forget_knowledge(id, expected_revision, now());
            }
            Change::Correct { title, text, .. } => {
                if let Some(title) = title {
                    let title = validate_title(&title)?;
                    if i.source_task.is_empty() {
                        i.topic = title.clone();
                    }
                    i.title = Some(title);
                    if text.trim() == i.text {
                        // A rename alone does not confirm or invalidate task evidence.
                        i.updated_at = now();
                        i.revision += 1;
                        return self
                            .database()
                            .save_knowledge(storage_write(&i, Some(expected_revision))?);
                    }
                }
                i.text = text.trim().to_string();
                i.state = State::Known;
                i.corrected = true;
                i.source.clear();
                i.quote.clear();
                i.expires_at = None;
            }
            Change::Review { .. } => {
                i.state = State::Review;
            }
        }
        i.updated_at = now();
        i.revision += 1;
        self.database()
            .save_knowledge(storage_write(&i, Some(expected_revision))?)
    }
}
