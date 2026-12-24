use crate::Protocol;
use crate::config::{ModelOptions, mapped_reasoning_effort};
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::{
    CancellationToken,
    model::{CapacitySettings, ContextBudget, LiveOutput, ModelBackend, ModelInput, ModelReply},
    tool::Result,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
const MODEL_CONNECT_SECONDS: u64 = 15;
const MODEL_OUTPUT_RESERVE_TOKENS: usize = 32_768;
pub struct Provider {
    pub protocol: Protocol,
    pub model: String,
    pub base: String,
    capacity_group: String,
    pub(crate) key: String,
    pub(crate) codex_config: bool,
    pub(crate) reasoning_effort: String,
    pub(crate) options: ModelOptions,
    pub(crate) client: reqwest::Client,
    pub(crate) cache_key_rejected: std::sync::atomic::AtomicBool,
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
        let client = reqwest::Client::builder()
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
            base: base.trim_end_matches('/').into(),
            capacity_group: format!("endpoint:{}", url.as_str().trim_end_matches('/')),
            key,
            codex_config: false,
            reasoning_effort,
            options,
            client,
            cache_key_rejected: Default::default(),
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
}
#[async_trait::async_trait]
impl ModelBackend for Provider {
    fn capacity_group(&self) -> Option<&str> {
        Some(self.capacity_group())
    }
    fn context_budget(&self) -> ContextBudget {
        let mut budget = ContextBudget::default();
        if let Some(window) = self.options.context_window_tokens {
            budget.window_tokens = window;
        }
        if let Some(max_output) = self.options.max_output_tokens {
            budget.output_reserve_tokens = max_output;
        } else if self.protocol == Protocol::OpenaiResponses {
            budget.output_reserve_tokens = MODEL_OUTPUT_RESERVE_TOKENS;
        }
        budget
    }

    fn metadata(&self) -> Value {
        json!({"protocol":self.protocol,"model":self.model,"base_url":self.base,
            "stream":false,"reasoning_effort":self.reasoning_effort,
            "input_types":&self.options.input_types,
            "output_reserve_tokens":self.context_budget().output_reserve_tokens})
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
