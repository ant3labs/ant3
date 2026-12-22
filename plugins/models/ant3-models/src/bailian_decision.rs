//! System One wire transport. The caller supplies the decision question and interprets the response.
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::{
    CancellationToken,
    tool::{Error, Result},
};
use serde_json::Value;

pub struct DecisionTransport {
    endpoint: String,
    model: String,
    key: String,
    client: reqwest::Client,
}
impl DecisionTransport {
    pub fn new(base: String, model: String, key: String) -> PResult<Self> {
        let mut url =
            reqwest::Url::parse(&base).map_err(|_| fault(400, "invalid_decision_endpoint"))?;
        if !["http", "https"].contains(&url.scheme())
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || key.trim().is_empty()
            || model.trim().is_empty()
        {
            return Err(fault(400, "invalid_decision_configuration"));
        }
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&if path.ends_with("/systemone") {
            path
        } else {
            format!("{path}/systemone")
        });
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| fault(500, "http_client_error"))?;
        Ok(Self {
            endpoint: url.to_string(),
            model,
            key,
            client,
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn model(&self) -> &str {
        &self.model
    }
    pub async fn decide(&self, request: Value, cancel: CancellationToken) -> Result<Value> {
        let mut response = tokio::select! {
            _=cancel.cancelled()=>return Err(Error::new("cancelled")),
            r=self.client.post(&self.endpoint).bearer_auth(&self.key).json(&request).send()=>r.map_err(|_|Error::new("decision_network_error"))?,
        };
        if !response.status().is_success() {
            return Err(Error::new(format!(
                "decision_http_{}",
                response.status().as_u16()
            )));
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = tokio::select! {_=cancel.cancelled()=>return Err(Error::new("cancelled")),chunk=response.chunk()=>chunk.map_err(|_|Error::new("decision_network_error"))?};
            let Some(chunk) = chunk else { break };
            if bytes.len() + chunk.len() > 512 * 1024 {
                return Err(Error::new("decision_response_too_large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::new("decision_invalid_response"))
    }
}
