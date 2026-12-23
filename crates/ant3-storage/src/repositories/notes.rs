//! SQL operations for the board notes blackboard.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub fn active_note_tx(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<Option<Value>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
                'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
                'superseded_by',superseded_by,'created_at',created_at)
             FROM board_notes WHERE root_id=? AND key=? AND status='active'
             ORDER BY revision DESC LIMIT 1",
            params![root, key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(body.map(|value| serde_json::from_str(&value)).transpose()?)
}

#[allow(clippy::too_many_arguments)]
pub fn insert_note_tx(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    revision: i64,
    body: &str,
    status: &str,
    support: &str,
    score: f64,
    run: &str,
    superseded_by: Option<i64>,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_notes(root_id,key,revision,body,status,support,support_score,
            source_run_id,superseded_by,created_at) VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![
            root,
            key,
            revision,
            body,
            status,
            support,
            score,
            run,
            superseded_by,
            at
        ],
    )?;
    Ok(())
}

pub fn note_key_count_tx(tx: &Transaction<'_>, root: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(DISTINCT key) FROM board_notes WHERE root_id=?",
        [root],
        |row| row.get(0),
    )?)
}

pub fn max_revision_tx(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT max(revision) FROM board_notes WHERE root_id=? AND key=?",
        params![root, key],
        |row| row.get(0),
    )?)
}

pub fn supersede_tx(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    revision: i64,
    replacement: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_notes SET status='superseded',superseded_by=?
         WHERE root_id=? AND key=? AND revision=?",
        params![replacement, root, key, revision],
    )?;
    Ok(())
}

pub fn task_exists_tx(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_tasks WHERE id=?)",
        [root],
        |row| row.get(0),
    )?)
}

pub fn list_notes_tx(tx: &Transaction<'_>, root: &str) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
            'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
            'superseded_by',superseded_by,'created_at',created_at)
         FROM board_notes WHERE root_id=? ORDER BY key,revision DESC LIMIT 256",
    )?;
    let rows = statement
        .query_map([root], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|body| serde_json::from_str(&body).map_err(Into::into))
        .collect()
}

impl crate::Database {
    pub fn max_note_revision(&self, root: &str, key: &str) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT coalesce(max(revision),0) FROM board_notes WHERE root_id=? AND key=?",
            params![root, key],
            |row| row.get(0),
        )?)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_note_command(
        &self,
        scope: &str,
        command_key: &str,
        fingerprint: &str,
        root: &str,
        note_key: &str,
        body: &str,
        support: &str,
        run: &str,
        score: f64,
        expected_active_revision: Option<i64>,
        expected_status: Option<&str>,
        revision: i64,
        status: &str,
        superseded_by: Option<i64>,
        event_kind: &str,
        event_body: &Value,
        response: &Value,
        max_writes: usize,
        max_notes: usize,
        at: i64,
    ) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) =
                crate::repositories::board_transitions::replay(tx, scope, command_key, fingerprint)?
            {
                return Ok(value);
            }
            if crate::repositories::commands::command_count_for_scope_tx(
                tx,
                &format!("board:{scope}"),
            )? >= max_writes
            {
                return Err(crate::fault(409, "board_note_quota"));
            }
            let current = active_note_tx(tx, root, note_key)?;
            let actual_revision = current
                .as_ref()
                .and_then(|value| value["revision"].as_i64());
            let actual_status = current.as_ref().and_then(|value| value["status"].as_str());
            if actual_revision != expected_active_revision || actual_status != expected_status {
                return Err(crate::fault(409, "note_revision_conflict"));
            }
            if expected_active_revision.is_none() && note_key_count_tx(tx, root)? >= max_notes {
                return Err(crate::fault(409, "board_note_capacity"));
            }
            insert_note_tx(
                tx,
                root,
                note_key,
                revision,
                body,
                status,
                support,
                score,
                run,
                superseded_by,
                at,
            )?;
            if status == "active"
                && let Some(previous) = expected_active_revision
            {
                supersede_tx(tx, root, note_key, previous, revision)?;
            }
            crate::repositories::events::append_tx(tx, event_kind, root, event_body, at)?;
            crate::repositories::board_transitions::receipt(
                tx,
                scope,
                command_key,
                fingerprint,
                response.clone(),
            )
        })
    }

    pub fn active_note(&self, root: &str, key: &str) -> PResult<Option<Value>> {
        let connection = self.lock()?;
        let body: Option<String> = connection
            .query_row(
                "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
                    'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
                    'superseded_by',superseded_by,'created_at',created_at)
                 FROM board_notes WHERE root_id=? AND key=? AND status='active'
                 ORDER BY revision DESC LIMIT 1",
                params![root, key],
                |row| row.get(0),
            )
            .optional()?;
        body.map(|value| serde_json::from_str(&value).map_err(Into::into))
            .transpose()
    }

    pub fn board_notes(&self, root: &str) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM board_tasks WHERE id=?)",
            [root],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(crate::fault(404, "board_task_not_found"));
        }
        let mut statement = connection.prepare(
            "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
                'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
                'superseded_by',superseded_by,'created_at',created_at)
             FROM board_notes WHERE root_id=? ORDER BY key,revision DESC LIMIT 256",
        )?;
        statement
            .query_map([root], |row| row.get::<_, String>(0))?
            .map(|row| serde_json::from_str(&row?).map_err(Into::into))
            .collect()
    }
}
