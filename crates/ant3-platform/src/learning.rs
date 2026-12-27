//! Private device memory. Shared facts keep their separate evidence and audit rules.
use crate::store::Store;
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    User,
    Environment,
    Procedure,
    Failure,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    kind: Kind,
    key: String,
    scope: String,
    text: String,
    #[serde(default)]
    receipt: Option<usize>,
}

fn safe(s: &str, limit: usize) -> bool {
    ant3_plugin_api::security::safe_memory_text(s, limit)
}

// Require the actual project/topic phrase. Do not infer device scope from a model's label.
fn matches_scope(query: &str, scope: &str) -> bool {
    if scope == "*" {
        return true;
    }
    let query = query.to_lowercase();
    let scope = scope.to_lowercase();
    query.match_indices(&scope).any(|(i, _)| {
        let word = |c: char| c.is_ascii_alphanumeric();
        (!scope.starts_with(word) || !query[..i].ends_with(word))
            && (!scope.ends_with(word) || !query[i + scope.len()..].starts_with(word))
    })
}

use ant3_plugin_api::learning::Evidence;

impl Store {
    pub fn learning_requests(&self, run: &str, request: &str) -> PResult<Vec<String>> {
        if !self.plugin_enabled("ant3-memory")? {
            return Ok(Vec::new());
        }
        let mut updates = self.database().learning_requests(run)?;
        updates.reverse();
        updates.insert(0, request.into());
        Ok(updates
            .into_iter()
            .map(|s| {
                s.chars()
                    .rev()
                    .take(1400)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect()
            })
            .collect())
    }

    pub fn learn_private(
        &self,
        run: &str,
        at: i64,
        evidence: &Evidence,
        candidates: &[Value],
    ) -> PResult<usize> {
        if !self.plugin_enabled("ant3-memory")? {
            return Ok(0);
        }
        let mut rows = Vec::new();
        for raw in candidates.iter().take(5) {
            let Ok(c) = serde_json::from_value::<Candidate>(raw.clone()) else {
                continue;
            };
            let key = c.key.trim();
            let scope = c.scope.trim();
            let text = c.text.trim();
            if !safe(key, 64)
                || !safe(scope, 56)
                || !safe(text, 480)
                || text.chars().count() < 4
                || (scope == "*" && c.kind != Kind::User)
                || (scope != "*"
                    && (scope.chars().count() < 2
                        || !evidence.requests.iter().any(|s| matches_scope(s, scope))))
            {
                continue;
            }
            let (kind, label, days) = match c.kind {
                Kind::User => ("user", "偏好", 180_i64),
                Kind::Environment => ("environment", "环境", 30),
                Kind::Procedure => ("procedure", "方法", 90),
                Kind::Failure => ("failure", "失败", 7),
            };
            let reference = if c.kind == Kind::User {
                let Some(index) = evidence.requests.iter().rposition(|s| s.contains(text)) else {
                    continue;
                };
                format!("request:{index}")
            } else {
                let Some(index) = c.receipt else { continue };
                let Some(receipt) = evidence.receipts.iter().find(|r| r["index"] == index) else {
                    continue;
                };
                if (receipt["failed"] == true) != (c.kind == Kind::Failure) {
                    continue;
                }
                if c.kind == Kind::Procedure && (!evidence.successful || receipt["exit"] != 0) {
                    continue;
                }
                format!("receipt:{index}")
            };
            let hash = crate::workspaces::digest(format!(
                "{kind}\0{}\0{}",
                scope.to_lowercase(),
                key.to_lowercase()
            ));
            let id = format!("learned-{}", &hash[7..]);
            let name = format!("{} · {scope} · {key}", label);
            rows.push(ant3_storage::repositories::knowledge::PrivateMemoryWrite {
                id,
                kind: kind.to_owned(),
                scope: scope.to_owned(),
                name,
                text: text.to_owned(),
                source_run: run.to_owned(),
                evidence: reference,
                observed_at: at,
                expires_at: at + days * 86_400_000,
            });
        }
        self.database().save_private_memories(&rows, now())
    }

    pub fn recall_workshop(&self, query: &str) -> PResult<Vec<Value>> {
        let mut items = Vec::new();
        self.merge_workshop_recall(query, &mut items)?;
        Ok(items)
    }

    /// Authorization may change while a previously received snapshot is live.
    /// Never treat omission by the prompt budget as evidence of agreement.
    pub fn merge_workshop_recall(&self, query: &str, items: &mut Vec<Value>) -> PResult<()> {
        if !self.plugin_enabled("ant3-knowledge")? {
            return Ok(());
        }
        let facts = self.database().live_workshop_facts(now() - 15_000)?;
        let mut remaining = 4096usize;
        let identity = |v: &Value| {
            (
                v["topic"].as_str().unwrap_or_default().to_lowercase(),
                v["aspect"].as_str().unwrap_or_default().to_lowercase(),
            )
        };
        let mut seen = std::collections::HashMap::new();
        let mut conflicts = std::collections::HashSet::new();
        for local in items.iter() {
            seen.insert(identity(local), local["text"].clone());
        }
        for (topic, raw) in facts {
            if !matches_scope(query, &topic) {
                continue;
            }
            let fact: Value = serde_json::from_str(&raw)?;
            let key = identity(&fact);
            if let Some(old) = seen.insert(key.clone(), fact["text"].clone())
                && old != fact["text"]
            {
                conflicts.insert(key);
            }
            if let Some(left) = remaining.checked_sub(raw.len() + 1) {
                remaining = left;
                items.push(fact);
            }
        }
        for item in items {
            if conflicts.contains(&identity(item)) {
                item["state"] = json!("review");
            }
        }
        Ok(())
    }

    pub fn recall_private(&self, request: &str) -> PResult<Vec<Value>> {
        if !self.plugin_enabled("ant3-memory")? {
            return Ok(Vec::new());
        }
        let rows = self.database().private_memory(now())?;
        let mut items = Vec::new();
        let mut bytes = 4096usize;
        for row in rows {
            let scope = row.scope;
            if !matches_scope(request, &scope) {
                continue;
            }
            let item = json!({"kind":row.kind,"scope":scope,"name":row.name,
                "text":row.text,"run":row.source_run,"source":row.evidence,
                "at":row.observed_at,"corrected":row.corrected,"observations":row.confirmations});
            let size = item.to_string().len() + 1;
            if size > bytes {
                continue;
            }
            items.push(item);
            bytes -= size;
            if items.len() >= 10 {
                break;
            }
        }
        Ok(items)
    }
}
