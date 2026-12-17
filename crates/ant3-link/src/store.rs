use crate::{PairRequest, PairResponse, Routes};
use ant3_storage::database;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

use crate::limits::DEVICE_SESSION_SECONDS as SESSION_SECONDS;

pub(crate) const LEGACY_FULL_ACCESS: u8 = 3;

pub struct PairingLink {
    pub id: String,
    pub url: String,
    pub code: String,
    pub expires_at: i64,
}

#[derive(Serialize, Deserialize)]
pub struct AccessEntry {
    pub id: String,
    pub name: Option<String>,
    #[serde(default)]
    pub device_type: Option<String>,
    pub client: bool,
    #[serde(default)]
    pub worker: bool,
    pub expires_at: i64,
    pub last_seen: Option<i64>,
    #[serde(skip)]
    pub invitation_url: Option<String>,
}

#[derive(Clone)]
pub struct AccessStore {
    file: PathBuf,
    host_id: String,
}

impl AccessStore {
    fn import_legacy_sharing(db: &Connection, legacy: &Path) -> Result<()> {
        database::import_legacy_tables(
            db,
            legacy,
            &["identity", "pairing_links", "paired_clients", "route_identity"],
            &[],
        )
    }

    pub fn migrate_legacy_sharing(data_dir: &Path, legacy: &Path) -> Result<()> {
        Self::import_legacy_sharing(&database::open(data_dir)?, legacy)?;
        database::archive_legacy_database(legacy, data_dir)
    }

