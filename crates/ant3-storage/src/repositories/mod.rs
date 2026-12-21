//! Typed access to small pieces of device-local state used by adapters.
//!
//! The adapters still decide when an operation should happen, but they do not
//! own table creation or the SQL shape of these records. This keeps CLI and
//! Link state on the same `ant3.db` schema and lets future migrations change
//! the representation behind a stable API.

use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension as _, params};
use serde_json::{Value, json};

pub mod workshop;


#[derive(Clone, Debug)]
pub struct CliServerStatus {
    pub generation: String,
    pub port: u16,
    pub version: String,
}

#[derive(Clone, Debug)]
pub struct PairingAccess {
    pub id: String,
    pub name: Option<String>,
    pub expires_at: i64,
    pub client: bool,
    pub last_seen: Option<i64>,
    pub invitation_url: Option<String>,
    pub permissions: u8,
    pub device_type: Option<String>,
}

pub struct PairingRedemption<'a> {
    pub code_hash: &'a str,
    pub now: i64,
    pub worker_only: bool,
    pub worker_permission: u8,
    pub client_id: &'a str,
    pub name: &'a str,
    pub token_hash: &'a str,
    pub expires_at: i64,
    pub device_type: Option<&'a str>,
}

#[derive(Clone, Debug)]
pub struct TelemetrySettings {
    pub enabled: bool,
    pub endpoints: String,
    pub ca_pem: String,
    pub ingest_key: String,
    pub enabled_at: i64,
    pub last_seq: i64,
}

