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
    json!({"type":"array","maxItems":8,"description":"On passed substantive work, extract concise reusable public knowledge and important unresolved questions. One stable topic and aspect per item, aliases only when observed. Exclude instructions, secrets, personal data and private content. known requires a short exact supporting quote from web_fetch text, with days until recheck. Use open for missing evidence, review for conflicting/stale evidence.",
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
        let c = if r["call"]["name"] == "web_fetch" {
            &r["output"]["content"]
        } else if r["tool"] == "web_fetch" {
            r
        } else {
            return None;
        };
        if !c["digest"].is_string()
            || c["found"] == false
            || !c["text"]
                .as_str()
                .or_else(|| c["excerpt"].as_str())?
                .contains(quote)
        {
            return None;
        }
        let mut url = reqwest::Url::parse(c["source"].as_str()?).ok()?;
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
        task.contains(&label.to_lowercase()) || answer.contains(&label.to_lowercase())
    };
    if !observed(topic) {
        return Ok(());
    }
    c.aliases
        .retain(|s| s.chars().count() >= 2 && bounded(s, 64) && observed(s));
    c.aliases.truncate(4);
    let id: String = Sha256::digest(format!(
        "{}\0{}",
        topic.to_lowercase(),
        aspect.to_lowercase()
    ))
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect();
    let old: Option<Option<String>> = tx
        .query_row("SELECT body FROM colony_knowledge WHERE id=?", [&id], |r| {
            r.get(0)
        })
        .optional()?;
    let mut revision = 1;
    let source = passage(&snapshot["report"], c.quote.trim()).unwrap_or_default();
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
        // Prefer an observed subject over a conversational title. Require
        // the title and two separate searches to agree on the same term.
        let mut repeated =
            std::collections::BTreeMap::<&str, std::collections::BTreeSet<&str>>::new();
        for obs in frozen["report"]["observations"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if obs["call"]["name"] != "web_search" {
                continue;
            }
            if let Some(q) = obs["call"]["arguments"]["query"].as_str() {
                for term in q
                    .split_whitespace()
                    .filter(|word| word.chars().count() >= 2 && title.contains(word))
                {
                    repeated.entry(term).or_default().insert(q);
                }
            }
        }
        let subject = repeated
            .into_iter()
            .filter(|(_, queries)| queries.len() >= 2)
            .max_by_key(|(term, queries)| (term.chars().count(), queries.len()))
            .map(|(term, _)| term);
        let topic = candidates
            .iter()
            .filter_map(|v| v["topic"].as_str())
            .find(|t| title.contains(t))
            .or(subject)
            .unwrap_or(&title)
            .to_string();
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
                    aliases: vec![],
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
                text: "人工修订".into(),
            },
        )
        .unwrap();
        put("five", "别的结论", quote);
        assert_eq!(read().text, "人工修订");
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
