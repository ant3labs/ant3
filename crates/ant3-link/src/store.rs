use crate::{PairRequest, PairResponse, Routes};
use ant3_storage::database;
use anyhow::{Result, ensure};
use rusqlite::{Connection, Transaction, TransactionBehavior};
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
        let file = database::path(data_dir);
        Self::import_legacy_sharing(&database::open(data_dir)?, legacy)?;
        let _storage = ant3_storage::Database::open(&file)?;
        database::archive_legacy_database(legacy, data_dir)
    }

    pub fn open(data_dir: &Path) -> Result<Self> {
        let file = database::path(data_dir);
        let db = database::open(data_dir)?;
        let legacy = data_dir.join("sharing.sqlite");
        Self::import_legacy_sharing(&db, &legacy)?;
        drop(db);
        let _storage = ant3_storage::Database::open(&file)?;
        let db = database::open(data_dir)?;
        db.execute(
            "UPDATE pairing_links SET url = NULL WHERE expires_at <= ?1 AND url IS NOT NULL",
            [now()],
        )?;
        let storage = ant3_storage::Database::open(&file)?;
        let host_id = storage.host_identity()?;
        database::archive_legacy_database(&legacy, data_dir)?;
        Ok(Self { file, host_id })
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    pub(crate) fn route_signer(&self) -> Result<ring::signature::Ed25519KeyPair> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut seed = [0u8; 32];
        SystemRandom::new()
            .fill(&mut seed)
            .map_err(|_| anyhow::anyhow!("could not generate route identity"))?;
        let storage = ant3_storage::Database::open(&self.file)?;
        let seed = storage.route_identity_seed(&seed)?;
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
        let storage = ant3_storage::Database::open(&self.file)?;
        redeem(&storage, request)
    }

    pub(crate) fn authorize(&self, token: &str, record_activity: bool, device_type: Option<&str>) -> Result<Option<(String, u8)>> {
        let hash = digest(token);
        let now = now();
        let storage = ant3_storage::Database::open(&self.file)?;
        Ok(storage
            .authorize_pairing_client(&hash, now, record_activity, known_device_type(device_type))?
            .map(|(id, permissions, _)| (id, permissions)))
    }

    pub(crate) fn disconnect(&self, token: &str) -> Result<()> {
        let storage = ant3_storage::Database::open(&self.file)?;
        storage.delete_pairing_client(&digest(token))?;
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
        let url = routes.invitation(&self.host_id, &code)?;
        let storage = ant3_storage::Database::open(&self.file)?;
        storage.purge_pairing_state(now)?;
        storage.insert_pairing_link(
            &id,
            &digest(&code),
            expires_at,
            (!label.is_empty()).then_some(label.as_str()),
            permissions,
            &url,
        )?;
        Ok(PairingLink {
            id,
            url,
            code,
            expires_at,
        })
    }

    pub fn access_entries(&self) -> Result<Vec<AccessEntry>> {
        let storage = ant3_storage::Database::open(&self.file)?;
        Ok(storage
            .list_pairing_access(now())?
            .into_iter()
            .map(|entry| AccessEntry {
                id: entry.id,
                name: entry.name,
                expires_at: entry.expires_at,
                client: entry.client,
                last_seen: entry.last_seen,
                invitation_url: entry.invitation_url,
                worker: entry.permissions == crate::WORKER_PERMISSION,
                device_type: entry.device_type,
            })
            .collect())
    }

    pub fn revoke_access(&self, id: &str, client: bool) -> Result<()> {
        self.remove_access(id, client)?;
        Ok(())
    }

    pub fn remove_access(&self, id: &str, client: bool) -> Result<bool> {
        let storage = ant3_storage::Database::open(&self.file)?;
        Ok(storage.delete_pairing_link(id, client)?)
    }

    pub fn revoke_all(&self) -> Result<()> {
        let storage = ant3_storage::Database::open(&self.file)?;
        storage.delete_all_pairing_state()?;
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

fn redeem(storage: &ant3_storage::Database, input: PairRequest) -> Result<Option<PairResponse>> {
    let now = now();
    let token = secret();
    let name = clean_label(&input.name);
    let client_id = Uuid::new_v4().to_string();
    let Some((permissions, _label)) = storage.redeem_pairing(ant3_storage::state::PairingRedemption {
        code_hash: &digest(&input.code),
        now,
        worker_only: input.worker_only,
        worker_permission: crate::WORKER_PERMISSION,
        client_id: &client_id,
        name: &name,
        token_hash: &digest(&token),
        expires_at: now + SESSION_SECONDS,
        device_type: known_device_type(input.device_type.as_deref()),
    })? else {
        return Ok(None);
    };
    let permissions = if permissions == crate::WORKER_PERMISSION {
        crate::WORKER_PERMISSION
    } else {
        LEGACY_FULL_ACCESS
    };
    Ok(Some(PairResponse {
        token,
        route_catalog: None,
        permissions,
    }))
}
