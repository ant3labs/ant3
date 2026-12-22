use crate::{
    Driver, Error, Observation, Request, Result, is_observation, target, validate_request,
};
use serde_json::{Value, json};
use std::sync::Arc;

struct Snapshot {
    window: (u64, u64),
    request: Request,
    observation: Observation,
}

/// Keeps model latency outside the native capture-to-action interval.
/// Coordinates are rebound only when a fresh capture is byte-for-byte identical
/// and its window geometry matches. A changed view is returned without input.
pub struct GuardedDriver {
    inner: Arc<dyn Driver>,
    snapshots: tokio::sync::Mutex<Vec<Snapshot>>,
}

impl GuardedDriver {
    pub fn new(inner: Arc<dyn Driver>) -> Self {
        Self {
            inner,
            snapshots: tokio::sync::Mutex::new(Vec::new()),
        }
    }

    fn remember(snapshots: &mut Vec<Snapshot>, request: Request, observation: Observation) {
        let Some(window) = target(&request.arguments) else {
            return;
        };
        snapshots.retain(|s| s.window != window);
        // Large observations remain available to the caller, but never grant an
        // action lease or grow this per-session cache without a bound.
        if observation.failed
            || observation
                .images
                .iter()
                .map(|i| i.data_base64.len())
                .sum::<usize>()
                > 8 * 1024 * 1024
        {
            return;
        }
        if snapshots.len() == 8 {
            snapshots.remove(0);
        }
        snapshots.push(Snapshot {
            window,
            request,
            observation,
        });
    }
}

fn same_frame(old: &Observation, fresh: &Observation) -> bool {
    !fresh.failed
        && old.data["screenshot_frame_valid"] == true
        && fresh.data["screenshot_frame_valid"] == true
        && [
            "pid",
            "window_id",
            "window_bounds",
            "screenshot_width",
            "screenshot_height",
            "screenshot_scale",
        ]
        .iter()
        .all(|key| !old.data[*key].is_null() && old.data[*key] == fresh.data[*key])
        && !old.images.is_empty()
        && old.images.len() == fresh.images.len()
        && old.images.iter().zip(&fresh.images).all(|(a, b)| {
            !a.data_base64.is_empty()
                && a.mime_type == b.mime_type
                && a.data_base64 == b.data_base64
                && usable_image(a, &old.data)
        })
}

fn usable_image(image: &crate::Image, metadata: &Value) -> bool {
    use base64::Engine;
    let Some(format) = (match image.mime_type.as_str() {
        "image/png" => Some(image::ImageFormat::Png),
        "image/jpeg" => Some(image::ImageFormat::Jpeg),
        _ => None,
    }) else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&image.data_base64) else {
        return false;
    };
    let reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format);
    let Ok((width, height)) = reader.into_dimensions() else {
        return false;
    };
    if u64::from(width) * u64::from(height) > 16 * 1024 * 1024
        || metadata["screenshot_width"] != width
        || metadata["screenshot_height"] != height
    {
        return false;
    }
    let Ok(decoded) = image::load_from_memory_with_format(&bytes, format) else {
        return false;
    };
    let rgba = decoded.to_rgba8();
    let mut visible = rgba.pixels().filter(|pixel| pixel.0[3] != 0);
    let Some(first) = visible.next() else {
        return false;
    };
    // Protected/unavailable windows can return valid but blank captures.
    // Identical blank images do not prove the hidden interface stayed still.
    visible.any(|pixel| pixel != first)
}

#[async_trait::async_trait]
impl Driver for GuardedDriver {
    async fn tools(&self) -> Result<Vec<Value>> {
        let mut tools = self.inner.tools().await?;
        for tool in &mut tools {
            if tool["name"]
                .as_str()
                .is_some_and(|name| !is_observation(name) && name != "launch_app")
            {
                let description = tool["description"].as_str().unwrap_or_default();
                tool["description"] = json!(format!(
                    "{description}\nReturns the action result plus a fresh screenshot/AX observation of the same window in this call. Inspect post_observation and action_result separately; dispatch success is not task success. A failed post-observation never retries the action."
                ));
            }
        }
        Ok(tools)
    }

