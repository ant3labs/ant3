//! Authenticated loopback HTTP client shared by CLI and outward MCP adapters.
use ant3_plugin_api::identity::valid_name;
use reqwest::{Method, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Write, path::Path, time::Duration};

pub type ClientResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone)]
pub struct PlatformClient {
    http: reqwest::Client,
    base: String,
    token: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    #[serde(rename = "operator.snapshot")]
    Snapshot,
    BoardList,
    BoardEnergy {
        id: String,
    },
    BoardTraces {
        root: String,
    },
    SwarmPool,
    PresetExperience,
    WorkspaceCatalog,
    WorkspaceDirectory {
        id: String,
        path: String,
    },
    WorkspaceFile {
        id: String,
        path: String,
    },
    BoardShow {
        id: String,
    },
    #[serde(rename = "operator.board.publish")]
    BoardPublish {
        input: ant3_server::contracts::board::TaskRequest,
        key: String,
    },
    BoardStatus {
        id: String,
    },
    BoardInput {
        id: String,
        text: String,
        question_id: Option<String>,
        run_id: Option<String>,
        key: String,
    },
    BoardControl {
        id: String,
        run: String,
        pause: bool,
        key: String,
    },
    BoardCancel {
        id: String,
    },
    BoardReview {
        id: String,
        input: ant3_server::contracts::board::ReviewInput,
        key: String,
    },
    #[serde(rename = "operator.message.list")]
    MessagesList {
        #[serde(default)]
        after: i64,
        limit: Option<usize>,
        instance_id: Option<String>,
        direction: Option<String>,
    },
    #[serde(rename = "operator.message.read")]
    MessagesShow {
        id: String,
    },
    #[serde(rename = "operator.message.send")]
    MessagesSend {
        id: String,
        input: ant3_server::contracts::messaging::MessageInput,
        key: String,
    },
    #[serde(rename = "operator.message.resolve")]
    MessagesAction {
        id: String,
        action: String,
        note: String,
        key: String,
    },
    #[serde(rename = "operator.preset.list")]
    PresetsList,
    #[serde(rename = "operator.preset.publish")]
    PresetsPublish {
        preset: Value,
    },
    PresetsConfigure {
        name: String,
        version: String,
        configuration: Value,
    },
    PresetsRetire {
        name: String,
        version: String,
    },
    SettingsShow,
    SettingsCatalog,
    SettingsUpdate {
        patch: Value,
    },
    ModelsList,
    ModelsSave {
        input: Value,
    },
    ModelsDiscover {
        input: Value,
    },
    ModelsTest {
        input: Value,
    },
    ModelsDefault {
        id: String,
    },
    ModelsRemove {
        id: String,
    },
    DeliveriesWork {
        before: Option<i64>,
    },
    DeliveriesFiles {
        before: Option<i64>,
    },
    ArtifactShow {
        id: String,
    },
    #[serde(rename = "operator.fleet.list")]
    FleetsList,
    #[serde(rename = "operator.fleet.create")]
    FleetsCreate {
        plan: ant3_server::contracts::FleetPlan,
        key: String,
    },
    #[serde(rename = "operator.fleet.read")]
    FleetsShow {
        id: String,
    },
    #[serde(rename = "operator.fleet.scale")]
    FleetsScale {
        id: String,
        expected_revision: i64,
        count: usize,
        key: String,
    },
    #[serde(rename = "operator.fleet.terminate")]
    FleetsTerminate {
        id: String,
        expected_revision: i64,
        key: String,
    },
    #[serde(rename = "operator.operation.read")]
    OperationsShow {
        id: String,
    },
    #[serde(rename = "operator.instance.list")]
    InstancesList,
    #[serde(rename = "operator.instance.control")]
    InstancesAction {
        id: String,
        action: String,
    },
    #[serde(rename = "operator.instance.session.read")]
    InstancesSession {
        id: String,
    },
    RunsList,
    #[serde(rename = "operator.run.read")]
    RunsShow {
        id: String,
    },
    #[serde(rename = "operator.run.cancel")]
    RunsCancel {
        id: String,
    },
    EventsTail,
    #[serde(rename = "operator.event.list")]
    EventsList {
        #[serde(default)]
        after: u64,
    },
    #[serde(rename = "diagnostics.overview")]
    DiagnosticsOverview,
    #[serde(rename = "diagnostics.backup")]
    DiagnosticsBackup,
}
impl Command {
    pub fn read_only(&self) -> bool {
        matches!(
            self,
            Self::BoardList
                | Self::BoardEnergy { .. }
                | Self::BoardTraces { .. }
                | Self::SwarmPool
                | Self::PresetExperience
                | Self::WorkspaceCatalog
                | Self::WorkspaceDirectory { .. }
                | Self::WorkspaceFile { .. }
                | Self::BoardShow { .. }
                | Self::BoardStatus { .. }
                | Self::SettingsShow
                | Self::SettingsCatalog
                | Self::ModelsList
                | Self::DeliveriesWork { .. }
                | Self::DeliveriesFiles { .. }
                | Self::ArtifactShow { .. }
                | Self::MessagesList { .. }
                | Self::MessagesShow { .. }
                | Self::Snapshot
                | Self::PresetsList
                | Self::FleetsList
                | Self::FleetsShow { .. }
                | Self::OperationsShow { .. }
                | Self::InstancesList
                | Self::InstancesSession { .. }
                | Self::RunsList
                | Self::RunsShow { .. }
                | Self::EventsTail
                | Self::EventsList { .. }
                | Self::DiagnosticsOverview
        )
    }
}
#[derive(Debug)]
struct HttpError {
    status: reqwest::StatusCode,
    code: String,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "HTTP {}: {}", self.status.as_u16(), self.code)
    }
}

