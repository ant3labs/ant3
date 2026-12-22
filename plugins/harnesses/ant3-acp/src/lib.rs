//! ACP Harness adapter for operator-registered external agents.

mod limits {
    pub const ACP_SESSIONS_PER_RUN: usize = 16;
    pub const ACP_PROMPT_BYTES: usize = 1024 * 1024;
    pub const ACP_TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3_600);
    pub const ACP_FRAME_BYTES: u64 = 8 * 1024 * 1024;
    pub const ACP_OUTPUT_BYTES: usize = 256 * 1024;
}
/// Run-scoped system plugin for operator-registered ACP executors.
mod timeline;
mod transport;
mod process;
pub use transport::approve;

use tokio::sync::Mutex;
use ant3::{
    CancellationToken, Context, Error, HarnessBackend, HarnessCapabilities, HarnessRequest,
    Report, Result, Tool, ToolOutput, ToolSpec,
};
use ant3_platform::{domain::permissions::ApprovalMode, presets::AgentChoice, store::Store};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use async_trait::async_trait;
use ant3_mcp::mcp::Bridge;
use transport::Session;

use limits::ACP_SESSIONS_PER_RUN as MAX_SESSIONS;
pub const MAX_PROMPT: usize = limits::ACP_PROMPT_BYTES;
use limits::ACP_TURN_TIMEOUT as TURN_TIMEOUT;

fn tracking_schema() -> Value {
    json!({"type":"array","maxItems":32,
        "items":{"type":"string","minLength":1,"maxLength":512},
        "description":"Optional regular files this call intends to change, relative to ANT3_WORKSPACE."})
}

#[derive(Clone, Default)]
pub struct AcpExecutors(Arc<BTreeMap<String, Executor>>, Arc<Vec<AgentDisplay>>);

pub struct SelectedRequest {
    pub choice: AgentChoice,
    pub mode: Option<ApprovalMode>,
    pub prompt: String,
}

pub struct AcpContextResources {
    pub bridge: Option<Bridge>,
    pub server: Option<Value>,
    pub has_history: bool,
    pub history_guidance: Option<String>,
}

#[async_trait]
pub trait AcpContextProvider: Send + Sync {
    async fn prepare(&self, supports_http: bool) -> std::result::Result<Option<AcpContextResources>, String>;
}

#[async_trait]
pub trait AcpWorkspaceChange: Send + Sync {
    fn set_temp(&self, command: &mut tokio::process::Command);
    async fn finish(self: Box<Self>);
}

#[async_trait]
pub trait AcpWorkspaceProvider: Send + Sync {
    async fn start(
        &self,
        delivery: &str,
        root: &std::path::Path,
        paths: &Value,
    ) -> Result<Option<Box<dyn AcpWorkspaceChange>>>;
    fn tracking_schema(&self) -> Value;
}

#[derive(Clone)]
pub struct AcpHost {
    pub context: Arc<dyn AcpContextProvider>,
    pub workspace: Arc<dyn AcpWorkspaceProvider>,
}

impl AcpHost {
    pub fn new(
        context: Arc<dyn AcpContextProvider>,
        workspace: Arc<dyn AcpWorkspaceProvider>,
    ) -> Self {
        Self { context, workspace }
    }
}

/// HarnessBackend adapter for a selected external ACP executor.
///
/// Worker still owns the Store and workspace binding. The adapter translates
/// the common HarnessRequest into one ACP session and returns the common
/// Harness Report shape.
pub struct AcpHarnessBackend {
    executors: AcpExecutors,
    store: Store,
    workspace: PathBuf,
    choice: AgentChoice,
    mode: Option<ApprovalMode>,
    host: AcpHost,
}

impl AcpHarnessBackend {
    pub fn new(
        executors: AcpExecutors,
        store: Store,
        workspace: PathBuf,
        choice: AgentChoice,
        mode: Option<ApprovalMode>,
        host: AcpHost,
    ) -> Self {
        Self { executors, store, workspace, choice, mode, host }
    }
}

