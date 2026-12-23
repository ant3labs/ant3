pub mod extract;
mod pdf;
pub mod runtime;
use ant3_plugin_api::tool::WorkspaceAccess;
use ant3_plugin_api::{FrameSink, StaticPlugin};
pub use pdf::public_pdf_text;
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

pub fn plugin(frames: FrameSink, host: Arc<dyn WorkspaceAccess>, root: PathBuf) -> StaticPlugin {
    let tools = ["document.preview", "document.read", "document.export"].into_iter().zip(["render", "document", "document"]).map(|(name, handler)| {
        let (description, fields) = match name {
            "document.preview" => (
                "Render a local SVG/HTML offline at selected times (milliseconds, ascending) or a PDF page (1-based). Inspect the contact sheet, differences and layout. External resources blocked.",
                json!({"page":{"type":"integer","minimum":1},"times_ms":{"type":"array","maxItems":8,"items":{"type":"integer","minimum":0,"maximum":30000}},"width":{"type":"integer"},"height":{"type":"integer"}}),
            ),
            "document.read" => (
                "Read PDF page, DOCX text/table, XLSX sheet or PPTX slide. section is 1-based, offset is a row index.",
                json!({"section":{"type":"integer","minimum":1},"offset":{"type":"integer","minimum":0}}),
            ),
            "document.export" => (
                "Write new PDF, DOCX, XLSX or PPTX from sections [{name,rows:[[values]]}] or convert path. Text and values only, no styling or formula execution.",
                json!({"output":{"type":"string"},"sections":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"rows":{"type":"array","items":{"type":"array"}}},"required":["name","rows"]}}}),
            ),
            _ => unreachable!(),
        };
        (crate::runtime::spec(name, description, fields), include_str!("operations.py"), handler)
    }).collect();
    crate::runtime::plugin("ant3-documents", tools, frames, host, root)
}
