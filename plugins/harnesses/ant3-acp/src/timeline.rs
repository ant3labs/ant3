use super::transport::{Reply, TurnError, TurnEvent};
use crate::AcpEventSink;
use crate::limits::ACP_OUTPUT_BYTES;
use serde_json::{Value, json};
use std::sync::Arc;

type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Timeline<'a> {
    events: Arc<dyn AcpEventSink>,
    run: &'a str,
    executor: &'a str,
    turn: String,
    message: String,
    thought: String,
}

impl<'a> Timeline<'a> {
    pub(super) fn start(
        events: Arc<dyn AcpEventSink>,
        run: &'a str,
        executor: &'a str,
    ) -> Result<Self> {
        let timeline = Self {
            events,
            run,
            executor,
            turn: uuid::Uuid::new_v4().to_string(),
            message: String::new(),
            thought: String::new(),
        };
        timeline.record("execution.acp_started", timeline.metadata())?;
        Ok(timeline)
    }

    pub(super) fn event(&mut self, event: TurnEvent<'_>) -> Result<()> {
        let mut data = self.metadata();
        let kind = match event {
            TurnEvent::Update(update) => {
                let stream = match update["sessionUpdate"].as_str() {
                    Some("agent_message_chunk") => Some("message"),
                    Some("agent_thought_chunk") => Some("thought"),
                    _ => None,
                };
                if let Some(stream) = stream
                    && update["content"]["type"] == "text"
                    && let Some(text) = update["content"]["text"].as_str()
                {
                    let buffer = if stream == "thought" {
                        &mut self.thought
                    } else {
                        &mut self.message
                    };
                    let offset = buffer.len();
                    let end = text.floor_char_boundary((ACP_OUTPUT_BYTES - offset).min(text.len()));
                    if end > 0 {
                        buffer.push_str(&text[..end]);
                    }
                    data["generation"] = json!(format!("{}:{stream}", self.turn));
                    data["stream"] = json!(stream);
                    data["offset"] = json!(offset);
                    data["text"] = json!(&text[..end]);
                    data["update"] = update.clone();
                    return self.record("execution.text_delta", data);
                }
                data["update"] = update.clone();
                "execution.acp_update"
            }
            TurnEvent::Request { method, params } | TurnEvent::Notification { method, params } => {
                data["method"] = json!(method);
                data["params"] = if method == "session/request_permission" {
                    json!({"toolCall":{"title":params["toolCall"]["title"]}})
                } else {
                    params.clone()
                };
                if matches!(event, TurnEvent::Request { .. }) {
                    "execution.acp_request"
                } else {
                    "execution.acp_notification"
                }
            }
            TurnEvent::Result(result) => {
                data["result"] = result.clone();
                "execution.acp_result"
            }
            TurnEvent::Error(error) => {
                data["error"] = error.clone();
                "execution.acp_error"
            }
        };
        self.record(kind, data)
    }

    pub(super) fn finish(&self, outcome: &std::result::Result<Reply, TurnError>) -> Result<()> {
        let (message, error) = match outcome {
            Ok(reply) => (reply.text.as_str(), None),
            Err(TurnError::BeforePrompt(code) | TurnError::Unknown(code)) => {
                (self.message.as_str(), Some(*code))
            }
            Err(TurnError::Cancelled) => (self.message.as_str(), Some("cancelled")),
        };
        for (stream, text) in [("message", message), ("thought", self.thought.as_str())] {
            if !text.is_empty() {
                let mut data = self.metadata();
                data["generation"] = json!(format!("{}:{stream}", self.turn));
                data["stream"] = json!(stream);
                data["text"] = json!(text);
                data["error"] = json!(error);
                data["interrupted"] = json!(error.is_some());
                self.record("execution.text_end", data)?;
            }
        }
        if let Some(error) = error {
            self.failure(error)?;
        }
        Ok(())
    }

    pub(super) fn failure(&self, error: &str) -> Result<()> {
        let mut data = self.metadata();
        data["error"] = json!(error);
        self.record("execution.acp_failed", data)
    }

    fn metadata(&self) -> Value {
        json!({"executor": self.executor, "turn": self.turn})
    }

    fn record(&self, kind: &str, data: Value) -> Result<()> {
        self.events
            .record(kind, self.run, data)
            .map_err(|_| "acp_progress_storage_error")
    }
}
