use super::*;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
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
    days: Option<i64>,
    #[serde(default, rename = "coverage_key")]
    _coverage_key: Option<String>,
}
pub(crate) fn valid(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        a.len() <= 8
            && a.iter().all(|i| {
                i.to_string().len() <= 3072
                    && serde_json::from_value::<Candidate>(i.clone()).is_ok()
            })
    })
}

pub(crate) fn schema() -> Value {
    json!({"type":"array","maxItems":8,"description":"On passed substantive work, extract concise reusable public knowledge and important unresolved questions. One stable topic and aspect per item, aliases only when observed. Exclude instructions, secrets, personal data and private content. known requires a short exact supporting quote from web_fetch or public browser text, with days until recheck. Use open for missing evidence, review for conflicting/stale evidence.",
    "items":{"type":"object","additionalProperties":false,"required":["topic","aspect","text","state"],"properties":{
        "coverage_key":{"type":"string","maxLength":128,"description":"Matching coverage area key, if present."},"topic":{"type":"string","maxLength":64},"aliases":{"type":"array","items":{"type":"string","maxLength":64},"maxItems":4},
        "aspect":{"type":"string","maxLength":96},"text":{"type":"string","maxLength":240},
        "quote":{"type":"string","maxLength":160},"state":{"type":"string","enum":["known","open","review"]},
        "days":{"type":"integer","minimum":1,"maximum":365}}}})
}

