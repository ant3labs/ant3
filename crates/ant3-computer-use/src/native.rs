//! Shared native runtime used by both model-driven control and deterministic workflows.
use crate::{Driver, Error, Image, Observation, Request, Result, TOOLS, validate_request};
use cua_driver_sdk::CuaDriver;
pub use cua_driver_sdk::{ToolResult, current_mac_os_permission_status};
use serde_json::Value;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
mod exploration;

static IN_USE: AtomicBool = AtomicBool::new(false);
struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        IN_USE.store(false, Ordering::Release);
    }
}
pub struct Session {
    driver: Arc<CuaDriver>,
    lease: Mutex<Option<Lease>>,
    calls: tokio::sync::Mutex<()>,
}
impl Session {
    pub fn create() -> Result<Arc<Self>> {
        if IN_USE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(Error("computer_busy"));
        }
        let lease = Lease;
        let driver = CuaDriver::create(None).map_err(|_| Error("computer_driver_unavailable"))?;
        Ok(Arc::new(Self {
            driver,
            lease: Mutex::new(Some(lease)),
            calls: tokio::sync::Mutex::new(()),
        }))
    }
    /// Trusted workflow entry point. The SDK still validates schemas and target tokens.
    pub async fn call_tool(&self, name: String, args: String) -> Result<ToolResult> {
        let _serial = self.calls.lock().await;
        if self
            .lease
            .lock()
            .map_err(|_| Error("computer_driver_unavailable"))?
            .is_none()
        {
            return Err(Error("computer_session_closed"));
        }
        let result = self
            .driver
            .call_tool(name, args)
            .await
            .map_err(|error| match error {
                cua_driver_sdk::DriverError::Tool { error_code, .. }
                    if error_code.contains("screen_locked") =>
                {
                    Error("computer_screen_locked")
                }
                cua_driver_sdk::DriverError::InvalidArguments { .. } => {
                    Error("computer_invalid_tool_arguments")
                }
                _ => Error("computer_driver_call_failed"),
            })?;
        let metadata: Option<Value> = result
            .structured_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok());
        if result
            .error_code
            .as_deref()
            .is_some_and(|s| s.contains("screen_locked"))
            || metadata
                .as_ref()
                .and_then(|data| data.get("degraded_reason"))
                .and_then(Value::as_str)
                .is_some_and(|reason| {
                    reason == "screen_locked" || reason.starts_with("screen_locked:")
                })
        {
            return Err(Error("computer_screen_locked"));
        }
        Ok(result)
    }
    pub async fn shutdown(&self) -> Result<()> {
        let _serial = self.calls.lock().await;
        self.driver
            .shutdown()
            .await
            .map_err(|_| Error("computer_shutdown_failed"))?;
        self.lease
            .lock()
            .map_err(|_| Error("computer_driver_unavailable"))?
            .take();
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let lease = self.lease.get_mut().ok().and_then(Option::take);
        let driver = self.driver.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = driver.shutdown().await;
                drop(lease);
            });
        }
    }
}
#[async_trait::async_trait]
impl Driver for Session {
    async fn tools(&self) -> Result<Vec<Value>> {
        let raw: Value = serde_json::from_str(
            &self
                .driver
                .list_tools_json()
                .await
                .map_err(|_| Error("computer_catalog_unavailable"))?,
        )
        .map_err(|_| Error("computer_catalog_invalid"))?;
        let tools = raw
            .get("tools")
            .and_then(Value::as_array)
            .ok_or(Error("computer_catalog_invalid"))?;
        let mut tools: Vec<Value> = tools
            .iter()
            .filter(|tool| tool["name"].as_str().is_some_and(|n| TOOLS.contains(&n)))
            .cloned()
            .map(|mut tool| {
                if let Some(props) = tool
                    .pointer_mut("/inputSchema/properties")
                    .and_then(Value::as_object_mut)
                {
                    for name in [
                        "screenshot_out_file",
                        "scope",
                        "additional_arguments",
                        "urls",
                        "webkit_inspector_port",
                        "creates_new_application_instance",
                    ] {
                        props.remove(name);
                    }
                    if props.contains_key("target") {
                        props.insert("target".into(), serde_json::json!({
                            "type":"object", "description":"Exact observed application window.",
                            "properties":{"kind":{"type":"string","enum":["window"]},"pid":{"type":"integer","minimum":1},"window_id":{"type":"integer","minimum":1}},
                            "required":["kind","pid","window_id"], "additionalProperties":false
                        }));
                    }
                }
                if tool.pointer("/inputSchema/properties/target").is_some()
                    && let Some(schema) = tool["inputSchema"].as_object_mut()
                {
                    let required = schema.entry("required").or_insert_with(|| serde_json::json!([]));
                    if let Some(required) = required.as_array_mut()
                        && !required.iter().any(|value| value == "target")
                    {
                        required.push(Value::String("target".into()));
                    }
                }
                tool
            })
            .collect();
        tools.push(serde_json::json!({
            "name":"activate_app",
            "description":"Keep an observed application's current main/key window in the foreground. Use when temporary foreground input restores the previous app and dismisses menus or hover controls. This is an app activation, not a click and not proof that the requested window has focus. Re-list/observe the actual window before further input. Only use within the user's target application and task.",
            "inputSchema":{"type":"object","properties":{"pid":{"type":"integer","minimum":1},"window_id":{"type":"integer","minimum":1}},"required":["pid","window_id"],"additionalProperties":false}
        }));
        tools.push(exploration::hover_schema());
        Ok(tools)
    }
    async fn execute(&self, mut request: Request) -> Result<Observation> {
        validate_request(&request)?;
        if request.name == "activate_app" {
            return self.activate_app(request.arguments).await;
        }
        if request.name == "hover" {
            return self.hover(request.arguments).await;
        }
        if request.name == "get_window_state" {
            let args = request
                .arguments
                .as_object_mut()
                .ok_or(Error("invalid_computer_arguments"))?;
            args.entry("include_screenshot")
                .or_insert(Value::Bool(true));
            args.entry("max_image_dimension")
                .or_insert(Value::from(1920));
            args.entry("max_elements").or_insert(Value::from(500));
            args.entry("timeout_ms").or_insert(Value::from(10000));
        }
        let mut result = self
            .call_tool(request.name.clone(), request.arguments.to_string())
            .await?;
        // Recover an inconsistent upstream tree projection by repeating only
        // the read. Input actions must never be replayed this way.
        if request.name == "get_window_state"
            && result.error_code.as_deref() == Some("typed_output_mismatch")
        {
            let args = request
                .arguments
                .as_object_mut()
                .ok_or(Error("invalid_computer_arguments"))?;
            args.remove("since");
            args.insert("tree_format".into(), Value::String("text".into()));
            result = self
                .call_tool(request.name.clone(), request.arguments.to_string())
                .await?;
        }
        let data: Value = result
            .structured_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| Error("computer_observation_invalid"))?
            .unwrap_or(Value::Null);
        Ok(Observation {
            text: result.text,
            data,
            failed: result.is_error,
            error_code: result.error_code,
            images: result
                .images
                .into_iter()
                .map(|i| Image {
                    mime_type: i.mime_type,
                    data_base64: i.data_base64,
                })
                .collect(),
        })
    }
    async fn shutdown(&self) -> Result<()> {
        Session::shutdown(self).await
    }
}

