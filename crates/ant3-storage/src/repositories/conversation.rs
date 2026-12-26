//! Storage-owned conversation snapshots and history read models.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

const TURN: &str = "json_object('task_id',t.id,'title',t.title,'user',t.instructions,'state',t.state,'reply',coalesce(json_extract(t.result,'$.output'),(SELECT json_extract(r.review_result,'$.output') FROM runs r WHERE r.review_task_id=t.id ORDER BY r.review_created_at DESC,r.review_order DESC LIMIT 1)),'review',(SELECT json_object('decision',r.review_decision,'feedback',r.review_feedback) FROM runs r WHERE r.review_task_id=t.id AND r.review_author_kind='operator' ORDER BY r.review_created_at DESC,r.review_order DESC LIMIT 1))";

pub fn turn(tx: &Transaction<'_>, id: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            &format!("SELECT {TURN} FROM board_tasks t WHERE t.id=? AND t.parent_id IS NULL"),
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

#[derive(Clone, Debug)]
pub struct ArtifactRow {
    pub id: String,
    pub name: String,
    pub digest: String,
    pub bytes: usize,
    pub content: Option<String>,
}
pub fn delivered_artifacts(
    tx: &Transaction<'_>,
    task: &str,
    reply: &str,
) -> PResult<Vec<ArtifactRow>> {
    let mut statement=tx.prepare("SELECT a.id,a.name,a.digest,a.bytes,CASE WHEN a.kind='file' AND a.bytes<=262144 THEN a.content END FROM board_members b JOIN runs r ON r.id=b.run_id JOIN workspace_artifacts a ON a.run_id=r.id WHERE b.root_id=? AND r.state='completed' AND instr(?, '(ant3-artifact:'||a.id||')')>0 ORDER BY a.created_at DESC,a.rowid DESC LIMIT 5")?;
    statement
        .query_map(params![task, reply], |row| {
            Ok(ArtifactRow {
                id: row.get(0)?,
                name: row.get(1)?,
                digest: row.get(2)?,
                bytes: row.get(3)?,
                content: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn prior_outlines(tx: &Transaction<'_>, root: &str) -> PResult<Vec<String>> {
    let mut statement=tx.prepare("SELECT f.value FROM board_conversation_context c,json_each(c.snapshot,'$.recent_turns') t,json_each(t.value,'$.readable_artifacts') f WHERE c.task_id=? AND json_type(f.value,'$.outline')='array' ORDER BY t.key DESC LIMIT 3")?;
    statement
        .query_map([root], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn delivery_entry(
    tx: &Transaction<'_>,
    source_run: &str,
    reader_run: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx.query_row("SELECT c.snapshot,author.root_id FROM board_members reader JOIN board_tasks t ON t.id=reader.claimed_task_id AND t.run_id=reader.run_id AND t.state='running' JOIN board_conversation_context c ON c.task_id=reader.root_id JOIN board_members author ON author.run_id=? WHERE reader.run_id=?", params![source_run,reader_run], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
}

pub type ReplyTarget = (String, String, String, Option<String>);
pub fn reply_target(
    tx: &Transaction<'_>,
    source: &str,
    instance: &str,
) -> PResult<Option<ReplyTarget>> {
    Ok(tx.query_row("SELECT i.preset_name,i.preset_version,t.instructions,json_extract(r.report,'$.output') FROM board_members m JOIN instances i ON i.id=m.instance_id JOIN runs r ON r.id=m.run_id AND r.instance_id=i.id JOIN board_tasks t ON t.id=coalesce(m.claimed_task_id,m.task_id) JOIN board_tasks root ON root.id=m.root_id WHERE m.root_id=? AND m.instance_id=? AND root.finished_at IS NOT NULL AND r.state NOT IN ('queued','running','waiting')", params![source,instance], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).optional()?)
}

pub fn turns_except(
    tx: &Transaction<'_>,
    task: &str,
    source: &str,
    limit: usize,
) -> PResult<Vec<String>> {
    let mut statement=tx.prepare(&format!("SELECT {TURN} FROM board_tasks t WHERE t.parent_id IS NULL AND t.id<>? AND t.id<>? ORDER BY t.created_at DESC,t.rowid DESC LIMIT ?"))?;
    statement
        .query_map(params![task, source, limit], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn continuation_history(
    tx: &Transaction<'_>,
    task: &str,
    limit: usize,
) -> PResult<Vec<String>> {
    let mut statement=tx.prepare("SELECT json_object('user',json_extract(body,'$.previous_request'),'reply',json_extract(body,'$.previous_output')) FROM events WHERE subject=? AND kind='task.input_received' AND json_extract(body,'$.mode')='continuation' ORDER BY seq DESC LIMIT ?")?;
    statement
        .query_map(params![task, limit], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn workshop_history(
    tx: &Transaction<'_>,
    root: &str,
    query: &str,
    offset: u32,
) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(&format!(
        "SELECT {TURN} FROM board_tasks t WHERE t.parent_id IS NULL AND t.state='completed'\n         AND t.id<>?1 AND t.finished_at <= (SELECT created_at FROM board_tasks WHERE id=?1)\n         AND (?2='' OR instr(lower(t.title || ' ' || t.instructions || ' ' ||\n             coalesce(json_extract(t.result,'$.output'),'')),lower(?2))>0\n             OR EXISTS(SELECT 1 FROM board_members b JOIN workspace_artifacts a ON a.run_id=b.run_id\n                 WHERE b.root_id=t.id AND instr(lower(a.name),lower(?2))>0\n                 AND instr(json_extract(t.result,'$.output'),'(ant3-artifact:'||a.id||')')>0))\n         ORDER BY t.created_at DESC,t.rowid DESC LIMIT 9 OFFSET ?3"
    ))?;
    statement
        .query_map(params![root, query.trim(), offset], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn merge_history_files(tx: &Transaction<'_>, root: &str, handles: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_conversation_context SET snapshot=json_patch(snapshot,?1) WHERE task_id=?2",
        params![handles, root],
    )?;
    Ok(())
}

pub fn save_context(tx: &Transaction<'_>, task: &str, body: &str) -> PResult<()> {
    tx.execute("INSERT INTO board_conversation_context(task_id,snapshot) VALUES(?,?) ON CONFLICT(task_id) DO UPDATE SET snapshot=excluded.snapshot", params![task,body])?;
    Ok(())
}

fn excerpt(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let start = text.floor_char_boundary(limit * 2 / 3);
    let end = text.ceil_char_boundary(text.len() - limit / 3);
    format!("{}\n[…]\n{}", &text[..start], &text[end..])
}

fn shorten(mut turn: Value, user_limit: usize, reply_limit: usize) -> Value {
    if let Some(user) = turn["user"].as_str() {
        let user = user
            .strip_prefix("[原任务时间线](ant3-task:")
            .and_then(|body| body.split_once(")\n\n").map(|(_, body)| body))
            .unwrap_or(user);
        turn["user"] = serde_json::json!(excerpt(user, user_limit));
    }
    if let Some(reply) = turn["reply"].as_str() {
        turn["reply"] = serde_json::json!(excerpt(reply, reply_limit));
    }
    if let Some(feedback) = turn["review"]["feedback"].as_str() {
        turn["review"]["feedback"] = serde_json::json!(excerpt(feedback, user_limit / 2));
    }
    turn
}

fn content_digest(content: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "sha256:{}",
        Sha256::digest(content.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

fn index_delivered(tx: &Transaction<'_>, turn: &mut Value) -> PResult<()> {
    if turn["state"] != "completed" {
        return Ok(());
    }
    let Some(reply) = turn["reply"].as_str() else {
        return Ok(());
    };
    let artifacts = delivered_artifacts(tx, turn["task_id"].as_str().unwrap_or_default(), reply)?
        .into_iter()
        .map(|row| {
            let mut file = serde_json::json!({
                "id": row.id,
                "name": row.name,
                "digest": row.digest,
                "bytes": row.bytes
            });
            if let Some(text) = row.content
                && content_digest(&text) == file["digest"]
            {
                let mut offset = 0;
                let mut outline = Vec::new();
                for line in text.split_inclusive('\n') {
                    let heading = line.trim_start_matches('#');
                    if heading.len() != line.len() && heading.starts_with(' ') {
                        outline.push(serde_json::json!([offset, excerpt(heading.trim(), 80)]));
                        if outline.len() >= 16 {
                            break;
                        }
                    }
                    offset += line.chars().count();
                }
                if !outline.is_empty() {
                    file["outline"] = serde_json::json!(outline);
                }
            }
            Ok(file)
        })
        .collect::<PResult<Vec<Value>>>()?;
    if !artifacts.is_empty() {
        turn["readable_artifacts"] = serde_json::json!(artifacts);
    }
    Ok(())
}

pub fn schedule_context(
    tx: &Transaction<'_>,
    task: &str,
    reference: Option<&str>,
    recent_limit: usize,
    older_limit: usize,
) -> PResult<Option<String>> {
    let source = reference
        .map(|id| {
            crate::repositories::resource_ids::resolve(
                tx,
                crate::repositories::resource_ids::ResourceKind::Task,
                id,
            )
        })
        .transpose()?
        .flatten()
        .unwrap_or_default();
    let mut referenced = if source.is_empty() {
        None
    } else {
        turn(tx, &source)?
            .map(|body| -> PResult<Value> { Ok(serde_json::from_str(&body)?) })
            .transpose()?
    };
    if let Some(turn) = referenced.as_mut() {
        index_delivered(tx, turn)?;
        *turn = shorten(std::mem::take(turn), 2400, 4800);
    }
    let turns = turns_except(tx, task, &source, recent_limit + older_limit)?;
    if turns.is_empty() && referenced.is_none() {
        return Ok(None);
    }
    let mut recent = Vec::new();
    let mut older = Vec::new();
    for (index, body) in turns.iter().enumerate().rev() {
        let mut turn: Value = serde_json::from_str(body)?;
        if index < recent_limit && source.is_empty() {
            index_delivered(tx, &mut turn)?;
        }
        if index < recent_limit {
            recent.push(shorten(turn, 1500, 2000));
        } else {
            older.push(shorten(turn, 350, 450));
        }
    }
    if task == source {
        recent.clear();
        older.clear();
        for body in continuation_history(tx, task, recent_limit)?.iter().rev() {
            recent.push(shorten(serde_json::from_str(body)?, 1500, 2000));
        }
    }
    Ok(Some(
        serde_json::json!({
            "older_turn_excerpts": older,
            "recent_turns": recent,
            "referenced_task": referenced
        })
        .to_string(),
    ))
}

pub struct ReplyContext {
    pub preset_name: String,
    pub preset_version: String,
    pub context: Option<String>,
}

impl crate::Database {
    pub fn conversation_prior_outlines(&self, root: &str) -> PResult<Vec<String>> {
        self.transaction(|tx| prior_outlines(tx, root))
    }

    pub fn reply_context(
        &self,
        task: &str,
        source: &str,
        instance: &str,
        recent_limit: usize,
        older_limit: usize,
    ) -> PResult<ReplyContext> {
        self.transaction(|tx| {
            let (name, version, assignment, output) = reply_target(tx, source, instance)?
                .ok_or_else(|| crate::fault(400, "invalid_reply_target"))?;
            let context = schedule_context(tx, task, Some(source), recent_limit, older_limit)?;
            let context = context
                .map(|body| -> PResult<String> {
                    let mut view: Value = serde_json::from_str(&body)?;
                    if let Some(turn) = view["referenced_task"].as_object_mut() {
                        turn.insert(
                            "reply_to".to_owned(),
                            shorten(
                                serde_json::json!({
                                    "instance_id":instance,
                                    "preset_name":name,
                                    "preset_version":version,
                                    "user":assignment,
                                    "reply":output,
                                }),
                                1500,
                                3200,
                            ),
                        );
                    }
                    Ok(view.to_string())
                })
                .transpose()?;
            Ok(ReplyContext {
                preset_name: name,
                preset_version: version,
                context,
            })
        })
    }
}

impl crate::Database {
    pub fn schedule_context(
        &self,
        task: &str,
        reference: Option<&str>,
        recent_limit: usize,
        older_limit: usize,
    ) -> PResult<Option<String>> {
        self.transaction(|tx| schedule_context(tx, task, reference, recent_limit, older_limit))
    }
}

pub fn authorized_root(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT b.root_id FROM board_members b JOIN board_tasks t ON t.id=b.claimed_task_id JOIN runs r ON r.id=b.run_id WHERE b.run_id=? AND t.run_id=r.id AND t.state='running' AND r.state='running' AND r.cancel_requested=0", [run], |row| row.get(0)).optional()?)
}
pub fn context_snapshot(tx: &Transaction<'_>, root: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT snapshot FROM board_conversation_context WHERE task_id=?",
            [root],
            |row| row.get(0),
        )
        .optional()?)
}

impl crate::Database {
    pub fn workshop_history_rows(
        &self,
        run: &str,
        query: &str,
        offset: u32,
    ) -> PResult<(String, Vec<String>)> {
        self.transaction(|tx| {
            let root = authorized_root(tx, run)?
                .ok_or_else(|| crate::fault(403, "workspace_run_not_authorized"))?;
            Ok((root.clone(), workshop_history(tx, &root, query, offset)?))
        })
    }

    pub fn delivered_artifacts(&self, task: &str, reply: &str) -> PResult<Vec<ArtifactRow>> {
        self.transaction(|tx| delivered_artifacts(tx, task, reply))
    }

    pub fn merge_history_files(&self, root: &str, handles: &str) -> PResult<()> {
        self.immediate_transaction(|tx| merge_history_files(tx, root, handles))
    }

    pub fn conversation_context(&self, root: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT snapshot FROM board_conversation_context WHERE task_id=?",
                [root],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn conversation_delivery_entry(
        &self,
        source_run: &str,
        reader_run: &str,
    ) -> PResult<Option<(String, String)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT c.snapshot,author.root_id FROM board_members reader JOIN board_tasks t ON t.id=reader.claimed_task_id AND t.run_id=reader.run_id AND t.state='running' JOIN board_conversation_context c ON c.task_id=reader.root_id JOIN board_members author ON author.run_id=? WHERE reader.run_id=?",
                rusqlite::params![source_run, reader_run],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }
}
pub fn user_turn(tx: &Transaction<'_>, root: &str) -> PResult<(i64, i64, Vec<String>)> {
    let mut statement = tx.prepare("SELECT seq,coalesce(json_extract(body,'$.previous_input_seq'),0),substr(json_extract(body,'$.previous_request'),1,1024) FROM events WHERE subject=? AND kind='task.input_received' AND json_extract(body,'$.mode')='continuation' ORDER BY seq DESC")?;
    let mut rows = statement.query([root])?;
    let mut boundary = (0, 0);
    let mut requests = Vec::new();
    while let Some(row) = rows.next()? {
        if requests.is_empty() {
            boundary = (row.get(0)?, row.get(1)?);
        }
        if requests.len() == 4 {
            requests.pop();
        }
        requests.push(row.get::<_, Option<String>>(2)?.unwrap_or_default());
    }
    requests.reverse();
    Ok((boundary.0, boundary.1, requests))
}

impl crate::Database {
    pub fn conversation_user_turn(&self, root: &str) -> PResult<(i64, i64, Vec<String>)> {
        self.transaction(|tx| user_turn(tx, root))
    }
}
