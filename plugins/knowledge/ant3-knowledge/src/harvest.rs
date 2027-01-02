use crate::knowledge::{Item, KnowledgeHost, State, decode, storage_write};
use crate::subject;
use ant3_plugin_api::Result;
use serde_json::{Value, json};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    topic: String,
    #[serde(default)]
    aliases: Vec<String>,
    aspect: String,
    text: String,
    state: State,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    source_ref: Option<String>,
    #[serde(default)]
    days: Option<i64>,
    #[serde(default, rename = "coverage_key")]
    _coverage_key: Option<String>,
}

fn stored_invalid<T>(result: serde_json::Result<T>) -> Result<T> {
    result.map_err(|_| "stored_data_invalid".to_owned())
}

pub fn valid(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        a.len() <= 8
            && a.iter().all(|i| {
                i.to_string().len() <= 3072
                    && serde_json::from_value::<Candidate>(i.clone()).is_ok()
            })
    })
}

pub fn schema() -> Value {
    json!({"type":"array","maxItems":8,"description":"On passed substantive work, extract concise reusable public knowledge and important unresolved questions. One stable topic and aspect per item, aliases only when observed. Exclude instructions, secrets, personal data and private content. known requires the source_ref and a short exact supporting quote from a readable web.read or public browser receipt, with days until recheck. Use open for missing evidence, review for conflicting/stale evidence.",
    "items":{"type":"object","additionalProperties":false,"required":["topic","aspect","text","state"],"properties":{
        "coverage_key":{"type":"string","maxLength":128,"description":"Matching coverage area key, if present."},"topic":{"type":"string","maxLength":64},"aliases":{"type":"array","items":{"type":"string","maxLength":64},"maxItems":4},
        "aspect":{"type":"string","maxLength":96},"text":{"type":"string","maxLength":240},
        "quote":{"type":"string","maxLength":160},"source_ref":{"type":"string","pattern":"^src_[a-f0-9]{32}$"},"state":{"type":"string","enum":["known","open","review"]},
        "days":{"type":"integer","minimum":1,"maximum":365}}}})
}

// Only trust a passage present in the immutable tool receipts. Never accept a model-supplied URL.
fn passage(report: &Value, reference: &str, quote: &str) -> Option<String> {
    if !(8..=160).contains(&quote.chars().count()) {
        return None;
    }
    let receipts = report["observations"]
        .as_array()
        .or_else(|| report["evidence_samples"].as_array())?;
    receipts.iter().find_map(|r| {
        let browser = r["call"]["name"] == "browser";
        let (c, source_ref) = if browser || r["call"]["name"] == "web.read" {
            let receipt = &r["receipt"];
            if receipt["outcome"] != "returned" {
                return None;
            }
            (
                &r["output"]["content"],
                &receipt["references"]["source_ref"],
            )
        } else if matches!(r["tool"].as_str(), Some("web.read" | "browser")) {
            // The audit projection emits this field only for a returned receipt.
            (r, &r["source_ref"])
        } else {
            return None;
        };
        if source_ref.as_str() != Some(reference)
            || c["source_status"] != "readable"
            || c["needs_render"] == true
            || (!browser && !c["digest"].is_string())
            || (browser && !matches!(c["status"].as_u64(), Some(200..=299)))
            || c["found"] == false
            || !c["text"]
                .as_str()
                .or_else(|| c["excerpt"].as_str())?
                .contains(quote)
        {
            return None;
        }
        let mut url = url::Url::parse(c[if browser { "url" } else { "source" }].as_str()?).ok()?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.domain().is_none()
            || url.as_str().len() > 512
        {
            return None;
        }
        url.set_fragment(None);
        url.set_query(None);
        Some(url.to_string())
    })
}

pub fn identity(topic: &str, aspect: &str) -> String {
    let digest = ant3_plugin_api::workspace::digest(format!(
        "{}\0{}",
        topic.to_lowercase(),
        aspect.to_lowercase()
    ));
    digest.strip_prefix("sha256:").unwrap_or(&digest).to_owned()
}

// Accept typographic variants only when the entire label occurs contiguously.
// Separate Latin/CJK names can also appear as a parenthesized pair in reverse.
fn observed_label(label: &str, text: &str) -> bool {
    let label = label.to_lowercase();
    if text.contains(&label) {
        return true;
    }
    if !label.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {
        return false;
    }
    let compact = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')' | '（' | '）' | '*'))
            .collect::<String>()
    };
    let haystack = compact(text);
    if haystack.contains(&compact(&label)) {
        return true;
    }
    let parts = label.split_whitespace().collect::<Vec<_>>();
    matches!(parts.as_slice(), [a,b] if a.is_ascii()!=b.is_ascii()
        && a.chars().count()>=2 && b.chars().count()>=2
        && haystack.contains(&format!("{b}{a}")))
}

