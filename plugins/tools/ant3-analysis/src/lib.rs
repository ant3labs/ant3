use ant3_plugin_api::tool::{Error, Result, WorkspaceAccess};
use ant3_plugin_api::{CancellationToken, FrameSink, StaticPlugin};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub trait AnalysisHost: WorkspaceAccess {
    fn snapshot_rows(
        &self,
        path: &Path,
        query: &str,
        cancel: CancellationToken,
    ) -> Result<Vec<Value>>;
}

pub fn plugin(frames: FrameSink, host: Arc<dyn AnalysisHost>, root: PathBuf) -> StaticPlugin {
    let tools = ["data_analysis"].into_iter().zip(["analyze"]).map(|(name, handler)| {
        let (description, fields) = match name {
            "data_analysis" => (
                "Summarize CSV, JSON records or a SQLite snapshot (read-only sql). Optional numeric column and line chart.",
                json!({"column":{"type":"string"},"chart":{"type":"boolean"},"sql":{"type":"string"}}),
            ),
            _ => unreachable!(),
        };
        (ant3_documents::runtime::spec(name, description, fields), include_str!("operations.py"), handler)
    }).collect();
    let reader = host.clone();
    let prepare: ant3_documents::runtime::PrepareInput = Arc::new(move |args, cancel| {
        let path = PathBuf::from(
            args["path"]
                .as_str()
                .ok_or_else(|| Error::new("invalid_path"))?,
        );
        if matches!(
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("sqlite" | "sqlite3" | "db")
        ) {
            let query = args["sql"]
                .as_str()
                .ok_or_else(|| Error::new("invalid_arguments"))?;
            args["_snapshot_rows"] = json!(reader.snapshot_rows(&path, query, cancel)?);
        }
        Ok(())
    });
    ant3_documents::runtime::plugin_with_input(
        "ant3-analysis",
        tools,
        frames,
        host,
        root,
        Some(prepare),
    )
}
