//! Persistent device-wide Ant roster with permanent monotonic numbering (1..N).
//!
//! Each Ant belongs to a Preset (species), can hold at most one active task/instance at a time
//! (`status = 'busy'`), returns to `'ready'` when its run settles, and keeps its number forever
//! once retired (`status = 'dead'`).

use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AntRecord {
    pub id: String,
    pub number: i64,
    pub preset_name: String,
    pub preset_version: String,
    pub status: String,
    pub created_at: i64,
    pub died_at: Option<i64>,
    pub current_instance_id: Option<String>,
    pub current_task_id: Option<String>,
    pub current_task_title: Option<String>,
    pub tasks_completed: i64,
    pub tasks_failed: i64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct PresetAntCounts {
    pub alive: i64,
    pub ready: i64,
    pub busy: i64,
    pub dead: i64,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn next_number_tx(tx: &Transaction<'_>) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT COALESCE(MAX(number), 0) + 1 FROM ants",
        [],
        |row| row.get(0),
    )?)
}

/// Seed the initial visible colony (4 worker ants #1..#4 + 1 soldier ant #5) when the roster is empty.
pub fn ensure_initial_colony_tx(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    let existing: i64 = tx.query_row("SELECT count(*) FROM ants", [], |row| row.get(0))?;
    if existing > 0 {
        return Ok(());
    }
    let seeds = [
        ("worker-ant", "1.0.0", 4usize),
        ("soldier-ant", "1.0.0", 1usize),
    ];
    for (name, version, count) in seeds {
        let preset_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM presets WHERE name=?1 AND version=?2 AND retired=0)",
            params![name, version],
            |row| row.get(0),
        )?;
        if !preset_exists {
            continue;
        }
        for _ in 0..count {
            let _ = hatch_tx(tx, name, version, at)?;
        }
    }
    Ok(())
}

/// Hatch a new Ant of the given preset with the next permanent device-wide number.
pub fn hatch_tx(
    tx: &Transaction<'_>,
    preset_name: &str,
    preset_version: &str,
    at: i64,
) -> PResult<AntRecord> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM presets WHERE name=?1 AND version=?2 AND retired=0)",
        params![preset_name, preset_version],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(fault(404, "preset_not_found"));
    }
    let id = new_id();
    let number = next_number_tx(tx)?;
    tx.execute(
        "INSERT INTO ants(id, number, preset_name, preset_version, status, created_at)
         VALUES(?1, ?2, ?3, ?4, 'ready', ?5)",
        params![id, number, preset_name, preset_version, at],
    )?;
    Ok(AntRecord {
        id,
        number,
        preset_name: preset_name.to_owned(),
        preset_version: preset_version.to_owned(),
        status: "ready".to_owned(),
        created_at: at,
        died_at: None,
        current_instance_id: None,
        current_task_id: None,
        current_task_title: None,
        tasks_completed: 0,
        tasks_failed: 0,
    })
}

/// Retire (kill) an Ant permanently. Its number remains occupied forever and is never reused.
pub fn retire_tx(tx: &Transaction<'_>, ant_id: &str, at: i64) -> PResult<AntRecord> {
    let row = tx
        .query_row(
            "SELECT id, number, preset_name, preset_version, status, created_at, died_at, current_instance_id, tasks_completed, tasks_failed
             FROM ants WHERE id=?1",
            [ant_id],
            |row| {
                Ok(AntRecord {
                    id: row.get(0)?,
                    number: row.get(1)?,
                    preset_name: row.get(2)?,
                    preset_version: row.get(3)?,
                    status: row.get(4)?,
                    created_at: row.get(5)?,
                    died_at: row.get(6)?,
                    current_instance_id: row.get(7)?,
                    tasks_completed: row.get(8)?,
                    tasks_failed: row.get(9)?,
                    current_task_id: None,
                    current_task_title: None,
                })
            },
        )
        .optional()?;
    let Some(mut existing) = row else {
        return Err(fault(404, "ant_not_found"));
    };
    if existing.status == "dead" {
        return Err(fault(409, "ant_already_dead"));
    }
    if existing.status == "busy"
        && let Some(ref inst) = existing.current_instance_id
    {
        let active_run: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=?1 AND state IN ('queued','running','waiting'))",
            [inst],
            |row| row.get(0),
        )?;
        if active_run {
            return Err(fault(409, "ant_busy"));
        }
    }
    tx.execute(
        "UPDATE ants SET status='dead', died_at=?2, current_instance_id=NULL WHERE id=?1",
        params![ant_id, at],
    )?;
    if let Some(inst) = existing.current_instance_id.take() {
        let _ = crate::repositories::lifecycle::drain_tx(tx, &inst, false, at);
    }
    existing.status = "dead".to_owned();
    existing.died_at = Some(at);
    Ok(existing)
}

