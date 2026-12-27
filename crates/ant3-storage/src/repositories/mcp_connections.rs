//! Managed external MCP Server connection records.
use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpTransport {
    Http {
        url: String,
        bearer_token: Option<String>,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
}

impl McpTransport {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Http { .. } => "http",
            Self::Stdio { .. } => "stdio",
        }
    }
}

fn encode_transport(transport: &McpTransport) -> PResult<String> {
    let value = match transport {
        McpTransport::Http { url, bearer_token } => serde_json::json!({
            "transport": "http",
            "url": url,
            "bearer_token": bearer_token,
        }),
        McpTransport::Stdio { command, args, env } => serde_json::json!({
            "transport": "stdio",
            "command": command,
            "args": args,
            "env": env,
        }),
    };
    Ok(serde_json::to_string(&value)?)
}

fn decode_transport(config: &str) -> PResult<McpTransport> {
    let value: serde_json::Value =
        serde_json::from_str(config).map_err(|_| fault(500, "stored_mcp_config_invalid"))?;
    match value["transport"].as_str() {
        Some("http") => {
            let url = value["url"]
                .as_str()
                .ok_or_else(|| fault(500, "stored_mcp_config_invalid"))?
                .to_owned();
            let bearer_token = value["bearer_token"].as_str().map(str::to_owned);
            Ok(McpTransport::Http { url, bearer_token })
        }
        Some("stdio") => {
            let command = value["command"]
                .as_str()
                .ok_or_else(|| fault(500, "stored_mcp_config_invalid"))?
                .to_owned();
            let args = value["args"]
                .as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let env = value["env"]
                .as_object()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(McpTransport::Stdio { command, args, env })
        }
        _ => Err(fault(500, "stored_mcp_config_invalid")),
    }
}

#[derive(Clone, Debug)]
pub struct McpConnectionRecord {
    pub id: String,
    pub name: String,
    pub transport: McpTransport,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
pub struct McpConnectionWrite<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub transport: &'a McpTransport,
    pub enabled: bool,
}

fn record_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, String, String, bool, i64, i64)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get::<_, i64>(4)? != 0,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn decode_record(
    row: (String, String, String, String, bool, i64, i64),
) -> PResult<McpConnectionRecord> {
    let (id, name, _kind, config, enabled, created_at, updated_at) = row;
    let transport = decode_transport(&config)?;
    Ok(McpConnectionRecord {
        id,
        name,
        transport,
        enabled,
        created_at,
        updated_at,
    })
}

impl Database {
    pub fn mcp_connections(&self) -> PResult<Vec<McpConnectionRecord>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id,name,transport,config,enabled,created_at,updated_at
             FROM mcp_connections ORDER BY created_at,id",
        )?;
        let rows = statement.query_map([], record_from_row)?;
        let mut records = Vec::new();
        for row in rows {
            records.push(decode_record(row?)?);
        }
        Ok(records)
    }

    pub fn mcp_connection(&self, id: &str) -> PResult<Option<McpConnectionRecord>> {
        let connection = self.lock()?;
        let row = connection
            .query_row(
                "SELECT id,name,transport,config,enabled,created_at,updated_at
                 FROM mcp_connections WHERE id=?",
                [id],
                record_from_row,
            )
            .optional()?;
        row.map(decode_record).transpose()
    }

    pub fn save_mcp_connection(
        &self,
        write: &McpConnectionWrite<'_>,
        at: i64,
    ) -> PResult<McpConnectionRecord> {
        let config = encode_transport(write.transport)?;
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO mcp_connections(id,name,transport,config,enabled,created_at,updated_at)
                 VALUES(?,?,?,?,?,?,?)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name,transport=excluded.transport,
                 config=excluded.config,enabled=excluded.enabled,updated_at=excluded.updated_at",
                params![
                    write.id,
                    write.name,
                    write.transport.kind(),
                    config,
                    write.enabled as i64,
                    at,
                    at
                ],
            )?;
            let row = tx.query_row(
                "SELECT id,name,transport,config,enabled,created_at,updated_at
                 FROM mcp_connections WHERE id=?",
                [write.id],
                record_from_row,
            )?;
            decode_record(row)
        })
    }

    pub fn delete_mcp_connection(&self, id: &str) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            Ok(tx.execute("DELETE FROM mcp_connections WHERE id=?", [id])? > 0)
        })
    }
}
