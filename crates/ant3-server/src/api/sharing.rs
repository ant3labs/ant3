//! Local-only HTTP management endpoints for the in-process sharing Gateway and pairing state.

use super::{ApiError, App, PResult, fault};
use crate::{
    gateway::{AccessEntry, AccessStore, ShareOptions, Sharing},
    link::Routes,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use super::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SHARING_SETTING_KEY: &str = "sharing_gateway";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedSharingConfig {
    enabled: bool,
    #[serde(default)]
    addresses: Vec<String>,
    #[serde(default)]
    advertised: Vec<String>,
    #[serde(default)]
    relay: String,
}
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
};

struct ActiveSharing {
    sharing: Sharing,
    addresses: Vec<SocketAddr>,
    advertised: Vec<String>,
    relay: Option<String>,
}

#[derive(Clone)]
pub struct SharingController {
    data_dir: PathBuf,
    upstream_port: u16,
    token: String,
    active: Arc<Mutex<Option<ActiveSharing>>>,
}

impl SharingController {
    pub fn new(data_dir: PathBuf, upstream_port: u16, token: String) -> Self {
        Self {
            data_dir,
            upstream_port,
            token,
            active: Arc::new(Mutex::new(None)),
        }
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.active.lock() {
            *guard = None;
        }
    }

    pub fn restore_from_store(&self, store: &Store) {
        let raw = match store.setting_raw(SHARING_SETTING_KEY) {
            Ok(Some(raw)) => raw,
            _ => return,
        };
        let config = match serde_json::from_str::<PersistedSharingConfig>(&raw) {
            Ok(config) if config.enabled => config,
            _ => return,
        };
        let addresses: Vec<SocketAddr> = config
            .addresses
            .iter()
            .filter_map(|addr| addr.parse::<SocketAddr>().ok())
            .collect();
        if addresses.is_empty() {
            return;
        }
        let relay = (!config.relay.trim().is_empty()).then(|| config.relay.trim().to_owned());
        if let Err(error) = self.start_or_rebind(addresses.clone(), config.advertised.clone(), relay.clone()) {
            eprintln!("Daemon sharing auto-restore failed on saved addresses: {}", error.1);
            // Fall back to loopback listener on the saved port so local/relay management still recovers.
            if let Some(port) = addresses.first().map(|a| a.port()) {
                let fallback = vec![SocketAddr::from(([127, 0, 0, 1], port))];
                if let Err(fallback_err) = self.start_or_rebind(fallback, config.advertised, relay) {
                    eprintln!("Daemon sharing fallback restore failed: {}", fallback_err.1);
                }
            }
        }
    }

    fn access_store(&self) -> Result<AccessStore, ApiError> {
        AccessStore::open(&self.data_dir)
            .map_err(|error| fault(500, &format!("sharing_access_unavailable: {error}")))
    }

    fn status_json(&self) -> PResult<Value> {
        let guard = self
            .active
            .lock()
            .map_err(|_| fault(500, "sharing_lock_poisoned"))?;
        match guard.as_ref() {
            Some(active) => {
                let bound: Vec<String> = active
                    .sharing
                    .gateway()
                    .addresses()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                Ok(json!({
                    "running": true,
                    "addresses": bound,
                    "advertised": active.advertised,
                    "relay_configured": active.sharing.relay_configured(),
                }))
            }
            None => Ok(json!({
                "running": false,
                "addresses": [],
                "advertised": [],
                "relay_configured": false,
            })),
        }
    }

