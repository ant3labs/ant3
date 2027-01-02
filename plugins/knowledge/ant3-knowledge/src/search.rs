//! FTS5 ranking over scoped knowledge records using shared multilingual tokenization.
use crate::knowledge::{Item, KnowledgeHost, decode};
use ant3_plugin_api::Result;
use ant3_plugin_api::context::{RecordOrigin, RecordScope};
use ant3_plugin_api::text::{fts_or_query, is_cjk, tokens as shared_tokens};
use std::collections::{BTreeSet, HashSet};

pub fn tokens(s: &str) -> Vec<String> {
    shared_tokens(s)
}

pub(super) fn ranked(
    host: &dyn KnowledgeHost,
    scopes: &[RecordScope],
    q: &str,
    recall_mode: bool,
    at: i64,
) -> Result<Vec<Item>> {
    if scopes.is_empty() || !host.has_knowledge(scopes)? {
        return Ok(vec![]);
    }
    let Some(expr) = fts_or_query(q, 96) else {
        return Ok(vec![]);
    };
    let query_lower = q.chars().take(1024).collect::<String>().to_lowercase();
    let joined = query_lower.split_whitespace().collect::<String>();
    let terms: BTreeSet<String> = shared_tokens(&query_lower).into_iter().collect();

    let mut hits = Vec::new();
    let mut seen_keys = HashSet::new();
    for row in host.ranked_rows(scopes, &expr, 96)? {
        let mut item = decode(&row.body, at)?;
        item.scope = row.scope;
        item.origin = row.origin;

        // Deduplicate by (topic, aspect): because storage orders `colony` before
        // `personal`, layered Colony inheritance naturally lets Colony win conflicts.
        let dedup_key = (
            item.topic.trim().to_lowercase(),
            item.aspect.trim().to_lowercase(),
        );
        if !seen_keys.insert(dedup_key) {
            continue;
        }

        let labels = std::iter::once(&item.topic)
            .chain(item.title.iter())
            .chain(item.aliases.iter());
        let mut exact = false;
        let mut close = false;
        for label in labels {
            let lower = label.to_lowercase();
            exact |= if lower.chars().any(is_cjk) {
                joined.contains(&lower.split_whitespace().collect::<String>())
            } else {
                query_lower.match_indices(&lower).any(|(pos, _)| {
                    let boundary = |c: char| !c.is_alphanumeric() || is_cjk(c);
                    query_lower[..pos].chars().next_back().is_none_or(boundary)
                        && query_lower[pos + lower.len()..]
                            .chars()
                            .next()
                            .is_none_or(boundary)
                })
            };
            let label_tokens: BTreeSet<String> = shared_tokens(label).into_iter().collect();
            let common = label_tokens.intersection(&terms).count();
            let chars: Vec<char> = lower.chars().collect();
            let interior = chars.windows(4).skip(1).any(|w| {
                w.iter().all(|c| is_cjk(*c)) && query_lower.contains(&w.iter().collect::<String>())
            });
            close |= common >= 3 && (common * 4 >= label_tokens.len() * 3 || interior);
        }

        // In passive prompt recall:
        // - `Auto` (harvested) items remain strict against topic/title to avoid noise.
        // - `Manual` and `Agent` items allow full-text BM25 body matches so curated
        //   knowledge is actually found even when the user does not repeat the title.
        if recall_mode && item.origin == RecordOrigin::Auto && !exact && !close {
            continue;
        }

        let scope_tier = u8::from(item.scope != RecordScope::Colony);
        let match_tier = if exact {
            0u8
        } else if close {
            1u8
        } else {
            2u8
        };
        hits.push((scope_tier, match_tier, row.score, item));
    }

    hits.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then_with(|| a.2.total_cmp(&b.2))
    });
    Ok(hits.into_iter().map(|(_, _, _, item)| item).collect())
}
