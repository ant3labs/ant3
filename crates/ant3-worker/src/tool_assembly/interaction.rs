//! Interactive tool assembly and Run-local frame handling.
use crate::*;
use ant3_plugin_api::FrameSink;
use ant3_plugin_host::PluginHost;
use std::path::PathBuf;

pub fn file_runtime_available() -> bool {
    ant3_documents::runtime::runtime().is_some()
}

pub(super) fn tools(
    plugin_host: &mut PluginHost,
    store: &Host,
    run: &str,
    root: PathBuf,
    frames: Frames,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    let research = ant3_search::RunResearch::default();
    let plugins = store.plugin_states()?;
    let mut tools = Vec::new();
    if plugins.get("ant3-search").copied().unwrap_or(true) {
        let search = super::factories::search_plugin(store, run, &research);
        tools.extend(super::grants::register_tools(
            plugin_host,
            run,
            search,
            &allows,
        )?);
    }
    for plugin in
        super::factories::interaction_plugins(frames, store, run, root, research, &plugins)?
    {
        tools.extend(super::grants::register_tools(
            plugin_host,
            run,
            plugin,
            &allows,
        )?);
    }
    Ok(tools)
}

pub(super) fn frame_sink(frames: &Frames) -> FrameSink {
    let frames = frames.clone();
    Arc::new(move |content, mime_type, data_base64| {
        frames.put(
            content,
            Image {
                mime_type,
                data_base64,
            },
        );
    })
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
pub(crate) struct Frames(Arc<std::sync::Mutex<Option<(String, Image)>>>);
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
    pub(crate) fn attach(&self, input: &mut ModelInput) {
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
                        | "image.inspect"
                        | "document.preview"
                        | "data.analyze"
                ) && o.output.content["frame_id"] == *id
            })
            .map(|o| &o.call);
        if let Some(call) = call {
            input.turns.push(Turn::Context(json!({"ant3_image":image.data_base64,"media_type":image.mime_type,"screen_tool":call.name,"call_id":call.id})));
        }
    }
}
