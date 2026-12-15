use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{path::PathBuf, process::Stdio};
use tokio::io::AsyncWriteExt;

pub(super) fn runtime() -> Option<PathBuf> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let python = std::env::var_os("ANT3_TOOL_RUNTIME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".local/share/ant3/tool-runtime")))?
        .join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    let metadata = python.metadata().ok()?;
    #[cfg(unix)]
    if metadata.permissions().mode() & 0o111 == 0 { return None; }
    (python.is_absolute() && metadata.is_file())
        .then_some(python)
}

pub(super) fn tools(frames: Frames, store: &Store, root: PathBuf) -> Vec<Arc<dyn Tool>> {
    let Some(python) = runtime() else {
        return vec![];
    };
    [
        "visual_inspect",
        "render_preview",
        "document_read",
        "document_export",
        "data_analysis",
        "media_inspect",
        "media_export",
        "image_create",
    ]
    .into_iter()
    .map(|name| {
        Arc::new(FileTool {
            name,
            frames: frames.clone(),
            store: store.clone(),
            root: root.clone(),
            python: python.clone(),
        }) as Arc<dyn Tool>
    })
    .collect()
}

struct FileTool {
    name: &'static str,
    frames: Frames,
    store: Store,
    root: PathBuf,
    python: PathBuf,
}

