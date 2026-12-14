//! Derive research checks from observed work, even if an agent never used
//! planning tools. Candidate links are leads only and never authorize a fetch.
use ant3::Turn;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Lead {
    title: String,
    queries: BTreeSet<String>,
    score: usize,
    last_query: usize,
}

#[derive(Default)]
struct Evidence {
    searches: BTreeSet<String>,
    leads: BTreeMap<String, Lead>,
    attempted: BTreeSet<String>,
    readable: BTreeSet<String>,
    partial: BTreeSet<String>,
    assessed: bool,
    draft: bool,
}

fn link(value: &Value) -> Option<String> {
    let mut url = reqwest::Url::parse(value.as_str()?.trim()).ok()?;
    if url.scheme() != "https"
        || url.domain().is_none()
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > 512
    {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

// Reward a specific title matching several query terms across languages.
// Repeated appearances matter only across distinct queries.
fn overlap(query: &str, title: &str) -> usize {
    let title = title.to_lowercase();
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2 && title.contains(w))
        .collect::<BTreeSet<_>>()
        .len()
}

impl Evidence {
    fn observe(&mut self, name: &str, args: &Value, out: &Value) {
        match name {
            "web_search" => {
                let Some(q) = args["query"].as_str() else {
                    return;
                };
                let query = q
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase();
                if query.is_empty() {
                    return;
                }
                self.searches.insert(query.clone());
                // Duplicate pages and weak batches do not corroborate a lead.
                if out["weak_match"]==true || out["new_urls"]==0 { return; }
                for row in out["results"].as_array().into_iter().flatten().take(12) {
                    let Some(url) = link(&row["url"]) else {
                        continue;
                    };
                    let title: String = row["title"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(120)
                        .collect();
                    let score = overlap(&query, &title);
                    let lead = self.leads.entry(url).or_default();
                    if lead.queries.insert(query.clone()) {
                        lead.last_query = self.searches.len();
                    }
                    if score > lead.score || lead.title.is_empty() {
                        lead.title = title;
                        lead.score = score;
                    }
                }
            }
            "web_fetch" => {
                let Some(url) = link(&args["url"]) else {
                    return;
                };
                self.attempted.insert(url.clone());
                if out["error"].is_string()
                    || out["found"] == false
                    || out["needs_render"] == true
                    || out["format"] == "links"
                    || out["text"].as_str().is_none_or(|s| s.trim().is_empty())
                {
                    return;
                }
                if out["truncated"] == true || out["source_truncated"] == true {
                    self.partial.insert(url.clone());
                }
                self.readable.insert(url);
            }
            "platform.board.swarm" if out["coverage"].is_object() => self.assessed = true,
            "write" | "edit" | "platform.workspace.write" if out["error"].is_null() => {
                self.draft = true
            }
            _ => {}
        }
    }

    fn substantial(&self) -> bool {
        self.searches.len() >= 3 || self.attempted.len() >= 5
    }

    fn summary(&self) -> Value {
        let mut leads = self
            .leads
            .iter()
            .filter(|(u, l)| !self.attempted.contains(*u) && (l.score >= 2 || l.queries.len() >= 2))
            .collect::<Vec<_>>();
        leads.sort_by_key(|(_, l)| std::cmp::Reverse((l.score + l.queries.len().min(3), l.score)));
        // Preserve a concise match for the newest question alongside
        // high-frequency pages. Repeated syndication can crowd out originals.
        if let Some((index, _)) = leads
            .iter()
            .enumerate()
            .filter(|(_, (_, l))| l.score >= 2 && l.last_query == self.searches.len())
            .min_by_key(|(_, (_, l))| l.title.chars().count() * 100 / l.score)
        {
            leads[..=index].rotate_right(1);
        }
        let candidates = leads
            .iter()
            .take(4)
            .map(|(url, lead)| {
                json!({
                    "url":url,"title":lead.title,"searches":lead.queries.len()
                })
            })
            .collect::<Vec<_>>();
        json!({"distinct_searches":self.searches.len(),"fetch_targets":self.attempted.len(),
            "with_text":self.readable.len(),"without_text":self.attempted.len()-self.readable.len(),
            "partial_reads":self.partial.len(),"untrusted_unopened_leads":candidates})
    }
}

/// At most one prompt per stage, scoped to this request's durable history.
/// No timer, model-specific instructions, or changes to the cached tool prefix.
pub fn checkpoint(history: &[Turn], can_coordinate: bool) -> Option<Value> {
    // Once a draft check has run the auditor is the next consumer. Skip
    // replaying earlier searches for unrelated calls and delivery steps.
    let new_tools = history
        .iter()
        .rev()
        .take_while(|t| !matches!(t, Turn::Assistant(_)));
    if !new_tools.into_iter().any(|t| matches!(t,Turn::Tools(items) if items.iter().any(|o|
        matches!(o.call.name.as_str(),"web_search"|"web_fetch"|"write"|"edit"|"platform.workspace.write")))) {
        return None;
    }
    if history
        .iter()
        .rev()
        .any(|t| matches!(t,Turn::Context(v) if v["research_review"]["stage"]=="draft"))
    {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut reviewed_searches = 0;
    let mut evidence = Evidence::default();
    for turn in history {
        match turn {
            Turn::Context(v) => {
                if let Some(stage) = v["research_review"]["stage"].as_str() {
                    seen.insert(stage);
                    reviewed_searches = evidence.searches.len();
                }
            }
            Turn::Tools(items) => {
                for o in items {
                    evidence.observe(&o.call.name, &o.call.arguments, &o.output.content);
                }
            }
            _ => {}
        }
    }
    if !evidence.substantial() {
        return None;
    }
    let (stage, check) = if evidence.draft {
        (
            "draft",
            "Check the actual draft against the request and evidence. Repair material gaps with targeted edits before publishing. Distinguish attempted, inaccessible and uninspected sources. Do not regenerate unchanged material.",
        )
    } else if seen.contains("evidence") && evidence.searches.len() > reviewed_searches {
        (
            "follow_up",
            "New leads appeared after the first check. Inspect a relevant original if it can resolve a remaining material gap. Reuse existing evidence and avoid redundant reads.",
        )
    } else if evidence.attempted.len() >= 3 {
        (
            "evidence",
            "Check material claims against original passages. Review relevant unopened leads and incomplete reads under existing permissions. If support is missing, try a different source or method. Skip irrelevant or redundant leads. State remaining limits.",
        )
    } else {
        (
            "scope",
            "Identify the independent user goals, useful primary sources and stopping conditions. Resolve the highest-impact unknowns first.",
        )
    };
    if seen.contains(stage) {
        return None;
    }
    let mut review = json!({"stage":stage,"check":check,"observed_in_this_run":evidence.summary()});
    if can_coordinate && !evidence.assessed && !evidence.draft {
        review["coordination"] = json!(
            "For a multi-part goal use platform.board.swarm assess to track objectives and evidence. Delegate independent gaps only when useful within budget. Stay solo for coupled work."
        );
    }
    Some(review)
}

/// Recompute from the original observations, never from agent-authored text.
pub(crate) fn for_audit(report: &Value) -> Option<Value> {
    let mut evidence = Evidence::default();
    for item in report["observations"].as_array()? {
        if let Some(name) = item["call"]["name"].as_str() {
            evidence.observe(name, &item["call"]["arguments"], &item["output"]["content"]);
        }
    }
    evidence.substantial().then(|| evidence.summary())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ant3::{Call, Observation, ToolOutput};
    fn receipt(name: &str, args: Value, content: Value) -> Turn {
        Turn::Tools(vec![Observation {
            call: Call {
                id: "example".into(),
                name: name.into(),
                arguments: args,
            },
            output: ToolOutput {
                changed: false,
                content,
            },
        }])
    }
    fn search(q: &str) -> Turn {
        receipt(
            "web_search",
            json!({"query":q}),
            json!({"results":[
                {"title":"Repeated articles about an unrelated topic","url":"https://example.org/post"},
                {"title":"target release","url":"https://example.org/target#details"},
                {"title":"target release","url":"https://user:secret@example.org/private"}
            ]}),
        )
    }

    #[test]
    fn a_late_concise_result_survives_repeated_headlines() {
        let repeated: Vec<_> = (0..6)
            .map(|i| {
                json!({"title":"project annual update news summary",
            "url":format!("https://example.org/news{i}")})
            })
            .collect();
        let mut rows = Vec::new();
        for q in [
            "project annual update",
            "project news summary",
            "project annual news",
        ] {
            rows.push(receipt(
                "web_search",
                json!({"query":q}),
                json!({"results":repeated}),
            ));
        }
        let mut mixed = repeated.clone();
        mixed.push(json!({"title":"project update","url":"https://example.org/source"}));
        rows.push(receipt(
            "web_search",
            json!({"query":"project annual update summary"}),
            json!({"results":mixed}),
        ));
        let review = checkpoint(&rows, true).unwrap();
        assert_eq!(
            review["observed_in_this_run"]["untrusted_unopened_leads"][0]["url"],
            "https://example.org/source"
        );
    }
    #[test]
    fn checkpoints_follow_observed_work_without_repeats_or_mandatory_recruiting() {
        let mut h = vec![search("alpha"), search("ALPHA"), search("beta")];
        assert!(checkpoint(&h, true).is_none());
        h.push(search("gamma"));
        let scope = checkpoint(&h, false).unwrap();
        assert_eq!(scope["stage"], "scope");
        assert!(scope.get("coordination").is_none());
        assert!(checkpoint(&h, true).unwrap()["coordination"].is_string());
        h.push(Turn::Context(json!({"research_review":scope})));
        assert!(checkpoint(&h, true).is_none());
        for (i, c) in [
            json!({"found":false,"text":""}),
            json!({"text":"body","truncated":true}),
            json!({"error":"denied"}),
        ]
        .into_iter()
        .enumerate()
        {
            h.push(receipt(
                "web_fetch",
                json!({"url":format!("https://example.org/{i}")}),
                c,
            ));
        }
        let review = checkpoint(&h, true).unwrap();
        assert_eq!(review["stage"], "evidence");
        assert_eq!(review["observed_in_this_run"]["with_text"], 1);
        assert_eq!(review["observed_in_this_run"]["without_text"], 2);
        assert_eq!(review["observed_in_this_run"]["partial_reads"], 1);
        h.push(Turn::Context(json!({"research_review":review})));
        h.push(search("target release"));
        let late = checkpoint(&h, true).unwrap();
        assert_eq!(late["stage"], "follow_up");
        assert_eq!(
            late["observed_in_this_run"]["untrusted_unopened_leads"][0]["url"],
            "https://example.org/target"
        );
        assert!(!late.to_string().contains("secret"));
        h.push(Turn::Context(json!({"research_review":late})));
        h.push(search("another query"));
        assert!(checkpoint(&h, true).is_none());
        h.push(receipt(
            "web_fetch",
            json!({"url":"https://example.org/target"}),
            json!({"text":"verified"}),
        ));
        h.push(receipt("write", json!({}), json!({"path":"draft"})));
        let draft = checkpoint(&h, true).unwrap();
        assert_eq!(draft["stage"], "draft");
        assert!(!draft.to_string().contains("/target"));
        h.push(Turn::Context(json!({"research_review":draft})));
        assert!(checkpoint(&h, true).is_none());
    }
}