    async fn execute(&self, mut request: Request) -> Result<Observation> {
        validate_request(&request)?;
        let mut snapshots = self.snapshots.lock().await;
        let mutation = !is_observation(&request.name) && request.name != "launch_app";
        if mutation {
            let window =
                target(&request.arguments).ok_or(Error("computer_window_target_required"))?;
            let index = snapshots
                .iter()
                .position(|s| s.window == window)
                .ok_or(Error("computer_observation_required"))?;
            let pixel_input = request.name != "set_window_frame"
                && ["x", "y", "from_x", "from_y", "to_x", "to_y"]
                    .iter()
                    .any(|key| request.arguments.get(*key).is_some());
            let supplied_capture = request.arguments.get("capture_id").cloned();
            if pixel_input || supplied_capture.is_some() {
                let previous = &snapshots[index];
                if previous.observation.data["capture_id"]
                    .as_str()
                    .is_none_or(str::is_empty)
                    || supplied_capture.as_ref().is_some_and(|capture| {
                        !capture.is_string() || previous.observation.data["capture_id"] != *capture
                    })
                    || previous.observation.images.is_empty()
                {
                    return Err(Error("computer_capture_required"));
                }
                let mut refresh = previous.request.clone();
                let args = refresh
                    .arguments
                    .as_object_mut()
                    .ok_or(Error("invalid_computer_arguments"))?;
                args.remove("since");
                args.insert("include_accessibility_tree".into(), Value::Bool(false));
                args.insert("include_screenshot".into(), Value::Bool(true));
                args.insert("display_only".into(), Value::Bool(false));
                let fresh = self.inner.execute(refresh.clone()).await?;
                if fresh.failed {
                    snapshots.remove(index);
                    return Ok(fresh);
                }
                let unchanged = same_frame(&previous.observation, &fresh);
                let fresh_capture = fresh
                    .data
                    .get("capture_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                Self::remember(&mut snapshots, refresh, fresh.clone());
                if !unchanged || fresh_capture.is_none() {
                    let mut observation = fresh;
                    observation.failed = true;
                    observation.error_code = Some("computer_observation_changed".into());
                    observation.text = "窗口画面或几何信息已变化，或截图为空白/不可用，未派发原动作。请根据本次新观察重新判断；需要控件 token 时重新读取控件树。空白截图不能用于坐标操作。".into();
                    observation.data["action_effect"] = json!("not_dispatched");
                    return Ok(observation);
                }
                // Some SDK tools (right_click, scroll, keyboard focus) use the
                // current snapshot frame and do not accept capture_id. Their
                // implicit frame has just been refreshed and checked as well.
                if supplied_capture.is_some() {
                    request.arguments["capture_id"] = json!(fresh_capture);
                }
            }
            snapshots.retain(|s| s.window != window);
        }
        let action = self.inner.execute(request.clone()).await?;
        if mutation {
            let (pid, window_id) =
                target(&request.arguments).ok_or(Error("computer_window_target_required"))?;
            // Allow a paint after input, without spending a model round trip.
            // Do not wait for pixel stability: menus and hover UI are transient.
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            let observe = Request {
                name: "get_window_state".into(),
                arguments: json!({"pid":pid,"window_id":window_id}),
            };
            let mut fresh = match self.inner.execute(observe.clone()).await {
                Ok(fresh) => fresh,
                Err(error) => Observation {
                    text: "动作后的窗口观察未完成。先重新观察或列出目标应用窗口，核实结果后再决定下一步；不要重复原动作。".into(),
                    data: json!({}),
                    images: vec![],
                    failed: true,
                    error_code: Some(error.0.into()),
                },
            };
            if !fresh.failed {
                Self::remember(&mut snapshots, observe, fresh.clone());
            }
            if !fresh.data.is_object() {
                fresh.data = json!({});
            }
            fresh.data["post_observation"] = json!({
                "status":if fresh.failed {"unavailable"} else {"observed"},
                "error_code":fresh.error_code
            });
            fresh.data["action_result"] = json!({
                "name":request.name,"failed":action.failed,"error_code":action.error_code,
                "text":action.text,"data":action.data
            });
            fresh.text = format!(
                "动作返回：{}\n以下是同次调用中动作后的窗口观察；请检查实际变化。观察失败不代表动作未发生，不自动重试。\n{}",
                action.text, fresh.text
            );
            if action.failed {
                fresh.failed = true;
                // Lock state must win so the host stops the session.
                if fresh.error_code.as_deref() != Some("computer_screen_locked") {
                    fresh.error_code = action.error_code;
                }
            }
            return Ok(fresh);
        }
        if request.name == "get_window_state" {
            Self::remember(&mut snapshots, request, action.clone());
        }
        Ok(action)
    }

    async fn shutdown(&self) -> Result<()> {
        let mut snapshots = self.snapshots.lock().await;
        snapshots.clear();
        self.inner.shutdown().await
    }
}
