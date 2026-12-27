//! Pre-tokenize CJK (unicode61 treats an entire sentence as one word).
//! Retain complete identifiers alongside their constituent words.
use crate::knowledge::{Item, KnowledgeHost, decode};
use ant3_plugin_api::Result;
use std::collections::BTreeSet;

fn cjk(c: char) -> bool {
    matches!(c as u32,0x3040..=0x30ff|0x3400..=0x9fff|0xac00..=0xd7af|0x20000..=0x323af)
}

static SEGMENTER: std::sync::LazyLock<jieba_rs::Jieba> =
    std::sync::LazyLock::new(jieba_rs::Jieba::new);

pub fn tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    if s.chars().any(cjk) {
        out.extend(
            SEGMENTER
                .cut(s, false)
                .into_iter()
                .filter(|w| w.chars().all(cjk) && w.chars().count() > 2)
                .map(String::from),
        );
    }
    let mut prior = None;
    let mut word = String::new();
    let mut part = String::new();
    for c in s.chars().chain([' ']) {
        if c.is_alphanumeric() && !cjk(c) {
            if c.is_uppercase() && part.ends_with(char::is_lowercase) {
                if part.len() > 1 {
                    out.push(part.to_lowercase());
                }
                part.clear();
            }
            part.push(c);
            word.push(c);
            prior = None;
        } else {
            if part != word && part.len() > 1 {
                out.push(part.to_lowercase());
            }
            if word.chars().count() > 1 {
                out.push(word.to_lowercase());
            }
            word.clear();
            part.clear();
            if cjk(c) {
                if let Some(p) = prior {
                    out.push(format!("{p}{c}"));
                }
                prior = Some(c);
            } else {
                prior = None;
            }
        }
    }
    out
}

pub(super) fn ranked(
    host: &dyn KnowledgeHost,
    q: &str,
    strict: bool,
    at: i64,
) -> Result<Vec<Item>> {
    // Bound both parsing cost and MATCH expression size. Preserve a trailing
    // question even when the request starts with a long quoted passage.
    let mut query = q.chars().take(1024).collect::<String>();
    if query.len() < q.len() {
        query.push(' ');
        let tail = q[query.len() - 1..]
            .chars()
            .rev()
            .take(1024)
            .collect::<Vec<_>>();
        query.extend(tail.into_iter().rev());
    }
    if !host.has_knowledge()? {
        return Ok(vec![]);
    }
    let mut terms = BTreeSet::new();
    let words = tokens(&query);
    for t in words.iter().rev().take(32).chain(words.iter()).cloned() {
        if t.len() <= 96 {
            terms.insert(t);
        }
        if terms.len() == 96 {
            break;
        }
    }
    if terms.is_empty() {
        return Ok(vec![]);
    }
    let expr = terms
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    let mut hits = Vec::new();
    let q = query.to_lowercase();
    let joined = q.split_whitespace().collect::<String>();
    for raw in host.ranked_bodies(&expr)? {
        let item = decode(&raw, at)?;
        let labels = std::iter::once(&item.topic)
            .chain(item.title.iter())
            .chain(item.aliases.iter());
        let mut exact = false;
        let mut close = false;
        for label in labels {
            let lower = label.to_lowercase();
            exact |= if lower.chars().any(cjk) {
                joined.contains(&lower.split_whitespace().collect::<String>())
            } else {
                q.match_indices(&lower).any(|(at, _)| {
                    let boundary = |c: char| !c.is_alphanumeric() || cjk(c);
                    q[..at].chars().next_back().is_none_or(boundary)
                        && q[at + lower.len()..].chars().next().is_none_or(boundary)
                })
            };
            let tokens = tokens(label).into_iter().collect::<BTreeSet<_>>();
            let common = tokens.intersection(&terms).count();
            // A multi-character phrase inside a conversational label can
            // match even when the surrounding question is worded differently.
            let chars = lower.chars().collect::<Vec<_>>();
            let interior = chars
                .windows(4)
                .skip(1)
                .any(|w| w.iter().all(|c| cjk(*c)) && q.contains(&w.iter().collect::<String>()));
            close |= common >= 3 && (common * 4 >= tokens.len() * 3 || interior);
        }
        // Avoid injecting unrelated tasks based solely on generic body words.
        if strict && !exact && !close {
            continue;
        }
        hits.push((!exact, item));
    }
    hits.sort_by_key(|(partial, _)| *partial);
    Ok(hits.into_iter().map(|(_, item)| item).collect())
}
