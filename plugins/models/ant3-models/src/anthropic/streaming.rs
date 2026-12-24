use ant3_plugin_api::{
    model::{LiveOutput, ModelReply},
    tool::{Error, Result},
};

use crate::streaming::StreamDecoder;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Decoder {
    body: Value,
    blocks: BTreeMap<u64, (Value, String)>,
}
impl StreamDecoder for Decoder {
    fn event(&mut self, v: &Value, live: &LiveOutput) -> Result<bool> {
        match v["type"].as_str() {
            Some("message_start") => self.body = v["message"].clone(),
            Some("content_block_start") => {
                let index = v["index"]
                    .as_u64()
                    .ok_or_else(|| Error::new("provider_protocol_error"))?;
                if self.blocks.contains_key(&index) {
                    return Err(Error::new("provider_protocol_error"));
                }
                let block = v["content_block"].clone();
                if block["type"] == "text" {
                    live.text(block["text"].as_str().unwrap_or_default());
                } else if block["type"] == "thinking" {
                    live.reasoning(block["thinking"].as_str().unwrap_or_default());
                }
                self.blocks.insert(index, (block, String::new()));
            }
            Some("content_block_delta") => {
                let (block, args) = self
                    .blocks
                    .get_mut(
                        &v["index"]
                            .as_u64()
                            .ok_or_else(|| Error::new("provider_protocol_error"))?,
                    )
                    .ok_or_else(|| Error::new("provider_protocol_error"))?;
                match v["delta"]["type"].as_str() {
                    Some("text_delta") => {
                        let text = v["delta"]["text"]
                            .as_str()
                            .ok_or_else(|| Error::new("provider_protocol_error"))?;
                        block["text"] =
                            json!(block["text"].as_str().unwrap_or_default().to_owned() + text);
                        live.text(text);
                    }
                    Some("input_json_delta") if block["type"] == "tool_use" => {
                        let part = v["delta"]["partial_json"]
                            .as_str()
                            .ok_or_else(|| Error::new("provider_protocol_error"))?;
                        live.record_fragment(part);
                        args.push_str(part);
                    }
                    Some("thinking_delta") => {
                        let part = v["delta"]["thinking"]
                            .as_str()
                            .ok_or_else(|| Error::new("provider_protocol_error"))?;
                        block["thinking"] =
                            json!(block["thinking"].as_str().unwrap_or_default().to_owned() + part);
                        live.reasoning(part);
                    }
                    Some("signature_delta") if block["type"] == "thinking" => {
                        let part = v["delta"]["signature"]
                            .as_str()
                            .ok_or_else(|| Error::new("provider_protocol_error"))?;
                        block["signature"] = json!(
                            block["signature"].as_str().unwrap_or_default().to_owned() + part
                        );
                    }
                    Some("citations_delta") => {}
                    _ => return Err(Error::new("unsupported_provider_output")),
                }
            }
            Some("message_delta") => {
                self.body["stop_reason"] = v["delta"]["stop_reason"].clone();
                if let Some(usage) = v["usage"].as_object() {
                    for (key, value) in usage {
                        self.body["usage"][key] = value.clone();
                    }
                }
            }
            Some("message_stop") => return Ok(true),
            _ => {}
        }
        Ok(false)
    }
    fn finish(mut self: Box<Self>) -> Result<ModelReply> {
        let mut content = Vec::new();
        for (mut block, args) in self.blocks.into_values() {
            if block["type"] == "tool_use" && !args.is_empty() {
                block["input"] = crate::wire::parse_tool_arguments(&Value::String(args))?;
            }
            content.push(block);
        }
        self.body["content"] = json!(content);
        super::response::decode(self.body)
    }
}
