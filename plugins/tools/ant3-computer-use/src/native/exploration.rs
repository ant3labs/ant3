use super::*;
use serde_json::json;

pub(super) fn hover_schema() -> Value {
    json!({
        "name":"hover",
        "description":"Move the real pointer inside an observed foreground window without clicking, to discover hover-only controls and tooltips. First activate_app if needed. relative_x/relative_y are fractions of the entire captured window (0=left/top, 1=right/bottom), not pixel coordinates. Requires its current capture_id. Returns a fresh screenshot and AX tree immediately after hovering; inspect them before deciding what to do. Exact-window focus and unchanged-frame guards remain enforced.",
        "inputSchema":{"type":"object","properties":{
            "pid":{"type":"integer","minimum":1},"window_id":{"type":"integer","minimum":1},
            "capture_id":{"type":"string","minLength":1},
            "relative_x":{"type":"number","minimum":0,"exclusiveMaximum":1},
            "relative_y":{"type":"number","minimum":0,"exclusiveMaximum":1}
        },"required":["pid","window_id","capture_id","relative_x","relative_y"],"additionalProperties":false}
    })
}

impl Session {
    pub(super) async fn hover(&self, arguments: Value) -> Result<Observation> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Hover {
            pid: i32,
            window_id: u32,
            capture_id: String,
            relative_x: f64,
            relative_y: f64,
        }
        let input: Hover =
            serde_json::from_value(arguments).map_err(|_| Error("invalid_computer_arguments"))?;
        if input.capture_id.is_empty()
            || ![input.relative_x, input.relative_y]
                .iter()
                .all(|v| (0.0..1.0).contains(v))
        {
            return Err(Error("invalid_computer_arguments"));
        }
        // The GuardedDriver has just rebound this capture after comparing its
        // pixels and geometry. Check live ownership/lock state again via SDK.
        let check = self
            .call_tool(
                "get_window_state".into(),
                json!({
                    "pid":input.pid,"window_id":input.window_id,"include_screenshot":false,
                    "include_accessibility_tree":true,"max_elements":1
                })
                .to_string(),
            )
            .await?;
        let metadata: Value = check
            .structured_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);
        if check.is_error
            || metadata["pid"] != input.pid
            || metadata["window_id"] != input.window_id
            || metadata
                .get("degraded_reason")
                .is_some_and(|v| !v.is_null())
        {
            return Ok(refused(
                "computer_hover_target_unavailable",
                "目标窗口无法验证，未移动鼠标。",
            ));
        }
        let delivered = tokio::task::spawn_blocking(move || {
            if platform_macos::apps::frontmost_pid() != Some(input.pid) {
                return false;
            }
            let Some(before) = platform_macos::windows::window_info_by_id(input.window_id)
                .filter(|window| window.pid == input.pid && window.is_on_screen)
            else {
                return false;
            };
            let before = before.bounds;
            let expected =
                json!({"x":before.x,"y":before.y,"width":before.width,"height":before.height});
            // Reuse the upstream exact-key-window guard, not a global fallback.
            platform_macos::input::skylight::with_foreground_hid_activation(
                input.pid,
                input.window_id,
                || {
                    let window = platform_macos::windows::window_info_by_id(input.window_id)
                        .ok_or_else(|| std::io::Error::other("hover window unavailable"))?;
                    let b = window.bounds;
                    if window.pid != input.pid
                        || !window.is_on_screen
                        || json!({"x":b.x,"y":b.y,"width":b.width,"height":b.height}) != expected
                    {
                        return Err(std::io::Error::other("hover window changed").into());
                    }
                    platform_macos::input::mouse::move_cursor_desktop(
                        b.x + b.width * input.relative_x,
                        b.y + b.height * input.relative_y,
                    )
                },
            )
            .is_ok()
        })
        .await
        .map_err(|_| Error("computer_driver_call_failed"))?;
        if !delivered {
            return Ok(refused(
                "computer_hover_unverified",
                "无法确认目标应用在前台且窗口保持不变。请重新观察；需要保持前台时使用 activate_app。未发送点击或按键。",
            ));
        }
        Ok(Observation {
            text: "已移动真实鼠标，未点击；控件是否出现以随后的观察为准。".into(),
            data: json!({"pid":input.pid,"window_id":input.window_id,"hover_delivered":true}),
            images: vec![],
            failed: false,
            error_code: None,
        })
    }
}

fn refused(code: &str, message: &str) -> Observation {
    Observation {
        text: message.into(),
        data: json!({"effect":"unverifiable"}),
        images: vec![],
        failed: true,
        error_code: Some(code.into()),
    }
}
