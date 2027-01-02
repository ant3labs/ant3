//! Persisted model services and the revisioned runtime provider cache.
use crate::store::Store;
use ant3_models::Protocol;
use ant3_plugin_api::model::{CapacitySettings, ModelSpeed};
use ant3_storage::error::{PResult, fault};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use ant3_plugin_api::model::ModelSelection;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelServiceInput {
    pub id: Option<String>,
    pub protocol: Protocol,
    pub name: String,
    pub base_url: String,
    pub models: Vec<String>,
    pub default_model: Option<String>,
    pub api_key: Option<String>,
    #[serde(default)]
    pub reasoning: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub options: BTreeMap<String, ant3_models::ModelOptions>,
    pub capacity: Option<CapacitySettings>,
}

impl ModelServiceInput {
    fn selected_model(&self) -> PResult<Option<&str>> {
        match self.default_model.as_deref() {
            Some(model) if !self.models.iter().any(|name| name == model) => {
                Err(fault(400, "invalid_default_model"))
            }
            selected => Ok(selected),
        }
    }
}

/// One model's options from the saved per-model map, with the legacy
/// service-level reasoning map as a fallback.
pub(crate) fn options_for_model(
    options: &BTreeMap<String, ant3_models::ModelOptions>,
    reasoning: &BTreeMap<String, BTreeMap<String, String>>,
    model: &str,
) -> ant3_models::ModelOptions {
    let mut options = options.get(model).cloned().unwrap_or_default();
    if options.reasoning.is_empty() {
        options.reasoning = reasoning.get(model).cloned().unwrap_or_default();
    }
    options
}

/// Single construction path for every stored or probed model provider.
pub(crate) fn provider_for_model(
    protocol: Protocol,
    model: &str,
    base_url: &str,
    key: &str,
    options: ant3_models::ModelOptions,
    capacity: &CapacitySettings,
) -> PResult<ant3_models::Provider> {
    if !capacity.is_valid() {
        return Err(fault(400, "invalid_model_capacity"));
    }
    Ok(ant3_models::Provider::new_with_options(
        protocol,
        model.into(),
        base_url.into(),
        key.into(),
        options,
    )?
    .with_capacity(capacity))
}

pub(super) fn load(
    records: Vec<ant3_storage::repositories::models::ModelServiceRecord>,
) -> PResult<ant3_models::Models> {
    let mut models = ant3_models::Models::default();
    let mut limits = BTreeMap::<String, usize>::new();
    for row in records {
        let protocol = serde_json::from_value(json!(row.protocol))?;
        let model = row.default_model;
        let reasoning: BTreeMap<String, BTreeMap<String, String>> =
            serde_json::from_str(&row.reasoning).unwrap_or_default();
        let options_map: BTreeMap<String, ant3_models::ModelOptions> =
            serde_json::from_str(&row.options).unwrap_or_default();
        let options = options_for_model(&options_map, &reasoning, &model);
        let capacity: CapacitySettings = serde_json::from_str(&row.capacity)?;
        let provider = provider_for_model(
            protocol,
            &model,
            &row.base_url,
            &row.api_key,
            options,
            &capacity,
        )?;
        if let Some(limit) = capacity.max_concurrent {
            limits
                .entry(provider.capacity_group().to_owned())
                .and_modify(|current| *current = (*current).min(limit))
                .or_insert(limit);
        }
        let protocol = provider.protocol.clone();
        models.set_provider(provider)?;
        if row.is_default {
            models.preferred = Some(models.get(&protocol)?);
        }
    }
    ant3_plugin_host::configure_model_capacity(limits);
    Ok(models)
}

fn inherited_key(store: &Store, id: Option<&str>, protocol: &str, base: &str) -> PResult<String> {
    store.model_service_key(id, protocol, base)
}

