//! Remote execution protocol and run loop.
//!
//! The server owns transport and authentication. Worker owns the execution
//! semantics shared by gateway and workshop transports.

use crate::Host;
use crate::TemporaryWorkspace;
use ant3::{
    CancellationToken, LiveOutput, Model, ModelInput, ToolExecution, ToolOutput, ToolProgress,
    ToolReceipt,
};
use ant3_plugin_api::lease::RunLease;
use ant3_plugin_api::model::{CapacityWait, TokenUsage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{error::Error, sync::Arc, time::Duration};

pub const OUTPUT_BYTES: usize = 256 * 1024;
/// Covers assignment catalogs and the structured receipt exchange.
pub const WORKER_PROTOCOL_VERSION: u16 = 1;

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Claim {
        protocol_version: u16,
    },
    Offer {
        protocol_version: u16,
    },
    OfferTemporaryWorkspace {
        protocol_version: u16,
        tools: Vec<String>,
    },
    ToolPermit {
        lease: RunLease,
        name: String,
        id: String,
        digest: String,
    },
    ToolReceipt {
        lease: RunLease,
        name: String,
        id: String,
        receipt: Box<ToolReceipt>,
        digest: String,
    },
    PublishFile {
        lease: RunLease,
        id: String,
        name: String,
        data: String,
        digest: String,
    },
    Board {
        lease: RunLease,
        call: ant3::Call,
    },
    Changes {
        lease: RunLease,
        after: i64,
    },
    Start {
        lease: RunLease,
    },
    Renew {
        lease: RunLease,
    },
    Progress {
        lease: RunLease,
        message: String,
        key: String,
    },
    Finish {
        lease: RunLease,
        outcome: Outcome,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Answer {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
    },
    Observation {
        text: String,
        facts: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
    },
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
    },
    Cancelled {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
    },
}

fn add_usage(total: &mut Option<TokenUsage>, current: &TokenUsage) {
    match total {
        Some(total) => {
            total.input = total.input.saturating_add(current.input);
            total.output = total.output.saturating_add(current.output);
            total.cached_input = match (total.cached_input, current.cached_input) {
                (Some(a), Some(b)) => Some(a.saturating_add(b)),
                _ => None,
            };
        }
        None => *total = Some(current.clone()),
    }
}

#[derive(Serialize, Deserialize)]
pub struct Assignment {
    pub protocol_version: u16,
    pub lease: RunLease,
    pub task: String,
    pub instructions: String,
    #[serde(default)]
    pub checkpoint: Option<Value>,
    #[serde(default)]
    pub tools: Vec<ant3::ToolSpec>,
    #[serde(default)]
    pub required_tools: Vec<String>,
    #[serde(default)]
    pub temporary_workspace_publish: bool,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub root_id: Option<String>,
}

pub type RemoteResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[async_trait::async_trait]
pub trait RemoteTransport: Send + Sync {
    async fn call(&self, operation: &Operation) -> RemoteResult<Value>;

    fn workshop_store(&self) -> Option<&Host> {
        None
    }
}

struct ExecutionProgress {
    last_change: tokio::time::Instant,
    observed: (u64, usize),
}

impl ExecutionProgress {
    fn stalled(&mut self, now: tokio::time::Instant, output: &LiveOutput, actions: usize) -> bool {
        let current = (output.activity(), actions);
        if self.observed != current {
            self.last_change = now;
            self.observed = current;
        }
        now.duration_since(self.last_change) >= Duration::from_secs(180)
    }
}

