//! Authenticated loopback HTTP client shared by CLI and outward MCP adapters.
use ant3_domain::valid_name;
use reqwest::{Method, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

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
    Snapshot,
    BoardList,
    BoardEnergy { id: String },
    BoardTraces { root: String },
    SwarmPool,
    PresetExperience,
    WorkspaceCatalog,
    WorkspaceDirectory { id: String, path: String },
    WorkspaceFile { id: String, path: String },
    BoardShow {
        id: String,
    },
    BoardPublish {
        input: ant3_domain::board::PublishInput,
        key: String,
    },
    BoardCancel {
        id: String,
    },
    BoardReview {
        id: String,
        input: ant3_domain::board::ReviewInput,
        key: String,
    },
    MessagesList {
        #[serde(default)]
        after: i64,
        limit: Option<usize>,
        instance_id: Option<String>,
        direction: Option<String>,
    },
    MessagesShow {
        id: String,
    },
    MessagesSend {
        id: String,
        input: ant3_domain::messaging::MessageInput,
        key: String,
    },
    MessagesAction {
        id: String,
        action: String,
        note: String,
        key: String,
    },
    PresetsList,
    PresetsPublish {
        preset: Value,
    },
    FleetsList,
    FleetsCreate {
        plan: ant3_domain::fleets::FleetPlan,
        key: String,
    },
    FleetsShow {
        id: String,
    },
    FleetsScale {
        id: String,
        expected_revision: i64,
        count: usize,
        key: String,
    },
    FleetsTerminate {
        id: String,
        expected_revision: i64,
        key: String,
    },
    OperationsShow {
        id: String,
    },
    InstancesList,
    InstancesAction {
        id: String,
        action: String,
    },
    InstancesSession {
        id: String,
    },
    RunsShow {
        id: String,
    },
    RunsCancel {
        id: String,
    },
    EventsTail,
    EventsList {
        #[serde(default)]
        after: u64,
    },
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
                | Self::MessagesList { .. }
                | Self::MessagesShow { .. }
                | Self::Snapshot
                | Self::PresetsList
                | Self::FleetsList
                | Self::FleetsShow { .. }
                | Self::OperationsShow { .. }
                | Self::InstancesList
                | Self::InstancesSession { .. }
                | Self::RunsShow { .. }
                | Self::EventsTail
                | Self::EventsList { .. }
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

impl PlatformClient {
    pub fn local(port: u16, data_dir: &Path) -> ClientResult<Self> {
        let token = std::fs::read_to_string(data_dir.join("token"))?;
        let token = token.trim().to_owned();
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid local token file".into());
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
    async fn request(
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
            if key.is_empty() || key.len() > 160 || !key.bytes().all(|b| (0x20..=0x7e).contains(&b))
            {
                return Err(
                    "invalid idempotency key (1–160 printable ASCII characters required)".into(),
                );
            }
            request = request.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            let bytes = serde_json::to_vec(&body)?;
            if bytes.len() > ant3_domain::limits::HTTP_JSON_BYTES {
                return Err(format!("request exceeds {} bytes", ant3_domain::limits::HTTP_JSON_BYTES).into());
            }
            request = request
                .header("Content-Type", "application/json")
                .body(bytes);
        }
        // A timeout can follow a committed command. Never retry a write with a new key.
        let response = request.send().await.map_err(|_| "daemon connection failed or timed out; inspect state or retry the same content with the same key")?;
        let status = response.status();
        if !status.is_success() {
            let body = response.json::<Value>().await.unwrap_or(Value::Null);
            return Err(HttpError {
                status,
                code: body["error"]["code"].as_str().unwrap_or("request_failed").into(),
            }
            .into());
        }
        Ok(response.json().await?)
    }
    pub async fn capabilities(&self) -> ClientResult<Value> {
        let result = self.request(Method::GET, "/diagnostics/capabilities", None, None).await;
        match result {
            Err(error) if error.downcast_ref::<HttpError>()
                .is_some_and(|error| error.status == reqwest::StatusCode::NOT_FOUND) =>
            {
                Ok(self.execute(Command::Snapshot).await?["capabilities"].take())
            }
            result => result,
        }
    }

    pub async fn execute(&self, command: Command) -> ClientResult<Value> {
        use Command::*;
        let (method, path, body, key) = match command {
            BoardEnergy { id } => (
                Method::GET, object("board/tasks", &id, "/energy")?, None, None,
            ),
            BoardTraces { root } => (
                Method::GET, format!("/board/traces?root_id={}", segment(&root)?), None, None,
            ),
            SwarmPool => (Method::GET, "/swarm/pool".into(), None, None),
            PresetExperience => (Method::GET, "/presets/experience".into(), None, None),
            WorkspaceCatalog => (Method::GET, "/workspaces".into(), None, None),
            WorkspaceDirectory { ref id, ref path } | WorkspaceFile { ref id, ref path } => {
                let suffix = if matches!(command, WorkspaceFile { .. }) { "/workspace/file" } else { "/workspace" };
                let endpoint = object("agent-instances", id, suffix)?;
                let query: String = reqwest::Url::parse("http://localhost")?
                    .query_pairs_mut().append_pair("path", path).finish().query().unwrap_or_default().into();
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
            PresetsList | InstancesList => {
                let collection = match command {
                    PresetsList => "presets",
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
        };
        self.request(method, &path, body, key.as_deref()).await
    }
}
fn object(collection: &str, id: &str, suffix: &str) -> ClientResult<String> {
    if !valid_name(id) || matches!(id, "." | "..") {
        return Err("invalid object ID".into());
    }
    Ok(format!("/{collection}/{id}{suffix}"))
}

fn segment(value: &str) -> ClientResult<&str> {
    if !valid_name(value) || matches!(value, "." | "..") {
        Err("invalid object version".into())
    } else {
        Ok(value)
    }
}
