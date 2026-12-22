//! Host-independent collaboration dispatch contract.
use serde_json::Value;

pub struct DeviceCandidate {
    pub device_id: String,
    pub capabilities: Value,
}

/// A host collects live device facts and enforces authorization. An
/// orchestrator ranks eligible devices using its own coordination policy.
pub trait Orchestrator: Send + Sync {
    fn select_device(
        &self,
        candidates: &[DeviceCandidate],
        requirements: &Value,
        key: &str,
    ) -> Option<String>;
}
