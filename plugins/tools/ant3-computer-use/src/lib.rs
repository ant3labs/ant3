//! App-neutral computer interaction. No contacts, database, model or product dependency.
use serde::{Deserialize, Serialize};
use serde_json::Value;
mod guarded;
pub use guarded::GuardedDriver;

#[cfg(all(feature = "native", target_os = "macos"))]
pub mod native;

#[cfg(all(feature = "native", target_os = "macos"))]
mod tool;
#[cfg(all(feature = "native", target_os = "macos"))]
pub use tool::plugin;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub &'static str);
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub name: String,
    pub arguments: Value,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub mime_type: String,
    pub data_base64: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Observation {
    pub text: String,
    pub data: Value,
    pub images: Vec<Image>,
    pub failed: bool,
    pub error_code: Option<String>,
}

// Tool names describe generic primitives, never an app's navigation or UI layout.
pub const TOOLS: &[&str] = &[
    "list_apps",
    "list_windows",
    "launch_app",
    "activate_app",
    "hover",
    "get_window_state",
    "get_screen_size",
    "click",
    "double_click",
    "right_click",
    "scroll",
    "hotkey",
    "press_key",
    "type_text",
    "set_value",
    "invoke_menu",
    "set_window_frame",
    "drag",
];
pub fn is_observation(name: &str) -> bool {
    matches!(
        name,
        "list_apps" | "list_windows" | "get_window_state" | "get_screen_size"
    )
}
pub fn validate_request(request: &Request) -> Result<()> {
    if !TOOLS.contains(&request.name.as_str()) {
        return Err(Error("computer_tool_not_allowed"));
    }
    let args = request
        .arguments
        .as_object()
        .ok_or(Error("invalid_computer_arguments"))?;
    if request.name == "hover"
        && (args
            .get("capture_id")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
            || ["relative_x", "relative_y"].iter().any(|key| {
                args.get(*key)
                    .and_then(Value::as_f64)
                    .is_none_or(|v| !(0.0..1.0).contains(&v))
            }))
    {
        return Err(Error("invalid_computer_arguments"));
    }
    // Keep captures in memory; do not expose arbitrary files, launch arguments,
    // configuration, remote debugging or a second execution surface to the model.
    if args.keys().any(|k| {
        matches!(
            k.as_str(),
            "screenshot_out_file"
                | "scope"
                | "additional_arguments"
                | "urls"
                | "webkit_inspector_port"
                | "creates_new_application_instance"
        )
    }) {
        return Err(Error("computer_argument_not_allowed"));
    }
    if !matches!(
        request.name.as_str(),
        "list_apps" | "list_windows" | "launch_app" | "get_screen_size"
    ) && target(&request.arguments).is_none()
    {
        return Err(Error("computer_window_target_required"));
    }
    Ok(())
}
pub fn target(args: &Value) -> Option<(u64, u64)> {
    let args = if let Some(nested) = args.get("target") {
        if nested.get("kind")?.as_str()? != "window"
            || args.get("pid").is_some()
            || args.get("window_id").is_some()
        {
            return None;
        }
        nested
    } else {
        args
    };
    let pid = args.get("pid")?.as_u64()?;
    let window = args.get("window_id")?.as_u64()?;
    (pid > 0 && window > 0).then_some((pid, window))
}

#[async_trait::async_trait]
pub trait Driver: Send + Sync {
    async fn tools(&self) -> Result<Vec<Value>>;
    async fn execute(&self, request: Request) -> Result<Observation>;
    async fn shutdown(&self) -> Result<()>;
}