/// Reconcile any ant marked `busy` whose current instance no longer has an active run.
pub fn reconcile_busy_tx(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute(
        "UPDATE ants SET status='ready', current_instance_id=NULL
         WHERE status='busy'
           AND (
               current_instance_id IS NULL
               OR NOT EXISTS(
                   SELECT 1 FROM runs r
                   WHERE r.instance_id = ants.current_instance_id
                     AND r.state IN ('queued','running','waiting')
               )
           )",
        [],
    )?;
    Ok(())
}

/// Assign an existing ready Ant of `(preset_name, preset_version)` to `instance_id` and mark it busy.
///
/// Enforces strict 1-ant-1-active-task semantics:
/// - If `instance_id` is already bound to an Ant, marks that Ant busy (if alive) and returns it.
/// - Otherwise picks the lowest-numbered `ready` Ant of the matching preset.
/// - If the preset currently has zero living Ants (e.g. brand-new custom preset), hatches #N automatically.
/// - If the preset already has living Ants and all of them are busy, returns `409 ant_pool_busy`
///   unless `allow_auto_hatch` is true (e.g. workshop main conversation).
pub fn acquire_ant_for_instance_tx(
    tx: &Transaction<'_>,
    instance_id: &str,
    preset_name: &str,
    preset_version: &str,
    at: i64,
    allow_auto_hatch: bool,
) -> PResult<(String, i64)> {
    ensure_initial_colony_tx(tx, at)?;
    reconcile_busy_tx(tx)?;

    if let Some((ant_id, number)) = tx
        .query_row(
            "SELECT ant_id, ant_number FROM ant_instances WHERE instance_id=?1",
            [instance_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
    {
        tx.execute(
            "UPDATE ants SET status='busy', current_instance_id=?2 WHERE id=?1 AND status!='dead'",
            params![ant_id, instance_id],
        )?;
        return Ok((ant_id, number));
    }

    if let Some((ant_id, number)) = tx
        .query_row(
            "SELECT id, number FROM ants
             WHERE preset_name=?1 AND preset_version=?2 AND status='ready'
             ORDER BY number ASC LIMIT 1",
            params![preset_name, preset_version],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
    {
        tx.execute(
            "UPDATE ants SET status='busy', current_instance_id=?2 WHERE id=?1",
            params![ant_id, instance_id],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO ant_instances(instance_id, ant_id, ant_number) VALUES(?1, ?2, ?3)",
            params![instance_id, ant_id, number],
        )?;
        return Ok((ant_id, number));
    }

    let alive_count: i64 = tx.query_row(
        "SELECT count(*) FROM ants WHERE preset_name=?1 AND preset_version=?2 AND status!='dead'",
        params![preset_name, preset_version],
        |row| row.get(0),
    )?;
    if alive_count == 0 || allow_auto_hatch {
        let hatched = hatch_tx(tx, preset_name, preset_version, at)?;
        tx.execute(
            "UPDATE ants SET status='busy', current_instance_id=?2 WHERE id=?1",
            params![hatched.id, instance_id],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO ant_instances(instance_id, ant_id, ant_number) VALUES(?1, ?2, ?3)",
            params![instance_id, hatched.id, hatched.number],
        )?;
        return Ok((hatched.id, hatched.number));
    }

    Err(fault(409, "ant_pool_busy"))
}

/// Bind a ready wandering instance to a ready Ant (without marking it busy yet) so the pool size
/// matches the user's living ant population.
pub fn alive_count_for_preset_tx(tx: &Transaction<'_>, preset_name: &str) -> PResult<usize> {
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM ants WHERE preset_name=?1 AND status!='dead'",
        [preset_name],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count.max(0)).unwrap_or(0))
}

/// Release an Ant back to `'ready'` when its run finishes, updating completed/failed counters.
pub fn release_instance_tx(
    tx: &Transaction<'_>,
    instance_id: &str,
    run_state: &str,
) -> PResult<()> {
    let Some(ant_id) = tx
        .query_row(
            "SELECT ant_id FROM ant_instances WHERE instance_id=?1",
            [instance_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(());
    };
    let still_active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=?1 AND state IN ('queued','running','waiting'))",
        [instance_id],
        |row| row.get(0),
    )?;
    if still_active {
        return Ok(());
    }
    let completed_inc = i64::from(run_state == "completed");
    let failed_inc = i64::from(matches!(run_state, "failed" | "interrupted"));
    tx.execute(
        "UPDATE ants
         SET status = CASE WHEN status='dead' THEN 'dead' ELSE 'ready' END,
             current_instance_id = CASE WHEN current_instance_id=?2 THEN NULL ELSE current_instance_id END,
             tasks_completed = tasks_completed + ?3,
             tasks_failed = tasks_failed + ?4
         WHERE id=?1",
        params![ant_id, instance_id, completed_inc, failed_inc],
    )?;
    Ok(())
}