#[async_trait::async_trait]
impl HarnessBackend for AcpHarnessBackend {
    fn id(&self) -> &str {
        "ant3-acp"
    }

    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            session_resume: false,
            cancellation: true,
            timer_wait: false,
            user_input: false,
            model_selection: true,
            tool_execution: true,
        }
    }

    async fn execute(&self, request: HarnessRequest) -> Result<Report> {
        let missing = request.requirements.missing_from(self.capabilities());
        if !missing.is_empty() {
            return Err(Error::new("harness_capability_unavailable").explain(
                "The selected ACP Harness cannot satisfy this run's requirements.",
                json!({"backend": self.id(), "missing": missing}),
            ));
        }
        let prompt = request.event.payload["text"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| Error::new("invalid_input"))?;
        let output = self
            .executors
            .run_selected(
                self.store.clone(),
                self.workspace.clone(),
                &request.event.id,
                SelectedRequest {
                    choice: self.choice.clone(),
                    mode: self.mode,
                    prompt: prompt.to_owned(),
                },
                request.cancel,
                self.host.clone(),
            )
            .await?;
        Ok(Report {
            wait: None,
            question: None,
            run_id: request.event.id,
            output: output.content["output"].as_str().map(str::to_owned),
            error: None,
            observations: Vec::new(),
            usage: None,
            generation_ms: 0,
            execution_ms: None,
            metadata: output.content,
        })
    }
}

#[derive(Clone)]
pub struct AcpSource(Arc<dyn Fn() -> AcpExecutors + Send + Sync>);

impl AcpSource {
    pub fn new(snapshot: impl Fn() -> AcpExecutors + Send + Sync + 'static) -> Self {
        Self(Arc::new(snapshot))
    }

    pub fn snapshot(&self) -> AcpExecutors {
        (self.0)()
    }
}

impl From<AcpExecutors> for AcpSource {
    fn from(executors: AcpExecutors) -> Self {
        Self::new(move || executors.clone())
    }
}

#[derive(serde::Serialize)]
pub struct AgentDisplay {
    id: String,
    name: String,
    source: String,
    accent: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Executor {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    accent: Option<u32>,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default)]
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    inherit_env: Vec<String>,
    auth_method: Option<String>,
    #[serde(default)]
    disabled_models: Vec<String>,
}

fn enabled_by_default() -> bool {
    true
}

impl AcpExecutors {
    pub fn load(
        path: &Path,
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::parse(&std::fs::read(path)?).map_err(Into::into)
    }

