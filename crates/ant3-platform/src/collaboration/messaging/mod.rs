//! Durable local Outbox/Inbox and explicit first-party organization capability.
pub use crate::core_host::tools::messaging_package as package;
use crate::store::Store;
use ant3_plugin_api::identity::valid_name;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde_json::{Value, json};

pub use crate::core_host::messaging::{MessageAction, MessageInput, MessageQuery};
/// Only the host constructs AgentRun. HTTP/MCP bodies never accept sender identity.
#[derive(Clone, Copy)]
pub enum Sender<'a> {
    Operator,
    AgentRun(&'a str),
}
fn valid_key(key: &str) -> PResult<()> {
    if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
        Err(fault(400, "invalid_idempotency_key"))
    } else {
        Ok(())
    }
}
impl Store {
    pub fn send_message(
        &self,
        sender: Sender<'_>,
        recipient: &str,
        input: &MessageInput,
        key: &str,
    ) -> PResult<Value> {
        valid_key(key)?;
        if !valid_name(recipient)
            || input.text.trim().is_empty()
            || input.text.len() > crate::core_host::limits::AGENT_MESSAGE_BYTES
            || [&input.correlation_id, &input.causation_id]
                .into_iter()
                .flatten()
                .any(|s| !valid_name(s))
        {
            return Err(fault(400, "invalid_message"));
        }
        self.reconcile_lifecycle()?;
        let namespace = match sender {
            Sender::Operator => "operator".to_owned(),
            Sender::AgentRun(run) => format!("run:{run}"),
        };
        let command_key = format!("message:{namespace}:{recipient}:{key}");
        let fingerprint = serde_json::to_string(input)?;
        if let Some(receipt) = self
            .database()
            .message_command(&command_key, &fingerprint)?
        {
            return Ok(receipt);
        }
        self.database()
            .send_message(&ant3_storage::repositories::messages::SendMessageCommand {
                command_key: &command_key,
                fingerprint: &fingerprint,
                operator: matches!(sender, Sender::Operator),
                sender_run: match sender {
                    Sender::Operator => None,
                    Sender::AgentRun(run) => Some(run),
                },
                recipient,
                text: &input.text,
                correlation_id: input.correlation_id.as_deref(),
                causation_id: input.causation_id.as_deref(),
                max_run_messages: crate::core_host::limits::MESSAGES_PER_RUN,
                max_pending_total: crate::core_host::limits::MESSAGES_PENDING_TOTAL,
                max_pending_recipient: crate::core_host::limits::MESSAGES_PENDING_PER_RECIPIENT,
                max_correlation_messages: crate::core_host::limits::MESSAGES_PER_CORRELATION,
                max_causal_depth: crate::core_host::limits::MESSAGE_CAUSAL_DEPTH,
                at: now(),
            })
    }
    pub fn message(&self, id: &str) -> PResult<Value> {
        self.database().message(id)
    }
    pub fn messages(&self, query: &MessageQuery) -> PResult<Value> {
        let limit = query
            .limit
            .unwrap_or(crate::core_host::limits::MESSAGE_DEFAULT_PAGE);
        if query.after < 0
            || !(1..=crate::core_host::limits::MESSAGE_MAX_PAGE).contains(&limit)
            || query.instance_id.as_ref().is_some_and(|id| !valid_name(id))
            || query
                .direction
                .as_ref()
                .is_some_and(|s| !["inbox", "outbox"].contains(&s.as_str()))
            || query.direction.is_some() && query.instance_id.is_none()
        {
            return Err(fault(400, "invalid_message_query"));
        }
        let direction = query.direction.as_deref().unwrap_or("inbox");
        let (rows, next, more) = self.database().messages(
            query.after,
            limit,
            query.instance_id.as_deref(),
            direction,
        )?;
        Ok(json!({"messages":rows,"next_cursor":next,"has_more":more}))
    }
    pub fn recent_messages(&self) -> PResult<Vec<Value>> {
        self.database()
            .recent_messages(crate::core_host::limits::MESSAGE_MAX_PAGE)
    }
    pub fn message_action(&self, id: &str, action: &MessageAction, key: &str) -> PResult<Value> {
        valid_key(key)?;
        if !["discard", "resolve"].contains(&action.action.as_str())
            || action.note.trim().is_empty()
            || action.note.len() > crate::core_host::limits::MESSAGE_DISPOSITION_BYTES
        {
            return Err(fault(400, "invalid_message_action"));
        }
        let key = format!("message-action:{id}:{key}");
        let fingerprint = json!({"action":action.action,"note":action.note}).to_string();
        self.database().apply_message_action(
            id,
            &action.action,
            &action.note,
            &key,
            &fingerprint,
            now(),
        )
    }
    pub fn reconcile_messages(&self) -> PResult<()> {
        self.reconcile_lifecycle()?;
        self.database().reconcile_messages(now())
    }
}
