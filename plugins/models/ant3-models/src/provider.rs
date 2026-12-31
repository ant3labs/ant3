use crate::Protocol;
use crate::config::{ModelOptions, mapped_reasoning_effort};
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::{
    CancellationToken,
    model::{
        CapacitySettings, LiveOutput, ModelBackend, ModelContextLimits, ModelInput, ModelReply,
    },
    tool::Result,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
const MODEL_CONNECT_SECONDS: u64 = 15;
pub struct Provider {
    pub protocol: Protocol,
    pub model: String,
    pub base: String,
    capacity_group: String,
    pub(crate) opencode_root: Option<String>,
    pub(crate) opencode_free_base: Option<String>,
    pub(crate) key: String,
    pub(crate) codex_config: bool,
    pub(crate) reasoning_effort: String,
    pub(crate) options: ModelOptions,
    pub(crate) client: reqwest::Client,
    pub(crate) cache_key_rejected: std::sync::atomic::AtomicBool,
    pub(crate) reasoning_summary_rejected: std::sync::atomic::AtomicBool,
}

// OpenCode's inference gateway exposes the same models through
// protocol-specific base paths and requires a stable session header per
// conversation. Accept the documented gateway root and map it to the path for
// the selected protocol so a single saved service works across protocols.
fn opencode_gateway(protocol: &Protocol, url: &reqwest::Url) -> Option<(String, String, Option<String>)> {
    if url.scheme() != "https"
        || url.host_str() != Some("opencode.ai")
        || url.port_or_known_default() != Some(443)
    {
        return None;
    }
    let path = url.path().trim_end_matches('/');
    let root_path = if path == "/inference/go" || path.starts_with("/inference/go/") {
        "/inference/go"
    } else if path == "/inference" || path.starts_with("/inference/") {
        "/inference"
    } else {
        return None;
    };
    if !matches!(
        &path[root_path.len()..],
        "" | "/v1" | "/openai" | "/openai/v1" | "/anthropic" | "/anthropic/v1"
    ) {
        return None;
    }
    let suffix = match protocol {
        Protocol::OpenaiCompatible | Protocol::OpenaiResponses => "/openai/v1",
        Protocol::Anthropic => "/anthropic/v1",
        Protocol::CodexCli | Protocol::Demo => return None,
    };
    let root = format!("https://opencode.ai{root_path}");
    let free_base = (root_path == "/inference/go")
        .then(|| format!("https://opencode.ai/inference{suffix}"));
    Some((format!("{root}{suffix}"), root, free_base))
}
fn uses_free_route(
    model: &str,
    option: Option<bool>,
    free_base: Option<&str>,
    base: &str,
) -> bool {
    let Some(free_base) = free_base else {
        return false;
    };
    if free_base == base {
        return false;
    }
    option.unwrap_or_else(|| {
        model == "big-pickle"
            || (model.ends_with("-free") && model != "iceman-contributor-free")
    })
}

impl Provider {
    pub fn new(protocol: Protocol, model: String, base: String, key: String) -> PResult<Self> {
        Self::new_with_reasoning(protocol, model, base, key, None)
    }
    pub fn new_with_reasoning(
        protocol: Protocol,
        model: String,
        base: String,
        key: String,
        reasoning: Option<BTreeMap<String, String>>,
    ) -> PResult<Self> {
        let options = ModelOptions {
            reasoning: reasoning.unwrap_or_default(),
            ..Default::default()
        };
        Self::new_with_options(protocol, model, base, key, options)
    }
    pub fn new_with_options(
        protocol: Protocol,
        model: String,
        base: String,
        key: String,
        options: ModelOptions,
    ) -> PResult<Self> {
        let url = reqwest::Url::parse(&base).map_err(|_| fault(400, "invalid_model_base_url"))?;
        let protocol_key = serde_json::to_value(&protocol)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        if options
            .context_window_tokens
            .is_some_and(|window| !(1..=100_000_000).contains(&window))
            || options.max_output_tokens == Some(0)
            || options
                .speed
                .is_some_and(|speed| speed == ant3_plugin_api::model::ModelSpeed::Fast && !ant3_plugin_api::model::ModelSpeed::supports_fast(&protocol_key))
        {
            return Err(fault(400, "invalid_model_options"));
        }
        if model.trim().is_empty()
            || model.len() > crate::limits::MODEL_SERVICE_MODEL_BYTES
            || !["http", "https"].contains(&url.scheme())
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(fault(400, "invalid_model_configuration"));
        }
        let (base, opencode_root, opencode_free_base) = match opencode_gateway(&protocol, &url) {
            Some((base, root, free_base)) => (base, Some(root), free_base),
            None => (base.trim_end_matches('/').to_owned(), None, None),
        };
        let free_route = uses_free_route(&model, options.opencode_free, opencode_free_base.as_deref(), &base);
        let capacity_group = format!(
            "endpoint:{}",
            if free_route {
                opencode_free_base.as_deref().unwrap_or(&base).trim_end_matches('/')
            } else {
                base.trim_end_matches('/')
            }
        );
        let client = reqwest::Client::builder()
            .user_agent(concat!("ant3/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(MODEL_CONNECT_SECONDS))
            .read_timeout(Duration::from_secs(120))
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| fault(500, "http_client_error"))?;
        let reasoning_effort = mapped_reasoning_effort(
            &protocol,
            Some(&options.reasoning),
            options.reasoning_effort.as_deref(),
        );
        Ok(Self {
            protocol,
            model,
            base,
            capacity_group,
            opencode_root,
            opencode_free_base,
            key,
            codex_config: false,
            reasoning_effort,
            options,
            client,
            cache_key_rejected: Default::default(),
            reasoning_summary_rejected: Default::default(),
        })
    }
    pub fn startup_source(&self) -> &'static str {
        if self.codex_config {
            "codex"
        } else {
            "environment"
        }
    }

    pub fn capacity_group(&self) -> &str {
        &self.capacity_group
    }

    pub fn with_capacity(mut self, settings: &CapacitySettings) -> Self {
        if let Some(group) = &settings.group {
            self.capacity_group = format!("group:{group}");
        }
        self
    }

    pub fn key_for_storage(&self) -> &str {
        &self.key
    }

    pub(crate) fn models_url(&self) -> String {
        match &self.opencode_root {
            Some(root) => format!("{root}/v1/models"),
            None => format!("{}/models", self.base),
        }
    }

    pub(crate) fn opencode_catalog_url(&self) -> Option<String> {
        // The supplementary free catalog is always the OpenAI-shaped general
        // listing, regardless of the protocol used to route completion requests.
        self.opencode_free_base
            .as_ref()
            .map(|_| "https://opencode.ai/inference/v1/models".to_owned())
    }

    fn uses_opencode_free_route(&self) -> bool {
        uses_free_route(
            &self.model,
            self.options.opencode_free,
            self.opencode_free_base.as_deref(),
            &self.base,
        )
    }

    pub(crate) fn request_base(&self) -> &str {
        if self.uses_opencode_free_route() {
            self.opencode_free_base.as_deref().unwrap_or(&self.base)
        } else {
            &self.base
        }
    }
}
#[async_trait::async_trait]
impl ModelBackend for Provider {
    fn capacity_group(&self) -> Option<&str> {
        Some(self.capacity_group())
    }
    fn context_limits(&self) -> ModelContextLimits {
        ModelContextLimits {
            window_tokens: self.options.context_window_tokens,
            max_output_tokens: self.options.max_output_tokens,
        }
    }

    fn metadata(&self) -> Value {
        json!({"protocol":self.protocol,"model":self.model,"base_url":self.base,
            "stream":false,"reasoning_effort":self.reasoning_effort,
            "input_types":&self.options.input_types})
    }
    async fn complete(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        self.complete_request(input, live, cancel, false).await
    }
    async fn complete_streamed(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        self.complete_request(input, live, cancel, true).await
    }
    async fn discover_models(
        &self,
    ) -> std::result::Result<Vec<String>, ant3_plugin_api::model::ModelServiceError> {
        self.discover_model_names().await.map_err(|error| {
            ant3_plugin_api::model::ModelServiceError {
                status: error.0,
                code: error.1,
            }
        })
    }
    async fn test_connection(
        &self,
    ) -> std::result::Result<(), ant3_plugin_api::model::ModelServiceError> {
        self.probe_connection()
            .await
            .map_err(|error| ant3_plugin_api::model::ModelServiceError {
                status: error.0,
                code: error.1,
            })
    }
}