    pub fn parse(bytes: &[u8]) -> std::result::Result<Self, &'static str> {
        let entries: Vec<Executor> =
            serde_json::from_slice(bytes).map_err(|_| "invalid ACP executor configuration")?;
        let mut executors = BTreeMap::new();
        let mut display = Vec::new();
        let mut ids = std::collections::BTreeSet::new();
        for entry in entries {
            if !valid_id(&entry.id)
                || (entry.enabled && entry.command.trim().is_empty())
                || entry.command.contains('\0')
                || entry.args.iter().any(|arg| arg.contains('\0'))
                || entry.disabled_models.iter().any(String::is_empty)
                || entry.inherit_env.iter().any(|name| {
                    name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                || entry
                    .auth_method
                    .as_ref()
                    .is_some_and(|id| id.trim().is_empty())
            {
                return Err("invalid ACP executor registration");
            }
            if !ids.insert(entry.id.clone()) {
                return Err("duplicate ACP executor id");
            }
            display.push(AgentDisplay {
                id: entry.id.clone(),
                name: entry.name.clone().unwrap_or_else(|| entry.id.clone()),
                source: entry.source.clone().unwrap_or_else(|| entry.id.clone()),
                accent: entry.accent,
            });
            if entry.enabled {
                executors.insert(entry.id.clone(), entry);
            }
        }
        Ok(Self(Arc::new(executors), Arc::new(display)))
    }

    pub fn display(&self) -> &[AgentDisplay] {
        &self.1
    }

    pub fn capability(&self) -> Option<ToolSpec> {
        (!self.0.is_empty()).then(|| self.tool_spec(None))
    }

    fn tool_spec(&self, choice: Option<&AgentChoice>) -> ToolSpec {
        let executors: Vec<_> = self
            .0
            .keys()
            .filter(|id| choice.is_none_or(|c| c.executor == **id))
            .map(String::as_str)
            .collect();
        ToolSpec {
            name: "external.acp".into(),
            description: format!(
                "Send work to a registered ACP executor in this workspace. Executors: {}. \
                 Omit session_id to start; reuse the returned session_id with the same executor \
                 to send a follow-up during this Run. Review the returned text and stop reason.",
                executors.join(", ")
            ),
            parameters: json!({
                "type":"object",
                "additionalProperties":false,
                "required":["executor","prompt"],
                "properties":{
                    "executor":{"type":"string","enum":executors},
                    "track_paths":tracking_schema(),
                    "prompt":{"type":"string","minLength":1,"maxLength":MAX_PROMPT},
                    "session_id":{"type":"string","description":"Handle returned earlier in this Run"}
                }
            }),
            mutates: true,
        }
    }

    pub fn tool(
        &self,
        store: Store,
        workspace: PathBuf,
        choice: Option<AgentChoice>,
        mode: Option<ApprovalMode>,
        host: AcpHost,
    ) -> Option<Arc<dyn Tool>> {
        self.executor_tool(store, workspace, choice, host)
            .map(|mut tool| {
                tool.mode = mode;
                Arc::new(tool) as Arc<dyn Tool>
            })
    }

    fn executor_tool(
        &self,
        store: Store,
        workspace: PathBuf,
        choice: Option<AgentChoice>,
        host: AcpHost,
    ) -> Option<AcpTool> {
        (!self.0.is_empty()
            && choice
                .as_ref()
                .is_none_or(|c| self.0.contains_key(&c.executor)))
        .then(|| AcpTool {
            executors: self.clone(),
            store,
            workspace,
            sessions: Mutex::default(),
            mode: None,
            choice,
            host,
        })
    }
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn contains(&self, executor: &str) -> bool {
        self.0.contains_key(executor)
    }

    pub async fn run_selected(
        &self,
        store: Store,
        workspace: PathBuf,
        run: &str,
        request: SelectedRequest,
        cancel: CancellationToken,
        host: AcpHost,
    ) -> Result<ToolOutput> {
        let SelectedRequest { choice, mode, prompt } = request;
        let executor = choice.executor.clone();
        let mut tool = self
            .executor_tool(store, workspace, Some(choice), host)
            .ok_or_else(|| Error::new("acp_executor_not_registered"))?;
        tool.mode = mode;
        tool.execute(
            &Context {
                run_id: run.into(),
                event_id: run.into(),
                source: "platform".into(),
                task: "agent".into(),
                original_text: String::new(),
                metadata: Value::Null,
            },
            json!({"executor":executor,"prompt":prompt}),
            cancel,
        )
        .await
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

struct ActiveSession {
    executor: String,
    session: Session,
}

struct AcpTool {
    mode: Option<ApprovalMode>,
    executors: AcpExecutors,
    store: Store,
    workspace: PathBuf,
    sessions: Mutex<HashMap<String, ActiveSession>>,
    choice: Option<AgentChoice>,
    host: AcpHost,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prompt {
    executor: String,
    prompt: String,
    session_id: Option<String>,
    #[serde(default)]
    track_paths: Value,
}

#[async_trait::async_trait]
impl Tool for AcpTool {
    fn spec(&self) -> ToolSpec {
        self.executors.tool_spec(self.choice.as_ref())
    }

    async fn execute(
        &self,
        context: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let input: Prompt =
            serde_json::from_value(args).map_err(|_| Error::new("invalid_acp_input"))?;
        if input.prompt.trim().is_empty() || input.prompt.len() > MAX_PROMPT {
            return Err(Error::new("invalid_acp_prompt"));
        }
        if self
            .choice
            .as_ref()
            .is_some_and(|choice| choice.executor != input.executor)
        {
            return Err(Error::new("acp_executor_not_allowed"));
        }
        let executor = self
            .executors
            .0
            .get(&input.executor)
            .ok_or_else(|| Error::new("acp_executor_not_registered"))?;
        let mut sessions = self.sessions.lock().await;
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let mut timeline = timeline::Timeline::start(&self.store, &context.event_id, &input.executor)
            .map_err(Error::new)?;
        if let Some(handle) = &input.session_id {
            if !sessions.get(handle).is_some_and(|s|s.executor == input.executor) {
                return Err(Error::new("acp_session_not_found"));
            }
        } else if sessions.len() == MAX_SESSIONS {
            return Err(Error::new("acp_session_limit"));
        }
        let changes = self.host.workspace.start(
            &context.event_id,
            &self.workspace,
            &input.track_paths,
        ).await?;
        let (handle, mut session) = if let Some(handle) = input.session_id {
            let active = sessions.remove(&handle).unwrap();
            (handle, active.session)
        } else {
            std::fs::create_dir_all(&self.workspace)
                .map_err(|_| Error::new("workspace_io_error"))?;
            let workspace = self
                .workspace
                .canonicalize()
                .map_err(|_| Error::new("workspace_io_error"))?;
            let parent = self.workspace.parent().and_then(|p| p.canonicalize().ok());
            if workspace.parent() != parent.as_deref()
                || workspace.file_name() != self.workspace.file_name()
            {
                return Err(Error::new("acp_workspace_outside_instance"));
            }
            let task_run = self.store.board_run(&context.event_id).ok().flatten().is_some()
                && self.store.board_audit_job(&context.event_id).is_ok_and(|job| job.is_none());
            let settings = self
                .store
                .settings_config()
                .map_err(|error| Error::new(error.1))?;
            let default_model = settings
                .acp_default_models
                .get(&input.executor)
                .map(String::as_str);
            let setup = Session::open(
                executor,
                &workspace,
                self.choice.as_ref(),
                default_model,
                changes.as_deref(),
                &self.host,
            );
            let session = tokio::select! {
                biased;
                _ = cancel.cancelled() => Err("cancelled"),
                result = tokio::time::timeout(Duration::from_secs(30), setup) => {
                    result.unwrap_or(Err("acp_setup_timeout"))
                }
            };
            let mut session = session.map_err(|error| {
                let _ = timeline.failure(error);
                Error::new(error)
            })?;
            if task_run {
                session.approval_context = Some((self.store.clone(), context.event_id.clone(), input.executor.clone(), self.mode));
            }
            (uuid::Uuid::new_v4().to_string(), session)
        };

        let turn = session
            .turn(&input.prompt, cancel, TURN_TIMEOUT, |event| timeline.event(event))
            .await;
        if let Some(change)=changes {change.finish().await;}
        timeline.finish(&turn).map_err(Error::new)?;
        match turn {
            Ok(reply) => {
                sessions.insert(handle.clone(), ActiveSession { executor: input.executor.clone(), session });
                Ok(ToolOutput {
                    content: json!({
                        "executor":input.executor,"session_id":handle,
                        "output":reply.text,"output_truncated":reply.truncated,"stop_reason":reply.reason
                    }),
                    changed: true,
                })
            }
            Err(transport::TurnError::BeforePrompt(code)) => Err(Error::new(code)),
            Err(transport::TurnError::Unknown(code)) => Err(Error::new("acp_outcome_unknown")
                .explain(
                    "The execution could have changed the workspace. Inspect before retrying.",
                    json!({"executor":input.executor,"session_id":handle,"cause":code}),
                )),
            Err(transport::TurnError::Cancelled) => Err(Error::new("cancelled")),
        }
    }
}
