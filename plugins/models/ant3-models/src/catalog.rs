use crate::Provider;
use crate::Protocol;
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};
#[derive(Clone, Default)]
pub struct Models {
    pub preferred: Option<std::sync::Arc<Provider>>,
    pub compatible: Option<std::sync::Arc<Provider>>,
    pub responses: Option<std::sync::Arc<Provider>>,
    pub anthropic: Option<std::sync::Arc<Provider>>,
}
impl Models {
    pub fn set_provider(&mut self, provider: Provider) -> PResult<()> {
        let slot = match provider.protocol {
            Protocol::OpenaiCompatible => &mut self.compatible,
            Protocol::OpenaiResponses => &mut self.responses,
            Protocol::Anthropic => &mut self.anthropic,
            _ => return Err(fault(400, "invalid_provider_protocol")),
        };
        *slot = Some(std::sync::Arc::new(provider));
        Ok(())
    }
    pub fn from_env() -> Self {
        Self {
            preferred: None,
            compatible: Provider::from_env(Protocol::OpenaiCompatible)
                .ok()
                .map(std::sync::Arc::new),
            responses: Provider::from_env(Protocol::OpenaiResponses)
                .ok()
                .map(std::sync::Arc::new),
            anthropic: Provider::from_env(Protocol::Anthropic)
                .ok()
                .map(std::sync::Arc::new),
        }
    }
    pub fn default_provider(&self) -> Option<std::sync::Arc<Provider>> {
        self.preferred
            .clone()
            .or_else(|| self.responses.clone())
            .or_else(|| self.compatible.clone())
            .or_else(|| self.anthropic.clone())
    }

    pub fn get(&self, protocol: &Protocol) -> PResult<std::sync::Arc<Provider>> {
        match protocol {
            Protocol::OpenaiCompatible => self.compatible.clone(),
            Protocol::OpenaiResponses => self.responses.clone(),
            Protocol::Anthropic => self.anthropic.clone(),
            Protocol::CodexCli | Protocol::Demo => None,
        }
        .ok_or_else(|| fault(400, "model_not_configured"))
    }
    pub fn describe(&self) -> Value {
        let info = |protocol: &str, provider: &Option<std::sync::Arc<Provider>>| json!({"protocol":protocol,"configured":provider.is_some(),"model":provider.as_ref().map(|p|p.model.clone())});
        json!([
            info("openai-compatible", &self.compatible),
            info("openai-responses", &self.responses),
            info("anthropic", &self.anthropic)
        ])
    }
}