fn deepseek_official_url(base: &str) -> bool {
    reqwest::Url::parse(base).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("api.deepseek.com")
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

impl Store {
    pub fn search_api_setting(&self, key: &str) -> PResult<Option<String>> {
        let Some(value) = self.plugin_setting_value("ant3-search", "search.providers", key)? else {
            return Ok(None);
        };
        Ok(value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned))
    }

    pub fn search_api_enabled(&self, key: &str) -> PResult<bool> {
        let Some(value) = self.plugin_setting_value("ant3-search", "search.providers", key)? else {
            return Ok(true);
        };
        Ok(value.as_bool().unwrap_or(true))
    }

    // Search API credentials stay inside the kernel process and are never
    // returned by model service listings. Prefer an explicit ant3-search
    // plugin key, then a managed DeepSeek model service, then an
    // environment-backed startup provider.
    pub fn deepseek_search_api_key(&self) -> PResult<Option<String>> {
        if !self.search_api_enabled("deepseek_enabled")? {
            return Ok(None);
        }
        if let Some(key) = self.search_api_setting("deepseek_api_key")? {
            return Ok(Some(key));
        }
        let managed = self
            .model_service_records()?
            .into_iter()
            .find(|record| {
                deepseek_official_url(&record.base_url) && !record.api_key.trim().is_empty()
            })
            .map(|record| record.api_key);
        if managed.is_some() {
            return Ok(managed);
        }
        for provider in self.startup_models.values() {
            let key = provider.key_for_storage();
            if deepseek_official_url(&provider.base) && !key.trim().is_empty() {
                return Ok(Some(key.to_owned()));
            }
        }
        Ok(None)
    }

    // Startup providers remain in memory until explicitly imported. A key rotation
    // preserves references, but a different endpoint or model gets a new identity.
    pub fn set_startup_models(&mut self, models: &ant3_models::Models) {
        self.startup_models = std::sync::Arc::new(
            [&models.responses, &models.compatible, &models.anthropic]
                .into_iter()
                .flatten()
                .map(|provider| {
                    let identity = json!([
                        provider.startup_source(),
                        provider.protocol,
                        provider.base,
                        provider.model
                    ]);
                    let hash = Sha256::digest(identity.to_string());
                    let id = format!("startup-{}", uuid::Uuid::from_slice(&hash[..16]).unwrap());
                    (id, provider.clone())
                })
                .collect(),
        );
    }

    pub fn import_startup_model(&self, id: &str) -> PResult<()> {
        let provider = self
            .startup_models
            .get(id)
            .ok_or_else(|| fault(404, "model_service_missing"))?;
        // Never accept a client-supplied destination for a startup credential.
        self.save_service(
            ModelServiceInput {
                id: None,
                protocol: provider.protocol.clone(),
                name: json!(provider.protocol).as_str().unwrap().to_owned(),
                base_url: provider.base.clone(),
                models: vec![provider.model.clone()],
                default_model: Some(provider.model.clone()),
                api_key: Some(provider.key_for_storage().to_owned()),
                reasoning: BTreeMap::new(),
                options: BTreeMap::new(),
                capacity: None,
            },
            Some(id),
        )
    }

    pub fn save_model_provider(
        &self,
        protocol: Protocol,
        model: String,
        base_url: String,
        api_key: Option<String>,
    ) -> PResult<()> {
        let existing = self
            .model_service_for_protocol(json!(protocol).as_str().unwrap_or_default())?
            .map(|record| (record.id, record.name, record.models));
        let default_model = Some(model.clone());
        let (id, name, models) = if let Some((id, name, models)) = existing {
            let mut models: Vec<String> = serde_json::from_str(&models)?;
            models.retain(|existing| existing != &model);
            models.insert(0, model);
            (Some(id), name, models)
        } else {
            (
                None,
                json!(protocol).as_str().unwrap_or_default().into(),
                vec![model],
            )
        };
        self.save_model_service(ModelServiceInput {
            id,
            name,
            protocol,
            base_url,
            models,
            default_model,
            api_key,
            reasoning: BTreeMap::new(),
            options: BTreeMap::new(),
            capacity: None,
        })
    }

    pub fn save_model_service(&self, input: ModelServiceInput) -> PResult<()> {
        self.save_service(input, None)
    }

    fn save_service(&self, input: ModelServiceInput, startup_id: Option<&str>) -> PResult<()> {
        if input
            .capacity
            .as_ref()
            .is_some_and(|capacity| !capacity.is_valid())
        {
            return Err(fault(400, "invalid_model_capacity"));
        }
        let protocol = json!(input.protocol);
        let name = input.name.trim();
        let base = input.base_url.trim().trim_end_matches('/');
        let models = &input.models;
        if name.is_empty()
            || models.is_empty()
            || models.len() > ant3_models::limits::MODEL_SERVICE_MODELS
            || models.iter().any(|model| {
                model.trim().is_empty()
                    || model.len() > ant3_models::limits::MODEL_SERVICE_MODEL_BYTES
            })
        {
            return Err(fault(400, "invalid_model_service"));
        }
        if input.reasoning.keys().any(|model| !models.contains(model))
            || input.reasoning.values().any(|levels| {
                levels.iter().any(|(level, value)| {
                    !matches!(level.as_str(), "low" | "medium" | "high")
                        || value.trim().is_empty()
                        || value.len() > 64
                })
            })
        {
            return Err(fault(400, "invalid_model_reasoning"));
        }
        if input.options.keys().any(|model| !models.contains(model))
            || input.options.values().any(|options| {
                options.context_window_tokens.is_some_and(|window| !(1..=100_000_000).contains(&window))
                    || options.max_output_tokens == Some(0)
                    || options
                        .speed
                        .is_some_and(|speed| speed == ModelSpeed::Fast && !ModelSpeed::supports_fast(json!(input.protocol).as_str().unwrap_or_default()))
                    || options
                        .input_types
                        .iter()
                        .any(|kind| !matches!(kind.as_str(), "text" | "image"))
                    || options
                        .reasoning_effort
                        .as_deref()
                        .is_some_and(|level| !ant3_models::valid_reasoning_effort(level))
            })
        {
            return Err(fault(400, "invalid_model_options"));
        }
        let selected = input.selected_model()?.map(str::to_owned);
        let existing_default = if selected.is_none() {
            input
                .id
                .as_deref()
                .map(|id| self.model_service_default_model(id))
                .transpose()?
                .flatten()
        } else {
            None
        };
        let default_model = selected
            .as_deref()
            .or_else(|| {
                existing_default
                    .as_ref()
                    .filter(|model| models.contains(model))
                    .map(String::as_str)
            })
            .unwrap_or(&models[0]);
        let key = match input.api_key.clone() {
            Some(key) => key,
            None => inherited_key(
                self,
                input.id.as_deref(),
                protocol.as_str().unwrap_or_default(),
                base,
            )?,
        };
        let options = options_for_model(&input.options, &input.reasoning, default_model);
        provider_for_model(
            input.protocol,
            default_model,
            base,
            &key,
            options,
            &CapacitySettings::default(),
        )?;
        let id = input.id.clone().unwrap_or_else(|| {
            startup_id
                .map(str::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
        });
        if input.id.is_some() && !self.model_service_exists(&id)? {
            return Err(fault(404, "model_service_missing"));
        }
        let reasoning_json = json!(input.reasoning).to_string();
        let options_json = json!(input.options).to_string();
        let capacity_json = input
            .capacity
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        self.save_model_service_record(&ant3_storage::repositories::models::ModelServiceWrite {
            id: &id,
            protocol: protocol.as_str().unwrap_or_default(),
            name,
            base_url: base,
            models: &json!(models).to_string(),
            api_key: &key,
            default_model,
            reasoning: &reasoning_json,
            options: &options_json,
            capacity: capacity_json.as_deref(),
            is_default: startup_id.is_none() || self.startup_default_id() == startup_id,
        })?;
        self.refresh_model_services()?;
        self.record(
            "model_service.changed",
            &id,
            json!({
                "action": if input.id.is_some() {"updated"} else {"created"},
                "protocol": protocol,
                "api_key_changed": input.api_key.is_some(),
            }),
        )?;
        Ok(())
    }

    pub fn update_model_service(&self, id: &str, delete: bool) -> PResult<()> {
        if !self.model_service_exists(id)? {
            return Err(fault(404, "model_service_missing"));
        }
        if delete {
            self.delete_model_service(id)?;
        } else {
            self.set_default_model_service(id)?;
        }
        self.refresh_model_services()?;
        self.record(
            "model_service.changed",
            id,
            json!({"action":if delete {"deleted"} else {"default_set"}}),
        )?;
        Ok(())
    }

    pub fn select_model_service(&self, id: &str, selection: &ModelSelection) -> PResult<()> {
        if selection
            .reasoning_effort
            .as_deref()
            .is_some_and(|level| !ant3_models::valid_reasoning_effort(level))
        {
            return Err(fault(400, "invalid_model_reasoning"));
        }
        self.database().select_model_service(id, selection)?;
        self.refresh_model_services()?;
        self.record(
            "model_service.changed",
            id,
            json!({"action":"selected","model":selection.model}),
        )?;
        Ok(())
    }

    fn refresh_model_services(&self) -> PResult<()> {
        let mut cache = self.model_services.lock().unwrap();
        cache.1 = load(self.model_service_records()?)?;
        cache.0 += 1;
        Ok(())
    }

    pub fn model_service_for_probe(
        &self,
        input: ModelServiceInput,
    ) -> PResult<ant3_models::Provider> {
        let base = input.base_url.trim().trim_end_matches('/');
        let capacity = match &input.capacity {
            Some(settings) => settings.clone(),
            None => input
                .id
                .as_deref()
                .map(|id| self.database().provider_fields(id))
                .transpose()?
                .flatten()
                .filter(|saved| saved.base_url.trim_end_matches('/') == base)
                .map(|saved| serde_json::from_str(&saved.capacity))
                .transpose()?
                .unwrap_or_default(),
        };
        if !capacity.is_valid() {
            return Err(fault(400, "invalid_model_capacity"));
        }
        let model = input
            .selected_model()?
            .or_else(|| input.models.first().map(String::as_str))
            .unwrap_or("discovery")
            .to_owned();
        let options = options_for_model(&input.options, &input.reasoning, &model);
        let key = match input.api_key {
            Some(key) => key,
            None => inherited_key(
                self,
                input.id.as_deref(),
                json!(input.protocol).as_str().unwrap_or_default(),
                base,
            )?,
        };
        provider_for_model(
            input.protocol,
            &model,
            base,
            &key,
            options,
            &capacity,
        )
    }

    pub fn model_services(&self) -> PResult<Vec<Value>> {
        self.model_service_records()?
            .into_iter()
            .map(|record| {
                let models: Vec<String> = serde_json::from_str(&record.models)?;
                let reasoning: BTreeMap<String, BTreeMap<String, String>> =
                    serde_json::from_str(&record.reasoning).unwrap_or_default();
                let options: BTreeMap<String, ant3_models::ModelOptions> =
                    serde_json::from_str(&record.options).unwrap_or_default();
                let capacity: CapacitySettings = serde_json::from_str(&record.capacity)?;
                Ok(
                    json!({"id":record.id,"protocol":record.protocol,"name":record.name,
                    "base_url":record.base_url,"models":models,"has_key":record.has_key,
                    "is_default":record.is_default,"default_model":record.default_model,
                    "reasoning":reasoning,"options":options,"capacity":capacity}),
                )
            })
            .collect()
    }

    fn startup_default_id(&self) -> Option<&str> {
        self.startup_models
            .iter()
            .min_by_key(|(_, p)| match p.protocol {
                Protocol::OpenaiResponses => 0,
                Protocol::OpenaiCompatible => 1,
                _ => 2,
            })
            .map(|(id, _)| id.as_str())
    }

    // Keep the original managed-only list for clients that assume every row is editable.
    pub fn effective_model_services(&self, managed: &[Value]) -> Vec<Value> {
        let mut services = Vec::new();
        for (id, provider) in self.startup_models.iter() {
            if managed.iter().any(|service| service["id"] == *id) {
                continue;
            }
            services.push(json!({
                "id": id, "source": provider.startup_source(), "name": provider.protocol,
                "protocol": provider.protocol, "base_url": provider.base, "models": [provider.model],
                "default_model": provider.model, "has_key": !provider.key_for_storage().is_empty(),
                "is_default": false
            }));
        }
        for mut service in managed.iter().cloned() {
            service["source"] = json!("managed");
            services.push(service);
        }
        // Match load(): an explicit default wins, then the latest managed row per protocol.
        let mut selected = services.iter().position(|s| s["is_default"] == true);
        for protocol in ["openai-responses", "openai-compatible", "anthropic"] {
            let index = selected
                .filter(|&i| services[i]["protocol"] == protocol)
                .or_else(|| services.iter().rposition(|s| s["protocol"] == protocol));
            if let Some(i) = index {
                services[i]["protocol_default"] = json!(true);
                selected.get_or_insert(i);
            }
        }
        if let Some(i) = selected {
            services[i]["is_default"] = json!(true);
        }
        services
    }

    pub fn configured_models(&self, defaults: &ant3_models::Models) -> (u64, ant3_models::Models) {
        let cache = self.model_services.lock().unwrap();
        let overrides = &cache.1;
        (
            cache.0,
            ant3_models::Models {
                preferred: overrides.preferred.clone(),
                compatible: overrides
                    .compatible
                    .clone()
                    .or_else(|| defaults.compatible.clone()),
                responses: overrides
                    .responses
                    .clone()
                    .or_else(|| defaults.responses.clone()),
                anthropic: overrides
                    .anthropic
                    .clone()
                    .or_else(|| defaults.anthropic.clone()),
            },
        )
    }
}