pub fn list_ants_tx(tx: &Transaction<'_>) -> PResult<Vec<AntRecord>> {
    reconcile_busy_tx(tx)?;
    let mut stmt = tx.prepare(
        "SELECT a.id, a.number, a.preset_name, a.preset_version, a.status,
                a.created_at, a.died_at, a.current_instance_id,
                a.tasks_completed, a.tasks_failed,
                (SELECT bm.task_id FROM board_members bm
                 JOIN runs r ON r.id = bm.run_id
                 WHERE r.instance_id = a.current_instance_id
                   AND r.state IN ('queued','running','waiting')
                 ORDER BY r.created_at DESC LIMIT 1) AS active_task_id,
                (SELECT bt.title FROM board_members bm
                 JOIN runs r ON r.id = bm.run_id
                 JOIN board_tasks bt ON bt.id = bm.task_id
                 WHERE r.instance_id = a.current_instance_id
                   AND r.state IN ('queued','running','waiting')
                 ORDER BY r.created_at DESC LIMIT 1) AS active_task_title
         FROM ants a
         ORDER BY a.number ASC",
    )?;
    stmt.query_map([], |row| {
        Ok(AntRecord {
            id: row.get(0)?,
            number: row.get(1)?,
            preset_name: row.get(2)?,
            preset_version: row.get(3)?,
            status: row.get(4)?,
            created_at: row.get(5)?,
            died_at: row.get(6)?,
            current_instance_id: row.get(7)?,
            tasks_completed: row.get(8)?,
            tasks_failed: row.get(9)?,
            current_task_id: row.get(10)?,
            current_task_title: row.get(11)?,
        })
    })?
    .collect::<Result<Vec<_>, _>>()
    .map_err(Into::into)
}

pub fn preset_ant_counts_tx(tx: &Transaction<'_>) -> PResult<BTreeMap<(String, String), PresetAntCounts>> {
    reconcile_busy_tx(tx)?;
    let mut stmt = tx.prepare(
        "SELECT preset_name, preset_version, status, count(*)
         FROM ants
         GROUP BY preset_name, preset_version, status",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut counts: BTreeMap<(String, String), PresetAntCounts> = BTreeMap::new();
    for (name, version, status, count) in rows {
        let entry = counts.entry((name, version)).or_default();
        match status.as_str() {
            "ready" => {
                entry.ready += count;
                entry.alive += count;
            }
            "busy" => {
                entry.busy += count;
                entry.alive += count;
            }
            "dead" => {
                entry.dead += count;
            }
            _ => {}
        }
    }
    Ok(counts)
}

impl Database {
    pub fn ensure_initial_colony(&self, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| ensure_initial_colony_tx(tx, at))
    }

    pub fn list_ants(&self) -> PResult<Vec<AntRecord>> {
        self.immediate_transaction(list_ants_tx)
    }

    pub fn preset_ant_counts(&self) -> PResult<BTreeMap<(String, String), PresetAntCounts>> {
        self.immediate_transaction(preset_ant_counts_tx)
    }

    pub fn hatch_ant(
        &self,
        preset_name: &str,
        preset_version: Option<&str>,
        at: i64,
    ) -> PResult<AntRecord> {
        self.immediate_transaction(|tx| {
            let version = match preset_version {
                Some(v) if !v.trim().is_empty() => v.trim().to_owned(),
                _ => tx
                    .query_row(
                        "SELECT version FROM presets WHERE name=?1 AND retired=0 ORDER BY created_at DESC LIMIT 1",
                        [preset_name],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                    .ok_or_else(|| fault(404, "preset_not_found"))?,
            };
            let ant = hatch_tx(tx, preset_name, &version, at)?;
            crate::repositories::events::append_tx(
                tx,
                "ant.hatched",
                &ant.id,
                &json!({
                    "ant_id": ant.id,
                    "ant_number": ant.number,
                    "preset_name": ant.preset_name,
                    "preset_version": ant.preset_version,
                }),
                at,
            )?;
            Ok(ant)
        })
    }

    pub fn retire_ant(&self, ant_id: &str, at: i64) -> PResult<AntRecord> {
        self.immediate_transaction(|tx| {
            let ant = retire_tx(tx, ant_id, at)?;
            crate::repositories::events::append_tx(
                tx,
                "ant.retired",
                &ant.id,
                &json!({
                    "ant_id": ant.id,
                    "ant_number": ant.number,
                    "preset_name": ant.preset_name,
                    "preset_version": ant.preset_version,
                }),
                at,
            )?;
            Ok(ant)
        })
    }
}
