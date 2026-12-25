use ant3_plugin_api::orchestrator::RunDisposition;
use serde_json::Value;

pub fn settle_run(state: &str, report: Option<&Value>) -> RunDisposition {
    let failure = report.filter(|_| state == "failed");
    let code = failure.and_then(|report| report["error"]["code"].as_str());
    let recovery_exhausted =
        failure.is_some_and(|report| report["model_recovery_exhausted"].is_object());
    let model_failure = code.filter(|code| {
        recovery_exhausted
            || code.starts_with("provider_")
            || matches!(
                *code,
                "empty_response"
                    | "malformed_tool_json"
                    | "invalid_tool_json"
                    | "invalid_provider"
                    | "invalid_model_configuration"
                    | "unsupported_provider_output"
            )
    });
    let session_failure = code == Some("session_storage");
    let state = match state {
        "completed" => "completed",
        "cancelled" => "cancelled",
        "interrupted" => "interrupted",
        _ => "failed",
    };
    let error = match state {
        "interrupted" => "interrupted_outcome_unknown",
        _ if session_failure => "session_storage",
        _ => model_failure.unwrap_or("board_run_failed"),
    };
    RunDisposition {
        state,
        error: error.into(),
        model_failure: model_failure.map(str::to_owned),
        session_failure,
        provider_unavailable: failure
            .is_some_and(crate::algorithms::division::provider_unavailable),
        retryable: state == "failed" && !session_failure && model_failure.is_none(),
    }
}

pub fn retry_claimed(disposition: &RunDisposition, task: &Value) -> bool {
    disposition.retryable
        && task["collaboration"] == true
        && !(task["id"] != task["root_id"]
            && task["workshop"]["mode"] == "swarm"
            && task["workshop"]["can_recruit"] == false)
}

pub enum ParentAction {
    Wait,
    Resume,
    Block,
}

pub fn parent_action(
    count: usize,
    completed: usize,
    failed: usize,
    required_failed: usize,
) -> ParentAction {
    if count == 0 || completed + failed < count {
        ParentAction::Wait
    } else if required_failed > 0 {
        ParentAction::Block
    } else {
        ParentAction::Resume
    }
}

pub fn completion_kind(
    task: &Value,
    report: &Value,
    artifacts: bool,
    children: bool,
) -> Option<&'static str> {
    let kind = report["completion_kind"].as_str()?;
    if !matches!(kind, "review" | "delivery" | "reply") {
        return None;
    }
    Some(
        if !task["verification"].is_null()
            || task["review_state"] == "changes_requested"
            || kind == "review"
        {
            "review"
        } else if kind == "delivery" || artifacts || children {
            "delivery"
        } else {
            "reply"
        },
    )
}

pub enum InvitationAction<'a> {
    Ignore,
    Release,
    Fail(&'a str),
    Retry,
}

pub fn invitation_action<'a>(
    disposition: &'a RunDisposition,
    original_state: &str,
    task: &Value,
    latest: bool,
    claimed: bool,
) -> InvitationAction<'a> {
    if !latest || task["state"] != "pending" || task["route_state"] != "provisioned" {
        return InvitationAction::Ignore;
    }
    if claimed {
        return InvitationAction::Release;
    }
    if let Some(error) = disposition.model_failure.as_deref() {
        return InvitationAction::Fail(error);
    }
    if task["collaboration"] == true && matches!(original_state, "completed" | "failed") {
        InvitationAction::Retry
    } else {
        InvitationAction::Fail("board_agent_did_not_claim")
    }
}