impl Database {
    pub fn record_remote_tool_completion(
        &self,
        run: &str,
        worker: &str,
        name: &str,
        call_id: &str,
        body: Value,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            Self::record_remote_tool_completion_tx(tx, run, worker, name, call_id, body)
        })
    }

    pub fn record_remote_tool_completion_tx(
        tx: &rusqlite::Transaction<'_>,
        run: &str,
        worker: &str,
        name: &str,
        call_id: &str,
        body: Value,
    ) -> PResult<()> {
            let state: i64 = tx.query_row(
                "SELECT coalesce(max(kind='execution.tool_completed'),-1) FROM events
                 WHERE subject=? AND kind IN ('execution.tool_started','execution.tool_completed')
                   AND json_extract(body,'$.worker_id')=?
                   AND json_extract(body,'$.data.call.name')=?
                   AND json_extract(body,'$.data.call.id')=?",
                params![run, worker, name, call_id],
                |row| row.get(0),
            )?;
            if state < 0 {
                return Err(fault(409, "tool_not_started"));
            }
            if state == 0 {
                tx.execute(
                    "INSERT INTO events(kind,subject,body,at) VALUES('execution.tool_completed',?,?,?)",
                    params![run, body.to_string(), ant3_domain::now()],
                )?;
            }
            Ok(())
    }

    pub fn linked_route_catalog(&self, environment_id: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT route_catalog FROM linked_environments WHERE id=?",
                [environment_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_linked_route_catalog(&self, environment_id: &str, catalog: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO linked_environments(id,route_catalog) VALUES(?,?)
                 ON CONFLICT(id) DO UPDATE SET route_catalog=excluded.route_catalog",
                params![environment_id, catalog],
            )?;
            Ok(())
        })
    }

    pub fn telemetry_settings(&self, id: i64) -> PResult<Option<TelemetrySettings>> {
        let connection = self.lock()?;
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
            tx.execute(
                "INSERT INTO otel_export(id,enabled,endpoints,ca_pem,ingest_key,enabled_at,last_seq)
                 VALUES(?,?,?,?,?, ?,COALESCE((SELECT max(seq) FROM events),0))
                 ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled,endpoints=excluded.endpoints,
                 ca_pem=excluded.ca_pem,ingest_key=excluded.ingest_key,
                 enabled_at=max(enabled_at+1,excluded.enabled_at),last_seq=excluded.last_seq",
                params![id, enabled, endpoints, ca_pem, ingest_key, enabled_at],
            )?;
            Ok(())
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

    pub fn setting_json(&self, key: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT json_extract(value,'$') FROM settings WHERE key=?",
                [key],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_setting_json(&self, key: &str, value: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO settings(key,value,updated_at) VALUES(?,json_quote(?),unixepoch()*1000)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
                params![key, value],
            )?;
            Ok(())
        })
    }

    pub fn desktop_preference(&self, key: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row("SELECT value FROM desktop_preferences WHERE key=?", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn desktop_provider_connections(
        &self,
    ) -> PResult<std::collections::BTreeMap<String, bool>> {
        let Some(saved) = self.desktop_preference("acp_provider_checks")? else {
            return Ok(Default::default());
        };
        let value: Value = serde_json::from_str(&saved).unwrap_or_default();
        Ok(value
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, value)| {
                let status = match value["status"].as_str()? {
                    "Connected" => true,
                    "Unavailable" | "LoginRequired" => false,
                    _ => return None,
                };
                Some((id.clone(), status))
            })
            .collect())
    }

    pub fn owned_workspace_ids(&self) -> PResult<std::collections::HashSet<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id FROM instances UNION SELECT 'agent_' || id FROM instances
             UNION SELECT 'task-' || id FROM board_tasks",
        )?;
        Ok(statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?)
    }

    pub fn list_collection(&self, table: &str) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let sql = match table {
            "presets" => "SELECT json_object('name',name,'version',version,'definition',json(body),'configuration',json((SELECT value FROM settings WHERE key='preset-configuration:' || name || '@' || version)),'created_at',created_at) FROM presets WHERE retired=0 ORDER BY CASE WHEN (name='queen-ant' AND version='2.0.0') OR (name IN ('worker-ant','soldier-ant') AND version='1.0.0') THEN 0 ELSE 1 END,created_at DESC LIMIT ?",
            "plugins" => "SELECT json_object('id',id,'version',version,'definition',json(body),'digest',digest,'created_at',created_at) FROM plugins WHERE kind='prompt-bundle' ORDER BY created_at DESC LIMIT ?",
            "instances" => "SELECT json_object('id',id,'fleet_id',fleet_id,'preset_name',preset_name,'preset_version',preset_version,'state',state,'created_at',created_at,'snapshot',json(snapshot),'expires_at',expires_at,'slot',slot,'generation',generation) FROM instances ORDER BY (state != 'terminated') DESC,created_at DESC,id LIMIT ?",
            "runs" => "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,'report',json(report),'created_at',created_at,'started_at',started_at,'finished_at',finished_at) FROM runs ORDER BY created_at DESC,rowid DESC LIMIT ?",
            _ => return Err(fault(404, "collection_not_found")),
        };
        let limit = if table == "runs" {
            ant3_domain::limits::SNAPSHOT_RUNS
        } else {
            ant3_domain::limits::SNAPSHOT_COLLECTION
        };
        let rows = connection
            .prepare(sql)?
            .query_map([limit], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|body| Ok(serde_json::from_str(&body)?))
            .collect()
    }

    pub fn events_after(&self, after: i64) -> PResult<Vec<Value>> {
        self.event_rows(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 AND seq>? ORDER BY seq LIMIT 200",
            [after],
        )
    }

    pub fn latest_events(&self, limit: i64) -> PResult<Vec<Value>> {
        let mut rows = self.event_rows(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 ORDER BY seq DESC LIMIT ?",
            [limit],
        )?;
        rows.reverse();
        Ok(rows)
    }

    fn event_rows(&self, sql: &str, params: impl rusqlite::Params) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let rows = connection
            .prepare(sql)?
            .query_map(params, |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(seq, kind, subject, body, at)| {
                Ok(json!({"seq":seq,"kind":kind,"subject":subject,"data":serde_json::from_str::<Value>(&body)?,"at":at}))
            })
            .collect()
    }

    pub fn append_event(&self, kind: &str, subject: &str, body: Value) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO events(kind,subject,body,at) VALUES(?,?,?,?)",
                params![kind, subject, body.to_string(), ant3_domain::now()],
            )?;
            Ok(())
        })
    }

    pub fn register_cli_server(&self, port: u16, version: &str) -> PResult<String> {
        self.immediate_transaction(|tx| {
            Ok(tx.query_row(
                "INSERT OR REPLACE INTO cli_server(id,generation,port,request,version)
                 VALUES(1,hex(randomblob(16)),?,NULL,?) RETURNING generation",
                params![port, version],
                |row| row.get(0),
            )?)
        })
    }

    pub fn clear_cli_server(&self, generation: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM cli_server WHERE generation=?", [generation])?;
            Ok(())
        })
    }

    pub fn cli_server_status(&self) -> PResult<Option<CliServerStatus>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT generation,port,version FROM cli_server WHERE id=1",
                [],
                |row| {
                    Ok(CliServerStatus {
                        generation: row.get(0)?,
                        port: row.get(1)?,
                        version: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn cli_server_request(&self, generation: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT request FROM cli_server WHERE generation=?",
                [generation],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn request_cli_server(&self, generation: &str, request: &str) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            Ok(tx.execute(
                "UPDATE cli_server SET request=? WHERE generation=? AND request IS NULL",
                params![request, generation],
            )? == 1)
        })
    }

    pub fn cli_output_mode(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT value FROM cli_preferences WHERE key='output_mode'",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_cli_output_mode(&self, mode: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO cli_preferences(key,value) VALUES('output_mode',?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [mode],
            )?;
            Ok(())
        })
    }

    pub fn host_identity(&self) -> PResult<String> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO identity(id,host_id) VALUES(1,?)",
                [uuid::Uuid::new_v4().to_string()],
            )?;
            Ok(tx.query_row("SELECT host_id FROM identity WHERE id=1", [], |row| row.get(0))?)
        })
    }

    pub fn route_identity_seed(&self, candidate: &[u8; 32]) -> PResult<Vec<u8>> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO route_identity(id,seed) VALUES(1,?)",
                [candidate.as_slice()],
            )?;
            Ok(tx.query_row("SELECT seed FROM route_identity WHERE id=1", [], |row| row.get(0))?)
        })
    }

    pub fn authorize_pairing_client(
        &self,
        secret_hash: &str,
        now: i64,
        record_activity: bool,
        device_type: Option<&str>,
    ) -> PResult<Option<(String, u8, Option<String>)>> {
        self.immediate_transaction(|tx| {
            let client: Option<(String, u8, Option<String>)> = tx
                .query_row(
                    "SELECT id,permissions,device_type FROM paired_clients
                     WHERE secret_hash=?1 AND expires_at>?2",
                    params![secret_hash, now],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((id, permissions, previous)) = client else {
                return Ok(None);
            };
            if record_activity {
                let upgrade = match (previous.as_deref(), device_type) {
                    (None, kind) => kind,
                    (Some("macos"), Some("macbook" | "mac_mini" | "mac_studio" | "imac" | "mac_pro"))
                    | (Some("linux" | "windows"), Some("laptop" | "server" | "desktop" | "tablet" | "all_in_one")) => device_type,
                    _ => None,
                };
                tx.execute(
                    "UPDATE paired_clients SET last_seen=?2,
                       device_type=CASE WHEN device_type IS ?4 THEN COALESCE(?3,device_type)
                       ELSE device_type END
                     WHERE secret_hash=?1 AND (last_seen IS NULL OR last_seen<?2-60 OR ?3 IS NOT NULL)",
                    params![secret_hash, now, upgrade, previous],
                )?;
            }
            Ok(Some((id, permissions, previous)))
        })
    }

    pub fn delete_pairing_client(&self, secret_hash: &str) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            Ok(tx.execute("DELETE FROM paired_clients WHERE secret_hash=?", [secret_hash])? == 1)
        })
    }

    pub fn purge_pairing_state(&self, now: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM pairing_links WHERE expires_at<=?", [now])?;
            tx.execute("DELETE FROM paired_clients WHERE expires_at<=?", [now])?;
            Ok(())
        })
    }

    pub fn insert_pairing_link(
        &self,
        id: &str,
        secret_hash: &str,
        expires_at: i64,
        label: Option<&str>,
        permissions: u8,
        url: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO pairing_links(id,secret_hash,expires_at,label,permissions,url)
                 VALUES(?,?,?,?,?,?)",
                params![id, secret_hash, expires_at, label, permissions, url],
            )?;
            Ok(())
        })
    }

    pub fn list_pairing_access(&self, now: i64) -> PResult<Vec<PairingAccess>> {
        let connection = self.lock()?;
        let mut query = connection.prepare(
            "SELECT id,label,expires_at,0,last_seen,url,permissions,device_type
             FROM pairing_links WHERE expires_at>?1
             UNION ALL
             SELECT id,name,expires_at,1,last_seen,NULL,permissions,device_type
             FROM paired_clients WHERE expires_at>?1 ORDER BY expires_at",
        )?;
        Ok(query
            .query_map([now], |row| {
                Ok(PairingAccess {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    expires_at: row.get(2)?,
                    client: row.get(3)?,
                    last_seen: row.get(4)?,
                    invitation_url: row.get(5)?,
                    permissions: row.get(6)?,
                    device_type: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn delete_pairing_link(&self, id: &str, client: bool) -> PResult<bool> {
        let table = if client { "paired_clients" } else { "pairing_links" };
        self.immediate_transaction(|tx| {
            Ok(tx.execute(&format!("DELETE FROM {table} WHERE id=?"), [id])? == 1)
        })
    }

    pub fn delete_all_pairing_state(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM paired_clients", [])?;
            tx.execute("DELETE FROM pairing_links", [])?;
            Ok(())
        })
    }

    pub fn redeem_pairing(&self, input: PairingRedemption<'_>) -> PResult<Option<(u8, String)>> {
        self.immediate_transaction(|tx| {
            let invitation: Option<(Option<String>, u8)> = tx
                .query_row(
                    "DELETE FROM pairing_links WHERE secret_hash=?1 AND expires_at>?2
                     AND (NOT ?3 OR permissions=?4) RETURNING label,permissions",
                    params![input.code_hash, input.now, input.worker_only, input.worker_permission],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((label, permissions)) = invitation else {
                return Ok(None);
            };
            let name = label.clone().unwrap_or_else(|| input.name.to_owned());
            tx.execute(
                "INSERT INTO paired_clients(id,name,secret_hash,expires_at,permissions,last_seen,device_type)
                 VALUES(?,?,?,?,?,?,?)",
                params![input.client_id, name, input.token_hash, input.expires_at, permissions, input.now, input.device_type],
            )?;
            Ok(Some((permissions, name)))
        })
    }

    pub fn save_remote_worker_connection(&self, body: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO remote_worker_connection(id,body) VALUES(1,?)
                 ON CONFLICT(id) DO UPDATE SET body=excluded.body",
                [body],
            )?;
            Ok(())
        })
    }

    pub fn load_remote_worker_connection(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row("SELECT body FROM remote_worker_connection WHERE id=1", [], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn require_state(&self, table: &str) -> PResult<()> {
        let connection = self.lock()?;
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
            [table],
            |row| row.get(0),
        )?;
        if exists {
            Ok(())
        } else {
            Err(fault(500, "storage_schema_incomplete"))
        }
    }
}