impl Session {
    async fn activate_app(&self, arguments: Value) -> Result<Observation> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Target {
            pid: i32,
            window_id: u32,
        }
        let target: Target =
            serde_json::from_value(arguments).map_err(|_| Error("invalid_computer_arguments"))?;
        // Revalidate ownership, the live window and lock state through the same
        // SDK before changing focus. Exact-window input guards remain intact.
        let check = self
            .call_tool(
                "get_window_state".into(),
                serde_json::json!({
                    "pid":target.pid,"window_id":target.window_id,"include_screenshot":false,
                    "include_accessibility_tree":true,"max_elements":1
                })
                .to_string(),
            )
            .await?;
        let data: Value = check
            .structured_json
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok())
            .unwrap_or(Value::Null);
        if check.is_error
            || data["pid"] != target.pid
            || data["window_id"] != target.window_id
            || data
                .get("degraded_reason")
                .is_some_and(|value| !value.is_null())
        {
            return Ok(Observation {
                text: "未能重新验证目标窗口，未激活应用。请重新观察目标窗口。".into(),
                data,
                images: vec![],
                failed: true,
                error_code: Some("computer_activation_target_unavailable".into()),
            });
        }
        let accepted = platform_macos::apps::activate_pid(target.pid);
        Ok(Observation {
            text: if accepted {
                "已请求将目标应用保持在前台；请重新观察实际窗口和控件，再决定下一步。"
            } else {
                "系统未接受应用激活请求，请重新观察当前窗口。"
            }
            .into(),
            data: serde_json::json!({"pid":target.pid,"window_id":target.window_id,"activation_requested":accepted,"effect":"unverifiable"}),
            images: vec![],
            failed: !accepted,
            error_code: (!accepted).then(|| "computer_activation_failed".into()),
        })
    }
}
