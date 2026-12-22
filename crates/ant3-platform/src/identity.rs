//! Identifiers generated for host-owned records.
pub fn id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
