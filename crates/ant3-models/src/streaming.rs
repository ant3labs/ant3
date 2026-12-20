use super::*;
use std::collections::BTreeMap;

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

struct Decoder {
    protocol: Protocol,
    body: Value,
    tools: BTreeMap<u64, Value>,
    blocks: BTreeMap<u64, (Value, String)>,
    done: bool,
}
impl Decoder {
    fn new(protocol: &Protocol) -> Self {
        Self {
            protocol: protocol.clone(),
            body: json!({"choices":[{"message":{"content":"","tool_calls":[]},"finish_reason":null}]}),
            tools: BTreeMap::new(),
            blocks: BTreeMap::new(),
            done: false,
        }
    }
    fn event(&mut self, frame: &str, live: &LiveOutput) -> Result<()> {
        if frame == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let v: Value =
            serde_json::from_str(frame).map_err(|_| Error::new("provider_protocol_error"))?;
        if v.get("error").is_some() || v["type"] == "error" {
            return Err(Error::new("provider_stream_error"));
        }
        match self.protocol {
            Protocol::OpenaiCompatible => {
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
                        let tool=self.tools.entry(index).or_insert_with(||json!({"id":"","type":"function","function":{"name":"","arguments":""}}));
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
                                *target =
                                    json!(target.as_str().unwrap_or_default().to_owned() + part);
                            }
                        }
                    }
                    if !choice["finish_reason"].is_null() {
                        self.body["choices"][0]["finish_reason"] = choice["finish_reason"].clone();
                    }
                }
            }
            Protocol::OpenaiResponses => match v["type"].as_str() {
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
                    self.done = true;
                }
                Some("response.failed" | "response.incomplete") => {
                    return Err(Error::new("provider_incomplete"));
                }
                _ => {}
            },
            Protocol::Anthropic => match v["type"].as_str() {
                Some("message_start") => self.body = v["message"].clone(),
                Some("content_block_start") => {
                    let index = v["index"]
                        .as_u64()
                        .ok_or_else(|| Error::new("provider_protocol_error"))?;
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
                        Some("input_json_delta") => {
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
                            block["thinking"] = json!(
                                block["thinking"].as_str().unwrap_or_default().to_owned() + part
                            );
                            live.reasoning(part);
                        }
                        Some("signature_delta") | Some("citations_delta") => {}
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
                Some("message_stop") => self.done = true,
                _ => {}
            },
            Protocol::CodexCli | Protocol::Demo => return Err(Error::new("invalid_provider")),
        }
        Ok(())
    }
    fn finish(mut self) -> Result<ModelReply> {
        if !self.done {
            return Err(Error::new("provider_incomplete"));
        }
        match self.protocol {
            Protocol::OpenaiCompatible => {
                self.body["choices"][0]["message"]["tool_calls"] =
                    json!(self.tools.into_values().collect::<Vec<_>>())
            }
            Protocol::Anthropic => {
                let mut content = Vec::new();
                for (mut block, args) in self.blocks.into_values() {
                    if block["type"] == "tool_use" && !args.is_empty() {
                        block["input"] = serde_json::from_str(&args)
                            .map_err(|_| Error::new("invalid_tool_json"))?;
                    }
                    content.push(block);
                }
                self.body["content"] = json!(content);
            }
            _ => {}
        }
        Provider::decode(&self.protocol, self.body)
    }
}

pub(super) async fn receive(
    mut response: reqwest::Response,
    protocol: &Protocol,
    live: &LiveOutput,
    cancel: CancellationToken,
) -> Result<ModelReply> {
    let mut frames = Frames::default();
    let mut decoder = Decoder::new(protocol);
    while let Some(chunk) = tokio::select! { _=cancel.cancelled()=>return Err(Error::new("cancelled")), chunk=response.chunk()=>chunk.map_err(network_error)? }
    {
        for frame in frames.push(&chunk)? {
            decoder.event(&frame, live)?;
        }
        if decoder.done {
            return decoder.finish();
        }
    }
    decoder.finish()
}
