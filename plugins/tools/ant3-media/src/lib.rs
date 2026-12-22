use ant3_plugin_api::tool::WorkspaceAccess;
use ant3_plugin_api::{FrameSink, StaticPlugin};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

pub fn plugin(frames: FrameSink, host: Arc<dyn WorkspaceAccess>, root: PathBuf) -> StaticPlugin {
    let tools = ["media_inspect", "media_export"].into_iter().zip(["media", "media"]).map(|(name, handler)| {
        let (description, fields) = match name {
            "media_inspect" | "media_export" => (
                "Inspect media (probe/audio/transcribe locally), or export a clip to mp4/webm/wav/mp3/m4a/flac or frame to PNG/JPG. Times in seconds, max 600.",
                json!({"action":{"enum":["probe","audio","transcribe"]},"language":{"type":"string"},"start":{"type":"number","minimum":0},"duration":{"type":"number","minimum":0.01,"maximum":600}}),
            ),
            _ => unreachable!(),
        };
        (ant3_documents::runtime::spec(name, description, fields), include_str!("operations.py"), handler)
    }).collect();
    ant3_documents::runtime::plugin("ant3-media", tools, frames, host, root)
}
