use super::*;
use ant3_plugin_api::{FrameSink, StaticPlugin};

pub fn file_runtime_available() -> bool {
    ant3_documents::runtime::runtime().is_some()
}

pub(super) fn plugins(
    frames: Frames,
    store: &Store,
    run: &str,
    root: std::path::PathBuf,
) -> Vec<StaticPlugin> {
    let sink: FrameSink = Arc::new(move |content, mime_type, data_base64| {
        frames.put(
            content,
            Image {
                mime_type,
                data_base64,
            },
        );
    });
    let host = Arc::new(crate::tool_hosts::ToolHost {
        store: store.clone(),
        run: run.into(),
    });
    let browser = ant3_browser::plugin_with_web(
        Arc::new(BrowserHost {
            store: store.clone(),
            root: root.clone(),
        }),
        sink.clone(),
        host.clone(),
        run,
    );
    let plugins = vec![
        browser,
        ant3_documents::plugin(sink.clone(), host.clone(), root.clone()),
        ant3_media::plugin(sink.clone(), host.clone(), root.clone()),
        ant3_image::plugin(sink.clone(), host.clone(), root.clone()),
        ant3_analysis::plugin(sink.clone(), host, root),
    ];
    #[cfg(all(target_os = "macos", feature = "desktop"))]
    let plugins = {
        let mut plugins = plugins;
        plugins.push(ant3_computer_use::plugin(sink));
        plugins
    };
    plugins
}

struct BrowserHost {
    store: Store,
    root: std::path::PathBuf,
}

impl ant3_browser::BrowserHost for BrowserHost {
    fn resolve(&self, path: &str) -> ant3_plugin_api::Result<std::path::PathBuf> {
        crate::workspaces::resolved(&self.root, path).map_err(|error| error.1)
    }

    fn proxy(&self) -> ant3_plugin_api::Result<Option<String>> {
        ant3_search::web::proxy().map_err(|error| error.code)
    }

    fn observe(&self, content: &Value) {
        ant3_search::web::observe_browser(
            &crate::tool_hosts::ToolHost {
                store: self.store.clone(),
                run: String::new(),
            },
            content,
        );
    }
}

struct Image {
    mime_type: String,
    data_base64: String,
}

pub(super) fn approval(name: &str, args: &Value) -> String {
    let action = args["action"].as_str().unwrap_or_default();
    let mut details = args.clone();
    if let Some(obj) = details.as_object_mut() {
        obj.remove("action");
        for key in ["html", "value"] {
            if obj.contains_key(key) {
                obj.insert(key.into(), json!("[redacted]"));
            }
        }
        if let Some(url) = obj
            .get("url")
            .and_then(Value::as_str)
            .and_then(|s| reqwest::Url::parse(s).ok())
        {
            obj.insert(
                "url".into(),
                json!(format!(
                    "{}{}",
                    url.origin().ascii_serialization(),
                    url.path()
                )),
            );
        }
        if let Some(a) = obj.get_mut("arguments").and_then(Value::as_object_mut) {
            a.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "target"
                        | "pid"
                        | "window_id"
                        | "bundle_id"
                        | "app_name"
                        | "name"
                        | "key"
                        | "x"
                        | "y"
                        | "element_index"
                )
            });
        }
    }
    format!("{name} · {action} · {details}")
        .chars()
        .take(800)
        .collect()
}

// A frame is a run-local attachment. Only its opaque handle goes into tool history.
#[derive(Clone, Default)]
pub(super) struct Frames(Arc<std::sync::Mutex<Option<(String, Image)>>>);
impl Frames {
    fn put(&self, content: &mut Value, image: Image) {
        if !matches!(
            image.mime_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp"
        ) || image.data_base64.len() > 8 * 1024 * 1024
        {
            content["screenshot_error"] = json!("unsupported_or_oversized_frame");
            return;
        }
        let id = uuid::Uuid::new_v4().to_string();
        content["frame_id"] = json!(id);
        *self.0.lock().unwrap() = Some((id, image));
    }
    pub(super) fn attach(&self, input: &mut ModelInput) {
        let frame = self.0.lock().unwrap();
        let Some((id, image)) = frame.as_ref() else {
            return;
        };
        let call = input
            .turns
            .iter()
            .rev()
            .skip_while(|t| matches!(t, Turn::Context(v) if v["execution_feedback"].is_string()))
            .map_while(|t| match t {
                Turn::Tools(items) => Some(items),
                _ => None,
            })
            .flatten()
            .find(|o| {
                matches!(
                    o.call.name.as_str(),
                    "browser"
                        | "computer_use"
                        | "visual_inspect"
                        | "render_preview"
                        | "data_analysis"
                ) && o.output.content["frame_id"] == *id
            })
            .map(|o| &o.call);
        if let Some(call) = call {
            input.turns.push(Turn::Context(json!({"ant3_image":image.data_base64,"media_type":image.mime_type,"screen_tool":call.name,"call_id":call.id})));
        }
    }
}
