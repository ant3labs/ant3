//! Persisted model services and the revisioned runtime provider cache.
use crate::{domain::*, store::Store};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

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

pub(super) fn load(tx: &Transaction<'_>) -> PResult<ant3_models::Models> {
    let mut models = ant3_models::Models::default();
    let mut query = tx.prepare(
        "SELECT protocol, default_model, base_url, api_key, reasoning, options, is_default
         FROM model_services ORDER BY is_default, rowid",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let protocol = serde_json::from_value(json!(row.get::<_, String>(0)?))?;
        let model: String = row.get(1)?;
        let reasoning: BTreeMap<String, BTreeMap<String, String>> =
            serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default();
        let options_map: BTreeMap<String, ant3_models::ModelOptions> =
            serde_json::from_str(&row.get::<_, String>(5)?).unwrap_or_default();
        let mut options = options_map.get(&model).cloned().unwrap_or_default();
        if options.reasoning.is_empty() {
            options.reasoning = reasoning.get(&model).cloned().unwrap_or_default();
        }
        let provider = ant3_models::Provider::new_with_options(
            protocol,
            model.clone(),
            row.get(2)?,
            row.get(3)?,
            options,
        )?;
        let protocol = provider.protocol.clone();
        models.set_provider(provider)?;
        if row.get::<_, bool>(6)? {
            models.preferred = Some(models.get(&protocol)?);
        }
    }
    Ok(models)
}

