//! Shared isolated Python file adapter transport.
use ant3_plugin_api::tool::*;
use ant3_plugin_api::{CancellationToken, FrameSink, StaticPlugin};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;

pub fn runtime() -> Option<PathBuf> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let python = std::env::var_os("ANT3_TOOL_RUNTIME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".local/share/ant3/tool-runtime")))?
        .join(if cfg!(windows) {
            "Scripts/python.exe"
        } else {
            "bin/python"
        });
    let metadata = python.metadata().ok()?;
    #[cfg(unix)]
    if metadata.permissions().mode() & 0o111 == 0 {
        return None;
    }
    (python.is_absolute() && metadata.is_file()).then_some(python)
}

pub type PrepareInput = Arc<dyn Fn(&mut Value, CancellationToken) -> Result<()> + Send + Sync>;

pub fn plugin(
    id: &str,
    specs: Vec<(ToolSpec, &'static str, &'static str)>,
    frames: FrameSink,
    host: Arc<dyn WorkspaceAccess>,
    root: PathBuf,
) -> StaticPlugin {
    plugin_with_input(id, specs, frames, host, root, None)
}

pub fn plugin_with_input(
    id: &str,
    specs: Vec<(ToolSpec, &'static str, &'static str)>,
    frames: FrameSink,
    host: Arc<dyn WorkspaceAccess>,
    root: PathBuf,
    prepare: Option<PrepareInput>,
) -> StaticPlugin {
    let Some(python) = runtime() else {
        return StaticPlugin::from_tools(id, vec![]);
    };
    let tools = specs
        .into_iter()
        .map(|(spec, source, handler)| {
            let script = format!(
                "{}\n{source}\nhandler = {handler}\n{}",
                include_str!("runtime_common.py"),
                include_str!("runtime_main.py")
            );
            Arc::new(FileTool {
                name: spec.name.clone(),
                spec,
                frames: frames.clone(),
                host: host.clone(),
                root: root.clone(),
                python: python.clone(),
                script,
                prepare: prepare.clone(),
            }) as Arc<dyn Tool>
        })
        .collect();
    StaticPlugin::from_tools(id, tools)
}

struct FileTool {
    name: String,
    spec: ToolSpec,
    frames: FrameSink,
    host: Arc<dyn WorkspaceAccess>,
    root: PathBuf,
    python: PathBuf,
    script: String,
    prepare: Option<PrepareInput>,
}

#[async_trait::async_trait]
impl Tool for FileTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }
    async fn execute(
        &self,
        _: &Context,
        mut args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let root = self
            .host
            .workdir(&args)?
            .unwrap_or_else(|| self.root.clone());
        for key in ["path", "compare"] {
            if let Some(value) = args.get_mut(key) {
                let path = self.host.resolve(
                    &root,
                    value.as_str().ok_or_else(|| Error::new("invalid_path"))?,
                )?;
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
            self.name.as_str(),
            "document.export" | "media.export" | "image.create"
        ) {
            std::fs::create_dir_all(&root).map_err(|_| Error::new("workspace_io_error"))?;
            let path = args["output"]
                .as_str()
                .ok_or_else(|| Error::new("output_required"))?;
            Some(self.host.resolve(&root, path)?)
        } else {
            if args.get("output").is_some() {
                return Err(Error::new("invalid_arguments"));
            }
            None
        };
        if let Some(prepare) = self.prepare.clone() {
            let cancel = cancel.clone();
            args = tokio::task::spawn_blocking(move || {
                prepare(&mut args, cancel)?;
                Ok::<_, Error>(args)
            })
            .await
            .map_err(|_| Error::new("file_processing_failed"))??;
        }
        let (mut child, _group) = ant3_shell::process::spawn(
            tokio::process::Command::new(&self.python)
                .args(["-I", "-B", "-c", &self.script, &self.name])
                .current_dir(std::env::temp_dir())
                .env_clear()
                .env(
                    "ANT3_LOCAL_IMAGE_PORT",
                    std::env::var("ANT3_LOCAL_IMAGE_PORT").unwrap_or_default(),
                )
                .env("HOME", std::env::home_dir().unwrap_or_default())
                .envs(
                    ["SystemRoot", "TEMP", "TMP"]
                        .into_iter()
                        .filter_map(|key| std::env::var_os(key).map(|v| (key, v))),
                )
                .env(
                    "PATH",
                    if cfg!(windows) {
                        std::env::var_os("PATH").unwrap_or_default()
                    } else {
                        std::ffi::OsString::from(
                            "/usr/bin:/bin:/usr/sbin:/opt/homebrew/bin:/usr/local/bin",
                        )
                    },
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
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
            (self.frames)(
                &mut content,
                "image/png".into(),
                encoded.as_str().unwrap_or_default().to_string(),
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

pub fn spec(name: &str, description: &str, mut fields: Value) -> ToolSpec {
    fields["path"] = json!({"type":"string"});
    let writes = matches!(name, "document.export" | "media.export" | "image.create");
    if writes {
        fields["output"] = json!({"type":"string"});
    }
    let required = if writes { "output" } else { "path" };
    ToolSpec {
        name: name.into(),
        description: description.into(),
        mutates: writes,
        parameters: json!({"type":"object","required":[required],"additionalProperties":false,"properties":fields}),
    }
}
