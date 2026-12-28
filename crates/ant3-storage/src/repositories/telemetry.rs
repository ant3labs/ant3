use crate::repositories::types::TelemetrySettings;
use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};

pub(super) fn read_settings(
    connection: &rusqlite::Connection,
    id: i64,
) -> PResult<Option<TelemetrySettings>> {
    Ok(connection
        .query_row(
            "SELECT enabled,endpoints,ca_pem,ingest_key,enabled_at,last_seq
                 FROM otel_export WHERE id=?",
            [id],
            |row| {
                Ok(TelemetrySettings {
                    enabled: row.get(0)?,
                    endpoints: row.get(1)?,
                    ca_pem: row.get(2)?,
                    ingest_key: row.get(3)?,
                    enabled_at: row.get(4)?,
                    last_seq: row.get(5)?,
                })
            },
        )
        .optional()?)
}
pub(super) fn write_settings(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    enabled: bool,
    endpoints: &str,
    ca_pem: &str,
    ingest_key: &str,
    enabled_at: i64,
) -> PResult<()> {
    tx.execute(
                "INSERT INTO otel_export(id,enabled,endpoints,ca_pem,ingest_key,enabled_at,last_seq)
                 VALUES(?,?,?,?,?, ?,COALESCE((SELECT max(seq) FROM events),0))
                 ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled,endpoints=excluded.endpoints,
                 ca_pem=excluded.ca_pem,ingest_key=excluded.ingest_key,
                 enabled_at=max(enabled_at+1,excluded.enabled_at),last_seq=excluded.last_seq",
                params![id, enabled, endpoints, ca_pem, ingest_key, enabled_at],
            )?;
    Ok(())
}

impl Database {
    pub fn telemetry_settings(&self, id: i64) -> PResult<Option<TelemetrySettings>> {
        let db = self.lock()?;
        read_settings(&db, id)
    }

    pub fn save_telemetry_settings(
        &self,
        id: i64,
        enabled: bool,
        endpoints: &str,
        ca_pem: &str,
        ingest_key: &str,
        enabled_at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            write_settings(tx, id, enabled, endpoints, ca_pem, ingest_key, enabled_at)
        })
    }

    pub fn telemetry_enabled_at(&self, id: i64, debug: bool) -> PResult<Option<i64>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT enabled_at FROM otel_export WHERE id=? AND enabled=1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .filter(|_| debug || id == 0))
    }

    pub fn telemetry_active(&self, id: i64, enabled_at: i64) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM otel_export WHERE id=? AND enabled=1 AND enabled_at=?)",
            params![id, enabled_at],
            |row| row.get(0),
        )?)
    }

    pub fn advance_telemetry_cursor(&self, id: i64, enabled_at: i64, seq: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE otel_export SET last_seq=? WHERE id=? AND enabled_at=? AND last_seq<?",
                params![seq, id, enabled_at],
            )?;
            Ok(())
        })
    }
}
