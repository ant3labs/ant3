use crate::Protocol;
use crate::Provider;
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::model::{ModelBackend, ModelContextLimits, ModelInput};
use serde_json::Value;

/// A model returned by a service's model list endpoint, including optional
/// limits the service already reports for it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiscoveredModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub free: bool,
    /// Route through the general OpenCode catalog instead of the Go endpoint.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opencode_free: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<usize>,
}

const MAX_MODEL_LIST_BYTES: usize = 32 * 1024 * 1024;
const MAX_CONTEXT_TOKENS: usize = 100_000_000;

fn positive(value: &Value, max: usize) -> Option<usize> {
    value
        .as_u64()
        .and_then(|number| usize::try_from(number).ok())
        .filter(|number| *number > 0 && *number <= max)
}

fn non_chat_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.contains("embedding")
        || lower.starts_with("text-embedding")
        || lower.starts_with("tts-")
        || lower.starts_with("whisper-")
        || lower.starts_with("rerank")
}

fn zero_price(value: &Value) -> bool {
    value.as_f64().is_some_and(|price| price == 0.0)
}

fn is_free(model: &Value, id: &str) -> bool {
    id == "big-pickle"
        || id.ends_with("-free")
        || (zero_price(&model["cost"]["text"]["input"]["price"])
            && zero_price(&model["cost"]["text"]["output"]["price"]))
}

impl Provider {
    pub(crate) async fn discover_model_names(&self) -> PResult<Vec<String>> {
        Ok(self
            .discover_model_catalog()
            .await?
            .into_iter()
            .map(|model| model.id)
            .collect())
    }

    async fn fetch_json(&self, response: reqwest::Response, invalid_code: &str) -> PResult<Value> {
        let mut bytes = Vec::new();
        let mut response = response;
        while let Some(chunk) = response.chunk().await.map_err(|_| fault(502, invalid_code))? {
            if bytes.len().saturating_add(chunk.len()) > MAX_MODEL_LIST_BYTES {
                return Err(fault(502, invalid_code));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| fault(502, invalid_code))
    }

    async fn fetch_model_list(&self, url: &str) -> PResult<Vec<Value>> {
        let response = self.settings_request(self.client.get(url)).await?;
        let models = self.fetch_json(response, "invalid_model_list").await?;
        models["data"]
            .as_array()
            .cloned()
            .ok_or_else(|| fault(502, "invalid_model_list"))
    }

    fn catalog_entries(&self, models: Vec<Value>) -> Vec<DiscoveredModel> {
        let opencode_gateway = self.opencode_root.is_some();
        let mut seen = std::collections::HashSet::new();
        let mut result = Vec::new();
        for model in models {
            // OpenCode's catalog also contains embeddings and decision models.
            // Anthropic and some OpenAI-compatible gateways set `"type": "model"`.
            // Model services here only serve chat protocols.
            if model["type"]
                .as_str()
                .is_some_and(|kind| !matches!(kind, "chat" | "model"))
                || (!opencode_gateway
                    && model["id"].as_str().is_some_and(non_chat_id))
            {
                continue;
            }
            let Some(id) = model["id"].as_str() else {
                continue;
            };
            if id.is_empty()
                || id.len() > crate::limits::MODEL_SERVICE_MODEL_BYTES
                || !seen.insert(id.to_owned())
            {
                continue;
            }
            let free = is_free(&model, id);
            result.push(DiscoveredModel {
                id: id.to_owned(),
                name: model["name"]
                    .as_str()
                    .or_else(|| model["display_name"].as_str())
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                free,
                opencode_free: false,
                context_window_tokens: [
                    &model["max_model_len"],
                    &model["limit"]["context"],
                    &model["context_length"],
                ]
                .into_iter()
                .filter_map(|value| positive(value, MAX_CONTEXT_TOKENS))
                .min(),
                max_output_tokens: positive(&model["limit"]["output"], MAX_CONTEXT_TOKENS)
                    .or_else(|| positive(&model["max_output_tokens"], MAX_CONTEXT_TOKENS))
                    .or_else(|| positive(&model["top_provider"]["max_completion_tokens"], MAX_CONTEXT_TOKENS)),
            });
        }
        result
    }

    /// A saved model may predate a change to the serving engine's window.
    /// Probe once per run, never per generation. Listing is optional.
    pub async fn execution_limits(&self) -> ModelContextLimits {
        let mut limits = self.context_limits();
        if self.protocol != Protocol::OpenaiCompatible || self.opencode_root.is_some() {
            return limits;
        }
        let url = self.models_url();
        let Ok(Ok(models)) = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.fetch_model_list(&url),
        )
        .await
        else {
            return limits;
        };
        if let Some(entry) = self
            .catalog_entries(models)
            .into_iter()
            .find(|m| m.id == self.model)
        {
            limits.window_tokens = limits
                .window_tokens
                .into_iter()
                .chain(entry.context_window_tokens)
                .min();
            limits.max_output_tokens = limits
                .max_output_tokens
                .into_iter()
                .chain(entry.max_output_tokens)
                .min();
        }
        limits
    }

