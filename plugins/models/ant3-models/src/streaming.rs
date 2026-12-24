use crate::Protocol;
use crate::errors::network_error;
use ant3_plugin_api::{
    CancellationToken,
    model::{LiveOutput, ModelReply},
    tool::{Error, Result},
};
use serde_json::Value;
const MAX_STREAM_FRAME_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct Frames {
    bytes: Vec<u8>,
    data: Vec<String>,
    data_bytes: usize,
}
impl Frames {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>> {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > MAX_STREAM_FRAME_BYTES {
            return Err(Error::new("provider_response_too_large"));
        }
        let mut frames = Vec::new();
        while let Some(end) = self.bytes.iter().position(|&b| b == b'\n') {
            let line = self.bytes.drain(..=end).collect::<Vec<_>>();
            let line = std::str::from_utf8(&line)
                .map_err(|_| Error::new("provider_protocol_error"))?
                .trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    let frame = self.data.join("\n");
                    if frame.len() > MAX_STREAM_FRAME_BYTES {
                        return Err(Error::new("provider_response_too_large"));
                    }
                    frames.push(frame);
                    self.data.clear();
                    self.data_bytes = 0;
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                let data = data.strip_prefix(' ').unwrap_or(data);
                self.data_bytes = self.data_bytes.saturating_add(data.len() + 1);
                if self.data_bytes > MAX_STREAM_FRAME_BYTES {
                    return Err(Error::new("provider_response_too_large"));
                }
                self.data.push(data.to_owned());
            }
        }
        Ok(frames)
    }
}

pub(crate) trait StreamDecoder: Send {
    fn event(&mut self, value: &Value, live: &LiveOutput) -> Result<bool>;
    fn finish(self: Box<Self>) -> Result<ModelReply>;
}

pub(crate) async fn receive(
    mut response: reqwest::Response,
    protocol: &Protocol,
    live: &LiveOutput,
    cancel: CancellationToken,
) -> Result<ModelReply> {
    let mut decoder: Box<dyn StreamDecoder> = match protocol {
        Protocol::OpenaiCompatible => {
            Box::new(crate::openai_compatible::streaming::Decoder::default())
        }
        Protocol::OpenaiResponses => {
            Box::new(crate::openai_responses::streaming::Decoder::default())
        }
        Protocol::Anthropic => Box::new(crate::anthropic::streaming::Decoder::default()),
        _ => return Err(Error::new("invalid_provider")),
    };
    let mut frames = Frames::default();
    while let Some(chunk) = tokio::select! { _=cancel.cancelled()=>return Err(Error::new("cancelled")), chunk=response.chunk()=>chunk.map_err(network_error)? }
    {
        let mut done = false;
        for frame in frames.push(&chunk)? {
            if frame == "[DONE]" {
                done = true;
                continue;
            }
            let value: Value =
                serde_json::from_str(&frame).map_err(|_| Error::new("provider_protocol_error"))?;
            if !value["error"].is_null() || value["type"] == "error" {
                return Err(crate::errors::stream_error(&value));
            }
            done |= decoder.event(&value, live)?;
        }
        if done {
            return decoder.finish();
        }
    }
    Err(crate::errors::incomplete(&Value::Null, "stream_eof"))
}