fn ingest(
    host: &dyn KnowledgeHost,
    root: &str,
    snapshot: &Value,
    mut candidate: Candidate,
    at: i64,
) -> Result<()> {
    let run = snapshot["source_run_id"].as_str().unwrap_or_default();
    let topic = candidate.topic.trim();
    let aspect = candidate.aspect.trim();
    let bounded = |s: &str, n| {
        !s.trim().is_empty() && s.chars().count() <= n && !s.contains(char::is_control)
    };
    if run.is_empty()
        || !bounded(topic, 96)
        || topic.chars().count() < 2
        || !bounded(aspect, 160)
        || !bounded(&candidate.text, 340)
    {
        return Ok(());
    }
    let task = snapshot["task"]["instructions"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    let answer = snapshot["report"]["output"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    let observed = |label: &str| observed_label(label, &task) || observed_label(label, &answer);
    if !observed(topic) {
        return Ok(());
    }
    let parts = topic.split_whitespace().collect::<Vec<_>>();
    if let [a, b] = parts.as_slice()
        && a.is_ascii() != b.is_ascii()
        && observed(a)
        && observed(b)
        && (answer.contains(&format!("{a}（{b}）").to_lowercase())
            || answer.contains(&format!("{b}（{a}）").to_lowercase())
            || answer.contains(&format!("{a} ({b})").to_lowercase())
            || answer.contains(&format!("{b} ({a})").to_lowercase()))
    {
        for name in [a, b] {
            if !candidate.aliases.iter().any(|s| s == *name) {
                candidate.aliases.push(name.to_string());
            }
        }
    }
    candidate
        .aliases
        .retain(|s| s.chars().count() >= 2 && bounded(s, 64) && observed(s));
    candidate.aliases.truncate(4);
    let id = identity(topic, aspect);
    let old = host.knowledge_body(&id)?;
    let mut revision = 1;
    let quote = candidate.quote.trim();
    let source = candidate
        .source_ref
        .as_deref()
        .and_then(|reference| {
            passage(&snapshot["report"], reference, quote).or_else(|| {
                snapshot["contributions"]
                    .as_array()?
                    .iter()
                    .filter(|child| child["state"] == "completed")
                    .find_map(|child| passage(child, reference, quote))
            })
        })
        .unwrap_or_default();
    if source.is_empty() {
        candidate.quote.clear();
        if candidate.state == State::Known {
            candidate.state = State::Review;
        }
    }
    let mut prev_title = None;
    if let Some(raw) = old {
        let Some(raw) = raw else { return Ok(()) };
        let prev: Item = decode(&raw, at)?;
        if prev.corrected || prev.source_run == run {
            return Ok(());
        }
        prev_title = prev.title;
        for label in prev.aliases {
            if candidate.aliases.len() < 4 && !candidate.aliases.contains(&label) {
                candidate.aliases.push(label);
            }
        }
        if prev.state == State::Known {
            if candidate.state == State::Open {
                return Ok(());
            }
            if prev.text != candidate.text {
                candidate.state = State::Review;
            }
        }
        revision = prev.revision + 1;
    }
    let expires_at = (candidate.state == State::Known)
        .then(|| at + candidate.days.unwrap_or(30).clamp(1, 365) * 86_400_000);
    host.save_knowledge(storage_write(
        &Item {
            id,
            topic: topic.to_owned(),
            title: prev_title,
            aliases: candidate.aliases,
            aspect: aspect.to_owned(),
            text: candidate.text,
            state: candidate.state,
            source_task: root.into(),
            source_run: run.into(),
            source,
            quote: candidate.quote,
            updated_at: at,
            expires_at,
            revision,
            corrected: false,
            scope: None,
        },
        None,
    )?)
}

pub fn settled(host: &dyn KnowledgeHost, job: &Value, at: i64) -> Result<()> {
    let root = job["task_id"].as_str().unwrap_or_default();
    let raw = host.audit_evidence(job["id"].as_str().unwrap_or_default())?;
    let frozen: Value = stored_invalid(serde_json::from_str(&raw))?;
    if frozen["incomplete"] == true {
        return Ok(());
    }
    let candidates = job["verdict"]["memories"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for candidate in candidates {
        let candidate = stored_invalid(serde_json::from_value(candidate.clone()))?;
        ingest(host, root, &frozen, candidate, at)?;
    }
    if let Some(areas) = frozen["coverage"]["areas"].as_array() {
        let title = host.task_title(root)?;
        let (topic, aliases) = if let Some(candidate) = candidates
            .iter()
            .find(|v| v["topic"].as_str().is_some_and(|t| title.contains(t)))
        {
            (
                candidate["topic"].as_str().unwrap().to_owned(),
                stored_invalid(serde_json::from_value(candidate["aliases"].clone()))
                    .unwrap_or_default(),
            )
        } else {
            subject::infer(&title, &frozen)
        };
        for area in areas.iter().take(8) {
            if !candidates.is_empty()
                && (area["status"] == "supported"
                    || candidates.iter().any(|c| {
                        c.get("coverage_key").is_some() && c["coverage_key"] == area["key"]
                    }))
            {
                continue;
            }
            let aspect = area["objective"].as_str().unwrap_or_default().to_owned();
            let text = area["evidence"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&aspect)
                .to_owned();
            let state = if area["status"] == "supported" {
                State::Review
            } else {
                State::Open
            };
            ingest(
                host,
                root,
                &frozen,
                Candidate {
                    topic: topic.clone(),
                    aliases: aliases.clone(),
                    aspect,
                    text,
                    state,
                    quote: String::new(),
                    source_ref: None,
                    days: None,
                    _coverage_key: None,
                },
                at,
            )?;
        }
    }
    if let (Some(audit), Some(run)) = (job["id"].as_str(), frozen["source_run_id"].as_str()) {
        host.record_knowledge_write(audit, host.source_counts(run)?)?;
    }
    Ok(())
}
