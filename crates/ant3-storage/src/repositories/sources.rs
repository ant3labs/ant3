//! Persistence for the public information-source directory.

use crate::source_terms::{index_text, query_terms};
use crate::{Database, PResult, fault};
use ant3_plugin_api::source::{Change, Metadata};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::{Value, json};

const COOLING: &str = "(failures>0 AND last_attempt_at>unixepoch()-min(3600,300*failures))";
const SOURCE_COLUMNS: &str = "s.domain,url,name,kind,search_template,topics,languages,origin,
    last_outcome,last_attempt_at,last_success_at,last_useful_at,reads,useful,failures,
    coalesce(c.revision,0),c.deleted_at";
const SOURCE_RANK_SQL: &str =
    "SELECT source_key,bm25(information_source_search,0.0,6.0,4.0,3.0,0.5) AS score
     FROM information_source_search";

fn match_expression(text: &str, min_chars: usize) -> Option<String> {
    let terms = query_terms(text, min_chars);
    (!terms.is_empty()).then(|| {
        terms
            .into_iter()
            .map(|term| format!("\"{term}\""))
            .collect::<Vec<_>>()
            .join(" OR ")
    })
}

fn insert_index(
    tx: &Transaction<'_>,
    domain: &str,
    name: &str,
    topics: &str,
    languages: &str,
) -> PResult<()> {
    let index_tags = |tags: &str| -> PResult<String> {
        let tags: Vec<String> = serde_json::from_str(tags)?;
        Ok(index_text(&tags.join(" ")))
    };
    tx.execute(
        "INSERT INTO information_source_search(source_key,domain,name,topics,languages)
         VALUES(?1,?2,?3,?4,?5)",
        params![
            domain,
            index_text(domain),
            index_text(name),
            index_tags(topics)?,
            index_tags(languages)?
        ],
    )?;
    Ok(())
}

