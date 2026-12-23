use super::*;

pub fn checkpoint_receipts_tx(tx: &Transaction<'_>, run: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT json_object('tool',substr(scope,7,instr(substr(scope,7),':')-1),
            'command_key',key,'arguments',json(fingerprint),
            'status',json_extract(response,'$.status'),'revision',json_extract(response,'$.revision'))
         FROM commands WHERE scope IN ('board:progress:'||?1,'board:trace:'||?1,'board:note:'||?1)
           AND key!='remote-started' ORDER BY rowid DESC LIMIT 33",
    )?;
    Ok(statement
        .query_map([run], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn published_artifacts_for_run_tx(
    tx: &Transaction<'_>,
    run: &str,
) -> PResult<Vec<(String, String, String, i64)>> {
    let mut statement = tx.prepare(
        "SELECT id,name,digest,bytes FROM workspace_artifacts
         WHERE run_id=? ORDER BY created_at DESC LIMIT 16",
    )?;
    Ok(statement
        .query_map([run], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn report_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row("SELECT report FROM runs WHERE id=?", [run], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten())
}

pub fn expired_evidence_run_tx(
    tx: &Transaction<'_>,
    at: i64,
) -> PResult<Option<(String, String, String)>> {
    Ok(tx.query_row(
        "SELECT r.id,r.instance_id,m.task_id FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN board_evidence_sources e ON e.task_id=m.task_id LEFT JOIN run_leases l ON l.run_id=r.id
         WHERE r.state='queued' AND r.cancel_requested=0
           AND (r.created_at<=? OR l.generation>=3) LIMIT 1",
        [at - 180_000],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?)
}