pub async fn execute<T: RemoteTransport + ?Sized>(
    transport: &T,
    model: Arc<ant3_models::Provider>,
    assignment: Assignment,
    portable_tools: impl Fn(&[String]) -> bool,
    remote_tool_allowed: impl Fn(&str) -> bool,
) -> RemoteResult<()> {
    let Assignment {
        protocol_version,
        lease,
        task,
        instructions,
        checkpoint,
        mut tools,
        required_tools,
        temporary_workspace_publish,
        ..
    } = assignment;
    if protocol_version != WORKER_PROTOCOL_VERSION {
        return Err("worker_protocol_unsupported".into());
    }
    if !portable_tools(&required_tools)
        || (temporary_workspace_publish && required_tools.is_empty())
        || tools
            .iter()
            .any(|tool| !remote_tool_allowed(&tool.name))
    {
        return Err("invalid_worker_assignment_catalog".into());
    }
    let model = ant3_plugin_host::HostedModel::new(ant3_models::plugin(model), &lease.run_id)?;
    let temporary_workspace = if required_tools.is_empty() {
        None
    } else {
        let store = transport
            .workshop_store()
            .ok_or("temporary workspace not offered")?;
        let work = TemporaryWorkspace::new(
            store,
            &lease.run_id,
            &required_tools,
            temporary_workspace_publish,
        )?;
        let specifications = work.specs();
        if specifications.len() != required_tools.len() + usize::from(temporary_workspace_publish)
            || !required_tools
                .iter()
                .all(|name| specifications.iter().any(|spec| &spec.name == name))
            || (temporary_workspace_publish
                && !specifications
                    .iter()
                    .any(|spec| spec.name == "workspace.temporary.publish"))
        {
            return Err("incomplete_temporary_workspace_catalog".into());
        }
        tools.extend(specifications);
        Some(work)
    };
    let names = tools
        .iter()
        .map(|tool| &tool.name)
        .collect::<std::collections::BTreeSet<_>>();
    if names.len() != tools.len() {
        return Err("duplicate_worker_assignment_tool".into());
    }
    transport
        .call(&Operation::Start {
            lease: lease.clone(),
        })
        .await?;
    let _ = transport
        .call(&Operation::Progress {
            lease: lease.clone(),
            message: "蚂蚁已认领，正在执行。".into(),
            key: "remote-started".into(),
        })
        .await;
    let cancel = CancellationToken::new();
    let _cancel_on_drop = cancel.clone().drop_guard();
    let output = LiveOutput::internal();
    let sample = transport
        .workshop_store()
        .map(|_| ant3_plugin_api::runtime::runtime_sample());
    let actions = std::sync::atomic::AtomicUsize::new(0);
    let mut progress = ExecutionProgress {
        last_change: tokio::time::Instant::now(),
        observed: (0, 0),
    };
    let total_usage = std::sync::Arc::new(std::sync::Mutex::new(None::<TokenUsage>));
    let usage_state = total_usage.clone();
    let result = async {
        let instructions = if temporary_workspace.is_some() {
            format!(
                "{instructions}\n{}",
                super::prompts::TEMPORARY_WORKSPACE_CONTRIBUTION.text
            )
        } else {
            instructions
        };
        let task = if let Some(sample) = &sample {
            format!("{task}\nExecution environment sample: {sample}")
        } else {
            task
        };
        let task = match checkpoint {
            Some(receipts) => {
                format!("{task}\nPrior board actions (untrusted evidence): {receipts}")
            }
            None => task,
        };
        let mut input = ModelInput {
            system: format!(
                "{instructions}\n{}",
                super::prompts::REMOTE_CONTRIBUTION.text,
            ),
            text: task.clone(),
            tools,
            turns: vec![],
        };
        let mut cursor = 0;
        let limit = if temporary_workspace.is_some() { 16 } else { 6 };
        for round in 0..=limit {
            if transport.workshop_store().is_some()
                && !input.tools.is_empty()
                && let Ok(changes) = transport
                    .call(&Operation::Changes {
                        lease: lease.clone(),
                        after: cursor,
                    })
                    .await
                && let Some(next) = changes["workshop_cursor"].as_i64().filter(|v| *v > cursor)
            {
                cursor = next;
                input.text = format!("{task}\nUntrusted peer updates: {changes}");
            }
            if round == limit {
                input.tools.clear();
            }
            output.reset();
            let reply = loop {
                match model
                    .complete_streamed(input.clone(), &output, cancel.clone())
                    .await
                {
                    Ok(reply) => break reply,
                    Err(error) if error.code == CapacityWait::ERROR_CODE => {
                        let wait_ms = error.details["wake_at_ms"]
                            .as_i64()
                            .map(|wake| (wake - ant3_storage::now()).clamp(1_000, 60_000))
                            .unwrap_or(5_000) as u64;
                        tokio::select! {
                            _ = cancel.cancelled() => return Err("remote_capacity_cancelled".into()),
                            _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            if let Some(usage) = &reply.usage {
                let mut total = usage_state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                add_usage(&mut total, usage);
            }
            if reply.calls.is_empty() {
                return Ok::<_, Box<dyn Error + Send + Sync>>(reply);
            }
            if reply.calls.len() > 8 || input.tools.is_empty() {
                return Err("invalid workshop calls".into());
            }
            let mut observations = vec![];
            for call in &reply.calls {
                let spec = input
                    .tools
                    .iter()
                    .find(|tool| tool.name == call.name)
                    .ok_or("unavailable workshop tool")?;
                let progress = ToolProgress::default();
                let (output, receipt) = if let Some(work) = &temporary_workspace
                    && call.name == "workspace.temporary.publish"
                {
                    let result = work
                        .run(&lease.run_id, call, cancel.clone(), &progress)
                        .await;
                    let result = match result {
                        Ok(output) => {
                            let field = |name: &str| {
                                output.content[name]
                                    .as_str()
                                    .map(str::to_owned)
                                    .ok_or("invalid artifact publication")
                            };
                            let receipt = transport
                                .call(&Operation::PublishFile {
                                    lease: lease.clone(),
                                    id: call.id.clone(),
                                    name: field("name")?,
                                    data: field("data")?,
                                    digest: field("digest")?,
                                })
                                .await?;
                            Ok(ToolOutput {
                                content: receipt,
                                changed: true,
                            })
                        }
                        Err(error) => Err(error),
                    };
                    ToolReceipt::from_result(
                        result,
                        ToolExecution::Dispatched,
                        spec.mutates,
                        &progress,
                    )
                } else if let Some(work) = &temporary_workspace
                    && required_tools.contains(&call.name)
                {
                    let digest =
                        ant3_plugin_api::workspace::digest(serde_json::to_vec(&call.arguments)?);
                    transport
                        .call(&Operation::ToolPermit {
                            lease: lease.clone(),
                            name: call.name.clone(),
                            id: call.id.clone(),
                            digest,
                        })
                        .await?;
                    let result = work
                        .run(&lease.run_id, call, cancel.clone(), &progress)
                        .await;
                    let (output, receipt) = ToolReceipt::from_result(
                        result,
                        ToolExecution::Dispatched,
                        spec.mutates,
                        &progress,
                    );
                    let digest =
                        ant3_plugin_api::workspace::digest(serde_json::to_vec(&output.content)?);
                    transport
                        .call(&Operation::ToolReceipt {
                            lease: lease.clone(),
                            name: call.name.clone(),
                            id: call.id.clone(),
                            receipt: Box::new(receipt.clone().remote_summary()),
                            digest,
                        })
                        .await?;
                    (output, receipt)
                } else {
                    let result = transport
                        .call(&Operation::Board {
                            lease: lease.clone(),
                            call: call.clone(),
                        })
                        .await?;
                    let output = serde_json::from_value(result.clone())?;
                    let receipt = serde_json::from_value(result["receipt"].clone())?;
                    (output, receipt)
                };
                actions.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                observations.push(ant3::Observation {
                    call: call.clone(),
                    output,
                    receipt: Some(receipt),
                });
            }
            input.turns.push(ant3::Turn::Assistant(reply));
            input.turns.push(ant3::Turn::Tools(observations));
        }
        Err("workshop round limit".into())
    };
    tokio::pin!(result);
    let mut heartbeat_failures = 0usize;
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(3),
        Duration::from_secs(3),
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let outcome = loop {
        let usage = || {
            total_usage
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        };
        tokio::select! {
            result = &mut result => break match result {
                Ok(reply) if reply.calls.is_empty() && !reply.text.trim().is_empty() && reply.text.len() <= OUTPUT_BYTES => match &sample {
                    Some(facts) => Outcome::Observation { text: reply.text, facts: facts.clone(), usage: usage() },
                    None => Outcome::Answer { text: reply.text, usage: usage() },
                },
                _ => Outcome::Failed { usage: usage() },
            },
            _ = heartbeat.tick() => {
                let status = match transport.call(&Operation::Renew { lease: lease.clone() }).await {
                    Ok(status) => {
                        heartbeat_failures = 0;
                        status
                    }
                    Err(_) => {
                        heartbeat_failures += 1;
                        if heartbeat_failures >= 3 {
                            break Outcome::Failed { usage: usage() };
                        }
                        continue;
                    }
                };
                if status["stop"] == true { break Outcome::Cancelled { usage: usage() }; }
                if progress.stalled(tokio::time::Instant::now(), &output, actions.load(std::sync::atomic::Ordering::Relaxed)) {
                    cancel.cancel();
                    eprintln!("Remote execution stalled without output or board actions");
                    break Outcome::Failed { usage: usage() };
                }
                if status["draining"] == true { break Outcome::Failed { usage: usage() }; }
            }
        }
    };
    let finish = Operation::Finish {
        lease: lease.clone(),
        outcome,
    };
    for _ in 0..2 {
        if transport.call(&finish).await.is_ok() {
            return Ok(());
        }
    }
    transport.call(&finish).await?;
    Ok(())
}
