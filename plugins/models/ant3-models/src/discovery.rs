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

fn positive(value: &Value) -> Option<usize> {
    value
        .as_u64()
        .and_then(|number| usize::try_from(number).ok())
        .filter(|number| *number > 0)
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

    async fn fetch_model_list(&self, url: &str) -> PResult<Vec<Value>> {
        let response = self.settings_request(self.client.get(url)).await?;
        let models: Value = response
            .json()
            .await
            .map_err(|_| fault(502, "invalid_model_list"))?;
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
            // Model services here only serve chat protocols.
            if opencode_gateway && model["type"].as_str().is_some_and(|kind| kind != "chat") {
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
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                free,
                opencode_free: false,
                context_window_tokens: positive(&model["limit"]["context"])
                    .or_else(|| positive(&model["context_length"])),
                max_output_tokens: positive(&model["limit"]["output"])
                    .or_else(|| positive(&model["max_output_tokens"]))
                    .or_else(|| positive(&model["top_provider"]["max_completion_tokens"])),
            });
        }
        result
    }

    pub async fn discover_model_catalog(&self) -> PResult<Vec<DiscoveredModel>> {
        let mut result = self.catalog_entries(self.fetch_model_list(&self.models_url()).await?);
        if let Some(url) = self.opencode_catalog_url() {
            let listed = self.fetch_model_list(&url).await?;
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
