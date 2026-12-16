//! The ACP v1 stdio exchange. Ant³ advertises no client filesystem or terminal APIs.
use super::Executor;
use crate::colony_memory::{HISTORY_NAME, History, Memory, STDIO_FLAG, mcp_tools};
use ant3_plugins::mcp::Bridge;
use ant3::CancellationToken;
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

use crate::limits::ACP_FRAME_BYTES as MAX_FRAME;
use crate::limits::ACP_OUTPUT_BYTES as MAX_OUTPUT;
type ProtocolResult<T> = Result<T, &'static str>;

pub(super) struct Session {
    _group: crate::process::Group,
    _child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    frame: Vec<u8>,
    next_id: u64,
    id: String,
    _memory_bridge: Option<Bridge>,
    has_history: bool,
    pub(super) approval_context: Option<(ant3_platform::store::Store, String, String, Option<ant3_platform::domain::permissions::ApprovalMode>)>,
}

struct PendingApproval<'store> {
    store: &'store ant3_platform::store::Store,
    run: &'store str,
    id: String,
}

impl Drop for PendingApproval<'_> {
    fn drop(&mut self) {
        let _ = self.store.close_approval(self.run, &self.id);
    }
}

pub(crate) async fn approve(store: &ant3_platform::store::Store, run: &str, prompt: &str, mode: Option<ant3_platform::domain::permissions::ApprovalMode>) -> bool {
    let mode = mode.unwrap_or(ant3_platform::domain::permissions::ApprovalMode::Ask);
    let Ok(id) = store.request_approval_in_mode(run, prompt, mode) else { return false };
    let pending = PendingApproval { store, run, id };
    loop {
        match store.approval_decision(run, &pending.id) {
            Ok(Some(decision)) => return decision,
            Ok(None) => tokio::time::sleep(Duration::from_millis(350)).await,
            Err(_) => return false,
        }
    }
}

pub(super) struct Reply {
    pub text: String,
    pub truncated: bool,
    pub reason: String,
}