fn refresh_index(tx: &Transaction<'_>, domain: &str) -> PResult<()> {
    let (name, topics, languages): (String, String, String) = tx.query_row(
        "SELECT name,topics,languages FROM information_source WHERE domain=?1",
        [domain],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    tx.execute(
        "DELETE FROM information_source_search WHERE source_key=?1",
        [domain],
    )?;
    insert_index(tx, domain, &name, &topics, &languages)
}

pub(crate) fn backfill_index(tx: &Transaction<'_>) -> PResult<()> {
    let mut statement = tx.prepare(
        "SELECT domain,name,topics,languages FROM information_source
         WHERE domain NOT IN (SELECT source_key FROM information_source_search)",
    )?;
    let missing = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (domain, name, topics, languages) in missing {
        insert_index(tx, &domain, &name, &topics, &languages)?;
    }
    Ok(())
}

fn entry(row: &Row<'_>) -> rusqlite::Result<Value> {
    let text = |index: usize| row.get::<_, String>(index);
    let number = |index: usize| row.get::<_, Option<i64>>(index);
    Ok(json!({
        "domain": text(0)?, "url": text(1)?, "name": text(2)?, "kind": text(3)?,
        "search_template": row.get::<_, Option<String>>(4)?,
        "topics": serde_json::from_str::<Value>(&text(5)?).unwrap_or_default(),
        "languages": serde_json::from_str::<Value>(&text(6)?).unwrap_or_default(),
        "origin": text(7)?, "last_outcome": text(8)?,
        "last_attempt_at": number(9)?, "last_success_at": number(10)?,
        "last_useful_at": number(11)?, "reads": number(12)?,
        "useful": number(13)?, "failures": number(14)?,
        "revision": row.get::<_, i64>(15)?, "deleted_at": number(16)?,
    }))
}

fn write_metadata(
    tx: &Transaction<'_>,
    domain: &str,
    source: &Metadata,
    create: bool,
) -> PResult<()> {
    let sql = if create {
        "INSERT INTO information_source(domain,url,name,kind,search_template,topics,languages,origin)
         VALUES(?1,?2,?3,?4,?5,?6,?7,'discovered')"
    } else {
        "UPDATE information_source SET url=?2,name=?3,kind=?4,search_template=?5,
            topics=?6,languages=?7,updated_at=unixepoch() WHERE domain=?1"
    };
    tx.execute(
        sql,
        params![
            domain,
            source.url,
            source.name,
            source.kind.as_str(),
            source.search_template,
            json!(source.topics).to_string(),
            json!(source.languages).to_string()
        ],
    )?;
    refresh_index(tx, domain)
}

impl Database {
    pub fn list_sources(
        &self,
        kind: &str,
        query: &str,
        limit: u64,
        offset: u64,
        explore: bool,
        include_deleted: bool,
    ) -> PResult<(Vec<Value>, bool)> {
        let order = if explore {
            "last_attempt_at,s.domain".to_owned()
        } else {
            format!(
                "{COOLING} ASC,(last_useful_at IS NOT NULL) DESC,
                 useful DESC,last_success_at DESC,reads DESC,s.rowid"
            )
        };
        let indexed = match_expression(query, 1);
        let connection = self.lock()?;
        let mut statement = connection.prepare(&format!(
            "WITH matched AS MATERIALIZED (
                {SOURCE_RANK_SQL} WHERE ?6 IS NOT NULL AND information_source_search MATCH ?6
             )
             SELECT {SOURCE_COLUMNS} FROM information_source s
             LEFT JOIN information_source_catalog_state c ON c.domain=s.domain
             LEFT JOIN matched m ON m.source_key=s.domain
             WHERE (?1='' OR kind=?1) AND (?5 OR c.deleted_at IS NULL)
               AND (m.score IS NOT NULL
                    OR instr(lower(name||' '||s.domain||' '||topics||' '||languages),lower(?2))>0)
             ORDER BY (lower(s.domain)=lower(?2) OR lower(name)=lower(?2)) DESC,
                      (m.score IS NULL),m.score,{order} LIMIT ?3 OFFSET ?4"
        ))?;
        let mut entries = statement
            .query_map(
                params![kind, query, limit + 1, offset, include_deleted, indexed],
                entry,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let more = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        Ok((entries, more))
    }

    pub fn change_source(&self, domain: &str, change: &Change, key: &str) -> PResult<Value> {
        let fingerprint = serde_json::to_string(change)?;
        self.immediate_transaction(|tx| {
            if let Some((prior, response)) =
                crate::repositories::commands::command_response(tx, "source.catalog", key)?
            {
                return if prior == fingerprint {
                    Ok(serde_json::from_str(&response)?)
                } else {
                    Err(fault(409, "idempotency_conflict"))
                };
            }
            let current = tx.query_row(
                "SELECT coalesce(c.revision,0),c.deleted_at IS NOT NULL FROM information_source s
                 LEFT JOIN information_source_catalog_state c ON c.domain=s.domain WHERE s.domain=?1",
                [domain],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
            ).optional()?;
            let (revision, deleted) = match change {
                Change::Create { source, .. } => {
                    if current.is_some() { return Err(fault(409, "source_already_exists")); }
                    write_metadata(tx, domain, source, true)?;
                    (1, false)
                }
                Change::Update { revision, .. }
                | Change::Delete { revision, .. }
                | Change::Restore { revision, .. } => {
                    let (current_revision, was_deleted) =
                        current.ok_or_else(|| fault(404, "source_not_found"))?;
                    if *revision != current_revision { return Err(fault(409, "source_revision_changed")); }
                    let restoring = matches!(change, Change::Restore { .. });
                    if restoring != was_deleted {
                        return Err(fault(409, if was_deleted { "source_deleted" } else { "source_active" }));
                    }
                    if let Change::Update { source, .. } = change {
                        write_metadata(tx, domain, source, false)?;
                    }
                    (current_revision + 1, matches!(change, Change::Delete { .. }))
                }
            };
            tx.execute(
                "INSERT INTO information_source_catalog_state(domain,revision,deleted_at)
                 VALUES(?1,?2,CASE WHEN ?3 THEN unixepoch() END)
                 ON CONFLICT(domain) DO UPDATE SET revision=excluded.revision,deleted_at=excluded.deleted_at",
                params![domain, revision, deleted],
            )?;
            let source = tx.query_row(
                &format!("SELECT {SOURCE_COLUMNS} FROM information_source s
                          JOIN information_source_catalog_state c ON c.domain=s.domain WHERE s.domain=?1"),
                [domain],
                entry,
            )?;
            let response = json!({"action":change.action(),"source":source,"untrusted_content":true});
            tx.execute(
                "INSERT INTO commands(scope,key,fingerprint,response) VALUES('source.catalog',?1,?2,?3)",
                params![key, fingerprint, response.to_string()],
            )?;
            crate::repositories::events::append_tx(
                tx, "source.catalog_changed", domain,
                &json!({"action":change.action(),"revision":revision}), crate::now(),
            )?;
            Ok(response)
        })
    }

    pub fn source_candidates(&self, task: &str, words: &str) -> PResult<Vec<Value>> {
        let indexed = match_expression(task, 2);
        let rank_order =
            "cooling,relevance DESC,(score IS NULL),score,useful DESC,last_success_at DESC,domain";
        let connection = self.lock()?;
        let mut statement = connection.prepare(&format!(
            "WITH matched AS MATERIALIZED (
                {SOURCE_RANK_SQL} WHERE ?3 IS NOT NULL AND information_source_search MATCH ?3
             ),
             candidates AS (
                SELECT s.domain,kind,topics,reads,useful,last_outcome,origin,last_success_at,
                    m.score,
                    {COOLING} AS cooling,
                    CASE WHEN instr(?1,lower(s.domain))>0 OR instr(?1,lower(name))>0 THEN 2
                         WHEN EXISTS (SELECT 1 FROM json_each(topics) WHERE
                            CASE WHEN value NOT GLOB '*[^a-zA-Z0-9]*'
                                 THEN instr(?2,' '||lower(value)||' ')>0
                                 ELSE instr(?1,lower(value))>0 END) THEN 1 ELSE 0 END AS relevance
                FROM information_source s LEFT JOIN information_source_catalog_state c ON c.domain=s.domain
                LEFT JOIN matched m ON m.source_key=s.domain
                WHERE c.deleted_at IS NULL AND kind!='search'
                  AND (origin='builtin' OR useful>0 OR c.revision IS NOT NULL)
            ), ranked AS (
                SELECT *, row_number() OVER (PARTITION BY origin ORDER BY {rank_order}) AS pos
                FROM candidates WHERE origin='builtin' OR relevance>0 OR score IS NOT NULL
            )
            SELECT domain,kind,topics,reads,useful,last_outcome,origin FROM ranked
            WHERE origin='builtin' OR pos<=4
            ORDER BY {rank_order} LIMIT 12"
        ))?;
        let mut rows = statement.query(params![task, words, indexed])?;
        let mut candidates = Vec::new();
        while let Some(row) = rows.next()? {
            let text = |index: usize| row.get::<_, String>(index);
            candidates.push(json!([
                text(0)?,
                text(1)?,
                serde_json::from_str::<Value>(&text(2)?)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                text(5)?,
                text(6)?
            ]));
        }
        Ok(candidates)
    }

    pub fn record_site(
        &self,
        host: &str,
        outcome: &str,
        kind: Option<&str>,
        topics: &[&str],
    ) -> PResult<bool> {
        if host.len() > 253
            || !host.contains('.')
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            return Err(fault(400, "invalid_public_origin"));
        }
        self.immediate_transaction(|tx| {
            let discovered = outcome == "readable"
                && tx.execute(
                    "INSERT OR IGNORE INTO information_source(domain,url,name,kind,origin)
                     VALUES(?1,'https://'||?1||'/',?1,'other','discovered')",
                    [host],
                )? != 0;
            let changed = tx.execute(
                "UPDATE information_source SET
                    kind=CASE WHEN origin='discovered' AND NOT EXISTS (
                        SELECT 1 FROM information_source_catalog_state c WHERE c.domain=?1
                    ) THEN coalesce(?3,kind) ELSE kind END,
                    topics=CASE WHEN origin='discovered' AND ?4!='[]' AND NOT EXISTS (
                        SELECT 1 FROM information_source_catalog_state c WHERE c.domain=?1
                    ) THEN (
                        SELECT json_group_array(value) FROM (
                            SELECT value FROM (SELECT value,key AS pos FROM json_each(?4)
                                UNION ALL SELECT value,key+4 FROM json_each(information_source.topics))
                            GROUP BY value COLLATE NOCASE ORDER BY min(pos) LIMIT 6
                        )
                    ) ELSE topics END,
                    reads=reads+(?2='readable'), useful=useful+(?2='useful'),
                    last_useful_at=CASE WHEN ?2='useful' THEN unixepoch() ELSE last_useful_at END,
                    failures=CASE WHEN ?2='readable' THEN 0
                        WHEN ?2 IN ('useful','empty') THEN failures ELSE failures+1 END,
                    last_attempt_at=CASE WHEN ?2='useful' THEN last_attempt_at ELSE unixepoch() END,
                    last_success_at=CASE WHEN ?2='readable' THEN unixepoch() ELSE last_success_at END,
                    last_outcome=?2,updated_at=unixepoch()
                 WHERE domain=?1 AND (?2!='useful' OR reads>0)
                   AND NOT EXISTS (SELECT 1 FROM information_source_catalog_state c
                                   WHERE c.domain=?1 AND c.deleted_at IS NOT NULL)",
                params![host, outcome, kind, json!(topics).to_string()],
            )?;
            if discovered || (changed > 0 && !topics.is_empty()) {
                refresh_index(tx, host)?;
            }
            Ok(changed > 0)
        })
    }
}