    fn start_or_rebind(
        &self,
        addresses: Vec<SocketAddr>,
        advertised: Vec<String>,
        relay: Option<String>,
    ) -> PResult<Value> {
        if addresses.is_empty() {
            return Err(fault(400, "sharing_addresses_required"));
        }
        let mut guard = self
            .active
            .lock()
            .map_err(|_| fault(500, "sharing_lock_poisoned"))?;
        if let Some(current) = guard.as_mut() {
            if current.addresses == addresses
                && current.advertised == advertised
                && current.relay == relay
            {
                let bound: Vec<String> = current
                    .sharing
                    .gateway()
                    .addresses()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                return Ok(json!({
                    "running": true,
                    "addresses": bound,
                    "advertised": current.advertised,
                    "relay_configured": current.sharing.relay_configured(),
                }));
            }
            let relay_change = if current.relay == relay {
                None
            } else {
                Some(relay.as_deref())
            };
            if current
                .sharing
                .rebind(&addresses, &advertised, relay_change)
                .is_ok()
            {
                current.addresses = addresses;
                current.advertised = advertised;
                current.relay = relay;
                let bound: Vec<String> = current
                    .sharing
                    .gateway()
                    .addresses()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                return Ok(json!({
                    "running": true,
                    "addresses": bound,
                    "advertised": current.advertised,
                    "relay_configured": current.sharing.relay_configured(),
                }));
            }
            *guard = None;
        }

        let access = self.access_store()?;
        let sharing = Sharing::start(
            ShareOptions {
                addresses: &addresses,
                advertised: &advertised,
                relay: relay.as_deref(),
                discovered: true,
            },
            self.upstream_port,
            self.token.clone(),
            access,
            &tokio::runtime::Handle::current(),
        )
        .map_err(|error| ApiError(500, error.to_string()))?;

        let bound: Vec<String> = sharing
            .gateway()
            .addresses()
            .iter()
            .map(ToString::to_string)
            .collect();
        let relay_configured = sharing.relay_configured();
        *guard = Some(ActiveSharing {
            sharing,
            addresses,
            advertised: advertised.clone(),
            relay,
        });
        Ok(json!({
            "running": true,
            "addresses": bound,
            "advertised": advertised,
            "relay_configured": relay_configured,
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StartSharingRequest {
    addresses: Vec<String>,
    #[serde(default)]
    advertised: Vec<String>,
    #[serde(default)]
    relay: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateInvitationRequest {
    routes: Vec<String>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    minutes: Option<u16>,
}

#[derive(Deserialize)]
pub(super) struct RevokeQuery {
    #[serde(default)]
    device: bool,
}

fn entry_json(entry: AccessEntry) -> Value {
    json!({
        "id": entry.id,
        "name": entry.name,
        "device_type": entry.device_type,
        "client": entry.client,
        "worker": entry.worker,
        "expires_at": entry.expires_at,
        "last_seen": entry.last_seen,
        "invitation_url": entry.invitation_url,
    })
}

pub(super) async fn status(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(app.sharing.status_json()?))
}

pub(super) async fn start(
    State(app): State<App>,
    Json(body): Json<StartSharingRequest>,
) -> PResult<Json<Value>> {
    let addresses = body
        .addresses
        .iter()
        .map(|address| {
            address
                .parse::<SocketAddr>()
                .map_err(|_| fault(400, "invalid_sharing_address"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let relay_trimmed = body.relay.trim().to_owned();
    let relay = (!relay_trimmed.is_empty()).then(|| relay_trimmed.clone());
    let status = app
        .sharing
        .start_or_rebind(addresses, body.advertised.clone(), relay)?;
    let persisted = PersistedSharingConfig {
        enabled: true,
        addresses: body.addresses,
        advertised: body.advertised,
        relay: relay_trimmed,
    };
    if let Ok(encoded) = serde_json::to_string(&persisted) {
        let _ = app.store.save_setting_raw(SHARING_SETTING_KEY, &encoded);
    }
    Ok(Json(status))
}

pub(super) async fn stop(State(app): State<App>) -> PResult<Json<Value>> {
    app.sharing.stop();
    let persisted = PersistedSharingConfig {
        enabled: false,
        addresses: Vec::new(),
        advertised: Vec::new(),
        relay: String::new(),
    };
    if let Ok(encoded) = serde_json::to_string(&persisted) {
        let _ = app.store.save_setting_raw(SHARING_SETTING_KEY, &encoded);
    }
    Ok(Json(app.sharing.status_json()?))
}

pub(super) async fn list_access(State(app): State<App>) -> PResult<Json<Value>> {
    let access = app.sharing.access_store()?;
    let entries = access
        .access_entries()
        .map_err(|error| ApiError(500, error.to_string()))?;
    Ok(Json(Value::Array(
        entries.into_iter().map(entry_json).collect(),
    )))
}

pub(super) async fn create_invitation(
    State(app): State<App>,
    Json(body): Json<CreateInvitationRequest>,
) -> PResult<Json<Value>> {
    let access = app.sharing.access_store()?;
    let routes = Routes::new(&body.routes).map_err(|error| ApiError(400, error.to_string()))?;
    let minutes = body.minutes.unwrap_or(30).clamp(1, 60);
    let link = access
        .create_invite(&routes, &body.label, i64::from(minutes) * 60)
        .map_err(|error| ApiError(400, error.to_string()))?;
    Ok(Json(json!({
        "id": link.id,
        "url": link.url,
        "expires_at": link.expires_at,
    })))
}

pub(super) async fn revoke_access(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(query): Query<RevokeQuery>,
) -> PResult<Json<Value>> {
    let access = app.sharing.access_store()?;
    let removed = access
        .remove_access(&id, query.device)
        .map_err(|error| ApiError(500, error.to_string()))?;
    if !removed {
        return Err(fault(404, "sharing_access_not_found"));
    }
    Ok(Json(json!({
        "revoked": id,
        "device": query.device,
    })))
}

pub(super) async fn revoke_all(State(app): State<App>) -> PResult<Json<Value>> {
    let access = app.sharing.access_store()?;
    access
        .revoke_all()
        .map_err(|error| ApiError(500, error.to_string()))?;
    Ok(Json(json!({ "revoked": "all" })))
}