pub(super) enum TurnError {
    BeforePrompt(&'static str),
    Unknown(&'static str),
    Cancelled,
}

pub(super) enum TurnEvent<'a> {
    Update(&'a Value),
    Notification { method: &'a str, params: &'a Value },
    Request { method: &'a str, params: &'a Value },
    Result(&'a Value),
    Error(&'a Value),
}

fn final_text(result: &Value) -> Option<String> {
    for field in ["output", "text", "content", "message"] {
        let value = &result[field];
        if let Some(text) = value.as_str().or_else(|| value["text"].as_str())
            && !text.is_empty()
        {
            return Some(text.into());
        }
        if let Some(blocks) = value.as_array().or_else(|| value["content"].as_array()) {
            let text: String = blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

fn enabled_model<'a>(
    preferred: Option<&'a str>,
    default: Option<&'a str>,
    option: Option<&'a Value>,
    legacy: &'a Value,
    disabled: &[String],
) -> ProtocolResult<Option<&'a str>> {
    let enabled = |model: &str| !disabled.iter().any(|id| id == model);
    if let Some(preferred) = preferred {
        return enabled(preferred)
            .then_some(Some(preferred))
            .ok_or("acp_model_disabled");
    }
    let current = option
        .and_then(|option| option["currentValue"].as_str())
        .or_else(|| legacy["currentModelId"].as_str());
    let available = option.map_or(&legacy["availableModels"], |option| &option["options"]);
    let available = available
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|entry| {
            entry["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(entry))
        })
        .filter_map(|entry| {
            entry["value"]
                .as_str()
                .or_else(|| entry["modelId"].as_str())
        })
        .filter(|model| enabled(model));
    if let Some(default) = default.filter(|default| {
        enabled(default)
            && (current == Some(*default) || available.clone().any(|model| model == *default))
    }) {
        return Ok((current != Some(default)).then_some(default));
    }
    if disabled.is_empty() || current.is_some_and(enabled) {
        return Ok(None);
    }
    available
        .into_iter()
        .next()
        .map(Some)
        .ok_or("acp_no_enabled_models")
}

impl Session {
    pub async fn open(
        executor: &Executor,
        workspace: &Path,
        choice: Option<&ant3_platform::presets::AgentChoice>,
        default_model: Option<&str>,
        changes: Option<&crate::workspaces::changes::CommandChange>,
        memory: Option<Memory>,
        history: Option<History>,
    ) -> ProtocolResult<Self> {
        let mut command = Command::new(&executor.command);
        command
            .args(&executor.args)
            .current_dir(workspace)
            .env_clear()
            .envs(
                ["PATH", "HOME", "USER", "TMPDIR", "LANG", "SystemRoot", "USERPROFILE", "TEMP", "TMP", "APPDATA", "LOCALAPPDATA"]
                    .into_iter()
                    .chain(executor.inherit_env.iter().map(String::as_str))
                    .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(change)=changes {change.set_temp(&mut command);}
        let (mut child, group) = crate::process::spawn(&mut command).map_err(|_| "acp_spawn_failed")?;
        let mut session = Self {
            _group: group,
            input: child.stdin.take().ok_or("acp_pipe_closed")?,
            output: BufReader::new(child.stdout.take().ok_or("acp_pipe_closed")?),
            _child: child,
            frame: Vec::new(),
            next_id: 0,
            id: String::new(),
            _memory_bridge: None,
            has_history: false,
            approval_context: None,
        };
        let initialized = session
            .request(
                "initialize",
                json!({
                    "protocolVersion":1,"clientCapabilities":{},
                    "clientInfo":{"name":"ant3","version":env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        if initialized["protocolVersion"] != 1 {
            return Err("acp_unsupported_protocol_version");
        }
        if let Some(method) = &executor.auth_method {
            if !initialized["authMethods"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|entry| entry["id"] == method.as_str()))
            {
                return Err("acp_auth_method_unavailable");
            }
            session
                .request("authenticate", json!({"methodId":method}))
                .await
                .map_err(|_| "acp_auth_failed")?;
        }
        let mut servers = choice
            .map(|choice| choice.mcp_servers.clone())
            .unwrap_or_default();
        let has_history = history.is_some();
        let has_memory = memory.is_some();
        if has_memory || has_history {
            let supports_http = initialized["agentCapabilities"]["mcpCapabilities"]["http"] == true;
            let setup = async {
                let name = "ant3_colony_environment";
                let tools = mcp_tools(memory, history).map_err(std::io::Error::other)?;
                let bridge = Bridge::start(name, tools).await?;
                let server = if supports_http {
                    json!({"type":"http","name":name,"url":bridge.url(),"headers":[]})
                } else {
                    json!({"name":name,"command":std::env::current_exe()?,"args":[STDIO_FLAG,bridge.url()],"env":[]})
                };
                Ok::<_, std::io::Error>((bridge, server))
            };
            match setup.await {
                Ok((bridge, server)) => {
                    servers.retain(|server| server["name"] != "ant3_colony_environment");
                    servers.push(server);
                    session._memory_bridge = Some(bridge);
                    session.has_history = has_history;
                }
                Err(_) if has_memory => return Err("colony_memory_bridge_failed"),
                Err(_) => {}
            }
        }
        let created = session
            .request("session/new", json!({"cwd":workspace,"mcpServers":servers}))
            .await?;
        session.id = created["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 1024)
            .ok_or("acp_invalid_session_id")?
            .into();
        let model_option = created["configOptions"]
            .as_array()
            .and_then(|options| options.iter().find(|option| option["category"] == "model"));
        let models = &created["models"];
        let preferred = choice.and_then(|choice| choice.model.as_deref());
        if let Some(model) = enabled_model(
            preferred,
            default_model,
            model_option,
            models,
            &executor.disabled_models,
        )? {
            if let Some(option) = model_option {
                if option["currentValue"] != model {
                    session
                        .request(
                            "session/set_config_option",
                            json!({
                                "sessionId":session.id,"configId":option["id"],"value":model
                            }),
                        )
                        .await
                        .map_err(|_| "acp_model_not_available")?;
                }
            } else if models.is_object() {
                if models["currentModelId"] != model {
                    session
                        .request(
                            "session/set_model",
                            json!({
                                "sessionId":session.id,"modelId":model
                            }),
                        )
                        .await
                        .map_err(|_| "acp_model_not_available")?;
                }
            } else {
                return Err("acp_model_selection_unsupported");
            }
        }
        Ok(session)
    }

    pub async fn turn(
        &mut self,
        prompt: &str,
        cancel: CancellationToken,
        timeout: Duration,
        mut progress: impl FnMut(TurnEvent<'_>) -> ProtocolResult<()>,
    ) -> Result<Reply, TurnError> {
        if cancel.is_cancelled() {
            return Err(TurnError::BeforePrompt("cancelled"));
        }
        let prompt = if self.has_history {
            std::borrow::Cow::Owned(format!("{prompt}{}", History::guidance(HISTORY_NAME)))
        } else {
            std::borrow::Cow::Borrowed(prompt)
        };
        let deadline = tokio::time::Instant::now() + timeout;
        let send = self.start(
            "session/prompt",
            json!({
                "sessionId":self.id,"prompt":[{"type":"text","text":prompt}]
            }),
        );
        let id = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(TurnError::Unknown("cancelled_during_acp_send")),
            result = tokio::time::timeout_at(deadline, send) => {
                result.map_err(|_| TurnError::Unknown("acp_send_timeout"))?.map_err(TurnError::Unknown)?
            }
        };

        let mut reply = Reply {
            text: String::new(),
            truncated: false,
            reason: String::new(),
        };
        let mut collect = |event: TurnEvent<'_>| {
            if !reply.truncated
                && let TurnEvent::Update(update) = event
                && update["sessionUpdate"] == "agent_message_chunk"
                && update["content"]["type"] == "text"
                && let Some(text) = update["content"]["text"].as_str()
            {
                let remaining = MAX_OUTPUT - reply.text.len();
                let end = text.floor_char_boundary(remaining.min(text.len()));
                reply.text.push_str(&text[..end]);
                reply.truncated |= end < text.len();
            }
            progress(event)
        };
        let finished = tokio::select! {
            biased;
            result = tokio::time::timeout_at(deadline, self.response(id, false, &mut collect)) => match result {
                Ok(receipt) => Some(receipt.map_err(TurnError::Unknown)?),
                Err(_) => None,
            },
            _ = cancel.cancelled() => None,
        };
        let receipt = if let Some(receipt) = finished {
            receipt
        } else {
            let cancelled = tokio::time::timeout(Duration::from_secs(2), async {
                self.send(json!({
                    "jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.id}
                }))
                .await?;
                self.response(id, true, &mut collect).await
            })
            .await;
            match cancelled {
                Ok(Ok(receipt)) if receipt["stopReason"] == "cancelled" => {
                    return Err(TurnError::Cancelled);
                }
                Ok(Ok(receipt)) => receipt,
                _ => return Err(TurnError::Unknown("acp_cancel_unconfirmed")),
            }
        };
        reply.reason = receipt["stopReason"]
            .as_str()
            .filter(|reason| {
                matches!(
                    *reason,
                    "end_turn" | "max_tokens" | "max_turn_requests" | "refusal" | "cancelled"
                )
            })
            .ok_or(TurnError::Unknown("acp_invalid_stop_reason"))?
            .into();
        if reply.reason == "cancelled" {
            return Err(TurnError::Cancelled);
        }
        if let Some(text) = final_text(&receipt) {
            let end = text.floor_char_boundary(MAX_OUTPUT.min(text.len()));
            reply.text = text[..end].into();
            reply.truncated = end < text.len();
        }
        Ok(reply)
    }

    async fn request(&mut self, method: &str, params: Value) -> ProtocolResult<Value> {
        let id = self.start(method, params).await?;
        self.response(id, false, |_| Ok(())).await
    }

    async fn start(&mut self, method: &str, params: Value) -> ProtocolResult<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    async fn send(&mut self, request: Value) -> ProtocolResult<()> {
        let mut line = serde_json::to_vec(&request).map_err(|_| "acp_protocol_error")?;
        line.push(b'\n');
        self.input
            .write_all(&line)
            .await
            .map_err(|_| "acp_pipe_closed")
    }

    async fn response(
        &mut self,
        id: u64,
        cancelling: bool,
        mut event: impl FnMut(TurnEvent<'_>) -> ProtocolResult<()>,
    ) -> ProtocolResult<Value> {
        loop {
            let n = (&mut self.output)
                .take(MAX_FRAME + 1 - self.frame.len() as u64)
                .read_until(b'\n', &mut self.frame)
                .await
                .map_err(|_| "acp_pipe_closed")?;
            if n == 0 {
                return Err("acp_disconnected");
            }
            if self.frame.len() as u64 > MAX_FRAME {
                return Err("acp_frame_too_large");
            }
            let message: Value =
                serde_json::from_slice(&self.frame).map_err(|_| "acp_protocol_error")?;
            self.frame.clear();
            if message["jsonrpc"] != "2.0" {
                return Err("acp_protocol_error");
            }
            if let Some(method) = message["method"].as_str() {
                let params = &message["params"];
                if let Some(request_id) = message.get("id") {
                    if params["sessionId"] == self.id.as_str() {
                        event(TurnEvent::Request { method, params })?;
                    }
                    self.respond_to_client_request(request_id, method, params, cancelling)
                        .await?;
                } else if method == "session/update" && params["sessionId"] == self.id.as_str() {
                    event(TurnEvent::Update(&params["update"]))?;
                } else if method != "session/update"
                    && (params["sessionId"].is_null() || params["sessionId"] == self.id.as_str())
                {
                    event(TurnEvent::Notification { method, params })?;
                }
                continue;
            }
            if message["id"] != id
                || message.get("result").is_some() == message.get("error").is_some()
            {
                return Err("acp_protocol_error");
            }
            if let Some(error) = message.get("error") {
                event(TurnEvent::Error(error))?;
                return Err("acp_remote_error");
            }
            event(TurnEvent::Result(&message["result"]))?;
            return Ok(message["result"].clone());
        }
    }

    async fn respond_to_client_request(
        &mut self,
        request_id: &Value,
        method: &str,
        params: &Value,
        cancelling: bool,
    ) -> ProtocolResult<()> {
        let mut response = json!({"jsonrpc":"2.0","id":request_id});
        if method == "session/request_permission" && params["sessionId"] == self.id.as_str() {
            let reject = params["options"].as_array().and_then(|options| {
                options
                    .iter()
                    .find(|option| option["kind"] == "reject_once")
                    .and_then(|option| option["optionId"].as_str())
            });
            let allow = params["options"].as_array().and_then(|options| options.iter().find(|option|option["kind"]=="allow_once")).and_then(|option| option["optionId"].as_str());
            let mut choice = reject;
            if !cancelling && let Some(allow) = allow && Some(allow) != reject
                && let Some((store, run, executor, mode)) = &self.approval_context
                && let Some(title) = params["toolCall"]["title"].as_str().filter(|title| !title.trim().is_empty())
            {
                let prompt = format!("{executor} · {title}");
                let kind = params["toolCall"]["kind"].as_str().unwrap_or_default();
                if mode.is_some_and(|mode| mode.accepts_acp(kind)) || approve(store, run, &prompt, *mode).await {
                    choice = Some(allow);
                }
            }
            response["result"] = match choice.filter(|_| !cancelling) {
                Some(id) => json!({"outcome":{"outcome":"selected","optionId":id}}),
                None => json!({"outcome":{"outcome":"cancelled"}}),
            };
        } else {
            response["error"] = json!({"code":-32601,"message":"Client method unavailable"});
        }
        self.send(response).await
    }
}

#[cfg(test)]
mod model_tests {
    use super::*;

    #[test]
    fn disabled_model_is_replaced_in_both_discovery_formats() {
        let disabled = ["a".to_owned()];
        let legacy =
            json!({"currentModelId":"a","availableModels":[{"modelId":"a"},{"modelId":"b"}]});
        let option =
            json!({"currentValue":"a","options":[{"options":[{"value":"a"},{"value":"b"}]}]});
        assert_eq!(
            enabled_model(None, None, None, &legacy, &disabled),
            Ok(Some("b"))
        );
        assert_eq!(
            enabled_model(None, None, Some(&option), &Value::Null, &disabled),
            Ok(Some("b"))
        );
        assert_eq!(
            enabled_model(Some("a"), None, None, &legacy, &disabled),
            Err("acp_model_disabled")
        );
        assert_eq!(
            enabled_model(Some("b"), None, None, &legacy, &disabled),
            Ok(Some("b"))
        );
        assert_eq!(
            enabled_model(None, None, None, &legacy, &["a".into(), "b".into()]),
            Err("acp_no_enabled_models")
        );
        assert_eq!(
            enabled_model(None, Some("b"), None, &legacy, &[]),
            Ok(Some("b"))
        );
        assert_eq!(
            enabled_model(Some("a"), Some("b"), None, &legacy, &[]),
            Ok(Some("a"))
        );
        assert_eq!(
            enabled_model(None, Some("missing"), None, &legacy, &[]),
            Ok(None)
        );
        assert_eq!(
            enabled_model(None, Some("b"), None, &legacy, &["b".into()]),
            Ok(None)
        );
    }
}
