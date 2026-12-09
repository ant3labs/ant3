use anyhow::{Result, ensure};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

pub(crate) use crate::limits::DISCOVERED_ROUTES as MAX_DISCOVERED;
const PROBE_DOMAIN: &str = "ant3-route-proof-v1:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteCatalog {
    pub host_id: String,
    pub public_key: String,
    pub routes: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct ProofRequest {
    pub nonce: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Proof {
    pub signature: String,
}

pub(crate) fn challenge(nonce: &str) -> String {
    format!("{PROBE_DOMAIN}{nonce}")
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn from_hex<const N: usize>(text: &str) -> Result<[u8; N]> {
    ensure!(
        text.len() == 2 * N && text.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid hexadecimal data"
    );
    let mut bytes = [0; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16)?;
    }
    Ok(bytes)
}

impl RouteCatalog {
    pub(crate) fn validate(&self, expected: Option<&str>) -> bool {
        uuid::Uuid::parse_str(&self.host_id).is_ok()
            && expected.is_none_or(|id| id == self.host_id)
            && from_hex::<32>(&self.public_key).is_ok()
            && self.routes.len() <= MAX_DISCOVERED
    }

    pub(crate) fn verify(&self, nonce: &str, proof: Proof) -> Result<()> {
        let key = from_hex::<32>(&self.public_key)?;
        let signature = from_hex::<64>(&proof.signature)?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(challenge(nonce).as_bytes(), &signature)
            .map_err(|_| anyhow::anyhow!("route identity verification failed"))
    }
}
