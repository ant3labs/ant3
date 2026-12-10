use axum::Json;
use serde_json::Value;
use std::sync::LazyLock;

static CAPABILITIES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../docs/implementation-status.json"))
        .expect("embedded implementation status must be valid JSON")
});

pub(super) async fn capabilities() -> Json<&'static Value> {
    Json(&CAPABILITIES)
}
