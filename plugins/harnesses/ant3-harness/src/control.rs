//! Native harness session control tools (`session.ask_user` and `session.wait`).

use crate::{CancellationToken, Context, Error, Result, Tool, ToolOutput, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

pub const ASK_TOOL: &str = "session.ask_user";
pub const WAIT_TOOL: &str = "session.wait";

pub const RUN_WAIT_MIN_SECONDS: i64 = 5;
pub const RUN_WAIT_REASON_CHARS: usize = 240;
pub const RUN_WAIT_MAX_SECONDS: i64 = 7 * 24 * 60 * 60;

/// A host may park this execution until the UTC epoch deadline and resume
/// with the same conversation and a fresh delivery ID.
#[derive(Clone, Serialize, Deserialize)]
pub struct TimerWait {
    pub wake_at_ms: i64,
    pub reason: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserQuestion {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_type: Option<String>,
    #[serde(default)]
    pub choices: Vec<String>,
}

impl UserQuestion {
    pub fn valid(&self) -> bool {
        let label = |value: &str, limit| !value.trim().is_empty() && value.len() <= limit;
        label(&self.prompt, 2000)
            && self.choices.len() <= 5
            && self.choices.iter().all(|choice| label(choice, 240))
            && match self.input_type.as_deref() {
                None => true,
                Some("single" | "multiple") => {
                    self.choices.len() >= 2
                        && self.choices.iter().enumerate().all(|(index, choice)| {
                            self.choices[..index]
                                .iter()
                                .all(|other| other.trim() != choice.trim())
                        })
                }
                Some("text" | "number" | "date" | "secure_confirm") => self.choices.is_empty(),
                _ => false,
            }
    }
}

pub fn control_tool(name: &str) -> Arc<dyn Tool> {
    Arc::new(Control {
        ask: name == ASK_TOOL,
    })
}

struct Control {
    ask: bool,
}

#[async_trait::async_trait]
impl Tool for Control {
    fn spec(&self) -> ToolSpec {
        if self.ask {
            ToolSpec {
                name: ASK_TOOL.into(),
                description: "Ask only for a blocking decision, alone after independent work. Use a short localized prompt. Set input_type: text for free input (e.g. city), number for a quantity, date for YYYY-MM-DD, single or multiple with 2-5 distinct choices (multiple returns a JSON array), secure_confirm for a personal yes/no confirmation only. Never request passwords, codes or secrets. Confirmation is not tool permission or proof of identity. After 15 minutes without an answer, continue safely without assuming consent or report what is missing.".into(),
                parameters: json!({"type":"object","properties":{
                    "prompt":{"type":"string","minLength":1,"maxLength":2000},
                    "input_type":{"type":"string","enum":["text","number","date","single","multiple","secure_confirm"]},
                    "choices":{"type":"array","maxItems":5,"items":{"type":"string","minLength":1,"maxLength":240}}
                },"required":["prompt"],"additionalProperties":false}),
                mutates: false,
            }
        } else {
            ToolSpec {
                name: WAIT_TOOL.into(),
                description: "Suspend this run until a timer elapses. Use for an external operation that is still pending. Call alone after receiving prior tool results. The same task resumes with its history and can recheck the existing operation. Include a short user-visible reason without credentials.".into(),
                parameters: json!({"type":"object","properties":{
                    "seconds":{"type":"integer","minimum":RUN_WAIT_MIN_SECONDS,"maximum":RUN_WAIT_MAX_SECONDS},
                    "reason":{"type":"string","minLength":1,"maxLength":240}
                },"required":["seconds","reason"],"additionalProperties":false}),
                mutates: false,
            }
        }
    }

    async fn execute(
        &self,
        _: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let content = if self.ask {
            let question = serde_json::from_value::<UserQuestion>(args)
                .ok()
                .filter(UserQuestion::valid)
                .ok_or_else(|| Error::new("invalid_arguments"))?;
            json!({"state":"waiting_for_user","question":question})
        } else {
            let wait = timer_wait(&args).ok_or_else(|| Error::new("invalid_arguments"))?;
            json!(wait)
        };
        Ok(ToolOutput {
            content,
            changed: false,
        })
    }
}

fn timer_wait(arguments: &Value) -> Option<TimerWait> {
    if arguments.as_object()?.len() != 2 {
        return None;
    }
    let seconds = arguments.get("seconds")?.as_i64()?;
    let reason = arguments.get("reason")?.as_str()?.trim();
    if !(RUN_WAIT_MIN_SECONDS..=RUN_WAIT_MAX_SECONDS).contains(&seconds)
        || reason.is_empty()
        || reason.chars().count() > RUN_WAIT_REASON_CHARS
    {
        return None;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(TimerWait {
        wake_at_ms: i64::try_from(now.as_millis()).ok()? + seconds * 1000,
        reason: reason.to_owned(),
    })
}
