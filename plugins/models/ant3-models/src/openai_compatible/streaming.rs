use ant3_plugin_api::{
    model::{LiveOutput, ModelReply},
    tool::{Error, Result},
};

use crate::streaming::StreamDecoder;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) struct Decoder {
    body: Value,
    tools: BTreeMap<u64, Value>,
}
impl Default for Decoder {
    fn default() -> Self {
        Self {
            body: json!({"choices":[{"message":{"content":"","tool_calls":[]},"finish_reason":null}]}),
            tools: BTreeMap::new(),
        }
    }
}
impl StreamDecoder for Decoder {
    fn event(&mut self, v: &Value, live: &LiveOutput) -> Result<bool> {
        if let Some(usage) = v.get("usage").filter(|v| !v.is_null()) {
            self.body["usage"] = usage.clone();
        }
        let Some(choices) = v["choices"].as_array() else {
            return Err(Error::new("provider_protocol_error"));
        };
        for choice in choices
            .iter()
            .filter(|c| c["index"].as_u64().unwrap_or(0) == 0)
        {
            if let Some(text) = choice["delta"]["content"].as_str() {
                let out = self.body["choices"][0]["message"]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
                    + text;
                self.body["choices"][0]["message"]["content"] = json!(out);
                live.text(text);
            }
            if let Some(reasoning) = choice["delta"]["reasoning_content"].as_str() {
                let current = self.body["choices"][0]["message"]["reasoning_content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                self.body["choices"][0]["message"]["reasoning_content"] =
                    json!(current + reasoning);
                live.reasoning(reasoning);
            }
            if choice["delta"]["refusal"].as_str().is_some() {
                return Err(Error::new("provider_refusal"));
            }
            for call in choice["delta"]["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let index = call["index"]
                    .as_u64()
                    .ok_or_else(|| Error::new("provider_protocol_error"))?;
                let tool = self.tools.entry(index).or_insert_with(
                    || json!({"id":"","type":"function","function":{"name":"","arguments":""}}),
                );
                for key in ["id", "name", "arguments"] {
                    let part = if key == "id" {
                        &call[key]
                    } else {
                        &call["function"][key]
                    };
                    if let Some(part) = part.as_str() {
                        live.record_fragment(part);
                        let target = if key == "id" {
                            &mut tool[key]
                        } else {
                            &mut tool["function"][key]
                        };
                        *target = json!(target.as_str().unwrap_or_default().to_owned() + part);
                    }
                }
            }
            if !choice["finish_reason"].is_null() {
                self.body["choices"][0]["finish_reason"] = choice["finish_reason"].clone();
            }
        }
        Ok(false)
    }
    fn finish(mut self: Box<Self>) -> Result<ModelReply> {
        self.body["choices"][0]["message"]["tool_calls"] =
            json!(self.tools.into_values().collect::<Vec<_>>());
        super::response::decode(self.body)
    }
}
