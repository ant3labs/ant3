use ant3_plugin_api::{model::FailureKind, tool::Error};

use crate::Provider;
use serde_json::{Value, json};
pub(crate) fn rejects_reasoning_summary(response: &Value) -> bool {
    let error = &response["error"];
    let param = error["param"].as_str().unwrap_or_default();
    let message = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    param == "reasoning.summary"
        || (message.contains("summary")
            && (message.contains("reasoning") || param.contains("reasoning"))
            && [
                "unsupported",
                "not supported",
                "unknown",
                "unrecognized",
                "not permitted",
                "unexpected",
                "invalid",
                "verified",
                "organization",
            ]
            .iter()
            .any(|reason| message.contains(reason)))
        || response["detail"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["type"] == "extra_forbidden"
                    && item["loc"]
                        .as_array()
                        .and_then(|a| a.last())
                        .is_some_and(|v| v == "summary")
            })
        })
}

pub(crate) fn rejects_cache_key(response: &Value) -> bool {
    let error = &response["error"];
    let message = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    error["param"] == "prompt_cache_key"
        || (message.contains("prompt_cache_key")
            && [
                "unsupported",
                "not supported",
                "unknown",
                "unrecognized",
                "not permitted",
                "unexpected",
            ]
            .iter()
            .any(|reason| message.contains(reason)))
        || response["detail"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["type"] == "extra_forbidden"
                    && item["loc"]
                        .as_array()
                        .and_then(|a| a.last())
                        .is_some_and(|v| v == "prompt_cache_key")
            })
        })
}

pub(crate) fn network_error(error: reqwest::Error) -> Error {
    Error::new(if error.is_timeout() {
        "provider_timeout"
    } else {
        "provider_network_error"
    })
    .explain(
        "Model service connection failed",
        json!({"model_failure": FailureKind::Transport}),
    )
}

fn provider_kind(code: Option<&str>, kind: Option<&str>, status: u16) -> FailureKind {
    use FailureKind::*;
    match (code, kind, status) {
        (Some("prefill_memory_exceeded" | "server_overloaded" | "overloaded"), _, _)
        | (_, Some("overloaded_error"), _)
        | (_, _, 503 | 529) => Capacity,
        (Some("context_length_exceeded" | "context_window_exceeded" | "prompt_too_long"), _, _) => {
            InputLimit
        }
        (Some("rate_limit_exceeded"), _, _) | (_, Some("rate_limit_error"), _) | (_, _, 429) => {
            RateLimit
        }
        (Some("content_filter" | "content_policy_violation"), _, _) => Policy,
        (Some("invalid_api_key"), _, _) | (_, Some("authentication_error"), _) | (_, _, 401) => {
            Authentication
        }
        (Some("insufficient_permissions"), _, _)
        | (_, Some("permission_error"), _)
        | (_, _, 403) => Permission,
        (Some("model_not_found"), _, _) | (_, Some("not_found_error"), _) | (_, _, 404) => {
            Configuration
        }
        (_, _, 408 | 500..=599 | 0) => Transport,
        _ => RequestRejected,
    }
}

pub(crate) fn incomplete(response: &Value, event: &str) -> Error {
    incomplete_with_reason(response, event, response["incomplete_details"]["reason"].as_str())
}

pub(crate) fn incomplete_with_reason(response: &Value, event: &str, reason: Option<&str>) -> Error {
    let kind = match reason {
        Some("max_output_tokens" | "max_tokens" | "length") => FailureKind::OutputLimit,
        Some("content_filter" | "refusal") => FailureKind::Policy,
        Some("model_context_window_exceeded") => FailureKind::InputLimit,
        _ => FailureKind::Incomplete,
    };
    Error::new("provider_incomplete").explain(
        "Model response ended without a completed reply",
        json!({"model_failure":kind,"terminal_event":event,"provider_status":response["status"],
            "incomplete_reason":reason,"provider_error_code":response["error"]["code"]}),
    )
}

pub(crate) fn refusal() -> Error {
    Error::new("provider_refusal").explain(
        "Model service declined to provide an answer",
        json!({"model_failure":FailureKind::Policy}),
    )
}

impl Provider {
    pub(crate) fn http_error(&self, status: u16, provider_error: &Value) -> Error {
        let mut message = provider_error["error"]["message"]
            .as_str()
            .unwrap_or("Provider rejected the request")
            .to_string();
        if !self.key.is_empty() {
            message = message.replace(&self.key, "[redacted]");
        }
        Error::new(format!("provider_http_{status}")).explain(
            message.chars().take(600).collect::<String>(),
            json!({"http_status":status,"model_failure":provider_kind(
                provider_error["error"]["code"].as_str(),
                provider_error["error"]["type"].as_str(),
                status,
            ),
                "provider_error_type":provider_error["error"]["type"],
                "provider_error_code":provider_error["error"]["code"]}),
        )
    }
}

/// Error frames may arrive after an HTTP 200. Keep terminal authentication
/// and request errors distinct from stream errors that can be retried.
pub(crate) fn stream_error(frame: &Value) -> Error {
    let kind = frame["error"]["type"].as_str();
    let code = frame["error"]["code"]
        .as_str()
        .or_else(|| frame["code"].as_str());
    let status = match kind.or(code) {
        Some("authentication_error" | "invalid_api_key") => 401,
        Some("permission_error" | "insufficient_permissions") => 403,
        Some("invalid_request_error") => 400,
        Some("not_found_error" | "model_not_found") => 404,
        Some("rate_limit_error" | "rate_limit_exceeded") => 429,
        Some("overloaded_error" | "server_overloaded") => 503,
        _ => 0,
    };
    Error::new(if status == 0 { "provider_stream_error".to_owned() } else { format!("provider_http_{status}") })
        .explain("Model service terminated the stream", json!({
            "model_failure":provider_kind(code,kind,status),"provider_error_type":kind,"provider_error_code":code,
        }))
}
