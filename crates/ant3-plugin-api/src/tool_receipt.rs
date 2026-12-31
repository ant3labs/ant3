use super::{Error, ToolOutput, ToolProgress};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolExecution {
    NotStarted,
    Dispatched,
    Reused,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Returned,
    Running,
    Error,
    Cancelled,
}

impl ToolOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Returned => "returned",
            Self::Running => "running",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolEffect {
    None,
    Committed,
    Possible,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRetry {
    CorrectArguments,
    SafeAfterRefresh,
    InspectEffects,
    DoNotRetry,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ToolFailure {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ToolReferences {
    /// Opaque evidence references are valid within the producing Run.
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reuse_scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_registration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_status: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ToolReceipt {
    pub outcome: ToolOutcome,
    pub execution: ToolExecution,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_started: Option<bool>,
    pub effect: ToolEffect,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<ToolRetry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ToolFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<ToolReferences>,
}

impl ToolReceipt {
    pub fn from_output(
        output: &ToolOutput,
        execution: ToolExecution,
        mutates: bool,
        progress: &ToolProgress,
        rejection: Option<ToolRetry>,
    ) -> Self {
        let content = &output.content;
        let field = |key: &str| content[key].as_str().map(str::to_owned);
        let exit_code = content["exit_code"].as_i64();
        let error_code = content["error"]
            .as_str()
            .or_else(|| content["error"]["code"].as_str());
        let outcome = if content["cancelled"] == true || error_code == Some("cancelled") {
            ToolOutcome::Cancelled
        } else if !content["error"].is_null()
            || content["success"] == false
            || exit_code.is_some_and(|n| n != 0)
        {
            ToolOutcome::Error
        } else if content["running"] == true {
            ToolOutcome::Running
        } else {
            ToolOutcome::Returned
        };
        let command_started = progress.command_started();
        let failed = matches!(outcome, ToolOutcome::Error | ToolOutcome::Cancelled);
        let execution = if rejection.is_some() {
            ToolExecution::NotStarted
        } else {
            execution
        };
        // A shell exit code confirms process status, not a change in its target scope.
        let effect = if progress.has_committed_effect()
            || (output.changed && !progress.needs_effect_observation())
        {
            ToolEffect::Committed
        } else if execution == ToolExecution::Unknown || content["outcome_unknown"] == true {
            ToolEffect::Unknown
        } else if execution == ToolExecution::NotStarted
            || !mutates
            || command_started == Some(false)
        {
            ToolEffect::None
        } else if failed && command_started.is_none() {
            ToolEffect::Unknown
        } else {
            ToolEffect::Possible
        };
        let retry = failed.then(|| match effect {
            ToolEffect::None => rejection.unwrap_or(ToolRetry::DoNotRetry),
            _ => ToolRetry::InspectEffects,
        });
        let error = failed.then(|| ToolFailure {
            code: error_code
                .unwrap_or_else(|| {
                    if outcome == ToolOutcome::Cancelled {
                        "cancelled"
                    } else if exit_code.is_some_and(|n| n != 0) {
                        "command_exit_nonzero"
                    } else {
                        "tool_failed"
                    }
                })
                .to_owned(),
            message: field("message")
                .or_else(|| content["error"]["message"].as_str().map(str::to_owned)),
            details: content
                .get("details")
                .or_else(|| content["error"].get("details"))
                .cloned()
                .unwrap_or(Value::Null),
        });
        let source_ref = field("source_ref");
        let search_ref = field("search_ref");
        let references = (source_ref.is_some() || search_ref.is_some()).then(|| ToolReferences {
            scope: "run".into(),
            source_ref,
            search_ref,
            reuse_scope: field("reuse_scope"),
            source_registration: field("source_registration"),
            source_status: field("source_status"),
        });
        Self {
            outcome,
            execution,
            command_started,
            effect,
            retry,
            exit_code,
            error,
            references,
        }
    }

    pub fn from_result(
        result: super::Result<ToolOutput>,
        execution: ToolExecution,
        mutates: bool,
        progress: &ToolProgress,
    ) -> (ToolOutput, Self) {
        let (output, rejection) = match result {
            Ok(output) => (output, None),
            Err(error) => {
                if error.effect == Some(ToolEffect::Committed) {
                    progress.effect_committed();
                }
                let confirmed_none = error.effect == Some(ToolEffect::None);
                let uncertain = mutates
                    && error.code == "cancelled"
                    && error.rejected.is_none()
                    && !confirmed_none
                    && progress.command_started() != Some(false);
                let output = Self::error_output(&error, uncertain);
                if confirmed_none {
                    let mut receipt =
                        Self::from_output(&output, execution, false, progress, error.rejected);
                    if error.rejected.is_none() {
                        receipt.execution = execution;
                    }
                    return (output, receipt);
                }
                (output, error.rejected)
            }
        };
        let receipt = Self::from_output(&output, execution, mutates, progress, rejection);
        (output, receipt)
    }

    /// Cross-device receipts contain facts, never raw arguments, outputs or errors.
    pub fn remote_summary(mut self) -> Self {
        self.references = None;
        if let Some(error) = &mut self.error {
            if error.code.len() > 96
                || !error
                    .code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                error.code = "remote_tool_failed".into();
            }
            error.message = None;
            error.details = Value::Null;
        }
        self
    }

    pub fn error_output(error: &Error, uncertain: bool) -> ToolOutput {
        let mut content =
            serde_json::json!({"error":error.code,"message":error.message,"details":error.details});
        if uncertain {
            content["outcome_unknown"] = true.into();
        }
        ToolOutput {
            content,
            changed: false,
        }
    }
}