#[async_trait::async_trait]
impl Tool for FileTool {
    fn spec(&self) -> ToolSpec {
        let (description, mut fields) = match self.name {
            "visual_inspect" => (
                "Inspect an image, crop [left,top,width,height] and zoom, OCR or compare with another image. Coordinates in original pixels.",
                json!({"compare":{"type":"string"},"ocr":{"type":"boolean"},"zoom":{"type":"number","minimum":0.1,"maximum":8},"crop":{"type":"array","items":{"type":"integer"},"minItems":4,"maxItems":4}}),
            ),
            "render_preview" => (
                "Render a local SVG/HTML offline at selected times (milliseconds, ascending) or a PDF page (1-based). Inspect the contact sheet, differences and layout. External resources blocked.",
                json!({"page":{"type":"integer","minimum":1},"times_ms":{"type":"array","maxItems":8,"items":{"type":"integer","minimum":0,"maximum":30000}},"width":{"type":"integer"},"height":{"type":"integer"}}),
            ),
            "document_read" => (
                "Read PDF page, DOCX text/table, XLSX sheet or PPTX slide. section is 1-based, offset is a row index.",
                json!({"section":{"type":"integer","minimum":1},"offset":{"type":"integer","minimum":0}}),
            ),
            "document_export" => (
                "Write new PDF, DOCX, XLSX or PPTX from sections [{name,rows:[[values]]}] or convert path. Text and values only, no styling or formula execution.",
                json!({"output":{"type":"string"},"sections":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"rows":{"type":"array","items":{"type":"array"}}},"required":["name","rows"]}}}),
            ),
            "data_analysis" => (
                "Summarize CSV, JSON records or a SQLite snapshot (read-only sql). Optional numeric column and line chart.",
                json!({"column":{"type":"string"},"chart":{"type":"boolean"},"sql":{"type":"string"}}),
            ),
            "media_inspect" | "media_export" => (
                "Inspect media (probe/audio/transcribe locally), or export a clip to mp4/webm/wav/mp3/m4a/flac or frame to PNG/JPG. Times in seconds, max 600.",
                json!({"action":{"enum":["probe","audio","transcribe"]},"language":{"type":"string"},"start":{"type":"number","minimum":0},"duration":{"type":"number","minimum":0.01,"maximum":600}}),
            ),
            "image_create" => (
                "Create PNG from prompt with configured local diffusion server, or edit a workspace image via path, crop and shapes. Regions [x,y,width,height].",
                json!({"prompt":{"type":"string"},"width":{"type":"integer"},"height":{"type":"integer"},"background":{"type":"string"},"crop":{"type":"array","items":{"type":"integer"}},"shapes":{"type":"array","items":{"type":"object","properties":{"kind":{"enum":["rectangle","ellipse"]},"region":{"type":"array","items":{"type":"integer"}},"color":{"type":"string"}},"required":["region","color"]}}}),
            ),
            _ => unreachable!(),
        };
        fields["path"] = json!({"type":"string"});
        let writes = matches!(
            self.name,
            "document_export" | "media_export" | "image_create"
        );
        if writes {
            fields["output"] = json!({"type":"string"});
        }
        let required = if writes { "output" } else { "path" };
        ToolSpec {
            name: self.name.into(),
            description: description.into(),
            mutates: writes,
            parameters: json!({"type":"object","required":[required],"additionalProperties":false,"properties":fields}),
        }
    }

    async fn execute(
        &self,
        _: &Context,
        mut args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let root =
            crate::colony_memory::workdir(&self.store, &args)?.unwrap_or_else(|| self.root.clone());
        for key in ["path", "compare"] {
            if let Some(value) = args.get_mut(key) {
                let path = crate::workspaces::resolved(
                    &root,
                    value.as_str().ok_or_else(|| Error::new("invalid_path"))?,
                )
                .map_err(|e| Error::new(e.1))?;
                if !path
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= 128 * 1024 * 1024)
                {
                    return Err(Error::new("file_unavailable_or_too_large"));
                }
                *value = json!(path);
            }
        }
        let destination = if matches!(
            self.name,
            "document_export" | "media_export" | "image_create"
        ) {
            std::fs::create_dir_all(&root).map_err(|_| Error::new("workspace_io_error"))?;
            let path = args["output"]
                .as_str()
                .ok_or_else(|| Error::new("output_required"))?;
            Some(crate::workspaces::resolved(&root, path).map_err(|e| Error::new(e.1))?)
        } else {
            if args.get("output").is_some() {
                return Err(Error::new("invalid_arguments"));
            }
            None
        };
        let (mut child, _group) = crate::process::spawn(tokio::process::Command::new(&self.python)
            .args(["-I", "-B", "-c", include_str!("files.py"), self.name])
            .current_dir(std::env::temp_dir())
            .env_clear()
            .env(
                "ANT3_LOCAL_IMAGE_PORT",
                std::env::var("ANT3_LOCAL_IMAGE_PORT").unwrap_or_default(),
            )
            .env("HOME", std::env::home_dir().unwrap_or_default())
            .envs(["SystemRoot", "TEMP", "TMP"].into_iter().filter_map(|key|std::env::var_os(key).map(|v|(key,v))))
            .env("PATH", if cfg!(windows) { std::env::var_os("PATH").unwrap_or_default() }
                  else { std::ffi::OsString::from("/usr/bin:/bin:/usr/sbin:/opt/homebrew/bin:/usr/local/bin") })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
        )
            .map_err(|_| Error::new("file_runtime_unavailable"))?;
        let job = async {
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(args.to_string().as_bytes()).await?;
            drop(stdin);
            child.wait_with_output().await
        };
        let output = tokio::select! {
            _=cancel.cancelled()=>return Err(Error::new("cancelled")),
            r=tokio::time::timeout(Duration::from_secs(60),job)=>r.map_err(|_|Error::new("file_tool_timeout"))?.map_err(|_|Error::new("file_runtime_failed"))?,
        };
        let mut content: Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| Error::new("file_runtime_failed"))?;
        if let Some(encoded) = content.as_object_mut().and_then(|v| v.remove("frame")) {
            self.frames.put(
                &mut content,
                Image {
                    mime_type: "image/png".into(),
                    data_base64: encoded.as_str().unwrap_or_default().to_string(),
                },
            );
        }
        let changed =
            if let Some(encoded) = content.as_object_mut().and_then(|v| v.remove("artifact")) {
                let path = destination.ok_or_else(|| Error::new("invalid_file_result"))?;
                let data = STANDARD
                    .decode(
                        encoded
                            .as_str()
                            .ok_or_else(|| Error::new("invalid_file_result"))?,
                    )
                    .map_err(|_| Error::new("invalid_file_result"))?;
                use std::io::Write;
                let mut file = std::fs::File::create_new(path)
                    .map_err(|_| Error::new("output_unavailable"))?;
                file.write_all(&data)
                    .map_err(|_| Error::new("output_write_failed"))?;
                content["bytes"] = json!(data.len());
                content["path"] = args["output"].clone();
                true
            } else {
                false
            };
        Ok(ToolOutput { content, changed })
    }
}
