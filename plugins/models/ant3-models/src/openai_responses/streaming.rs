use ant3_plugin_api::{
    model::{LiveOutput, ModelReply},
    tool::{Error, Result},
};

use crate::streaming::StreamDecoder;
use serde_json::Value;

#[derive(Default)]
pub(crate) struct Decoder {
    body: Value,
}
impl StreamDecoder for Decoder {
    fn event(&mut self, v: &Value, live: &LiveOutput) -> Result<bool> {
        match v["type"].as_str() {
            Some("response.output_text.delta") => live.text(
                v["delta"]
                    .as_str()
                    .ok_or_else(|| Error::new("provider_protocol_error"))?,
            ),
            Some("response.function_call_arguments.delta") => {
                live.record_fragment(v["delta"].as_str().unwrap_or_default());
            }
            Some("response.reasoning_summary_text.delta") => {
                live.reasoning(v["delta"].as_str().unwrap_or_default());
            }
            Some("response.completed") => {
                self.body = v["response"].clone();
                return Ok(true);
            }
            Some("response.failed") if !v["response"]["error"].is_null() => {
                let mut error = crate::errors::stream_error(&v["response"]);
                error.details["terminal_event"] = v["type"].clone();
                return Err(error);
            }
            Some(event @ ("response.failed" | "response.incomplete")) => {
                return Err(crate::errors::incomplete(&v["response"], event));
            }
            _ => {}
        }
        Ok(false)
    }
    fn finish(self: Box<Self>) -> Result<ModelReply> {
        super::response::decode(self.body)
    }
}
