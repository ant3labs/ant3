//! Shared multilingual text tokenization and FTS5 query construction.
//!
//! Pre-tokenizes CJK via `jieba-rs` plus CJK bigrams and retains complete Latin
//! identifiers alongside camelCase sub-tokens so SQLite FTS5 (`unicode61`)
//! retrieves Chinese, English, and code identifiers accurately.

use std::collections::BTreeSet;

pub fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af | 0x20000..=0x323af
    )
}

static SEGMENTER: std::sync::LazyLock<jieba_rs::Jieba> =
    std::sync::LazyLock::new(jieba_rs::Jieba::new);

pub fn tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    if s.chars().any(is_cjk) {
        out.extend(
            SEGMENTER
                .cut(s, false)
                .into_iter()
                .filter(|w| w.chars().all(is_cjk) && w.chars().count() > 2)
                .map(String::from),
        );
    }
    let mut prior = None;
    let mut word = String::new();
    let mut part = String::new();
    for c in s.chars().chain([' ']) {
        if c.is_alphanumeric() && !is_cjk(c) {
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
            if is_cjk(c) {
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

/// Format text for storage into an FTS5 `unicode61` column.
pub fn fts_text(s: &str) -> String {
    tokens(s).join(" ")
}

/// Build a bounded FTS5 `OR` MATCH expression preserving both head and tail terms
/// of long inputs (so trailing user questions after quoted passages still match).
pub fn fts_or_query(q: &str, max_terms: usize) -> Option<String> {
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
    let mut terms = BTreeSet::new();
    let words = tokens(&query);
    let limit = max_terms.clamp(1, 96);
    for t in words.iter().rev().take(32).chain(words.iter()).cloned() {
        if t.len() <= 96 {
            terms.insert(t);
        }
        if terms.len() == limit {
            break;
        }
    }
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}
