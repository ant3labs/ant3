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