    pub async fn discover_model_catalog(&self) -> PResult<Vec<DiscoveredModel>> {
        let mut result = self.catalog_entries(self.fetch_model_list(&self.models_url()).await?);
        if let Some(url) = self.opencode_catalog_url()
            && let Ok(listed) = self.fetch_model_list(&url).await
        {
            let known: std::collections::HashSet<_> = result.iter().map(|model| model.id.clone()).collect();
            result.extend(
                self.catalog_entries(listed)
                    .into_iter()
                    .filter(|model| model.free && !known.contains(&model.id))
                    .map(|mut model| {
                        model.opencode_free = true;
                        model
                    }),
            );
        }
        result.sort_by(|left, right| left.id.cmp(&right.id));
        result.truncate(crate::limits::MODEL_SERVICE_MODELS);
        Ok(result)
    }

    pub(crate) async fn probe_connection(&self) -> PResult<()> {
        if matches!(
            self.protocol,
            Protocol::CodexCli | Protocol::Demo
        ) {
            return Err(fault(400, "invalid_provider_protocol"));
        }
        let path = match self.protocol {
            Protocol::OpenaiCompatible => "chat/completions",
            Protocol::OpenaiResponses => "responses",
            Protocol::Anthropic => "messages",
            _ => return Err(fault(400, "invalid_provider_protocol")),
        };
        let input = ModelInput {
            system: String::new(),
            text: "Reply OK.".into(),
            tools: Vec::new(),
            turns: Vec::new(),
        };
        let body = crate::wire::request_body(self, &input, Some(32));
        let request = self.client.post(format!("{}/{path}", self.request_base())).json(&body);
        let response = self.settings_request(request).await?;
        let reply = self.fetch_json(response, "invalid_model_response").await?;
        let field = match self.protocol {
            Protocol::OpenaiCompatible => "choices",
            Protocol::OpenaiResponses => "output",
            _ => "content",
        };
        if reply.get("error").is_some_and(|error| !error.is_null()) || !reply[field].is_array() {
            return Err(fault(502, "invalid_model_response"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_entries_accepts_model_type_and_display_name() {
        let provider = Provider::new(
            Protocol::OpenaiCompatible,
            "gpt-5.4".into(),
            "https://neo-ai.wansu.tech/v1".into(),
            String::new(),
        )
        .expect("provider");

        let entries = provider.catalog_entries(vec![
            json!({
                "id": "gpt-5.4",
                "object": "model",
                "type": "model",
                "display_name": "GPT-5.4"
            }),
            json!({
                "id": "chat-model",
                "type": "chat",
                "name": "Chat Model"
            }),
            json!({
                "id": "embed-model",
                "type": "embedding"
            }),
            json!({
                "id": "decision-model",
                "type": "decision"
            }),
            json!({
                "id": "text-embedding-3-large",
                "type": "model"
            }),
        ]);

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "gpt-5.4");
        assert_eq!(entries[0].name.as_deref(), Some("GPT-5.4"));
        assert_eq!(entries[1].id, "chat-model");
        assert_eq!(entries[1].name.as_deref(), Some("Chat Model"));
    }
}
