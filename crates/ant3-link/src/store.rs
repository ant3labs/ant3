use crate::{PairRequest, PairResponse, Routes};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const SESSION_SECONDS: i64 = 365 * 24 * 60 * 60;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Permissions(u8);

impl Permissions {
    pub fn new(publish: bool, review: bool) -> Self {
        Self(u8::from(publish) | (u8::from(review) << 1))
    }

    pub fn bits(self) -> u8 {
        self.0
    }

    pub fn from_bits(bits: u8) -> Self {
        Self(bits & 3)
    }

    pub fn publish(self) -> bool {
        self.0 & 1 != 0
    }

    pub fn review(self) -> bool {
        self.0 & 2 != 0
    }

    pub fn label(self) -> &'static str {
        match (self.publish(), self.review()) {
            (true, true) => "查看、发布和验收",
            (true, false) => "查看和发布",
            (false, true) => "查看和验收",
            (false, false) => "只读",
        }
    }
}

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
    pub client: bool,
    pub expires_at: i64,
    pub last_seen: Option<i64>,
    pub permissions: Permissions,
}

#[derive(Clone)]
pub struct AccessStore {
    file: PathBuf,
    host_id: String,
}

impl AccessStore {
    pub fn open(data_dir: &Path) -> Result<Self> {
        let file = data_dir.join("sharing.sqlite");
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options.open(&file)?;
        let db = connect(&file)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS identity (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                host_id TEXT NOT NULL,
                imported_desktop INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS pairing_links (
                id TEXT PRIMARY KEY NOT NULL, secret_hash TEXT UNIQUE NOT NULL,
                expires_at INTEGER NOT NULL, label TEXT, permissions INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS paired_clients (
                id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, secret_hash TEXT UNIQUE NOT NULL,
                expires_at INTEGER NOT NULL, permissions INTEGER NOT NULL, last_seen INTEGER
            );",
        )?;
        db.execute(
            "INSERT OR IGNORE INTO identity (id, host_id) VALUES (1, ?1)",
            [Uuid::new_v4().to_string()],
        )?;
        let host_id = db.query_row("SELECT host_id FROM identity WHERE id = 1", [], |row| {
            row.get(0)
        })?;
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
        let path = desktop_db
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("invalid desktop database path"))?;
        db.execute("ATTACH DATABASE ?1 AS desktop", [path])?;
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        let imported: bool = tx.query_row("SELECT imported_desktop FROM identity", [], |row| {
            row.get(0)
        })?;
        if !imported {
            tx.execute(
                "INSERT OR IGNORE INTO pairing_links (id, secret_hash, expires_at, label, permissions)
                 SELECT id, secret_hash, expires_at, label, permissions FROM desktop.pairing_links WHERE expires_at > ?1",
                [now()],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO paired_clients (id, name, secret_hash, expires_at, permissions, last_seen)
                 SELECT id, name, secret_hash, expires_at, permissions, last_seen FROM desktop.paired_clients WHERE expires_at > ?1",
                [now()],
            )?;
            tx.execute("UPDATE identity SET imported_desktop = 1 WHERE id = 1", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn connect(&self) -> Result<Connection> {
        connect(&self.file)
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

    pub(crate) fn authorize(
        &self,
        token: &str,
        record_activity: bool,
    ) -> Result<Option<Permissions>> {
        let db = self.connect()?;
        let hash = digest(token);
        let now = now();
        let value: Option<u8> = db
            .query_row(
                "SELECT permissions FROM paired_clients WHERE secret_hash = ?1 AND expires_at > ?2",
                params![hash, now],
                |row| row.get(0),
            )
            .optional()?;
        if record_activity && value.is_some() {
            db.execute(
                "UPDATE paired_clients SET last_seen = ?2
                 WHERE secret_hash = ?1 AND (last_seen IS NULL OR last_seen < ?2 - 60)",
                params![hash, now],
            )?;
        }
        Ok(value.map(Permissions))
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
        permissions: Permissions,
        lifetime: i64,
    ) -> Result<PairingLink> {
        ensure!(
            (60..=3600).contains(&lifetime),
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
        tx.execute(
            "INSERT INTO pairing_links (id, secret_hash, expires_at, label, permissions)
             VALUES (?1, ?2, ?3, NULLIF(?4, ''), ?5)",
            params![id, digest(&code), expires_at, label, permissions.0],
        )?;
        let url = routes.invitation(&self.host_id, &code)?;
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
            "SELECT id, label, expires_at, 0 AS client, NULL, permissions
             FROM pairing_links WHERE expires_at > ?1
             UNION ALL SELECT id, name, expires_at, 1, last_seen, permissions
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
                    permissions: Permissions(row.get(5)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn revoke_access(&self, id: &str, client: bool) -> Result<()> {
        let sql = if client {
            "DELETE FROM paired_clients WHERE id = ?1"
        } else {
            "DELETE FROM pairing_links WHERE id = ?1"
        };
        self.connect()?.execute(sql, [id])?;
        Ok(())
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

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    Ok(db)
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
    let invitation: Option<(u8, Option<String>)> = tx.query_row(
        "DELETE FROM pairing_links WHERE secret_hash = ?1 AND expires_at > ?2 RETURNING permissions, label",
        params![digest(&input.code), now],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let Some((permissions, label)) = invitation else {
        return Ok(None);
    };
    let token = secret();
    let name = label.unwrap_or_else(|| clean_label(&input.name));
    tx.execute(
        "INSERT INTO paired_clients (id, name, secret_hash, expires_at, permissions, last_seen)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            Uuid::new_v4().to_string(),
            name,
            digest(&token),
            now + SESSION_SECONDS,
            permissions,
            now
        ],
    )?;
    tx.commit()?;
    Ok(Some(PairResponse {
        token,
        permissions: Permissions(permissions),
    }))
}
