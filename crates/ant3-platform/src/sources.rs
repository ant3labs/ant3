//! Public origins and observed availability, separate from task and page contents.
use crate::{domain::*, store::Store};
use rusqlite::params;
use serde_json::{Value, json};

const COOLING: &str = "(failures>0 AND last_attempt_at>unixepoch()-min(3600,300*failures))";

impl Store {
    pub fn information_sources(&self, args: &Value) -> PResult<Value> {
        let query = args["query"].as_str().unwrap_or("").trim();
        let kind = args["kind"].as_str().unwrap_or("");
        let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 50);
        let offset = args["offset"].as_u64().unwrap_or(0).min(u32::MAX as u64);
        let order = if args["explore"] == true {
            "last_attempt_at,domain".to_owned()
        } else {
            format!("{COOLING} ASC,
             (last_useful_at IS NOT NULL) DESC,useful DESC,last_success_at DESC,reads DESC,rowid")
        };
        self.transaction(|tx|{
            let mut stmt=tx.prepare(&format!("SELECT domain,url,name,kind,search_template,topics,languages,origin,
                last_outcome,last_attempt_at,last_success_at,last_useful_at,reads,useful,failures
                FROM information_source WHERE (?1='' OR kind=?1)
                AND instr(lower(name||' '||domain||' '||topics||' '||languages),lower(?2))>0
                ORDER BY {order} LIMIT ?3 OFFSET ?4"))?;
            let mut entries=stmt.query_map(params![kind,query,limit+1,offset],|r|{
                let text=|n:usize| r.get::<_,String>(n);
                let num=|n:usize| r.get::<_,Option<i64>>(n);
                Ok(json!({"domain":text(0)?,"url":text(1)?,"name":text(2)?,"kind":text(3)?,
                  "search_template":r.get::<_,Option<String>>(4)?,
                  "topics":serde_json::from_str::<Value>(&text(5)?).unwrap_or_default(),
                  "languages":serde_json::from_str::<Value>(&text(6)?).unwrap_or_default(),
                  "origin":text(7)?,"last_outcome":text(8)?,"last_attempt_at":num(9)?,"last_success_at":num(10)?,
                  "last_useful_at":num(11)?,"reads":num(12)?,"useful":num(13)?,"failures":num(14)?}))
            })?.collect::<Result<Vec<_>,_>>()?;
            let more=entries.len()>limit as usize;
            entries.truncate(limit as usize);
            Ok(json!({"sources":entries,"next_offset":more.then_some(offset+limit),"untrusted_content":true}))
        })
    }

    /// Keep the small built-in directory visible even without a lexical match.
    /// Only surface learned sites that were useful and match this task.
    pub fn source_candidates(&self, task: &str) -> PResult<Vec<Value>> {
        let task = task.to_lowercase();
        // Match ASCII labels as words, including when adjacent to Chinese text.
        let mut words = String::from(" ");
        for word in task.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()) {
            words.push_str(word);
            words.push(' ');
        }
        self.transaction(|tx| {
            let mut stmt = tx.prepare(&format!(
                "WITH candidates AS (
                    SELECT domain,kind,topics,reads,useful,last_outcome,origin,last_success_at,
                        {COOLING} AS cooling,
                        CASE WHEN instr(?1,lower(domain))>0 OR instr(?1,lower(name))>0 THEN 2
                             WHEN EXISTS (SELECT 1 FROM json_each(topics) WHERE
                                CASE WHEN value NOT GLOB '*[^a-zA-Z0-9]*'
                                     THEN instr(?2,' '||lower(value)||' ')>0
                                     ELSE instr(?1,lower(value))>0 END) THEN 1
                             ELSE 0 END AS relevance
                    FROM information_source WHERE kind!='search' AND (origin='builtin' OR useful>0)
                 ), ranked AS (
                    SELECT *, row_number() OVER (PARTITION BY origin ORDER BY
                        cooling,relevance DESC,useful DESC,last_success_at DESC,domain) AS pos
                    FROM candidates WHERE origin='builtin' OR relevance>0
                 )
                 SELECT domain,kind,topics,reads,useful,last_outcome,origin
                 FROM ranked WHERE origin='builtin' OR pos<=4
                 ORDER BY cooling,relevance DESC,useful DESC,last_success_at DESC,domain
                 LIMIT 12"
            ))?;
            let mut rows = stmt.query([task, words])?;
            let mut candidates = Vec::new();
            while let Some(row) = rows.next()? {
                let text = |n: usize| row.get::<_, String>(n);
                candidates.push(json!([
                    text(0)?, text(1)?, serde_json::from_str::<Value>(&text(2)?)?,
                    row.get::<_, i64>(3)?, row.get::<_, i64>(4)?, text(5)?, text(6)?
                ]));
            }
            Ok(candidates)
        })
    }

    pub fn observe_site(&self, host: &str, outcome: &str, kind: Option<&str>) -> PResult<()> {
        self.record_site(host, outcome, kind, &[])
    }

    pub fn mark_useful_site(&self, host: &str, kind: Option<&str>, topics: &[&str]) -> PResult<()> {
        self.record_site(host, "useful", kind, topics)
    }

    fn record_site(&self, host: &str, outcome: &str, kind: Option<&str>, topics: &[&str]) -> PResult<()> {
        if host.len() > 253
            || !host.contains('.')
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            return Err(fault(400, "invalid_public_origin"));
        }
        self.transaction(|tx|{
            if outcome=="readable"{
                tx.execute("INSERT OR IGNORE INTO information_source(domain,url,name,kind,origin)
                    VALUES(?1,'https://'||?1||'/',?1,'other','discovered')",[host])?;
            }
            let changed=tx.execute("UPDATE information_source SET
                kind=CASE WHEN origin='discovered' THEN coalesce(?3,kind) ELSE kind END,
                topics=CASE WHEN origin='discovered' AND ?4!='[]' THEN (
                    SELECT json_group_array(value) FROM (
                        SELECT value FROM (SELECT value,key AS pos FROM json_each(?4) UNION ALL
                                           SELECT value,key+4 FROM json_each(information_source.topics))
                        GROUP BY value COLLATE NOCASE ORDER BY min(pos) LIMIT 6
                    )
                ) ELSE topics END,
                reads=reads+(?2='readable'), useful=useful+(?2='useful'),
                last_useful_at=CASE WHEN ?2='useful' THEN unixepoch() ELSE last_useful_at END,
                failures=CASE WHEN ?2='readable' THEN 0 WHEN ?2 IN ('useful','empty') THEN failures ELSE failures+1 END,
                last_attempt_at=CASE WHEN ?2='useful' THEN last_attempt_at ELSE unixepoch() END,
                last_success_at=CASE WHEN ?2='readable' THEN unixepoch() ELSE last_success_at END,
                last_outcome=?2,updated_at=unixepoch()
                WHERE domain=?1 AND (?2!='useful' OR reads>0)",params![host,outcome,kind,json!(topics).to_string()])?;
            if outcome=="useful" && changed==0{return Err(fault(400,"source_not_observed"))}
            Ok(())
        })
    }
}
