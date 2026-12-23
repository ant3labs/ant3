//! Execution facts produced by the device that actually ran a contribution.

use chrono::{DateTime, SecondsFormat};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::SystemTime;
use tokio::sync::RwLock;

pub type WorkGate = Arc<RwLock<()>>;

pub fn valid_runtime_sample(sample: &Value) -> bool {
    sample.as_object().is_some_and(|object| object.len() == 4)
        && ["os", "arch"].iter().all(|key| {
            sample[*key].as_str().is_some_and(|value| {
                !value.is_empty()
                    && value.len() <= 64
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            })
        })
        && (sample["parallelism"]
            .as_u64()
            .is_some_and(|value| value > 0)
            || sample.get("parallelism").is_some_and(Value::is_null))
        && sample["sampled_at"]
            .as_str()
            .is_some_and(|value| value.len() <= 40 && DateTime::parse_from_rfc3339(value).is_ok())
}

pub fn runtime_sample() -> Value {
    let sampled_at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|duration| DateTime::from_timestamp_millis(duration.as_millis() as i64))
        .map(|time| time.to_rfc3339_opts(SecondsFormat::Millis, true));
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "parallelism": std::thread::available_parallelism().ok().map(|value| value.get()),
        "sampled_at": sampled_at,
    })
}
