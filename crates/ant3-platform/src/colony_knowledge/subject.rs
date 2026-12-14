//! Fallback only when the reviewer omitted a subject. Join adjacent parts of
//! the title that recur across searches, without treating a parent as an alias.
use super::*;
use std::collections::BTreeSet;

pub(super) fn infer(title: &str, frozen: &Value) -> (String, Vec<String>) {
    let report = &frozen["report"];
    let queries = report["observations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["call"]["name"] == "web_search")
        .filter_map(|r| r["call"]["arguments"]["query"].as_str())
        .map(|q| {
            q.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        })
        .collect::<BTreeSet<_>>();
    let words = queries
        .iter()
        .flat_map(|q| q.split_whitespace())
        .filter(|w| w.chars().count() >= 2 && title.contains(w))
        .collect::<BTreeSet<_>>();
    let repeated = words
        .into_iter()
        .filter(|w| {
            queries
                .iter()
                .filter(|q| q.split_whitespace().any(|s| s == *w))
                .take(2)
                .count()
                == 2
        })
        .collect::<Vec<_>>();
    let mut best = "";
    let mut parts = vec![];
    for (i, _) in title.char_indices() {
        let mut rest = &title[i..];
        let mut found = vec![];
        while let Some(w) = repeated
            .iter()
            .filter(|w| rest.starts_with(**w))
            .max_by_key(|w| w.len())
        {
            found.push(*w);
            rest = &rest[w.len()..];
            let phrase = &title[i..title.len() - rest.len()];
            if phrase.chars().count() > best.chars().count() {
                best = phrase;
                parts = found.clone();
            }
            rest = rest.trim_start();
        }
    }
    if best.is_empty() {
        return (title.into(), vec![]);
    }
    let mut aliases = vec![];
    if parts.len() >= 3 {
        let suffix = best[parts[0].len()..].trim();
        if suffix.chars().count() >= 4 {
            aliases.push(suffix.into());
        }
    }
    // An emphasized name in the introduction needs independent search support.
    // Restrict aliases to compound names, never a lone shared token or a number.
    let intro = report["output"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(1200)
        .collect::<String>();
    for label in intro.split("**").skip(1).step_by(2).map(str::trim) {
        if aliases.len() >= 4 {
            break;
        }
        if label.chars().count() > 64
            || label.is_empty()
            || best.contains(label)
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || c == ' ' || c == '-')
            || aliases
                .iter()
                .any(|s: &String| s.eq_ignore_ascii_case(label))
        {
            continue;
        }
        let lower = label.to_lowercase();
        let compound = label
            .split_whitespace()
            .filter(|s| s.chars().any(char::is_alphabetic))
            .count()
            >= 2;
        let shared = parts.iter().skip(1).any(|w| label.contains(w));
        if !(compound || shared) {
            continue;
        }
        let corroborated = queries
            .iter()
            .filter(|q| {
                if compound {
                    format!(" {q} ").contains(&format!(" {lower} "))
                } else {
                    q.replace(' ', "").contains(&lower)
                }
            })
            .take(2)
            .count()
            == 2;
        if corroborated {
            aliases.push(label.into())
        }
    }
    (best.into(), aliases)
}

#[test]
fn compound_subject_requires_more_than_parent_name() {
    let frozen = json!({"report":{"output":"**ACME GLIDER** **Other Brand** **云端飞船**",
        "observations":(["蓝星 飞船 旗舰 规格","蓝星 飞船 旗舰 历史","Acme Glider data","ACME GLIDER launch","云端 飞船 旗舰","云端 飞船 技术"].map(|q|json!({"call":{"name":"web_search","arguments":{"query":q}}})))}});
    let (name, aliases) = infer("了解蓝星飞船旗舰吗", &frozen);
    assert_eq!(name, "蓝星飞船旗舰");
    assert_eq!(aliases, ["飞船旗舰", "ACME GLIDER", "云端飞船"]);
}
