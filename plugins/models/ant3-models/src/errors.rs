use ant3_plugin_api::tool::Error;

use crate::Provider;
use serde_json::{Value, json};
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
            json!({"http_status":status,
                "provider_error_type":provider_error["error"]["type"],
                "provider_error_code":provider_error["error"]["code"]}),
        )
    }
}
