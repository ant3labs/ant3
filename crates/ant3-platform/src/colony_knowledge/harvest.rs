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

#[cfg(test)]
mod tests {
    use super::*;
    fn store() -> Store {
        Store::open(std::path::Path::new(":memory:")).unwrap()
    }
    fn add(db: &Store, name: &str, alias: &str, run: &str, text: &str, quote: &str) {
        let frozen = json!({"task":{"instructions":name},"source_run_id":run,"report":{"output":alias,"observations":[
            {"call":{"name":"web_fetch"},"output":{"content":{"text":"这是已查到的一份技术资料","digest":"sha256:abc","source":"https://example.org/info?secret=redact"}}}
        ]}});
        db.transaction(|tx| {
            ingest(
                tx,
                "task",
                &frozen,
                Candidate {
                    topic: name.into(),
                    aliases: vec![alias.into()],
                    aspect: "版本信息".into(),
                    text: text.into(),
                    state: State::Known,
                    quote: quote.into(),
                    days: Some(7),
                    _coverage_key: None,
                },
            )
        })
        .unwrap();
    }
    #[test]
    fn subject_variants_require_contiguous_evidence() {
        assert!(observed_label("Orchid 兰花", "厂商兰花（orchid）"));
        assert!(observed_label("北风AI平台", "北风 ai 平台"));
        assert!(!observed_label("Orchid 兰花", "兰花与其他厂商 orchid"));
        assert!(!observed_label("BlueSky", "blue sky"));
    }
    #[test]
    fn multilingual_recall_and_precision() {
        let db = store();
        for (topic, alias) in [
            ("仰望汽车", "Yangwang"),
            ("上海银行", "Bank of Shanghai"),
            ("上海国投", ""),
            ("流形空间", ""),
            ("Ant3Runtime", "蚁群内核"),
            ("比亚迪", "BYD"),
            ("云栖材料", ""),
        ] {
            add(&db, topic, alias, "one", "技术资料", "未被读取的材料");
        }
        for (q, target) in [
            ("查一下仰望汽车销量", "仰望汽车"),
            ("YANGWANG history", "仰望汽车"),
            ("比亚迪的最新动态", "比亚迪"),
            ("研究一下byd", "比亚迪"),
            ("蚁群内核之前的结论？", "Ant3Runtime"),
            ("Ant3Runtime changes", "Ant3Runtime"),
            ("上海银行最近怎么样", "上海银行"),
            ("流形空间创始人", "流形空间"),
            ("云栖材料技术资料", "云栖材料"),
        ] {
            let hits = db.recall_knowledge(q).unwrap();
            assert_eq!(hits[0]["topic"], target, "{q}");
            assert_eq!(hits.len(), 1, "{q}");
        }
        for q in ["上海天气", "新版技术资料", "car BYDesign", "\" OR *", "'"] {
            assert!(db.recall_knowledge(q).unwrap().is_empty(), "{q}");
        }
        assert_eq!(db.knowledge("仰望", 0).unwrap()[0].topic, "仰望汽车");
    }

    #[test]
    fn provenance_conflict_expiry_correction_and_tombstone() {
        let db = store();
        let put = |run: &str, text: &str, quote: &str| add(&db, "测试项目", "", run, text, quote);
        let read = || db.knowledge("", 0).unwrap().remove(0);
        let quote = "已查到的一份技术资料";
        put("one", "错误来源", "从未查到的技术资料");
        assert_eq!(read().state, State::Review);
        put("two", "初版", quote);
        let i = read();
        assert_eq!(i.source, "https://example.org/info");
        assert_eq!(i.state, State::Known);
        put("three", "冲突", quote);
        assert_eq!(read().state, State::Review);
        put("four", "复核通过", quote);
        db.transaction(|tx| {
            tx.execute(
                "UPDATE colony_knowledge SET body=json_set(body,'$.expires_at',1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(read().state, State::Review);
        assert!(
            db.change_knowledge(&i.id, Change::Forget { revision: 1 })
                .is_err()
        );
        db.change_knowledge(
            &i.id,
            Change::Correct {
                revision: 4,
                title: Some("测试规范".into()),
                text: "人工修订".into(),
            },
        )
        .unwrap();
        put("five", "别的结论", quote);
        assert_eq!(read().text, "人工修订");
        assert_eq!(db.knowledge("测试规范", 0).unwrap()[0].id, i.id);
        assert!(db.knowledge("冲突", 0).unwrap().is_empty());
        db.change_knowledge(&i.id, Change::Forget { revision: 5 })
            .unwrap();
        put("six", "晚到的结论", quote);
        assert!(db.recall_knowledge("测试项目").unwrap().is_empty());
        assert!(db.knowledge("", 0).unwrap().is_empty());
    }
}

#[test]
fn shared_sentence_prefix_is_not_a_subject() {
    let db = Store::memory().unwrap();
    for topic in ["你知道仰望汽车吗", "你知道比亚迪吗", "你知道海尔吗"] {
        let frozen = json!({"task":{"instructions":topic},"source_run_id":"one"});
        db.transaction(|tx| {
            ingest(
                tx,
                "root",
                &frozen,
                Candidate {
                    topic: topic.into(),
                    aliases: vec![],
                    aspect: "公开资料".into(),
                    state: State::Open,
                    text: "缺少财务证据".into(),
                    quote: String::new(),
                    days: None,
                    _coverage_key: None,
                },
            )
        })
        .unwrap();
    }
    assert!(
        db.recall_knowledge("你知道另一家企业吗")
            .unwrap()
            .is_empty()
    );
    assert_eq!(db.recall_knowledge("再查仰望汽车的资料").unwrap().len(), 1);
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
