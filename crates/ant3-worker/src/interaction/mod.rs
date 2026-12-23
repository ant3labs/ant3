use super::*;
use ant3_plugin_api::{FrameSink, StaticPlugin};
use ant3_plugin_host::PluginDirectory;
use std::sync::OnceLock;

pub fn file_runtime_available() -> bool {
    ant3_documents::runtime::runtime().is_some()
}

#[derive(Clone)]
struct InteractionContext {
    frames: Frames,
    store: Host,
    run: String,
    root: std::path::PathBuf,
    research: ant3_search::RunResearch,
}

fn frame_sink(frames: &Frames) -> FrameSink {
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

fn directory() -> &'static PluginDirectory<InteractionContext, StaticPlugin> {
    static DIRECTORY: OnceLock<PluginDirectory<InteractionContext, StaticPlugin>> = OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let mut directory: PluginDirectory<InteractionContext, StaticPlugin> =
            PluginDirectory::default();
        directory
            .register("ant3-browser", |context| {
                let sink = frame_sink(&context.frames);
                let host = Arc::new(crate::tool_hosts::ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_browser::plugin_with_web(
                    Arc::new(BrowserHost {
                        store: context.store.clone(),
                        root: context.root.clone(),
                    }),
                    sink,
                    host,
                    &context.run,
                    &context.research,
                ))
            })
            .expect("valid browser plugin factory");
        directory
            .register("ant3-documents", |context| {
                let sink = frame_sink(&context.frames);
                let host = Arc::new(crate::tool_hosts::ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_documents::plugin(sink, host, context.root.clone()))
            })
            .expect("valid documents plugin factory");
        directory
            .register("ant3-media", |context| {
                let sink = frame_sink(&context.frames);
                let host = Arc::new(crate::tool_hosts::ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_media::plugin(sink, host, context.root.clone()))
            })
            .expect("valid media plugin factory");
        directory
            .register("ant3-image", |context| {
                let sink = frame_sink(&context.frames);
                let host = Arc::new(crate::tool_hosts::ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_image::plugin(sink, host, context.root.clone()))
            })
            .expect("valid image plugin factory");
        directory
            .register("ant3-analysis", |context| {
                let sink = frame_sink(&context.frames);
                let host = Arc::new(crate::tool_hosts::ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_analysis::plugin(sink, host, context.root.clone()))
            })
            .expect("valid analysis plugin factory");
        #[cfg(all(target_os = "macos", feature = "desktop"))]
        directory
            .register("ant3-computer-use", |context| {
                Ok(ant3_computer_use::plugin(frame_sink(&context.frames)))
            })
            .expect("valid computer-use plugin factory");
        directory
    })
}

pub(super) fn plugins(
    frames: Frames,
    store: &Host,
    run: &str,
    root: std::path::PathBuf,
    research: ant3_search::RunResearch,
) -> Vec<StaticPlugin> {
    directory()
        .build_all(&InteractionContext {
            frames,
            store: store.clone(),
            run: run.into(),
            root,
            research,
        })
        .unwrap_or_default()
}

struct BrowserHost {
    store: Host,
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
