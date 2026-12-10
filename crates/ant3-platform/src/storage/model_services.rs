//! Persisted model services and the revisioned runtime provider cache.
use crate::{domain::*, store::Store};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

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
        "SELECT protocol, default_model, base_url, api_key, is_default
         FROM model_services ORDER BY is_default, rowid",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let protocol = serde_json::from_value(json!(row.get::<_, String>(0)?))?;
        let provider = ant3_models::Provider::new(protocol, row.get(1)?, row.get(2)?, row.get(3)?)?;
        let protocol = provider.protocol.clone();
        models.set_provider(provider)?;
        if row.get::<_, bool>(4)? {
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

impl Store {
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
        })
    }

    pub fn save_model_service(&self, input: ModelServiceInput) -> PResult<()> {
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
            ant3_models::Provider::new(input.protocol, default_model.into(), base.into(), key.clone())?;
            if let Some(id) = input.id {
                let count = tx.execute(
                    "UPDATE model_services SET protocol=?, name=?, base_url=?, models=?, api_key=?, default_model=? WHERE id=?",
                    params![protocol.as_str(),name,base,json!(models).to_string(),key,default_model,id],
                )?;
                if count == 0 {
                    return Err(fault(404, "model_service_missing"));
                }
            } else {
                tx.execute(
                    "INSERT INTO model_services(id,protocol,name,base_url,models,api_key,default_model,is_default)
                     VALUES(?,?,?,?,?,?,?, NOT EXISTS(SELECT 1 FROM model_services))",
                    params![uuid::Uuid::new_v4().to_string(),protocol.as_str(),name,base,json!(models).to_string(),key,default_model],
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
        Ok(ant3_models::Provider::new(
            input.protocol,
            model,
            base.into(),
            key,
        )?)
    }

    pub fn model_services(&self) -> PResult<Vec<Value>> {
        self.transaction(|tx| {
            let mut query = tx.prepare("SELECT id,protocol,name,base_url,models,api_key != '',is_default,default_model FROM model_services ORDER BY rowid")?;
            let rows = query.query_map([], |row| Ok((
                row.get::<_,String>(0)?, row.get::<_,String>(1)?, row.get::<_,String>(2)?,
                row.get::<_,String>(3)?, row.get::<_,String>(4)?, row.get::<_,bool>(5)?, row.get::<_,bool>(6)?,
                row.get::<_,String>(7)?,
            )))?;
            rows.map(|row| {
                let (id, protocol, name, base_url, models, has_key, is_default, default_model) = row?;
                let models: Vec<String> = serde_json::from_str(&models)?;
                Ok(json!({"id":id,"protocol":protocol,"name":name,"base_url":base_url,"models":models,"has_key":has_key,"is_default":is_default,"default_model":default_model}))
            }).collect()
        })
    }

    pub fn saved_providers(&self) -> PResult<Vec<Value>> {
        let mut services = self.model_services()?;
        services.sort_by_key(|service| service["is_default"].as_bool().unwrap_or(false));
        let mut active = std::collections::BTreeMap::new();
        for service in services {
            if let Some(protocol) = service["protocol"].as_str() {
                active.insert(
                    protocol.to_owned(),
                    json!({
                        "protocol":protocol, "base_url":service["base_url"],
                        "model":service["default_model"], "has_key":service["has_key"],
                    }),
                );
            }
        }
        Ok(active.into_values().collect())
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
