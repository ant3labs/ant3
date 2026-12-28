//! Read-only runtime diagnostics for long-running health views.

use crate::{Database, PResult};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value, json};
use std::time::Duration;

const EVENT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
const CHECKPOINT_SAMPLE_LIMIT: i64 = 500;

fn percentile(values: &[i64], fraction: f64) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let index = ((values.len() - 1) as f64 * fraction).round() as usize;
    values.get(index).copied()
}

fn checkpoint_stats(connection: &Connection) -> PResult<Value> {
    let mut statement = connection
        .prepare("SELECT duration_ms,bytes FROM checkpoint_samples ORDER BY seq DESC LIMIT ?")?;
    let rows = statement
        .query_map([CHECKPOINT_SAMPLE_LIMIT], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut durations: Vec<i64> = rows.iter().map(|(duration, _)| *duration).collect();
    durations.sort_unstable();
    let bytes: Vec<i64> = rows.iter().map(|(_, bytes)| *bytes).collect();
    let max_bytes = bytes.iter().copied().max().unwrap_or_default();
    let average_bytes = if bytes.is_empty() {
        0
    } else {
        bytes.iter().map(|value| *value as i128).sum::<i128>() / bytes.len() as i128
    };
    Ok(json!({
        "samples": rows.len(),
        "window": CHECKPOINT_SAMPLE_LIMIT,
        "duration_ms": {
            "p50": percentile(&durations, 0.50),
            "p95": percentile(&durations, 0.95),
            "max": durations.last().copied(),
        },
        "write_bytes": {
            "latest": bytes.first().copied(),
            "average": average_bytes,
            "max": max_bytes,
        },
    }))
}

fn event_counts(connection: &Connection, since: i64) -> PResult<Value> {
    let mut counts = Map::new();
    let mut statement = connection.prepare(
        "SELECT kind,count(*) FROM events
         WHERE kind IN (
            'execution.compaction_started','execution.compaction_completed',
            'execution.compaction_failed','execution.compaction_fallback',
            'execution.context_calibration','run.lease_renewal_failed',
            'run.lease_expired','plugin.activation_changed','settings.changed',
            'board.root_stalled','execution.usage_unknown','model.credential_rejected',
            'run.budget_soft'
         ) AND at>=? GROUP BY kind",
    )?;
    let rows = statement
        .query_map([since], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (kind, count) in rows {
        counts.insert(kind, json!(count));
    }
    Ok(Value::Object(counts))
}

fn model_attempt_stats(connection: &Connection, since: i64) -> PResult<Value> {
    let (attempts, without_usage, tokens): (i64, i64, i64) = connection.query_row(
        "SELECT count(*),
                coalesce(sum(CASE WHEN json_extract(body,'$.usage') IS NULL THEN 1 ELSE 0 END),0),
                coalesce(sum(CASE WHEN json_extract(body,'$.usage') IS NULL THEN 0
                    ELSE coalesce(json_extract(body,'$.usage.input'),0)
                       + coalesce(json_extract(body,'$.usage.output'),0) END),0)
         FROM events WHERE kind='execution.model_attempt' AND at>=?",
        [since],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let mut errors = vec![];
    let mut statement = connection.prepare(
        "SELECT json_extract(body,'$.error') AS code,count(*) FROM events
         WHERE kind='execution.model_attempt' AND at>=?
           AND json_extract(body,'$.error') IS NOT NULL
         GROUP BY code ORDER BY count(*) DESC,code LIMIT 20",
    )?;
    for row in statement.query_map([since], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })? {
        let (code, count) = row?;
        errors.push(json!({"code":code,"count":count}));
    }
    let mut failures = vec![];
    let mut statement = connection.prepare(
        "SELECT coalesce(json_extract(body,'$.model_failure'),'unknown'),count(*) FROM events
         WHERE kind='execution.model_attempt' AND at>=?
           AND json_extract(body,'$.error') IS NOT NULL
         GROUP BY 1 ORDER BY count(*) DESC,1",
    )?;
    let mut credential_errors = 0;
    for row in statement.query_map([since], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })? {
        let (kind, count) = row?;
        if matches!(kind.as_str(), "authentication" | "permission") {
            credential_errors += count;
        }
        failures.push(json!({"kind":kind,"count":count}));
    }
    Ok(json!({
        "attempts": attempts,
        "without_usage": without_usage,
        "reported_tokens": tokens,
        "credential_errors": credential_errors,
        "errors": errors,
        "failures": failures,
    }))
}

impl Database {
    fn diagnostics_with(connection: &Connection, at: i64) -> PResult<Value> {
        let since = at.saturating_sub(EVENT_WINDOW_MS);
        let mut runs_by_state = Map::new();
        let mut statement = connection.prepare("SELECT state,count(*) FROM runs GROUP BY state")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (state, count) = row?;
            runs_by_state.insert(state, json!(count));
        }
        let age = |state: &str, column: &str| -> PResult<Option<i64>> {
            let timestamp: Option<i64> = connection.query_row(
                &format!("SELECT min({column}) FROM runs WHERE state=? AND {column} IS NOT NULL"),
                [state],
                |row| row.get(0),
            )?;
            Ok(timestamp.map(|timestamp| at.saturating_sub(timestamp).max(0)))
        };
        let oldest_queued_age_ms = age("queued", "created_at")?;
        let oldest_running_age_ms = age("running", "coalesce(started_at,created_at)")?;
        let oldest_waiting_age_ms = age("waiting", "created_at")?;

        let mut executors = Vec::new();
        let mut statement = connection.prepare(
            "SELECT coalesce(json_extract(body,'$.executor'),'unknown'),
                coalesce(json_extract(body,'$.harness_backend'),'unknown'),count(*)
         FROM events WHERE kind='execution.profile' AND at>=?
         GROUP BY 1,2 ORDER BY count(*) DESC,1,2",
        )?;
        for row in statement.query_map([since], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })? {
            let (executor, backend, count) = row?;
            executors.push(json!({
                "executor": executor,
                "harness_backend": backend,
                "profiles": count,
            }));
        }

        let mut pauses_by_reason = Map::new();
        let mut statement =
            connection.prepare("SELECT reason,count(*) FROM run_pauses GROUP BY reason")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (reason, count) = row?;
            pauses_by_reason.insert(reason, json!(count));
        }

        let mut stalled = Vec::new();
        let mut statement = connection.prepare(
            "SELECT r.id,r.state,coalesce(p.reason,''),r.created_at,r.started_at,
                    json_extract(r.report,'$.wait.reason')
             FROM runs r LEFT JOIN run_pauses p ON p.run_id=r.id
             WHERE p.reason='stalled'
                OR (r.state='waiting' AND json_extract(r.report,'$.stalled')=1)
             ORDER BY r.created_at LIMIT 50",
        )?;
        for row in statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })? {
            let (id, state, reason, created_at, started_at, wait_reason) = row?;
            stalled.push(json!({
                "id": id,
                "state": state,
                "reason": if reason.is_empty() { wait_reason.unwrap_or_default() } else { reason },
                "age_ms": at.saturating_sub(started_at.unwrap_or(created_at)).max(0),
            }));
        }

        let mut stalled_roots = Vec::new();
        let mut statement = connection.prepare(
            "SELECT id,title,finished_at FROM board_tasks
             WHERE parent_id IS NULL AND state='blocked' AND error='board_root_stalled'
             ORDER BY finished_at DESC,rowid DESC LIMIT 50",
        )?;
        for row in statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        })? {
            let (id, title, finished_at) = row?;
            stalled_roots.push(json!({
                "task_id": id,
                "title": title,
                "blocked_at": finished_at,
            }));
        }

        let mut leases = Map::new();
        let active_leases: i64 = connection.query_row(
            "SELECT count(*) FROM run_leases l JOIN runs r ON r.id=l.run_id
             WHERE r.state='running' AND l.expires_at IS NOT NULL AND l.expires_at>?",
            [at],
            |row| row.get(0),
        )?;
        let expired_leases: i64 = connection.query_row(
            "SELECT count(*) FROM run_leases l JOIN runs r ON r.id=l.run_id
             WHERE r.state='running' AND l.expires_at IS NOT NULL AND l.expires_at<=?",
            [at],
            |row| row.get(0),
        )?;
        let lease_renewal_failures: i64 = connection.query_row(
            "SELECT count(*) FROM events WHERE kind='run.lease_renewal_failed' AND at>=?",
            [since],
            |row| row.get(0),
        )?;
        let lease_expired_recoveries: i64 = connection.query_row(
            "SELECT count(*) FROM events WHERE kind='run.lease_expired' AND at>=?",
            [since],
            |row| row.get(0),
        )?;
        leases.insert("active".into(), json!(active_leases));
        leases.insert("expired".into(), json!(expired_leases));
        leases.insert("renewal_failures".into(), json!(lease_renewal_failures));
        leases.insert("expired_recoveries".into(), json!(lease_expired_recoveries));

        let pending_wakes: i64 = connection.query_row(
            "SELECT count(*) FROM run_waits WHERE wake_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        let next_wake_at: Option<i64> = connection.query_row(
            "SELECT min(wake_at) FROM run_waits WHERE wake_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;

        Ok(json!({
            "generated_at": at,
            "event_window_ms": EVENT_WINDOW_MS,
            "runs": {
                "by_state": runs_by_state,
                "oldest_queued_age_ms": oldest_queued_age_ms,
                "oldest_running_age_ms": oldest_running_age_ms,
                "oldest_waiting_age_ms": oldest_waiting_age_ms,
                "stalled": stalled,
                "stalled_roots": stalled_roots,
            },
            "waits": {
                "pending_wakes": pending_wakes,
                "next_wake_at": next_wake_at,
                "pauses_by_reason": pauses_by_reason,
            },
            "leases": leases,
            "checkpoints": checkpoint_stats(connection)?,
            "events_window": event_counts(connection, since)?,
            "model_attempts_window": model_attempt_stats(connection, since)?,
            "executors_window": executors,
        }))
    }

    pub fn database_file(&self) -> PResult<std::path::PathBuf> {
        let connection = self.lock()?;
        let file: Option<String> = connection
            .query_row(
                "SELECT file FROM pragma_database_list WHERE name='main'",
                [],
                |row| row.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .filter(|file| !file.is_empty());
        file.map(std::path::PathBuf::from)
            .ok_or_else(|| crate::fault(500, "database_path_unavailable"))
    }

    pub fn diagnostics_overview(&self, at: i64) -> PResult<Value> {
        let file = self.database_file()?.to_string_lossy().into_owned();
        if let Some(file) = Some(file.as_str()).filter(|file| std::path::Path::new(file).exists())
            && let Ok(reader) = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)
        {
            let _ = reader.busy_timeout(Duration::from_millis(500));
            let _ = reader.execute_batch("PRAGMA query_only=ON;");
            if let Ok(value) = Self::diagnostics_with(&reader, at) {
                return Ok(value);
            }
        }
        let connection = self.lock()?;
        Self::diagnostics_with(&connection, at)
    }
}
