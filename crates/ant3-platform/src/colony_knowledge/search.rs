//! Pre-tokenize CJK (unicode61 treats an entire sentence as one word).
//! Retain complete identifiers alongside their constituent words.
use super::*;
use rusqlite::Connection;
use std::collections::BTreeSet;

fn cjk(c: char) -> bool {
    matches!(c as u32,0x3040..=0x30ff|0x3400..=0x9fff|0xac00..=0xd7af|0x20000..=0x323af)
}

static SEGMENTER: std::sync::LazyLock<jieba_rs::Jieba> =
    std::sync::LazyLock::new(jieba_rs::Jieba::new);
pub(crate) fn tokens(s: &str) -> Vec<String> {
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

pub(super) fn index(tx: &Transaction<'_>, row: i64, item: Option<&Item>) -> PResult<()> {
    tx.execute("DELETE FROM colony_recall WHERE rowid=?", [row])?;
    if let Some(i) = item {
        let labels = format!("{} {} {}", i.topic, i.title.as_deref().unwrap_or_default(), i.aliases.join(" "));
        tx.execute(
            "INSERT INTO colony_recall(rowid,topic,aspect,content) VALUES(?,?,?,?)",
            params![
                row,
                tokens(&labels).join(" "),
                tokens(&i.aspect).join(" "),
                tokens(&i.text).join(" ")
            ],
        )?;
    }
    Ok(())
}

pub(super) fn ranked(db: &Connection, q: &str, strict: bool) -> PResult<Vec<Item>> {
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
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM colony_knowledge WHERE body IS NOT NULL)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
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
    let mut stmt = db.prepare(
        "SELECT k.body FROM colony_recall JOIN colony_knowledge k ON k.rowid=colony_recall.rowid
        WHERE colony_recall MATCH ? ORDER BY bm25(colony_recall,10,4,1),k.updated_at DESC LIMIT 96",
    )?;
    let mut hits = Vec::new();
    let q = query.to_lowercase();
    let joined = q.split_whitespace().collect::<String>();
    for row in stmt.query_map([expr], |r| r.get::<_, String>(0))? {
        let item = decode(&row?)?;
        let labels = std::iter::once(&item.topic).chain(item.title.iter()).chain(item.aliases.iter());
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
            let chars=lower.chars().collect::<Vec<_>>();
            let interior=chars.windows(4).skip(1).any(|w|w.iter().all(|c|cjk(*c)) && q.contains(&w.iter().collect::<String>()));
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

#[test]
fn jieba_terms_are_indexed_alongside_bigrams_and_reused_at_query_time() {
    let db = Store::memory().unwrap();
    let item = Item {
        id: "example".into(),
        title: None,
        topic: "中国科学院".into(),
        aspect: "计算机科学".into(),
        text: "自然语言".into(),
        aliases: vec![],
        state: State::Open,
        source_task: "task".into(),
        source_run: "run".into(),
        source: String::new(),
        quote: String::new(),
        updated_at: now(),
        expires_at: None,
        revision: 1,
        corrected: false,
    };
    db.transaction(|tx| save(tx, &item)).unwrap();
    let query = "中国科学院的自然语言研究";
    let words = tokens(query);
    for term in ["中国科学院", "自然语言", "科学", "语言"] {
        assert!(words.iter().any(|word| word == term), "{term}");
        let count: i64 = db
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM colony_recall WHERE colony_recall MATCH ?",
                [term],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "{term}");
    }
    assert_eq!(db.recall_knowledge(query).unwrap().len(), 1);
}