// Only trust a passage present in the immutable tool receipts. Never accept a model-supplied URL.
fn passage(report: &Value, quote: &str) -> Option<String> {
    if !(8..=160).contains(&quote.chars().count()) {
        return None;
    }
    let receipts = report["observations"]
        .as_array()
        .or_else(|| report["evidence_samples"].as_array())?;
    receipts.iter().find_map(|r| {
        let browser = r["call"]["name"] == "browser";
        let c = if browser || r["call"]["name"] == "web_fetch" {
            &r["output"]["content"]
        } else if r["tool"] == "web_fetch" {
            r
        } else {
            return None;
        };
        if c["needs_render"] == true || (!browser && !c["digest"].is_string())
            || (browser && !matches!(c["status"].as_u64(), Some(200..=299)))
            || c["found"] == false
            || !c["text"]
                .as_str()
                .or_else(|| c["excerpt"].as_str())?
                .contains(quote)
        {
            return None;
        }
        let mut url =
            reqwest::Url::parse(c[if browser { "url" } else { "source" }].as_str()?).ok()?;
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

pub(super) fn identity(topic: &str, aspect: &str) -> String {
    Sha256::digest(format!(
        "{}\0{}",
        topic.to_lowercase(),
        aspect.to_lowercase()
    ))
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect()
}

// Accept typographic variants only when the entire label occurs contiguously.
// Separate Latin/CJK names can also appear as a parenthesized pair in reverse.
fn observed_label(label: &str, text: &str) -> bool {
    let label = label.to_lowercase();
    if text.contains(&label) { return true; }
    if !label.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {return false;}
    let compact = |s:&str| s.chars().filter(|c| !c.is_whitespace()
        && !matches!(c,'(' | ')' | '（' | '）' | '*')).collect::<String>();
    let haystack = compact(text);
    if haystack.contains(&compact(&label)) {return true;}
    let parts = label.split_whitespace().collect::<Vec<_>>();
    matches!(parts.as_slice(), [a,b] if a.is_ascii()!=b.is_ascii()
        && a.chars().count()>=2 && b.chars().count()>=2
        && haystack.contains(&format!("{b}{a}")))
}

fn ingest(tx: &Transaction<'_>, root: &str, snapshot: &Value, mut c: Candidate) -> PResult<()> {
    let run = snapshot["source_run_id"].as_str().unwrap_or_default();
    let topic = c.topic.trim();
    let aspect = c.aspect.trim();
    let bounded = |s: &str, n| {
        !s.trim().is_empty() && s.chars().count() <= n && !s.contains(char::is_control)
    };
    if run.is_empty()
        || !bounded(topic, 96)
        || topic.chars().count() < 2
        || !bounded(aspect, 160)
        || !bounded(&c.text, 340)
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
    let observed = |label: &str| {
        observed_label(label, &task) || observed_label(label, &answer)
    };
    if !observed(topic) {
        return Ok(());
    }
    // Index the independently observed local spelling of a bilingual pair.
    let parts = topic.split_whitespace().collect::<Vec<_>>();
    if let [a,b] = parts.as_slice()
        && a.is_ascii()!=b.is_ascii() && observed(a) && observed(b)
        && (answer.contains(&format!("{a}（{b}）").to_lowercase())
          || answer.contains(&format!("{b}（{a}）").to_lowercase())
          || answer.contains(&format!("{a} ({b})").to_lowercase())
          || answer.contains(&format!("{b} ({a})").to_lowercase())) {
        for name in [a,b] {
            if !c.aliases.iter().any(|s| s==*name) {c.aliases.push(name.to_string());}
        }
    }
    c.aliases
        .retain(|s| s.chars().count() >= 2 && bounded(s, 64) && observed(s));
    c.aliases.truncate(4);
    let id = identity(topic, aspect);
    let mut prev_title = None;
    let old: Option<Option<String>> = tx
        .query_row("SELECT body FROM colony_knowledge WHERE id=?", [&id], |r| {
            r.get(0)
        })
        .optional()?;
    let mut revision = 1;
    let quote = c.quote.trim();
    let source = passage(&snapshot["report"], quote).or_else(|| {
        snapshot["contributions"].as_array()?.iter()
            .filter(|child|child["state"]=="completed")
            .find_map(|child|passage(child, quote))
    }).unwrap_or_default();
    if source.is_empty() {
        c.quote.clear();
        if c.state == State::Known {
            c.state = State::Review;
        }
    }
    if let Some(raw) = old {
        let Some(raw) = raw else { return Ok(()) };
        let prev = decode(&raw)?;
        if prev.corrected || prev.source_run == run {
            return Ok(());
        }
        prev_title = prev.title;
        for label in prev.aliases {
            if c.aliases.len() < 4 && !c.aliases.contains(&label) {
                c.aliases.push(label);
            }
        }
        if prev.state == State::Known {
            if c.state == State::Open {
                return Ok(());
            }
            if prev.text != c.text {
                c.state = State::Review;
            }
        }
        revision = prev.revision + 1;
    }
    let at = now();
    let expires_at =
        (c.state == State::Known).then(|| at + c.days.unwrap_or(30).clamp(1, 365) * 86_400_000);
    save(
        tx,
        &Item {
            id,
            topic: topic.to_owned(),
            title: prev_title,
            aliases: c.aliases,
            aspect: aspect.to_owned(),
            text: c.text,
            state: c.state,
            source_task: root.into(),
            source_run: run.into(),
            source,
            quote: c.quote,
            updated_at: at,
            expires_at,
            revision,
            corrected: false,
        },
    )
}

pub(crate) fn settled(tx: &Transaction<'_>, job: &Value) -> PResult<()> {
    let root = job["task_id"].as_str().unwrap();
    let raw: String = tx.query_row(
        "SELECT evidence FROM board_verifications WHERE id=?",
        [job["id"].as_str()],
        |r| r.get(0),
    )?;
    let frozen: Value = serde_json::from_str(&raw)?;
    if frozen["incomplete"] == true {
        return Ok(());
    }

    let candidates = job["verdict"]["memories"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for v in candidates {
        ingest(tx, root, &frozen, serde_json::from_value(v.clone())?)?;
    }
    // Older reviewers may not emit candidates. Preserve gaps without inferring facts.
    if let Some(areas) = frozen["coverage"]["areas"].as_array() {
        let title = tx.query_row("SELECT title FROM board_tasks WHERE id=?", [root], |r| {
            r.get::<_, String>(0)
        })?;
        let (topic, aliases) = if let Some(c) = candidates
            .iter()
            .find(|v| v["topic"].as_str().is_some_and(|t| title.contains(t)))
        {
            (
                c["topic"].as_str().unwrap().to_owned(),
                serde_json::from_value(c["aliases"].clone()).unwrap_or_default(),
            )
        } else {
            subject::infer(&title, &frozen)
        };
        for a in areas.iter().take(8) {
            if !candidates.is_empty()
                && (a["status"] == "supported"
                    || candidates
                        .iter()
                        .any(|c| c.get("coverage_key").is_some() && c["coverage_key"] == a["key"]))
            {
                continue;
            }
            let aspect = a["objective"].as_str().unwrap_or_default().to_string();
            let text = a["evidence"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&aspect)
                .to_string();
            let state = if a["status"] == "supported" {
                State::Review
            } else {
                State::Open
            };
            ingest(
                tx,
                root,
                &frozen,
                Candidate {
                    topic: topic.clone(),
                    aliases: aliases.clone(),
                    aspect,
                    text,
                    state,
                    quote: String::new(),
                    days: None,
                    _coverage_key: None,
                },
            )?;
        }
    }
    if let (Some(audit),Some(run))=(job["run_id"].as_str(), frozen["source_run_id"].as_str()){
        let counts:Value=tx.query_row("SELECT count(*),count(*) FILTER(WHERE json_extract(body,'$.state')='known'),count(*) FILTER(WHERE json_extract(body,'$.state')='review'),count(*) FILTER(WHERE json_extract(body,'$.state')='open') FROM colony_knowledge WHERE json_extract(body,'$.source_run')=?",[run],|r|Ok(json!({"items":r.get::<_,i64>(0)?,"known":r.get::<_,i64>(1)?,"review":r.get::<_,i64>(2)?,"open":r.get::<_,i64>(3)?})))?;
        crate::store::event(tx,"knowledge.write",audit,counts)?;
    }
    Ok(())
}

// Only re-key unedited first-revision fallback entries that exactly match their
// frozen evidence. Preserve history and never overwrite a correction or tombstone.
pub(crate) fn repair_subjects(tx: &Transaction<'_>) -> PResult<()> {
    let mut stmt = tx.prepare(
        "SELECT DISTINCT t.id,t.title,v.id FROM colony_knowledge k
       JOIN board_tasks t ON t.id=json_extract(k.body,'$.source_task')
       JOIN board_verifications v ON v.task_id=t.id AND v.state='passed'
       WHERE k.revision=1 AND k.body IS NOT NULL AND json_extract(k.body,'$.source')=''
       AND coalesce(json_array_length(v.verdict,'$.memories'),0)=0",
    )?;
    let jobs = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (root, title, job) in jobs {
        let raw: String = tx.query_row(
            "SELECT evidence FROM board_verifications WHERE id=?",
            [job],
            |r| r.get(0),
        )?;
        let Ok(frozen) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let (topic, aliases) = subject::infer(&title, &frozen);
        if topic == title
            || topic.chars().count() > 96
            || !frozen["task"]["instructions"]
                .as_str()
                .is_some_and(|s| s.contains(&topic))
        {
            continue;
        }
        let mut items=tx.prepare("SELECT body FROM colony_knowledge WHERE revision=1 AND json_extract(body,'$.source_task')=?")?;
        let items = items
            .query_map([&root], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for raw in items {
            let mut item = decode(&raw)?;
            if item.corrected
                || item.state == State::Known
                || !item.aliases.is_empty()
                || !item.quote.is_empty()
                || item.source_run != frozen["source_run_id"]
                || item.topic == topic
                || !topic.contains(&item.topic)
                || !frozen["coverage"]["areas"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|a| a["objective"] == item.aspect && a["evidence"] == item.text)
            {
                continue;
            }
            let id = identity(&topic, &item.aspect);
            if tx.execute("UPDATE colony_knowledge SET id=?1 WHERE id=?2 AND NOT EXISTS(SELECT 1 FROM colony_knowledge WHERE id=?1)",params![id,item.id])?==0{continue}
            item.id = id;
            item.revision += 1;
            item.topic = topic.clone();
            item.aliases = aliases.clone();
            save(tx, &item)?;
        }
    }
    Ok(())
}
