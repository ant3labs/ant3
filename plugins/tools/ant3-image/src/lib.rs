use ant3_plugin_api::tool::WorkspaceAccess;
use ant3_plugin_api::{FrameSink, StaticPlugin};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

pub fn plugin(frames: FrameSink, host: Arc<dyn WorkspaceAccess>, root: PathBuf) -> StaticPlugin {
    let tools = ["visual_inspect", "image_create"].into_iter().zip(["inspect", "create"]).map(|(name, handler)| {
        let (description, fields) = match name {
            "visual_inspect" => (
                "Inspect an image, crop [left,top,width,height] and zoom, OCR or compare with another image. Coordinates in original pixels.",
                json!({"compare":{"type":"string"},"ocr":{"type":"boolean"},"zoom":{"type":"number","minimum":0.1,"maximum":8},"crop":{"type":"array","items":{"type":"integer"},"minItems":4,"maxItems":4}}),
            ),
            "image_create" => (
                "Create PNG from prompt with configured local diffusion server, or edit a workspace image via path, crop and shapes. Regions [x,y,width,height].",
                json!({"prompt":{"type":"string"},"width":{"type":"integer"},"height":{"type":"integer"},"background":{"type":"string"},"crop":{"type":"array","items":{"type":"integer"}},"shapes":{"type":"array","items":{"type":"object","properties":{"kind":{"enum":["rectangle","ellipse"]},"region":{"type":"array","items":{"type":"integer"}},"color":{"type":"string"}},"required":["region","color"]}}}),
            ),
            _ => unreachable!(),
        };
        (ant3_documents::runtime::spec(name, description, fields), include_str!("operations.py"), handler)
    }).collect();
    ant3_documents::runtime::plugin("ant3-image", tools, frames, host, root)
}
