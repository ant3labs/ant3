use crate::Protocol;
use crate::Provider;
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};

/// A model returned by a service's model list endpoint, including optional
/// limits the service already reports for it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiscoveredModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<usize>,
}

fn positive(value: &Value) -> Option<usize> {
    value
        .as_u64()
        .and_then(|number| usize::try_from(number).ok())
        .filter(|number| *number > 0)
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

    pub async fn discover_model_catalog(&self) -> PResult<Vec<DiscoveredModel>> {
        let request = self.client.get(self.models_url());
        let response = self.settings_request(request).await?;
        let models: Value = response
            .json()
            .await
            .map_err(|_| fault(502, "invalid_model_list"))?;
        let data = models["data"]
            .as_array()
            .ok_or_else(|| fault(502, "invalid_model_list"))?;
        let opencode_gateway = self.opencode_root.is_some();
        let mut result: Vec<DiscoveredModel> = data
            .iter()
            // OpenCode's catalog also contains embeddings and decision models.
            // Model services here only serve chat protocols.
            .filter(|model| {
                !opencode_gateway || model["type"].as_str().is_none_or(|kind| kind == "chat")
            })
            .filter_map(|model| {
                let id = model["id"].as_str()?;
                if id.is_empty() || id.len() > crate::limits::MODEL_SERVICE_MODEL_BYTES {
                    return None;
                }
                Some(DiscoveredModel {
                    id: id.to_owned(),
                    context_window_tokens: positive(&model["limit"]["context"])
                        .or_else(|| positive(&model["context_length"])),
                    max_output_tokens: positive(&model["limit"]["output"])
                        .or_else(|| positive(&model["max_output_tokens"]))
                        .or_else(|| positive(&model["top_provider"]["max_completion_tokens"])),
                })
            })
            .collect();
        result.sort_by(|left, right| left.id.cmp(&right.id));
        result.dedup_by(|left, right| left.id == right.id);
        result.truncate(crate::limits::MODEL_SERVICE_MODELS);
        Ok(result)
    }

    pub(crate) async fn probe_connection(&self) -> PResult<()> {
        let (path, body) = match self.protocol {
            Protocol::OpenaiCompatible => (
                "chat/completions",
                json!({
                    "model":self.model,"messages":[{"role":"user","content":"Reply OK."}],"max_completion_tokens":32
                }),
            ),
            Protocol::OpenaiResponses => (
                "responses",
                json!({
                    "model":self.model,"input":"Reply OK.","max_output_tokens":32
                }),
            ),
            Protocol::Anthropic => (
                "messages",
                json!({
                    "model":self.model,"messages":[{"role":"user","content":"Reply OK."}],"max_tokens":32
                }),
            ),
            _ => return Err(fault(400, "invalid_provider_protocol")),
        };
        let request = self
            .client
            .post(format!("{}/{path}", self.base))
            .json(&body);
        let reply: Value = self
            .settings_request(request)
            .await?
            .json()
            .await
            .map_err(|_| fault(502, "invalid_model_response"))?;
        // Some proxy services report upstream failures inside a 200 response.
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
