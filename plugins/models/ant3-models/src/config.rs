use crate::Protocol;
use crate::{Models, Provider};
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::model::ModelSpeed;
use serde_json::Value;
use std::collections::BTreeMap;
const DEFAULT_REASONING_EFFORT: &str = "high";

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ModelOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<usize>,
    #[serde(default)]
    pub input_types: Vec<String>,
    #[serde(default)]
    pub reasoning: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Serialized as null when unset so an explicit clear is distinguishable
    /// from a legacy partial save that omitted the key.
    #[serde(default)]
    pub speed: Option<ModelSpeed>,
    /// Explicit true/false overrides OpenCode free routing; None uses conservative
    /// fallback detection for manually configured model IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_free: Option<bool>,
}

pub fn valid_reasoning_effort(level: &str) -> bool {
    matches!(level, "low" | "medium" | "high")
}

fn configured_reasoning_effort(protocol: &Protocol) -> String {
    if *protocol != Protocol::OpenaiResponses {
        return DEFAULT_REASONING_EFFORT.into();
    }
    let value = std::env::var("ANT3_OPENAI_RESPONSES_REASONING_EFFORT")
        .unwrap_or_else(|_| DEFAULT_REASONING_EFFORT.into());
    match value.as_str() {
        "low" | "medium" | "high" => value,
        _ => DEFAULT_REASONING_EFFORT.into(),
    }
}

pub(crate) fn mapped_reasoning_effort(
    protocol: &Protocol,
    mapping: Option<&BTreeMap<String, String>>,
    selected: Option<&str>,
) -> String {
    let level = selected
        .map(str::trim)
        .filter(|level| valid_reasoning_effort(level))
        .map(str::to_owned)
        .unwrap_or_else(|| configured_reasoning_effort(protocol));
    mapping
        .and_then(|values| values.get(&level))
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .unwrap_or(level)
}

impl Provider {
    pub fn from_env(protocol: Protocol) -> PResult<Self> {
        let (prefix, default) = match protocol {
            Protocol::OpenaiCompatible => ("OPENAI_COMPATIBLE", "https://api.openai.com/v1"),
            Protocol::OpenaiResponses => ("OPENAI_RESPONSES", "https://api.openai.com/v1"),
            Protocol::Anthropic => ("ANTHROPIC", "https://api.anthropic.com/v1"),
            Protocol::CodexCli | Protocol::Demo => return Err(fault(400, "demo_has_no_provider")),
        };
        let model = std::env::var(format!("ANT3_{prefix}_MODEL"))
            .map_err(|_| fault(400, "model_not_configured"))?;
        let key = std::env::var(format!("ANT3_{prefix}_API_KEY")).unwrap_or_default();
        let base =
            std::env::var(format!("ANT3_{prefix}_BASE_URL")).unwrap_or_else(|_| default.into());
        Self::new(protocol, model, base, key)
    }
}

impl Models {
    pub fn load_codex_responses(&mut self, root: &std::path::Path, model: &str) -> PResult<()> {
        let text = std::fs::read_to_string(root.join("config.toml"))
            .map_err(|_| fault(400, "codex_config_unavailable"))?;
        let config: toml::Value =
            toml::from_str(&text).map_err(|_| fault(400, "codex_config_invalid"))?;
        let provider = config
            .get("model_provider")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| fault(400, "codex_provider_missing"))?;
        let selected = config
            .get("model_providers")
            .and_then(|v| v.get(provider))
            .ok_or_else(|| fault(400, "codex_provider_missing"))?;
        if selected.get("wire_api").and_then(toml::Value::as_str) != Some("responses") {
            return Err(fault(400, "codex_provider_is_not_responses"));
        }
        let base = selected
            .get("base_url")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| fault(400, "codex_base_url_missing"))?;
        let key = if let Some(env) = selected.get("env_key").and_then(toml::Value::as_str) {
            std::env::var(env).map_err(|_| fault(400, "codex_provider_env_key_missing"))?
        } else {
            let text = std::fs::read_to_string(root.join("auth.json"))
                .map_err(|_| fault(400, "codex_auth_unavailable"))?;
            let auth: Value =
                serde_json::from_str(&text).map_err(|_| fault(400, "codex_auth_invalid"))?;
            auth["OPENAI_API_KEY"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fault(400, "codex_api_key_missing"))?
                .to_owned()
        };
        let mut provider =
            Provider::new(Protocol::OpenaiResponses, model.into(), base.into(), key)?;
        provider.codex_config = true;
        self.responses = Some(std::sync::Arc::new(provider));
        Ok(())
    }
}
