use crate::Protocol;
use crate::Provider;
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};
impl Provider {
    pub(crate) async fn discover_model_names(&self) -> PResult<Vec<String>> {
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
        let mut result: Vec<_> = data
            .iter()
            // OpenCode's catalog also contains embeddings and decision models.
            // Model services here only serve chat protocols.
            .filter(|model| {
                !opencode_gateway || model["type"].as_str().is_none_or(|kind| kind == "chat")
            })
            .filter_map(|model| model["id"].as_str())
            .filter(|id| !id.is_empty() && id.len() <= crate::limits::MODEL_SERVICE_MODEL_BYTES)
            .take(crate::limits::MODEL_SERVICE_MODELS)
            .map(str::to_owned)
            .collect();
        result.sort_unstable();
        result.dedup();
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
