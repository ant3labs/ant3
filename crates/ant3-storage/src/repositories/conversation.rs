//! Storage-owned conversation snapshots and history read models.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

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

    pub fn delivered_artifacts(
        &self,
        task: &str,
        reply: &str,
    ) -> PResult<Vec<ArtifactRow>> {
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