    pub fn open(data_dir: &Path) -> Result<Self> {
        let file = database::path(data_dir);
        let db = database::open(data_dir)?;
        let legacy = data_dir.join("sharing.sqlite");
        Self::import_legacy_sharing(&db, &legacy)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS identity (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                host_id TEXT NOT NULL,
                imported_desktop INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS pairing_links (
                id TEXT PRIMARY KEY NOT NULL, secret_hash TEXT UNIQUE NOT NULL,
                expires_at INTEGER NOT NULL, label TEXT, permissions INTEGER NOT NULL, url TEXT
            );
            CREATE TABLE IF NOT EXISTS paired_clients (
                id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, secret_hash TEXT UNIQUE NOT NULL,
                expires_at INTEGER NOT NULL, permissions INTEGER NOT NULL, last_seen INTEGER, device_type TEXT
            );",
        )?;
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        let has_url: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('pairing_links') WHERE name = 'url')",
            [],
            |row| row.get(0),
        )?;
        if !has_url {
            tx.execute("ALTER TABLE pairing_links ADD COLUMN url TEXT", [])?;
        }
        let has_device_type: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('paired_clients') WHERE name = 'device_type')",
            [],
            |row| row.get(0),
        )?;
        if !has_device_type {
            tx.execute("ALTER TABLE paired_clients ADD COLUMN device_type TEXT", [])?;
        }
        tx.execute(
            "UPDATE pairing_links SET url = NULL WHERE expires_at <= ?1 AND url IS NOT NULL",
            [now()],
        )?;
        tx.commit()?;
        db.execute(
            "INSERT OR IGNORE INTO identity (id, host_id) VALUES (1, ?1)",
            [Uuid::new_v4().to_string()],
        )?;
        let host_id = db.query_row("SELECT host_id FROM identity WHERE id = 1", [], |row| {
            row.get(0)
        })?;
        database::archive_legacy_database(&legacy, data_dir)?;
        Ok(Self { file, host_id })
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    pub(crate) fn route_signer(&self) -> Result<ring::signature::Ed25519KeyPair> {
        use ring::rand::{SecureRandom, SystemRandom};
        let db = self.connect()?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS route_identity (
            id INTEGER PRIMARY KEY CHECK (id = 1), seed BLOB NOT NULL
        )",
        )?;
        let mut seed = [0u8; 32];
        SystemRandom::new()
            .fill(&mut seed)
            .map_err(|_| anyhow::anyhow!("could not generate route identity"))?;
        db.execute(
            "INSERT OR IGNORE INTO route_identity (id, seed) VALUES (1, ?1)",
            [&seed[..]],
        )?;
        let seed: Vec<u8> =
            db.query_row("SELECT seed FROM route_identity WHERE id = 1", [], |row| {
                row.get(0)
            })?;
        ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|_| anyhow::anyhow!("invalid stored route identity"))
    }

    pub fn import_desktop(&self, desktop_db: &Path) -> Result<()> {
        let db = self.connect()?;
        let imported: bool = db.query_row("SELECT imported_desktop FROM identity", [], |row| {
            row.get(0)
        })?;
        if imported || !desktop_db.is_file() {
            return Ok(());
        }
        database::attach_legacy(&db, desktop_db)?;
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        let imported: bool = tx.query_row("SELECT imported_desktop FROM identity", [], |row| {
            row.get(0)
        })?;
        if !imported {
            for (table, required, optional) in [
                (
                    "pairing_links",
                    "id, secret_hash, expires_at",
                    [("label", "NULL"), ("permissions", "0")],
                ),
                (
                    "paired_clients",
                    "id, name, secret_hash, expires_at",
                    [("last_seen", "NULL"), ("permissions", "0")],
                ),
            ] {
                let mut columns = tx.prepare("SELECT name FROM pragma_table_info(?1, 'legacy')")?;
                let columns = columns
                    .query_map([table], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if columns.is_empty() {
                    continue;
                }
                let [(first, first_default), (second, second_default)] = optional;
                let value = |column, default| {
                    if columns.iter().any(|name| name == column) {
                        column
                    } else {
                        default
                    }
                };
                let first_value = value(first, first_default);
                let second_value = value(second, second_default);
                tx.execute(
                    &format!(
                        "INSERT OR IGNORE INTO main.{table} ({required}, {first}, {second})
                              SELECT {required}, {first_value}, {second_value}
                              FROM legacy.{table} WHERE expires_at > ?1"
                    ),
                    [now()],
                )?;
            }
            tx.execute("UPDATE identity SET imported_desktop = 1 WHERE id = 1", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn connect(&self) -> Result<Connection> {
        database::connect(&self.file)
    }

    pub(crate) fn redeem(&self, request: PairRequest) -> Result<Option<PairResponse>> {
        if !crate::valid_secret(&request.code)
            || request
                .host_id
                .as_ref()
                .is_some_and(|id| id != &self.host_id)
        {
            return Ok(None);
        }
        redeem(&self.connect()?, request)
    }

    pub(crate) fn authorize(&self, token: &str, record_activity: bool, device_type: Option<&str>) -> Result<Option<(String, u8)>> {
        let db = self.connect()?;
        let hash = digest(token);
        let now = now();
        let client = db
            .query_row(
                "SELECT id,permissions,device_type FROM paired_clients WHERE secret_hash=?1 AND expires_at>?2",
                params![hash, now],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, Option<String>>(2)?)),
            ).optional()?;
        let Some((id, permissions, previous)) = client else { return Ok(None) };
        if record_activity {
            let reported = known_device_type(device_type);
            let upgrade = match (previous.as_deref(), reported) {
                (None, kind) => kind,
                (Some("macos"), Some("macbook" | "mac_mini" | "mac_studio" | "imac" | "mac_pro")) |
                (Some("linux" | "windows"), Some("laptop" | "server" | "desktop" | "tablet" | "all_in_one")) => reported,
                _ => None,
            };
            db.execute(
                "UPDATE paired_clients SET last_seen = ?2, device_type = CASE WHEN device_type IS ?4 THEN COALESCE(?3, device_type) ELSE device_type END
                 WHERE secret_hash = ?1 AND (last_seen IS NULL OR last_seen < ?2 - 60
                     OR ?3 IS NOT NULL)",
                params![hash, now, upgrade, previous],
            )?;
        }
        Ok(Some((id, permissions)))
    }

    pub(crate) fn disconnect(&self, token: &str) -> Result<()> {
        self.connect()?.execute(
            "DELETE FROM paired_clients WHERE secret_hash = ?1",
            [digest(token)],
        )?;
        Ok(())
    }

    pub fn create_invite(
        &self,
        routes: &Routes,
        label: &str,
        lifetime: i64,
    ) -> Result<PairingLink> {
        self.invite(routes, label, lifetime, LEGACY_FULL_ACCESS)
    }

    pub fn create_worker_invite(&self, routes: &Routes, label: &str, lifetime: i64) -> Result<PairingLink> {
        self.invite(routes, label, lifetime, crate::WORKER_PERMISSION)
    }

    fn invite(&self, routes: &Routes, label: &str, lifetime: i64, permissions: u8) -> Result<PairingLink> {
        ensure!(
            (crate::limits::PAIRING_INVITE_MIN_SECONDS..=crate::limits::PAIRING_INVITE_MAX_SECONDS).contains(&lifetime),
            "invite lifetime must be 1–60 minutes"
        );
        let code = secret();
        let id = Uuid::new_v4().to_string();
        let now = now();
        let expires_at = now + lifetime;
        let label = clean_label(label);
        let db = self.connect()?;
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM pairing_links WHERE expires_at <= ?1", [now])?;
        tx.execute("DELETE FROM paired_clients WHERE expires_at <= ?1", [now])?;
        let url = routes.invitation(&self.host_id, &code)?;
        tx.execute(
            "INSERT INTO pairing_links (id, secret_hash, expires_at, label, permissions, url)
             VALUES (?1, ?2, ?3, NULLIF(?4, ''), ?5, ?6)",
            params![
                id,
                digest(&code),
                expires_at,
                label,
                permissions,
                url
            ],
        )?;
        tx.commit()?;
        Ok(PairingLink {
            id,
            url,
            code,
            expires_at,
        })
    }

    pub fn access_entries(&self) -> Result<Vec<AccessEntry>> {
        let db = self.connect()?;
        let mut query = db.prepare(
            "SELECT id, label, expires_at, 0 AS client, NULL, url, permissions, NULL
             FROM pairing_links WHERE expires_at > ?1
             UNION ALL SELECT id, name, expires_at, 1, last_seen, NULL, permissions, device_type
             FROM paired_clients WHERE expires_at > ?1 ORDER BY expires_at",
        )?;
        Ok(query
            .query_map([now()], |row| {
                Ok(AccessEntry {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    expires_at: row.get(2)?,
                    client: row.get(3)?,
                    last_seen: row.get(4)?,
                    invitation_url: row.get(5)?,
                    worker: row.get::<_, u8>(6)? == crate::WORKER_PERMISSION,
                    device_type: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn revoke_access(&self, id: &str, client: bool) -> Result<()> {
        self.remove_access(id, client)?;
        Ok(())
    }

    pub fn remove_access(&self, id: &str, client: bool) -> Result<bool> {
        let sql = if client {
            "DELETE FROM paired_clients WHERE id = ?1"
        } else {
            "DELETE FROM pairing_links WHERE id = ?1"
        };
        Ok(self.connect()?.execute(sql, [id])? != 0)
    }

    pub fn revoke_all(&self) -> Result<()> {
        let db = self.connect()?;
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM paired_clients", [])?;
        tx.execute("DELETE FROM pairing_links", [])?;
        tx.commit()?;
        Ok(())
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn digest(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn known_device_type(value: Option<&str>) -> Option<&str> {
    value.filter(|kind| matches!(*kind, "ios" | "ipados" | "android" | "macos" | "linux" | "windows"
        | "macbook" | "mac_mini" | "mac_studio" | "imac" | "mac_pro"
        | "laptop" | "server" | "desktop" | "tablet" | "all_in_one"))
}

fn clean_label(label: &str) -> String {
    label
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect()
}

fn redeem(db: &Connection, input: PairRequest) -> Result<Option<PairResponse>> {
    let now = now();
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let invitation: Option<(Option<String>, u8)> = tx
        .query_row(
            "DELETE FROM pairing_links WHERE secret_hash = ?1 AND expires_at > ?2
               AND (NOT ?3 OR permissions = ?4) RETURNING label,permissions",
            params![digest(&input.code), now, input.worker_only, crate::WORKER_PERMISSION],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((label, permissions)) = invitation else {
        return Ok(None);
    };
    let permissions = if permissions == crate::WORKER_PERMISSION {
        crate::WORKER_PERMISSION
    } else {
        LEGACY_FULL_ACCESS
    };
    let token = secret();
    let name = label.unwrap_or_else(|| clean_label(&input.name));
    tx.execute(
        "INSERT INTO paired_clients (id, name, secret_hash, expires_at, permissions, last_seen, device_type)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            Uuid::new_v4().to_string(),
            name,
            digest(&token),
            now + SESSION_SECONDS,
            permissions,
            now,
            known_device_type(input.device_type.as_deref())
        ],
    )?;
    tx.commit()?;
    Ok(Some(PairResponse {
        token,
        route_catalog: None,
        permissions,
    }))
}