impl std::error::Error for HttpError {}

pub(crate) fn mcp_error(error: Box<dyn std::error::Error + Send + Sync>) -> ant3_plugin_api::tool::Error {
    use ant3_plugin_api::tool::Error;
    if let Some(error) = error.downcast_ref::<HttpError>() {
        return Error::new(&error.code).explain("The Ant³ Server rejected the operator request.", json!({"status":error.status.as_u16()}));
    }
    Error::new("operator_request_failed").explain("Check the local Server and inspect the operation before repeating a write.", Value::Null)
}


impl PlatformClient {
    pub fn local(port: u16, data_dir: &Path) -> ClientResult<Self> {
        let token_path = data_dir.join("token");
        let token = std::fs::read_to_string(&token_path).map_err(|error| {
            format!(
                "Cannot read daemon token at {}: {error}. Pass --data-dir or set ANT3_DATA_DIR.",
                token_path.display()
            )
        })?;
        let token = token.trim().to_owned();
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("Invalid daemon token at {}", token_path.display()).into());
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(Policy::none())
                .no_proxy()
                .build()?,
            base: format!("http://127.0.0.1:{port}/api/v1"),
            token,
        })
    }
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
    ) -> ClientResult<Value> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(key) = key {
            validate_key(key)?;
            request = request.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            let bytes = serde_json::to_vec(&body)?;
            if bytes.len() > ant3_server::limits::HTTP_JSON_BYTES {
                return Err(format!(
                    "request exceeds {} bytes",
                    ant3_server::limits::HTTP_JSON_BYTES
                )
                .into());
            }
            request = request
                .header("Content-Type", "application/json")
                .body(bytes);
        }
        let response = self.send(request, key.is_some()).await?;
        Ok(response.json().await?)
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        keyed: bool,
    ) -> ClientResult<reqwest::Response> {
        let response = request.send().await.map_err(|error| {
            let guidance = if error.is_connect() {
                "Check that Ant³ is running and that --port matches."
            } else if keyed {
                "Inspect task state or retry the same content with the same key."
            } else {
                "Inspect daemon state before retrying."
            };
            format!("Request to {} failed: {error}. {guidance}", self.base)
        })?;
        let status = response.status();
        if !status.is_success() {
            let body = response.json::<Value>().await.unwrap_or(Value::Null);
            return Err(HttpError {
                status,
                code: body["error"]["code"]
                    .as_str()
                    .unwrap_or("request_failed")
                    .into(),
            }
            .into());
        }
        Ok(response)
    }

    pub async fn download_artifact(&self, id: &str, path: &Path) -> ClientResult<Value> {
        let endpoint = object("workspace-artifacts", id, "?download=true")?;
        self.download(&endpoint, path).await
    }

    pub async fn download_attachment(
        &self,
        id: &str,
        position: u32,
        path: &Path,
    ) -> ClientResult<Value> {
        let endpoint = object("board/tasks", id, &format!("?attachment={position}"))?;
        self.download(&endpoint, path).await
    }

    pub async fn download(&self, endpoint: &str, path: &Path) -> ClientResult<Value> {
        let request = self
            .http
            .get(format!("{}{endpoint}", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(180));
        let bytes = self.send(request, false).await?.bytes().await?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| format!("Cannot save {}: {error}", path.display()))?;
        if let Err(error) = file.write_all(&bytes) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(error.into());
        }
        Ok(json!({"output":path,"bytes":bytes.len()}))
    }

    pub async fn publish_with_attachments(
        &self,
        input: &ant3_server::contracts::board::TaskRequest,
        key: &str,
        attachments: &[std::path::PathBuf],
    ) -> ClientResult<Value> {
        self.upload_attachments(
            "/board/tasks/with-attachments",
            "task",
            input,
            key,
            attachments,
        )
        .await
    }

    pub async fn upload_attachments(
        &self,
        endpoint: &str,
        field: &str,
        input: &impl serde::Serialize,
        key: &str,
        attachments: &[std::path::PathBuf],
    ) -> ClientResult<Value> {
        use ant3_server::contracts::{TASK_ATTACHMENT_COUNT, TASK_ATTACHMENT_TOTAL_BYTES};
        use reqwest::multipart::Form;

        validate_key(key)?;
        if attachments.len() > TASK_ATTACHMENT_COUNT {
            return Err(format!("At most {TASK_ATTACHMENT_COUNT} attachments are allowed").into());
        }
        let mut remaining = TASK_ATTACHMENT_TOTAL_BYTES as u64;
        let task = serde_json::to_string(input)?;
        if task.len() > ant3_server::limits::TASK_MULTIPART_JSON_BYTES {
            return Err("Task JSON exceeds the attachment upload limit".into());
        }
        let mut form = Form::new().text(field.to_owned(), task);
        for path in attachments {
            let file = std::fs::metadata(path)
                .map_err(|error| format!("Cannot read attachment {}: {error}", path.display()))?;
            if !file.is_file() {
                return Err(format!("Attachment is not a regular file: {}", path.display()).into());
            }
            remaining = remaining
                .checked_sub(file.len())
                .ok_or("Attachments exceed the upload limit")?;
            form = form.file("attachment", path).await?;
        }
        let request = self
            .http
            .post(format!("{}{endpoint}", self.base))
            .bearer_auth(&self.token)
            .header("Idempotency-Key", key)
            .timeout(Duration::from_secs(180))
            .multipart(form);
        Ok(self.send(request, true).await?.json().await?)
    }

    pub async fn capabilities(&self) -> ClientResult<Value> {
        let result = self
            .request(Method::GET, "/diagnostics/capabilities", None, None)
            .await;
        match result {
            Err(error)
                if error
                    .downcast_ref::<HttpError>()
                    .is_some_and(|error| error.status == reqwest::StatusCode::NOT_FOUND) =>
            {
                self.execute(Command::Snapshot)
                    .await?
                    .get_mut("capabilities")
                    .map(Value::take)
                    .ok_or("This daemon does not expose the capability index".into())
            }
            result => result,
        }
    }

    pub async fn execute(&self, command: Command) -> ClientResult<Value> {
        use Command::*;
        let (method, path, body, key) = match command {
            BoardEnergy { id } => (
                Method::GET,
                object("board/tasks", &id, "/energy")?,
                None,
                None,
            ),
            BoardTraces { root } => (
                Method::GET,
                format!("/board/traces?root_id={}", segment(&root)?),
                None,
                None,
            ),
            SwarmPool => (Method::GET, "/swarm/pool".into(), None, None),
            PresetExperience => (Method::GET, "/presets/experience".into(), None, None),
            WorkspaceCatalog => (Method::GET, "/workspaces".into(), None, None),
            WorkspaceDirectory { ref id, ref path } | WorkspaceFile { ref id, ref path } => {
                let suffix = if matches!(command, WorkspaceFile { .. }) {
                    "/workspace/file"
                } else {
                    "/workspace"
                };
                let endpoint = object("agent-instances", id, suffix)?;
                let query: String = reqwest::Url::parse("http://localhost")?
                    .query_pairs_mut()
                    .append_pair("path", path)
                    .finish()
                    .query()
                    .unwrap_or_default()
                    .into();
                (Method::GET, format!("{endpoint}?{query}"), None, None)
            }
            BoardList => (Method::GET, "/board".into(), None, None),
            BoardShow { id } => (
                Method::GET,
                format!("/board/tasks/{}", segment(&id)?),
                None,
                None,
            ),
            BoardPublish { input, key } => (
                Method::POST,
                "/board/tasks".into(),
                Some(serde_json::to_value(input)?),
                Some(key),
            ),
            BoardStatus { id } => (
                Method::GET,
                object("board/tasks", &id, "/interaction")?,
                None,
                None,
            ),
            BoardInput {
                id,
                text,
                question_id,
                run_id,
                key,
            } => (
                Method::POST,
                object("board/tasks", &id, "/interaction")?,
                Some(json!({"text":text,"question_id":question_id,"run_id":run_id})),
                Some(key),
            ),
            BoardControl {
                id,
                run,
                pause,
                key,
            } => (
                Method::POST,
                object("board/tasks", &id, "/control")?,
                Some(json!({"run_id":run,"pause":pause})),
                Some(key),
            ),
            BoardCancel { id } => (
                Method::POST,
                format!("/board/tasks/{}/cancel", segment(&id)?),
                None,
                None,
            ),
            BoardReview { id, input, key } => (
                Method::POST,
                format!("/board/tasks/{}/review", segment(&id)?),
                Some(serde_json::to_value(input)?),
                Some(key),
            ),
            MessagesList {
                after,
                limit,
                instance_id,
                direction,
            } => {
                let mut query = reqwest::Url::parse("http://localhost/messages")?;
                {
                    let mut pairs = query.query_pairs_mut();
                    pairs.append_pair("after", &after.to_string());
                    if let Some(limit) = limit {
                        pairs.append_pair("limit", &limit.to_string());
                    }
                    if let Some(instance) = instance_id {
                        pairs.append_pair("instance_id", &instance);
                    }
                    if let Some(direction) = direction {
                        pairs.append_pair("direction", &direction);
                    }
                }
                (
                    Method::GET,
                    format!("/messages?{}", query.query().unwrap_or_default()),
                    None,
                    None,
                )
            }
            MessagesShow { id } => (Method::GET, object("messages", &id, "")?, None, None),
            MessagesSend { id, input, key } => (
                Method::POST,
                object("agent-instances", &id, "/messages")?,
                Some(serde_json::to_value(input)?),
                Some(key),
            ),
            MessagesAction {
                id,
                action,
                note,
                key,
            } => (
                Method::POST,
                object("messages", &id, "/actions")?,
                Some(json!({"action":action,"note":note})),
                Some(key),
            ),
            Snapshot => (Method::GET, "/snapshot".into(), None, None),
            PresetsList | InstancesList | RunsList => {
                let collection = match command {
                    PresetsList => "presets",
                    RunsList => "runs",
                    _ => "instances",
                };
                let snapshot = self.request(Method::GET, "/snapshot", None, None).await?;
                return Ok(json!({collection: snapshot[collection]}));
            }
            PresetsPublish { preset } => (
                Method::POST,
                "/presets".into(),
                Some(serde_json::to_value(preset)?),
                None,
            ),
            PresetsConfigure {
                name,
                version,
                configuration,
            } => (
                Method::PUT,
                format!(
                    "/presets/{}/{}/configuration",
                    segment(&name)?,
                    segment(&version)?
                ),
                Some(configuration),
                None,
            ),
            PresetsRetire { name, version } => (
                Method::DELETE,
                format!("/presets/{}/{}", segment(&name)?, segment(&version)?),
                None,
                None,
            ),
            SettingsShow => (Method::GET, "/settings".into(), None, None),
            SettingsCatalog => (Method::GET, "/settings/catalog".into(), None, None),
            SettingsUpdate { patch } => (Method::POST, "/settings".into(), Some(patch), None),
            ModelsList => (Method::GET, "/settings/model-services".into(), None, None),
            ModelsSave { input } => (
                Method::POST,
                "/settings/model-services".into(),
                Some(input),
                None,
            ),
            ModelsDiscover { input } => (
                Method::POST,
                "/settings/model-services/discover".into(),
                Some(input),
                None,
            ),
            ModelsTest { input } => (
                Method::POST,
                "/settings/model-services/test".into(),
                Some(input),
                None,
            ),
            ModelsDefault { id } => (
                Method::POST,
                object("settings/model-services", &id, "")?,
                None,
                None,
            ),
            ModelsRemove { id } => (
                Method::DELETE,
                object("settings/model-services", &id, "")?,
                None,
                None,
            ),
            DeliveriesWork { before } => {
                (Method::GET, page("/deliveries/work", before), None, None)
            }
            DeliveriesFiles { before } => {
                (Method::GET, page("/deliveries/files", before), None, None)
            }
            ArtifactShow { id } => (
                Method::GET,
                object("workspace-artifacts", &id, "")?,
                None,
                None,
            ),
            FleetsList => (Method::GET, "/agent-fleets".into(), None, None),
            FleetsCreate { plan, key } => (
                Method::POST,
                "/agent-fleets".into(),
                Some(serde_json::to_value(plan)?),
                Some(key),
            ),
            FleetsShow { id } => (Method::GET, object("agent-fleets", &id, "")?, None, None),
            FleetsScale {
                id,
                expected_revision,
                count,
                key,
            } => (
                Method::POST,
                object("agent-fleets", &id, "/actions")?,
                Some(json!({"action":"scale","expected_revision":expected_revision,"count":count})),
                Some(key),
            ),
            FleetsTerminate {
                id,
                expected_revision,
                key,
            } => (
                Method::POST,
                object("agent-fleets", &id, "/actions")?,
                Some(json!({"action":"terminate","expected_revision":expected_revision})),
                Some(key),
            ),
            OperationsShow { id } => (Method::GET, object("operations", &id, "")?, None, None),
            InstancesAction { id, action } => (
                Method::POST,
                object("agent-instances", &id, "/actions")?,
                Some(json!({"action":action})),
                None,
            ),
            InstancesSession { id } => (
                Method::GET,
                object("agent-instances", &id, "/session")?,
                None,
                None,
            ),
            RunsShow { id } => (Method::GET, object("runs", &id, "")?, None, None),
            RunsCancel { id } => (
                Method::POST,
                object("runs", &id, "/cancel")?,
                Some(json!({})),
                None,
            ),
            EventsTail => (Method::GET, "/events?tail=1".into(), None, None),
            EventsList { after } => (Method::GET, format!("/events?after={after}"), None, None),
            DiagnosticsOverview => (Method::GET, "/diagnostics/overview".into(), None, None),
            DiagnosticsBackup => (Method::POST, "/diagnostics/backup".into(), None, None),
        };
        self.request(method, &path, body, key.as_deref()).await
    }
}
fn validate_key(key: &str) -> ClientResult<()> {
    let limit = ant3_plugin_api::identity::COMMAND_KEY_BYTES;
    if key.is_empty() || key.len() > limit || !key.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(format!(
            "Invalid idempotency key (1–{limit} printable ASCII characters required)"
        )
        .into());
    }
    Ok(())
}

fn page(path: &str, before: Option<i64>) -> String {
    before.map_or_else(|| path.into(), |cursor| format!("{path}?before={cursor}"))
}

pub fn object(collection: &str, id: &str, suffix: &str) -> ClientResult<String> {
    if !valid_name(id) || matches!(id, "." | "..") {
        return Err("invalid object ID".into());
    }
    Ok(format!("/{collection}/{id}{suffix}"))
}

pub fn segment(value: &str) -> ClientResult<&str> {
    if !valid_name(value) || matches!(value, "." | "..") {
        Err("invalid object ID, name, or version".into())
    } else {
        Ok(value)
    }
}