fn inherited_key(
    tx: &Transaction<'_>,
    id: Option<&str>,
    protocol: &str,
    base: &str,
) -> PResult<String> {
    let key = tx.query_row(
        "SELECT api_key FROM model_services WHERE id=? AND protocol=? AND rtrim(base_url,'/')=?",
        params![id, protocol, base],
        |row| row.get(0),
    ).optional()?;
    Ok(key.unwrap_or_default())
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
    // Search API credentials stay inside the kernel process and are never
    // returned by model service listings. Prefer a managed DeepSeek model
    // service, then an environment-backed startup provider.
    pub fn deepseek_search_api_key(&self) -> PResult<Option<String>> {
        let managed = self.transaction(|tx| {
            let mut query = tx.prepare(
                "SELECT base_url, api_key FROM model_services
                 WHERE api_key != '' ORDER BY is_default DESC, rowid DESC",
            )?;
            let rows = query.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (base, key) = row?;
                if deepseek_official_url(&base) && !key.trim().is_empty() {
                    return Ok(Some(key));
                }
            }
            Ok(None)
        })?;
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
        let existing = self.transaction(|tx| {
            Ok(tx.query_row(
                "SELECT id, name, models FROM model_services WHERE protocol=? ORDER BY is_default DESC, rowid DESC LIMIT 1",
                [json!(protocol).as_str()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
            ).optional()?)
        })?;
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
        })
    }

    pub fn save_model_service(&self, input: ModelServiceInput) -> PResult<()> {
        self.save_service(input, None)
    }

    fn save_service(&self, input: ModelServiceInput, startup_id: Option<&str>) -> PResult<()> {
        let protocol = json!(input.protocol);
        let name = input.name.trim();
        let base = input.base_url.trim().trim_end_matches('/');
        let models = &input.models;
        if name.is_empty()
            || models.is_empty()
            || models.len() > crate::limits::MODEL_SERVICE_MODELS
            || models.iter().any(|model| {
                model.trim().is_empty() || model.len() > crate::limits::MODEL_SERVICE_MODEL_BYTES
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
                options.context_window_tokens == Some(0)
                    || options.max_output_tokens == Some(0)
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
        let mut cache = self.model_services.lock().unwrap();
        let current = self.transaction(|tx| {
            let existing_default = if selected.is_none() && let Some(id) = &input.id {
                tx.query_row("SELECT default_model FROM model_services WHERE id=?", [id], |row| {
                    row.get::<_, String>(0)
                }).optional()?
            } else {
                None
            };
            let default_model = selected.as_deref()
                .or_else(|| existing_default.as_ref().filter(|model| models.contains(model)).map(String::as_str))
                .unwrap_or(&models[0]);
            let key = match input.api_key {
                Some(key) => key,
                None => inherited_key(tx, input.id.as_deref(), protocol.as_str().unwrap_or_default(), base)?,
            };
            let mut options = input.options.get(default_model).cloned().unwrap_or_default();
            if options.reasoning.is_empty() { options.reasoning = input.reasoning.get(default_model).cloned().unwrap_or_default(); }
            ant3_models::Provider::new_with_options(
                input.protocol,
                default_model.into(),
                base.into(),
                key.clone(),
                options,
            )?;
            let reasoning_json = json!(input.reasoning).to_string();
            let options_json = json!(input.options).to_string();
            if let Some(id) = input.id {
                let count = tx.execute(
                    "UPDATE model_services SET protocol=?, name=?, base_url=?, models=?, api_key=?, default_model=?, reasoning=?, options=? WHERE id=?",
                    params![protocol.as_str(),name,base,json!(models).to_string(),key,default_model,reasoning_json,options_json,id],
                )?;
                if count == 0 {
                    return Err(fault(404, "model_service_missing"));
                }
            } else {
                tx.execute(
                    "INSERT INTO model_services(id,protocol,name,base_url,models,api_key,default_model,reasoning,options,is_default)
                     VALUES(?,?,?,?,?,?,?,?,?, ? AND NOT EXISTS(SELECT 1 FROM model_services WHERE is_default=1))
                     ON CONFLICT(id) DO NOTHING",
                    params![startup_id.map(str::to_owned).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                            protocol.as_str(),name,base,json!(models).to_string(),key,default_model,reasoning_json,options_json,
                            startup_id.is_none() || self.startup_default_id() == startup_id],
                )?;
            }
            load(tx)
        })?;
        cache.1 = current;
        cache.0 += 1;
        Ok(())
    }

    pub fn update_model_service(&self, id: &str, delete: bool) -> PResult<()> {
        let mut cache = self.model_services.lock().unwrap();
        let current = self.transaction(|tx| {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM model_services WHERE id=?)",
                [id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(fault(404, "model_service_missing"));
            }
            if delete {
                tx.execute("DELETE FROM model_services WHERE id=?", [id])?;
                tx.execute(
                    "UPDATE model_services SET is_default=1
                    WHERE id=(SELECT id FROM model_services ORDER BY rowid LIMIT 1)
                      AND NOT EXISTS(SELECT 1 FROM model_services WHERE is_default=1)",
                    [],
                )?;
            } else {
                tx.execute(
                    "UPDATE model_services SET is_default=0 WHERE is_default=1",
                    [],
                )?;
                tx.execute("UPDATE model_services SET is_default=1 WHERE id=?", [id])?;
            }
            load(tx)
        })?;
        cache.1 = current;
        cache.0 += 1;
        Ok(())
    }

    pub fn model_service_for_probe(
        &self,
        input: ModelServiceInput,
    ) -> PResult<ant3_models::Provider> {
        let base = input.base_url.trim().trim_end_matches('/');
        let model = input
            .selected_model()?
            .or_else(|| input.models.first().map(String::as_str))
            .unwrap_or("discovery")
            .to_owned();
        let reasoning = input.reasoning.get(&model).cloned();
        let options =
            input
                .options
                .get(&model)
                .cloned()
                .unwrap_or_else(|| ant3_models::ModelOptions {
                    reasoning: reasoning.clone().unwrap_or_default(),
                    ..Default::default()
                });
        let key = match input.api_key {
            Some(key) => key,
            None => self.transaction(|tx| {
                inherited_key(
                    tx,
                    input.id.as_deref(),
                    json!(input.protocol).as_str().unwrap_or_default(),
                    base,
                )
            })?,
        };
        Ok(ant3_models::Provider::new_with_options(
            input.protocol,
            model,
            base.into(),
            key,
            options,
        )?)
    }

    pub fn model_services(&self) -> PResult<Vec<Value>> {
        self.transaction(|tx| {
            let mut query = tx.prepare("SELECT id,protocol,name,base_url,models,api_key != '',is_default,default_model,reasoning,options FROM model_services ORDER BY rowid")?;
            let rows = query.query_map([], |row| Ok((
                row.get::<_,String>(0)?, row.get::<_,String>(1)?, row.get::<_,String>(2)?,
                row.get::<_,String>(3)?, row.get::<_,String>(4)?, row.get::<_,bool>(5)?, row.get::<_,bool>(6)?,
                row.get::<_,String>(7)?, row.get::<_,String>(8)?, row.get::<_,String>(9)?,
            )))?;
            rows.map(|row| {
                let (id, protocol, name, base_url, models, has_key, is_default, default_model, reasoning, options) = row?;
                let models: Vec<String> = serde_json::from_str(&models)?;
                let reasoning: BTreeMap<String, BTreeMap<String, String>> = serde_json::from_str(&reasoning).unwrap_or_default();
                let options: BTreeMap<String, ant3_models::ModelOptions> = serde_json::from_str(&options).unwrap_or_default();
                Ok(json!({"id":id,"protocol":protocol,"name":name,"base_url":base_url,"models":models,"has_key":has_key,"is_default":is_default,"default_model":default_model,"reasoning":reasoning,"options":options}))
            }).collect()
        })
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
