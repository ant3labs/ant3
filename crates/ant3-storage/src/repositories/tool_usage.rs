//! Read only the event stream needed for the local tool usage report.
use crate::PResult;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{path::Path, time::Duration};

pub struct ToolUsageEvent {
    pub run: String,
    pub started: bool,
    pub at: i64,
    pub data: Value,
}

pub fn visit_tool_usage(
    file: &Path,
    since: i64,
    mut visit: impl FnMut(ToolUsageEvent),
) -> PResult<()> {
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let mut query = db.prepare(
        "SELECT subject,kind='execution.tool_started',at,body FROM events
         WHERE kind IN ('execution.tool_started','execution.tool_completed') AND at>=?
         ORDER BY seq",
    )?;
    let mut rows = query.query([since])?;
    while let Some(row) = rows.next()? {
        let mut body: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        visit(ToolUsageEvent {
            run: row.get(0)?,
            started: row.get(1)?,
            at: row.get(2)?,
            data: body["data"].take(),
        });
    }
    Ok(())
}
