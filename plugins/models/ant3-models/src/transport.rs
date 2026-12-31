use crate::Protocol;
use crate::{
    Provider,
    errors::{network_error, rejects_cache_key, rejects_reasoning_summary},
    streaming,
    wire::wire_tool_name,
};
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::{
    CancellationToken,
    model::{LiveOutput, ModelInput, ModelReply, ModelSpeed},
    tool::{Error, Result},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
const MAX_MODEL_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

// Only the exact, collision-checked aliases sent with this request may
// select a function. Misspellings are explained by the Harness, never run.
fn restore_tool_names(reply: &mut ModelReply, names: &[(String, String)]) {
    for call in &mut reply.calls {
        if let Some((_, original)) = names.iter().find(|(wire, _)| wire == &call.name) {
            call.name = original.clone();
        }
    }
}

fn session_token(seed: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(seed);
    let mut token = String::with_capacity(36);
    token.push_str("ses_");
    for byte in digest.iter().take(16) {
        let _ = write!(token, "{byte:02x}");
    }
    token
}

impl Provider {
    fn opencode_session(
        &self,
        live: Option<&LiveOutput>,
        input: Option<&ModelInput>,
    ) -> Option<String> {
        self.opencode_root.as_ref()?;
        if let Some(live) = live {
            let metadata = live.metadata();
            if let Some(id) = metadata["session_id"].as_str().filter(|id| !id.is_empty()) {
                return Some(session_token(format!("session:{id}").as_bytes()));
            }
            if let Some(key) = metadata["prompt_cache_key"]
                .as_str()
                .filter(|key| !key.is_empty())
            {
                return Some(session_token(format!("cache:{key}").as_bytes()));
            }
        }
        if let Some(input) = input {
            let mut seed = Vec::with_capacity(input.system.len() + input.text.len() + 1);
            seed.extend_from_slice(input.system.as_bytes());
            seed.push(0);
            seed.extend_from_slice(input.text.as_bytes());
            return Some(session_token(&seed));
        }
        Some(session_token(
            format!("{}:{}", self.base, self.model).as_bytes(),
        ))
    }

    pub(crate) async fn settings_request(
        &self,
        mut request: reqwest::RequestBuilder,
    ) -> PResult<reqwest::Response> {
        if self.protocol == Protocol::Anthropic {
            request = request.header("anthropic-version", "2023-06-01");
            if !self.key.is_empty() {
                request = request.header("x-api-key", &self.key);
            }
        } else if !self.key.is_empty() {
            request = request.bearer_auth(&self.key);
        }
        if let Some(session) = self.opencode_session(None, None) {
            request = request.header("x-opencode-session", session);
        }
        let response = request
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .map_err(|error| {
                fault(
                    502,
                    if error.is_timeout() {
                        "provider_timeout"
                    } else {
                        "provider_network_error"
                    },
                )
            })?;
        if !response.status().is_success() {
            return Err(fault(
                502,
                &format!("provider_http_{}", response.status().as_u16()),
            ));
        }
        Ok(response)
    }

    pub(crate) async fn complete_request(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
        streaming: bool,
    ) -> Result<ModelReply> {
        let path = match self.protocol {
            Protocol::OpenaiCompatible => "chat/completions",
            Protocol::OpenaiResponses => "responses",
            Protocol::Anthropic => "messages",
            Protocol::CodexCli | Protocol::Demo => return Err(Error::new("invalid_provider")),
        };
        let names: Vec<_> = input
            .tools
            .iter()
            .map(|tool| (wire_tool_name(&tool.name), tool.name.clone()))
            .collect();
        let unique: std::collections::HashSet<_> = names.iter().map(|(wire, _)| wire).collect();
        if unique.len() != names.len() {
            return Err(Error::new("provider_tool_alias_collision"));
        }
        let opencode_session = self.opencode_session(Some(live), Some(&input));
        let output_limit = live
            .max_output_tokens()
            .or_else(|| self.options.max_output_tokens.map(|tokens| tokens as u64));
        let mut body = crate::wire::request_body(self, &input, output_limit);
        if matches!(self.protocol, Protocol::OpenaiCompatible | Protocol::OpenaiResponses) {
            let tier = match self.options.speed {
                Some(ModelSpeed::Fast) => Some("fast"),
                _ if reqwest::Url::parse(&self.base)
                    .is_ok_and(|url| url.host_str() == Some("api.openai.com")) =>
                {
                    Some("default")
                }
                _ => None,
            };
            if let Some(tier) = tier {
                body["service_tier"] = json!(tier);
            }
        }
        body["stream"] = json!(streaming);
        if streaming && self.protocol == Protocol::OpenaiCompatible {
            body["stream_options"] = json!({"include_usage":true});
        }
        if self.protocol == Protocol::OpenaiResponses
            && self
                .reasoning_summary_rejected
                .load(std::sync::atomic::Ordering::Relaxed)
            && let Some(reasoning) = body.get_mut("reasoning").and_then(Value::as_object_mut)
        {
            reasoning.remove("summary");
        }
        if self.protocol == Protocol::OpenaiResponses
            && !self
                .cache_key_rejected
                .load(std::sync::atomic::Ordering::Relaxed)
            && let Some(key) = live.metadata()["prompt_cache_key"].as_str()
        {
            body["prompt_cache_key"] = json!(key);
        }
        let mut response = self
            .send_model_request(path, &body, live, &cancel, opencode_session.as_deref())
            .await?;
        for _ in 0..2 {
            let has_cache_key = body.get("prompt_cache_key").is_some();
            let has_summary = body
                .get("reasoning")
                .and_then(|r| r.get("summary"))
                .is_some();
            if !(has_cache_key || has_summary) || !matches!(response.status().as_u16(), 400 | 422) {
                break;
            }
            let status = response.status().as_u16();
            let error = tokio::select! {
                _ = cancel.cancelled() => return Err(Error::new("cancelled")),
                result = response.json::<Value>() => result.unwrap_or(Value::Null),
            };
            let mut stripped = false;
            if has_cache_key && rejects_cache_key(&error) {
                self.cache_key_rejected
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                body.as_object_mut().unwrap().remove("prompt_cache_key");
                stripped = true;
            }
            if has_summary && rejects_reasoning_summary(&error) {
                self.reasoning_summary_rejected
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                if let Some(reasoning) = body.get_mut("reasoning").and_then(Value::as_object_mut) {
                    reasoning.remove("summary");
                }
                stripped = true;
            }
            if !stripped {
                return Err(self.http_error(status, &error));
            }
            response = self
                .send_model_request(path, &body, live, &cancel, opencode_session.as_deref())
                .await?;
        }
        self.decode_response(response, streaming, &names, live, cancel)
            .await
    }

    async fn send_model_request(
        &self,
        path: &str,
        body: &Value,
        live: &LiveOutput,
        cancel: &CancellationToken,
        opencode_session: Option<&str>,
    ) -> Result<reqwest::Response> {
        let mut request = self
            .client
            .post(format!("{}/{path}", self.request_base()))
            .json(body);
        if self.protocol == Protocol::Anthropic {
            request = request.header("anthropic-version", "2023-06-01");
            if !self.key.is_empty() {
                request = request.header("x-api-key", &self.key);
            }
        } else if !self.key.is_empty() {
            request = request.bearer_auth(&self.key);
        }
        if let Some(session) = opencode_session {
            request = request.header("x-opencode-session", session);
        }
        tokio::select! {
            biased;
            _=cancel.cancelled()=>Err(Error::new("cancelled")),
            response=async {
                live.request_sent();
                let response = request.send().await.map_err(network_error)?;
                live.response_status(response.status().as_u16());
                Ok(response)
            }=>response,
        }
    }

    async fn decode_response(
        &self,
        mut response: reqwest::Response,
        streaming: bool,
        names: &[(String, String)],
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        let status = response.status();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| {
                value.parse::<u64>().ok().or_else(|| {
                    let when = httpdate::parse_http_date(value).ok()?;
                    Some(
                        when.duration_since(std::time::SystemTime::now())
                            .unwrap_or_default()
                            .as_secs()
                            .saturating_add(1),
                    )
                })
            })
            .map(|seconds| seconds.min(300));
        if streaming
            && status.is_success()
            && response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("text/event-stream"))
        {
            let mut reply = streaming::receive(response, &self.protocol, live, cancel).await?;
            if !reply.text.is_empty() || !reply.calls.is_empty() || reply.reasoning.is_some() {
                live.first_output();
            }
            restore_tool_names(&mut reply, names);
            return Ok(reply);
        }
        let mut bytes = vec![];
        while let Some(chunk) = tokio::select! {_=cancel.cancelled()=>return Err(Error::new("cancelled")),chunk=response.chunk()=>chunk.map_err(network_error)?}
        {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_MODEL_RESPONSE_BYTES {
                return Err(Error::new("provider_response_too_large"));
            }
        }
        if !status.is_success() {
            let provider_error = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
            let mut error = self.http_error(status.as_u16(), &provider_error);
            if let Some(seconds) = retry_after {
                error.details["retry_after_seconds"] = json!(seconds);
            }
            return Err(error);
        }
        let body =
            serde_json::from_slice(&bytes).map_err(|_| Error::new("provider_protocol_error"))?;
        let mut reply = crate::wire::decode(&self.protocol, body)?;
        if !reply.text.is_empty() || !reply.calls.is_empty() || reply.reasoning.is_some() {
            live.first_output();
        }
        restore_tool_names(&mut reply, names);
        Ok(reply)
    }
}
