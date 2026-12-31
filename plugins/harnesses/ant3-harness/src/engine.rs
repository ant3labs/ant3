//! Bounded model/tool execution and durable session settlement.
use crate::context::SessionBudget;
use crate::*;
use ant3_plugin_api::model::{CapacityWait, ContextSettings, FailureKind, ModelPurpose};
use ant3_plugin_api::tool::model_tool_name;
use serde_json::json;
use std::{
    collections::{BTreeSet, VecDeque},
    future::Future,
    sync::Arc,
    task::Poll,
    time::Instant,
};


fn dispatch_effect_policy(
    registry: &Registry,
    name: &str,
    admitted: &[ToolSpec],
) -> ant3_plugin_api::tool::ToolEffectPolicy {
    registry
        .tools
        .get(name)
        .map(|tool| tool.effect_policy())
        .unwrap_or_else(|| {
            if admitted
                .iter()
                .find(|spec| spec.name == name)
                .is_some_and(|spec| spec.mutates)
            {
                ant3_plugin_api::tool::ToolEffectPolicy::Effectful
            } else {
                ant3_plugin_api::tool::ToolEffectPolicy::ReadOnly
            }
        })
}

fn command_control(name: &str) -> bool {
    matches!(name, "shell.output" | "shell.input" | "shell.stop")
}

fn skill_management(name: &str) -> bool {
    matches!(name, "skill.list" | "skill.save")
}

const MODEL_RETRY_SECONDS: [u64; 5] = [1, 2, 4, 8, 16];

fn transient_model_error(code: &str) -> bool {
    matches!(
        code,
        "provider_timeout"
            | "provider_network_error"
            | "provider_stream_error"
            | "provider_http_408"
            | "provider_http_429"
    ) || code
        .strip_prefix("provider_http_")
        .and_then(|s| s.parse::<u16>().ok())
        .is_some_and(|status| (500..600).contains(&status))
}

async fn retry_model<T, F: Future<Output = Result<T>>, N: Future<Output = Result<()>>>(
    cancel: &CancellationToken,
    durable_recovery: bool,
    mut request: impl FnMut() -> F,
    notify: impl Fn(Value) -> N,
) -> Result<T> {
    // Board Runs use the durable wait queue as their single retry owner.
    if durable_recovery {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        return request().await.map_err(|mut error| {
            if FailureKind::from_error(&error).is_none() && transient_model_error(&error.code) {
                if !error.details.is_object() {
                    *error.details = json!({});
                }
                error.details["model_failure"] = json!(FailureKind::Transport);
            }
            error
        });
    }
    let mut delays = MODEL_RETRY_SECONDS.into_iter().enumerate();
    loop {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let error = match request().await {
            Err(error)
                if FailureKind::from_error(&error).map_or_else(
                    || transient_model_error(&error.code),
                    |kind| matches!(kind, FailureKind::Transport | FailureKind::Capacity | FailureKind::RateLimit)
                        && transient_model_error(&error.code),
                ) =>
            {
                error
            }
            result => return result,
        };
        let Some((index, seconds)) = delays.next() else {
            return Err(error);
        };
        let progress = json!({"retry":index+1, "max_retries":MODEL_RETRY_SECONDS.len(),
            "delay_seconds":seconds, "error_code":error.code});
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::new("cancelled")),
            _ = async {
                let _ = tokio::time::timeout(Duration::from_secs(1), notify(progress)).await;
                tokio::time::sleep(Duration::from_secs(seconds)).await;
            } => {}
        }
    }
}

// Compare complete model rounds, ignoring provider-generated call IDs.
#[derive(Default)]
struct Repetitions(VecDeque<u64>);

fn projection_fingerprints(input: &ModelInput) -> Result<Vec<u64>> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    fn fingerprint(value: &impl serde::Serialize) -> Result<u64> {
        let mut hash = DefaultHasher::new();
        serde_json::to_vec(value)
            .map_err(|_| Error::new("protocol"))?
            .hash(&mut hash);
        Ok(hash.finish())
    }
    let mut prefix = Vec::with_capacity(input.turns.len() + 1);
    prefix.push(fingerprint(&(&input.text, &input.system, &input.tools))?);
    for turn in &input.turns {
        prefix.push(fingerprint(turn)?);
    }
    Ok(prefix)
}

impl Repetitions {
    fn record(&mut self, batch: &[Observation]) -> usize {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut signature = DefaultHasher::new();
        for item in batch {
            let output = &item.output.content;
            let name = item.call.name.as_str();
            let deterministic = matches!(name, "file.read" | "file.grep" | "file.find")
                || matches!(
                    output["error"].as_str(),
                    Some(
                        "edit_no_match"
                            | "edit_ambiguous"
                            | "edit_overlap"
                            | "patch_context_mismatch"
                            | "edit_conflict"
                            | "invalid_arguments"
                    )
                );
            if !deterministic
                || item.output.changed
                || output["running"] == true
                || matches!(
                    name,
                    "shell.output" | "shell.input" | "shell.stop" | "shell.start" | "shell.session" | "shell.run" | WAIT_TOOL | ASK_TOOL
                )
            {
                self.0.clear();
                return 0;
            }
            (&item.call.name, &item.call.arguments, output).hash(&mut signature);
        }
        if self.0.len() == 20 {
            self.0.pop_front();
        }
        self.0.push_back(signature.finish());
        let history = self.0.make_contiguous();
        (1..=4)
            .map(|period| {
                let mut chunks = history.rchunks_exact(period);
                let Some(pattern) = chunks.next() else {
                    return 0;
                };
                1 + chunks.take_while(|chunk| *chunk == pattern).count()
            })
            .max()
            .unwrap_or(0)
    }
}

pub struct Ant {
    timer_wait: bool,
    user_input: bool,
    registry: Registry,
    limits: Limits,
    trace: trace::Trace,
    context_settings: ContextSettings,
    task_context: String,
    cache_scope: Option<String>,
}
impl Ant {
    fn tool_not_allowed(&self, task: &AgentProfile, name: &str) -> Error {
        let denied = Error::new("tool_not_allowed");
        if let Some(tool) = task.tools.iter().find(|tool| tool.as_str() == name || model_tool_name(tool) == name) {
            let visible = model_tool_name(tool);
            let hint = if command_control(tool) {
                "Start an authorized background command first. Its receipt includes a command_id.".into()
            } else if skill_management(tool) {
                "Load skill_creator for an explicit request to manage a custom skill.".into()
            } else {
                format!("Use the visible function {visible}, or load it via tool_search({}).", json!({"names":[visible]}))
            };
            return denied.explain(hint, json!({"reason":"not_loaded","candidates":[tool]}))
                .before_execution(ToolRetry::CorrectArguments);
        }
        if task.skills.iter().any(|skill| skill == name) {
            return denied.explain(
                format!("This is a skill. Call load_skill({}).", json!({"name":name})),
                json!({"reason":"skill_name"}),
            );
        }
        if self.registry.tools.contains_key(name) {
            return denied.explain("This tool is not authorized for this task. Do not retry it.",
                json!({"reason":"not_authorized"}));
        }
        // Suggestions never change dispatch or reveal another task's tools.
        let hint = name.strip_prefix("ant3-").unwrap_or(name).replace('-', ".");
        let suffix = format!(".{hint}");
        let candidates: Vec<_> = task.tools.iter()
            .filter(|tool| tool.replace('-', ".") == hint || tool.ends_with(&suffix))
            .take(5).collect();
        denied.explain(
            "Unrecognized function name. Use an exact visible function identifier. For a missing function use tool_search with the intended action. This error does not imply a permission denial.",
            json!({"reason":"unknown_name","candidates":candidates}),
        ).before_execution(ToolRetry::CorrectArguments)
    }
    pub fn new(registry: Registry, limits: Limits) -> Self {
        Self {
            timer_wait: false,
            user_input: false,
            registry,
            limits,
            trace: trace::Trace::default(),
            context_settings: ContextSettings::default(),
            task_context: String::new(),
            cache_scope: None,
        }
    }
    /// Enable durable timer requests for a host that can park and resume runs.
    pub fn with_timer_wait(mut self) -> Self {
        self.timer_wait = true;
        self
    }
    pub fn with_user_input(mut self) -> Self {
        self.user_input = true;
        self
    }
    /// Context policy values come from host settings; the kernel resolves them
    /// with the selected model's raw limits.
    pub fn with_context_settings(mut self, settings: ContextSettings) -> Self {
        self.context_settings = settings;
        self
    }
    /// Append per-run data after reusable instructions, sections and skill descriptions.
    pub fn with_task_context(mut self, context: String) -> Self {
        self.task_context = context;
        self
    }
    /// A routing hint only. Independent sessions never read one another's turns.
    pub fn with_cache_scope(mut self, scope: Option<&str>) -> Self {
        self.cache_scope = scope.filter(|s| !s.is_empty()).map(str::to_owned);
        self
    }
    /// Every event this harness produced, newest last. Trace is owned by the
    /// harness, so it needs no capability or host setup.
    pub fn trace_events(&self) -> Vec<trace::TraceEvent> {
        self.trace.events()
    }
    async fn emit(
        &self,
        ctx: &Context,
        sequence: &tokio::sync::Mutex<u32>,
        kind: &str,
        data: Value,
    ) -> Result<()> {
        let mut sequence = sequence.lock().await;
        let event = Event {
            sequence: *sequence,
            kind: kind.into(),
            data,
        };
        *sequence += 1;
        self.trace(ctx, kind, event.data.clone()).await;
        for observer in &self.registry.observers {
            observer.on_event(ctx, &event).await?;
        }
        Ok(())
    }
    async fn trace(&self, ctx: &Context, kind: &str, data: Value) {
        if matches!(
            kind,
            "compaction_started"
                | "compaction_completed"
                | "compaction_failed"
                | "compaction_fallback"
                | "context_calibration"
        ) {
            let mut observed = data.clone();
            if kind == "compaction_started"
                && let Some(object) = observed.as_object_mut()
            {
                // Trace retains the full request for local inspection; durable
                // diagnostics only need boundaries, counts and targets.
                object.remove("input");
            }
            let event = Event {
                sequence: 0,
                kind: kind.to_owned(),
                data: observed,
            };
            for observer in &self.registry.observers {
                let _ = observer.on_event(ctx, &event).await;
            }
        }
        let event = trace::TraceEvent::new(ctx, kind, data);
        self.trace.push(event.clone());
        if let Some(sink) = &self.registry.trace {
            let _ = tokio::time::timeout(Duration::from_secs(2), sink.record(event)).await;
        }
    }
    /// Execute an isolated turn. Use `run_session` for a continuing conversation.
    pub async fn run(
        &self,
        event: InboundEvent,
        model: &str,
        cancel: CancellationToken,
    ) -> Result<Report> {
        self.run_session(
            &session::MemorySessionStore::default(),
            "ephemeral",
            event,
            model,
            cancel,
        )
        .await
    }
    pub async fn run_session(
        &self,
        store: &dyn session::SessionStore,
        session_id: &str,
        event: InboundEvent,
        model: &str,
        cancel: CancellationToken,
    ) -> Result<Report> {
        if session_id.is_empty() || session_id.len() > 1024 || event.id.is_empty() {
            return Err(Error::new("input_limit"));
        }
        let request = self
            .registry
            .sources
            .get(&event.source)
            .ok_or_else(|| Error::new("unknown_source"))?
            .decode(&event)?;
        if request.text.trim().is_empty() {
            return Err(Error::new("empty_input"));
        }
        let task = self
            .registry
            .tasks
            .get(&request.task)
            .ok_or_else(|| Error::new("unknown_task"))?;
        let model_id = model.to_owned();
        let model = self
            .registry
            .models
            .get(model)
            .ok_or_else(|| Error::new("unknown_model"))?;
        let mut limits = model.context_limits();
        let mut budget = context::ContextBudget::resolve(&self.context_settings, &limits)?;
        let model_metadata = model.metadata();
        let mut tools = task
            .tools
            .iter()
            .map(|n| {
                self.registry
                    .tools
                    .get(n)
                    .map(|t| t.spec())
                    .ok_or_else(|| Error::new("unknown_tool"))
            })
            .collect::<Result<Vec<_>>>()?;
        let progressive = self.registry.has_service("progressive-tools");
        let available_tools = tools.clone();
        if progressive {
            tools.clear();
            let initial = self.registry.service::<Vec<String>>("progressive-tools")?;
            tools.extend(
                available_tools
                    .iter()
                    .filter(|t| {
                        initial.contains(&t.name) || task.required_tool.as_ref() == Some(&t.name)
                    })
                    .cloned(),
            );
            let mut names: Vec<_> = available_tools.iter()
                .filter(|tool| !command_control(&tool.name) && !skill_management(&tool.name))
                .map(|tool| model_tool_name(&tool.name))
                .collect();
            names.sort_unstable();
            names.dedup();
            tools.push(ToolSpec {
                name: "tool_load".into(),
                description: crate::prompts::TOOL_LOAD_DESCRIPTION.text.into(),
                parameters: json!({"type":"object","properties":{
                    "query":{"type":"string","minLength":1,"maxLength":200,"description":"Search the names and descriptions of authorized tools."},
                    "names":{"type":"array","description":"Exact tool names returned by discovery.","minItems":1,"maxItems":8,"items":{"type":"string","enum":names}}
                },"additionalProperties":false}),
                mutates: false,
            });
        }
        let wait_tool = crate::control::control_tool(WAIT_TOOL);
        let ask_tool = crate::control::control_tool(ASK_TOOL);
        if self.timer_wait {
            if available_tools.iter().any(|tool| tool.name == WAIT_TOOL) {
                return Err(Error::new("reserved_tool_name"));
            }
            tools.push(wait_tool.spec());
        }
        if self.user_input {
            if available_tools.iter().any(|tool| tool.name == ASK_TOOL) {
                return Err(Error::new("reserved_tool_name"));
            }
            tools.push(ask_tool.spec());
        }
        if task
            .required_tool
            .as_ref()
            .is_some_and(|n| !task.tools.contains(n))
        {
            return Err(Error::new("invalid_task"));
        }
        let ctx = Context {
            run_id: uuid::Uuid::new_v4().to_string(),
            source: event.source,
            event_id: event.id,
            call_id: String::new(),
            task: request.task,
            original_text: request.text.clone(),
            metadata: event.payload.get("context").cloned().unwrap_or(Value::Null),
        };
        let delivery = serde_json::to_string(&(&ctx.source, &ctx.event_id))
            .map_err(|_| Error::new("protocol"))?;
        let run_group = ctx.event_id.rsplit_once(":resume:")
            .filter(|(_, part)| part.parse::<u32>().is_ok())
            .map_or(ctx.event_id.as_str(), |(run, _)| run).to_owned();
        let mut session = store.load(session_id).await?;
        session.ensure_supported()?;
        if session.active_run.is_some() {
            return Err(Error::new("session_busy"));
        }
        let durable_model_recovery = event.payload["durable_model_recovery"] == true;
        let resume_model_capacity = event.payload["resume_model_capacity"] == true;
        let portable_history_before = event.payload["portable_history_before"]
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .filter(|&index| index <= session.turns.len())
            .or_else(|| session.requests.last().and_then(|last| last.portable_history_before));
        let mut fingerprint_input = event.payload.clone();
        if let Some(object) = fingerprint_input.as_object_mut() {
            object.remove("durable_model_recovery");
            object.remove("resume_model_capacity");
            object.remove("portable_history_before");
        }
        let fingerprint = fingerprint_input.to_string();
        // A retry may follow a lost host acknowledgement. Replay any successful
        // attempt before allocating a new delivery, including successful retries.
        let retry = event.payload.get("retry").and_then(Value::as_bool) == Some(true);
        let prefix = format!("{delivery}#");
        if retry
            && let Some((_, report)) = session.completed.iter().find(|(key, report)| {
                (*key == &delivery || key.starts_with(&prefix)) && report.error.is_none()
            })
        {
            return Ok(report.clone());
        }
        let delivery = if retry && session.inputs.contains_key(&delivery) {
            let attempt = session
                .inputs
                .keys()
                .filter_map(|key| key.strip_prefix(&prefix)?.parse::<usize>().ok())
                .max()
                .unwrap_or(0)
                + 1;
            format!("{prefix}{attempt}")
        } else {
            delivery
        };
        if session
            .inputs
            .get(&delivery)
            .is_some_and(|old| old != &fingerprint)
        {
            return Err(Error::new("delivery_conflict"));
        }
        if let Some(report) = session.completed.get(&delivery) {
            return Ok(report.clone());
        }
        session.active_run = Some(ctx.run_id.clone());
        session.active_delivery = Some(delivery.clone());
        session.inputs.insert(delivery.clone(), fingerprint);
        if !resume_model_capacity || session.turns.is_empty() {
            session.active_start = session.turns.len();
            session.turns.push(Turn::User(request.text));
        }
        if let Some(context) = event.payload.get("model_context").filter(|v| !v.is_null()) {
            session.turns.push(Turn::Context(context.clone()));
        }
        session.checkpoint(store, session_id).await?;
        let mut report = Report {
            wait: None,
            question: None,
            run_id: ctx.run_id.clone(),
            output: None,
            error: None,
            observations: vec![],
            usage: None,
            generation_ms: 0,
            execution_ms: None,
            metadata: Value::Null,
        };
        let sequence = tokio::sync::Mutex::new(0);
        let start = Instant::now();
        let mut count = 0u64;
        let mut seen: BTreeSet<String> = session.turns.iter().filter_map(|turn| {
            if let Turn::Assistant(reply) = turn { Some(&reply.calls) } else { None }
        }).flatten().map(|call| call.id.clone()).collect();
        let mut tool_response_repair_attempted = false;
        let mut empty_response_repair_attempted = false;
        let mut load_completion_checked = false;
        // Contract failures retain their shorter per-call limit.
        let mut stalled_call: Option<(String, usize)> = None;
        let mut repetitions = Repetitions::default();
        let mut prior_prefix: Vec<u64> = Vec::new();
        let mut cycles = 0;
        // Token accounting across every model round of this turn: summed usage
        // plus the time actually spent inside model calls (not tool work).
        let mut saw_usage = false;
        let mut total_input = 0u64;
        let mut total_output = 0u64;
        let mut total_cached = Some(0u64);
        let mut generation = Duration::ZERO;
        let mut model_retry_checkpoint = false;
        let mut undispatched_request = None;
        let mut input_limit_error: Option<Error> = None;
        let mut input_limit_repair_attempted = false;
        // Deltas of the model call in flight, kept so an interrupted call still
        // contributes the text the user already saw.
        let mut live = LiveOutput::default();
        let mut live_unreported = false;
        let result = async {
            self.emit(&ctx, &sequence, "started", json!({"task":task.name,"session_id":session_id,"input":ctx.original_text})).await?;
            let mut instructions = task.instructions.clone();
            let mut sections = self.registry.prompts.values().collect::<Vec<_>>();
            sections.sort_by_key(|section| (section.order(), section.name()));
            for section in sections {
                let rendered = tokio::select! { biased;
                    _ = cancel.cancelled() => return Err(Error::new("cancelled")),
                    r = tokio::time::timeout(self.remaining(start)?, section.render(&ctx, cancel.clone())) => r.map_err(|_|Error::new("timeout"))??
                };
                instructions.push_str(&format!("\n\n{}", rendered));
            }

            if !tools.is_empty() || progressive || !task.skills.is_empty() {
                instructions.push_str(crate::prompts::TOOL_RECEIPT_GUIDANCE.text);
            }
            let mut loaded_skills = self.visible_skill_names(&session);
            if progressive {
                instructions.push_str(crate::prompts::PROGRESSIVE_TOOL_GUIDANCE.text);
            }
            if !task.skills.is_empty() {
                let catalog = task.skills.iter().map(|name| {
                    self.registry.skills.get(name).map(|s| s.info()).ok_or_else(|| Error::new("unknown_skill"))
                }).collect::<Result<Vec<_>>>()?;
                instructions.push_str(crate::prompts::SKILL_GUIDANCE.text);
                instructions.push_str("\nSkill names and purposes:");
                for skill in catalog {
                    instructions.push_str(&format!("\n{}: {}", skill.name, skill.description));
                }
                tools.push(ToolSpec { name:"skill_load".into(),description:crate::prompts::SKILL_LOAD_DESCRIPTION.text.into(),parameters:json!({"type":"object","properties":{"name":{"type":"string","enum":task.skills},"resource":{"type":"string","minLength":1,"description":"Optional reference resource ID declared by this skill."}},"required":["name"],"additionalProperties":false}),mutates:false });
            }
            if !self.task_context.is_empty() {
                instructions.push_str("\n\n");
                instructions.push_str(&self.task_context);
            }
            // The host supplies the initial catalog for this delivery, including
            // any definitions retained for a resumed Run. Unrelated turns must
            // not accumulate every schema ever loaded by the session.
            let round_limit = u64::from(self.limits.rounds);
            'rounds: for round in (0u64..).take_while(|r| round_limit == u64::from(u32::MAX) || *r < round_limit) {
                if cancel.is_cancelled() { return Err(Error::new("cancelled")); }
                // Keep the schemas in the same order regardless of which tool
                // call or skill made an authorized definition visible.
                tools.sort_by(|left, right| left.name.cmp(&right.name));
                self.remaining(start)?;
                let mut input_cursor = 0;
                if self.user_input {
                    loop {
                        let input = store.operator_input().await?;
                        input_cursor = input.cursor;
                        if input.messages.is_empty() {
                            break;
                        }
                        let previous_turns = session.turns.len();
                        session.turns.extend(input.messages.into_iter().map(Turn::User));
                        if session.checkpoint_input(store, session_id, input_cursor, false).await? {
                            repetitions.0.clear();
                            cycles = 0;
                            stalled_call = None;
                            break;
                        }
                        session.turns.truncate(previous_turns);
                    }
                }
                if self.user_input
                    && let Some(update) = store.peer_context(&session.turns[session.active_start..]).await?
                {
                    session.turns.push(Turn::Context(update));
                }
                if cycles >= 5 {
                    return Err(Error::new("tool_limit").explain(
                        crate::prompts::REPEATED_TOOL_CYCLE.text, json!({"reason":"repeated_tool_cycle","cycles":cycles})));
                }
                {
                    let mut projected = session::Session::project(&session.turns, session.compaction.as_ref(),
                        &instructions, &tools, portable_history_before.unwrap_or(0))?;
                    crate::context::project(&mut projected)?;
                    let mut used = budget.used_tokens(&session, &projected, &model_id, &model_metadata)?;
                    let forced = input_limit_error.take();
                    if forced.is_some() {
                        // The service rejected this size. Keep the smaller budget
                        // for subsequent rounds even if its catalog was stale.
                        limits.window_tokens = Some(budget.window_tokens.min(used));
                        budget = context::ContextBudget::resolve(&self.context_settings, &limits)?;
                    }
                    self.trace(&ctx,"context_usage",json!({"used_tokens":used,"window_tokens":budget.window_tokens,"used_percent":used as f64 * 100.0 / budget.window_tokens as f64,"budget":budget})).await;
                    let trigger = if forced.is_some() { "input_limit" } else { "threshold" };
                    if used >= budget.trigger_tokens() || forced.is_some() {
                        let target = budget.target_tokens();
                        let summary_deadline = Instant::now() + Duration::from_secs(60);
                        let fallback_target = target.min(budget.input_limit().saturating_sub(1));
                        let generations = session
                            .compaction
                            .as_ref()
                            .map_or(1, |current| current.generations.saturating_add(1));
                        while used > target {
                            let before = used;
                            let summary_chain = session.compaction.as_ref().map_or(0, |c| c.generations);
                            let expired = Instant::now() >= summary_deadline;
                            let plan = if expired { None } else { budget.plan(&session)? };
                            let Some((through, mut input)) = plan else {
                                let Some(comp) = budget.fallback(
                                    &session,
                                    &instructions,
                                    &tools,
                                    portable_history_before.unwrap_or(0),
                                    fallback_target,
                                )? else {
                                    if let Some(error) = forced.as_ref() { return Err(error.clone()); }
                                    if before <= budget.input_limit() { break; }
                                    return Err(Error::new("context_limit"));
                                };
                                let through_fallback = comp.through;
                                let projected = session::Session::project(
                                    &session.turns,
                                    Some(&comp),
                                    &instructions,
                                    &tools,
                                    portable_history_before.unwrap_or(0),
                                )?;
                                let after = budget.estimate(&projected)?;
                                let previous = session.compaction.replace(comp);
                                if let Err(error) = session.checkpoint(store, session_id).await {
                                    session.compaction = previous;
                                    return Err(error);
                                }
                                self.trace(&ctx,"compaction_fallback",json!({
                                    "trigger":trigger,"reason":if expired { "compaction_timeout" } else { "no_plan" },"through":through_fallback,
                                    "before_tokens":before,"after_tokens_estimate":after,
                                    "target_tokens":target,"generations":generations,
                                })).await;
                                loaded_skills = self.visible_skill_names(&session);
                                used = after;
                                continue;
                            };
                            for policy in &self.registry.policies {
                                tokio::select! { biased;
                                    _=cancel.cancelled()=>return Err(Error::new("cancelled")),
                                    r=tokio::time::timeout(self.remaining(start)?, policy.before_step(&ctx, &mut input))=>r.map_err(|_|Error::new("timeout"))??
                                }
                            }
                            if !input.tools.is_empty() { return Err(Error::new("policy_tool_not_allowed")); }
                            if budget.estimate(&input)? > budget.input_limit() { return Err(Error::new("context_limit")); }
                            session.requests.push(session::RequestRecord {
                                purpose:Some("compaction".into()), run_id:ctx.run_id.clone(),run_group:Some(run_group.clone()), model:model_id.clone(),
                                system:input.system.clone(), tools:vec![], history_start:0, history_end:through,
                                portable_history_before, model_metadata:model.metadata(), compaction:session.compaction.clone(), override_input:Some(input.clone()),
                            });
                            session.checkpoint(store, session_id).await?;
                            self.trace(&ctx,"compaction_started",json!({
                                "trigger":trigger,"through":through,"before_tokens":before,
                                "target_tokens":target,"generations":summary_chain,"input":input,
                            })).await;
                            let internal = LiveOutput::internal().with_max_output_tokens(budget.max_summary_tokens as u64)
                                .with_purpose(ModelPurpose::Compaction);
                            internal.set_metadata(self.call_metadata(
                                &session,
                                session_id,
                                &[],
                                "compaction",
                            )?);
                            let began = Instant::now();
                            let summary_cancel = cancel.child_token();
                            let wait = self.remaining(start)?.min(summary_deadline.saturating_duration_since(began));
                            let outcome = tokio::select! { biased;
                                _=cancel.cancelled()=>Err(Error::new("cancelled")),
                                r=tokio::time::timeout(wait, model.complete(input,&internal,summary_cancel.clone()))=>r.unwrap_or_else(|_| {
                                    summary_cancel.cancel();
                                    Err(Error::new("compaction_timeout"))
                                })
                            };
                            if outcome.as_ref().err().is_some_and(|error| error.code == CapacityWait::ERROR_CODE) {
                                undispatched_request = session.requests.len().checked_sub(1);
                                model_retry_checkpoint = durable_model_recovery;
                                return outcome.map(|_| ());
                            }
                            generation += began.elapsed();
                            let (installed, fallback_reason, fallback_error) = match outcome {
                                Ok(reply) => {
                                    if let Some(tokens) = &reply.usage {
                                        saw_usage = true;
                                        total_input = total_input.saturating_add(tokens.input);
                                        total_output = total_output.saturating_add(tokens.output);
                                        total_cached = total_cached.zip(tokens.cached_input).map(|(total, cached)| total.saturating_add(cached));
                                    } else { total_cached = None; }
                                    if cancel.is_cancelled() { return Err(Error::new("cancelled")); }
                                    let proposed = budget.proposed(through, &reply, generations);
                                    match proposed {
                                        Ok(proposed) => {
                                            let next = session::Session::project(&session.turns, Some(&proposed), &instructions, &tools,
                                                portable_history_before.unwrap_or(0))?;
                                            let after = budget.estimate(&next)?;
                                            if after >= before {
                                                (false, Some("no_progress"), None)
                                            } else {
                                                let previous = session.compaction.replace(proposed);
                                                if let Err(error) = session.checkpoint(store, session_id).await {
                                                    session.compaction = previous;
                                                    return Err(error);
                                                }
                                                self.trace(&ctx,"compaction_completed",json!({
                                                    "trigger":trigger,"through":through,"before_tokens":before,
                                                    "after_tokens_estimate":after,"generations":generations,
                                                })).await;
                                                loaded_skills = self.visible_skill_names(&session);
                                                used = after;
                                                (true, None, None)
                                            }
                                        }
                                        Err(error) => (false, Some("invalid_summary"), Some(error)),
                                    }
                                }
                                Err(error) if cancel.is_cancelled() || error.code == "cancelled" => {
                                    return Err(Error::new("cancelled"));
                                }
                                Err(error) => (false, Some("summary_error"), Some(error)),
                            };
                            if installed {
                                continue;
                            }
                            let reason = fallback_reason.unwrap_or("summary_error");
                            let error = fallback_error;
                            self.trace(&ctx,"compaction_failed",json!({
                                "trigger":trigger,"through":through,"reason":reason,
                                "error":error,"generations":generations,
                            })).await;
                            if let Some(comp) = budget.fallback(
                                &session,
                                &instructions,
                                &tools,
                                portable_history_before.unwrap_or(0),
                                fallback_target,
                            )? {
                                let through_fallback = comp.through;
                                let projected = session::Session::project(
                                    &session.turns,
                                    Some(&comp),
                                    &instructions,
                                    &tools,
                                    portable_history_before.unwrap_or(0),
                                )?;
                                let after = budget.estimate(&projected)?;
                                let previous = session.compaction.replace(comp);
                                if let Err(error) = session.checkpoint(store, session_id).await {
                                    session.compaction = previous;
                                    return Err(error);
                                }
                                self.trace(&ctx,"compaction_fallback",json!({
                                    "trigger":trigger,"reason":reason,"through":through_fallback,
                                    "before_tokens":before,"after_tokens_estimate":after,
                                    "target_tokens":target,"generations":generations,
                                })).await;
                                loaded_skills = self.visible_skill_names(&session);
                                used = after;
                            } else if let Some(error) = forced.as_ref() {
                                return Err(error.clone());
                            } else if before <= budget.input_limit() {
                                break;
                            } else if let Some(error) = error {
                                if matches!(error.code.as_str(), "invalid_compaction_summary" | "compaction_no_progress") {
                                    model_retry_checkpoint = false;
                                    let _ = error;
                                    return Err(Error::new("context_limit"));
                                }
                                model_retry_checkpoint = durable_model_recovery && FailureKind::from_error(&error)
                                    .is_some_and(FailureKind::can_resume);
                                return Err(error);
                            } else {
                                return Err(Error::new("context_limit"));
                            }
                        }
                    }
                }
                // The wait before the first token is the longest silent stretch
                // of a turn; announce it so the surface can say what is happening.
                let started = json!({"round":round+1, "model":model_metadata.get("model"),
                    "protocol":model_metadata.get("protocol"), "request_index":session.requests.len(),
                    "history_len":session.turns.len()});
                self.emit(&ctx,&sequence,"model_started",started).await?;
                if cycles >= 3 || matches!(&stalled_call, Some((_, 2))) {
                    session.turns.push(Turn::Context(json!({"execution_feedback":"Recent tool calls repeated with identical results. Use the evidence already obtained. Change your approach or narrow the query. If blocked, explain what remains and why. Do not repeat side effects."})));
                    self.trace(&ctx,"tool_cycle_warning",json!({"cycles":cycles})).await;
                }
                session.requests.push(session::RequestRecord {
                    purpose:None,
                    run_id:ctx.run_id.clone(),run_group:Some(run_group.clone()), model:model_id.clone(), system:instructions.clone(),tools:tools.clone(),
                    history_start:0, history_end:session.turns.len(), model_metadata:model.metadata(), compaction:session.compaction.clone(), override_input:None,
                    portable_history_before,
                });
                let mut input = session.request_input(session.requests.len()-1)?;
                let original = (!self.registry.policies.is_empty()).then(|| serde_json::to_value(&input))
                    .transpose().map_err(|_|Error::new("protocol"))?;
                for policy in &self.registry.policies {
                    let decision = tokio::select! { biased;
                        _=cancel.cancelled()=>Err(Error::new("cancelled")),
                        r=tokio::time::timeout(self.remaining(start)?, policy.before_step(&ctx, &mut input))=>r.map_err(|_|Error::new("timeout")).and_then(|r|r)
                    };
                    self.trace(&ctx,"policy_before_step",json!({"policy":policy.name(),"error":decision.as_ref().err()})).await;
                    if let Err(error) = decision { session.requests.pop(); return Err(error); }
                }
                // Policies cannot expand the registered tool/schema authority.
                if input.tools.iter().any(|t| !tools.iter().any(|allowed| serde_json::to_value(allowed).ok() == serde_json::to_value(t).ok())) {
                    session.requests.pop();
                    return Err(Error::new("policy_tool_not_allowed"));
                }
                let input_tokens = budget.used_tokens(&session, &input, &model_id, &model_metadata)?;
                if input_tokens > budget.input_limit() {
                    session.requests.pop();
                    return Err(Error::new("context_limit"));
                }
                if let Some(original) = original
                    && serde_json::to_value(&input).map_err(|_|Error::new("protocol"))? != original {
                    session.requests.last_mut().unwrap().override_input = Some(input.clone());
                }
                session.checkpoint(store,session_id).await?;
                let metadata=self.call_metadata(&session, session_id, &input.tools, "agent")?;
                // Compare projections before provider encoding. No prompts or hashes leave the run.
                let prefix=projection_fingerprints(&input)?;
                let shared=prior_prefix.iter().zip(&prefix).take_while(|(a,b)|a==b).count();
                let cache=json!({"phase":metadata["cache_phase"],"tools_changed":metadata["tools_changed"],
                    "previous_turns":prior_prefix.len().saturating_sub(1),"shared_turns":shared.saturating_sub(1),
                    "header_changed":!prior_prefix.is_empty() && shared==0});
                prior_prefix=prefix;
                if let Some(max_output) = limits.max_output_tokens {
                    let available = budget.window_tokens.saturating_sub(input_tokens);
                    live = LiveOutput::default().with_max_output_tokens(max_output.min(available) as u64);
                }
                live.set_metadata(metadata);
                self.trace(&ctx,"model_request",json!({"model":model.metadata(),"input":input})).await;
                let remaining = self.remaining(start)?;
                let model_started = Instant::now();
                // Count only instruction-bearing receipts in the final projection, after
                // compaction and policy edits. Keep the instructions out of analytics.
                let skill_context: Vec<_> = Self::skill_receipts(&input.turns)
                    .map(|(name, id)| json!({"name":name, "call_id":id}))
                    .collect();
                let admitted_tools = input.tools.clone();
                live.reset();
                live_unreported = true;
                let estimated_input_tokens = budget.estimate(&input)?;
                let model_cancel = cancel.child_token();
                let response = tokio::time::timeout(remaining, retry_model(&model_cancel, durable_model_recovery, || {
                    live.reset();
                    model.complete(input.clone(), &live, model_cancel.clone())
                }, |mut data| {
                    data["round"] = json!(round + 1);
                    data["elapsed_ms"] = json!(model_started.elapsed().as_millis() as u64);
                    self.emit(&ctx, &sequence, "model_progress", data)
                }));
                tokio::pin!(response);
                let mut interval = tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_secs(2), Duration::from_secs(30)
                );
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let poll_period = Duration::from_millis(500);
                let mut operator_poll = tokio::time::interval_at(tokio::time::Instant::now() + poll_period, poll_period);
                operator_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let outcome = loop {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err(Error::new("cancelled")),
                        result = &mut response => break result.map_err(|_| Error::new("timeout"))?,
                        _ = operator_poll.tick(), if self.user_input => {
                            if store.operator_input().await?.cursor != input_cursor {
                                model_cancel.cancel();
                                let _ = tokio::time::timeout(Duration::from_secs(1), &mut response).await;
                                generation += model_started.elapsed();
                                live_unreported = false;
                                continue 'rounds;
                            }
                        }
                        _ = interval.tick() => {
                            let _ = tokio::time::timeout(Duration::from_secs(1), self.emit(
                                &ctx, &sequence, "model_progress",
                                json!({"round": round + 1, "elapsed_ms": model_started.elapsed().as_millis() as u64}),
                            )).await;
                        }
                    }
                };
                if outcome.as_ref().err().is_some_and(|error| error.code == CapacityWait::ERROR_CODE) {
                    // The prepared request is already in the append-only checkpoint.
                    undispatched_request = session.requests.len().checked_sub(1);
                    model_retry_checkpoint = durable_model_recovery;
                    live_unreported = false;
                    return outcome.map(|_| ());
                }
                generation += model_started.elapsed();
                let reply = match outcome.and_then(|reply| {
                    // Reject the entire response before any call is admitted. An
                    // ID must identify one invocation in the durable conversation.
                    let mut batch = BTreeSet::new();
                    for call in &reply.calls {
                        if call.id.is_empty() { return Err(Error::new("invalid_tool_call_id")); }
                        if seen.contains(&call.id) || !batch.insert(&call.id) {
                            return Err(Error::new("duplicate_call_id"));
                        }
                    }
                    Ok(reply)
                }) {
                    Err(error) if FailureKind::from_error(&error) == Some(FailureKind::InputLimit)
                        && !input_limit_repair_attempted && round + 1 < round_limit =>
                    {
                        budget.validate()?;
                        self.trace(&ctx, "model_response_rejected", json!({"error":error,"recovery":"compact_context"})).await;
                        input_limit_error = Some(error);
                        input_limit_repair_attempted = true;
                        live_unreported = false;
                        continue;
                    }
                    Err(error) if matches!(error.code.as_str(), "malformed_tool_json" | "invalid_tool_call_id" | "duplicate_call_id") => {
                        let retry = !tool_response_repair_attempted && round + 1 < round_limit;
                        self.emit(&ctx, &sequence, "model_response_rejected", json!({
                            "round":round + 1,"error":{"code":error.code},"retry":retry,
                        })).await?;
                        if !retry { return Err(error); }
                        let feedback = if error.code == "malformed_tool_json" {
                            crate::prompts::MALFORMED_TOOL_JSON.text
                        } else {
                            crate::prompts::INVALID_TOOL_CALL_ID.text
                        };
                        session.turns.push(Turn::Context(json!({"execution_feedback":feedback})));
                        tool_response_repair_attempted = true;
                        live_unreported = false;
                        continue;
                    }
                    other => other.inspect_err(|error| {
                        model_retry_checkpoint = durable_model_recovery && FailureKind::from_error(error)
                            .is_some_and(FailureKind::can_resume);
                    })?,
                };
                // Only consecutive rejections share the one-repair limit.
                input_limit_repair_attempted = false;
                if let Some(tokens) = &reply.usage {
                    saw_usage = true;
                    total_input = total_input.saturating_add(tokens.input);
                    total_output = total_output.saturating_add(tokens.output);
                    total_cached = total_cached.zip(tokens.cached_input).map(|(total, cached)| total.saturating_add(cached));
                    self.trace(&ctx,"context_calibration",json!({
                        "estimated_input_tokens":estimated_input_tokens,
                        "raw_estimated_input_tokens":context::estimated_tokens(&input)?,
                        "safety_percent":budget.estimate_safety_percent,
                        "actual_input_tokens":tokens.input,
                        "delta_tokens":estimated_input_tokens as i64 - tokens.input as i64,
                    })).await;
                } else { total_cached = None; }
                self.trace(&ctx,"model_reply",serde_json::to_value(&reply).map_err(|_|Error::new("protocol"))?).await;
                if reply.calls.is_empty() && reply.text.trim().is_empty() {
                    live_unreported = false;
                    let retry = !empty_response_repair_attempted && round + 1 < round_limit;
                    self.trace(&ctx, "model_response_rejected", json!({"error":{"code":"empty_response"},"retry":retry})).await;
                    if !retry { return Err(Error::new("empty_response")); }
                    session.turns.push(Turn::Context(json!({"execution_feedback":crate::prompts::EMPTY_RESPONSE.text})));
                    empty_response_repair_attempted = true;
                    continue;
                }
                session.turns.push(Turn::Assistant(reply.clone()));
                live_unreported = false;
                if self.user_input {
                    if !session.checkpoint_input(store, session_id, input_cursor, reply.calls.is_empty()).await? {
                        session.turns.pop();
                        continue;
                    }
                } else {
                    session.checkpoint(store, session_id).await?;
                }
                seen.extend(reply.calls.iter().map(|call| call.id.clone()));
                // Reasoning is carried on the completed event so a later replay
                // shows what the model was thinking, not just what it called.
                let mut completed = json!({"tools":reply.calls.iter().map(|c| &c.name).collect::<Vec<_>>(),"text":reply.text});
                completed["usage"] = json!(reply.usage);
                completed["skill_context"] = Value::Array(skill_context);
                completed["request_index"] = json!(session.requests.len() - 1);
                completed["cache_projection"]=cache;
                if let Some(reasoning) = &reply.reasoning {
                    completed["reasoning"] = json!(reasoning);
                    let generation = format!("reasoning-{}", session.requests.len() - 1);
                    self.emit(&ctx, &sequence, "execution.text_delta", json!({
                        "generation":generation,
                        "stream":"thought",
                        "offset":0,
                        "text":reasoning,
                    })).await?;
                    self.emit(&ctx, &sequence, "execution.text_end", json!({
                        "generation":generation,
                        "stream":"thought",
                        "text":reasoning,
                    })).await?;
                }
                self.emit(&ctx,&sequence,"model_completed",completed).await?;
                if reply.calls.is_empty() {
                    if self.user_input && store.operator_input().await?.cursor != input_cursor {
                        continue 'rounds;
                    }
                    // A named schema load does not perform the requested operation.
                    // Let the model check its proposed answer once using the newly
                    // visible definitions; information-only tasks may still finish.
                    if progressive && !load_completion_checked && report.observations.last().is_some_and(|item| {
                        item.call.name == "tool_load"
                            && item.output.content["loaded"].as_array().is_some_and(|names| !names.is_empty())
                            && item.output.content.get("error").is_none()
                    }) {
                        load_completion_checked = true;
                        session.turns.push(Turn::Context(json!({"execution_feedback":crate::prompts::LOAD_COMPLETION_CHECK.text})));
                        continue 'rounds;
                    }
                    if task.required_tool.as_ref().is_some_and(|n| !report.observations.iter().any(|o| &o.call.name == n && o.output.changed)) { return Err(Error::new("required_tool_not_completed")); }
                    report.output = Some(reply.text);
                    return Ok(());
                }
                let single_call = reply.calls.len() == 1;
                let batch_start = report.observations.len();
                let mut repeated_failure = false;
                let mut calls = VecDeque::from(reply.calls);
                let mut pending = Vec::new();
                let batch_cancel = cancel.child_token();
                let mut batch_error = None;
                while !calls.is_empty() || !pending.is_empty() {
                    if pending.is_empty() {
                        // ponytail: fixed batches of four avoid unbounded fan-out;
                        // a sliding window can replace this if stragglers matter.
                        let capacity = if self.limits.tool_calls == u32::MAX { 4 } else {u64::from(self.limits.tool_calls).saturating_sub(count).min(4) as usize};
                        let batch: Vec<_> = calls.iter().take(capacity)
                            .take_while(|call| self.parallel_allowed(call, &admitted_tools, task))
                            .map_while(|original| {
                                let mut effective = original.clone();
                                // An invalid call goes through serial rejection with its own receipt.
                                crate::arguments::prepare(&mut effective, &admitted_tools).ok()?;
                                Some((original.clone(), effective))
                            })
                            .collect();
                        if batch.len() > 1 {
                            // Admit the entire batch before polling any tool. A
                            // failed checkpoint/observer here starts no effects.
                            if cancel.is_cancelled() { return Err(Error::new("cancelled")); }
                            self.remaining(start)?;
                            let previous_dispatches = session.dispatches.len();
                            for (original, call) in &batch {
                                let effect_policy = dispatch_effect_policy(&self.registry, &call.name, &admitted_tools);
                                session.dispatches.push(session::ToolDispatch {
                                    run_id: ctx.run_id.clone(),
                                    original: original.clone(),
                                    effective: call.clone(),
                                    denied: None,
                                    effect_policy,
                                });
                            }
                            if self.user_input {
                                if !session.checkpoint_input(store, session_id, input_cursor, false).await? {
                                    session.dispatches.truncate(previous_dispatches);
                                    skipped_for_user_input(&mut session, &mut report, calls);
                                    session.checkpoint(store, session_id).await?;
                                    continue 'rounds;
                                }
                            } else {
                                session.checkpoint(store,session_id).await?;
                            }
                            for (_, call) in &batch {
                                self.emit(&ctx,&sequence,"tool_started",json!({"call":call,"mutates":false})).await?;
                            }
                            // Reuse a read only inside this already admitted parallel batch.
                            // Every provider call ID still receives its own durable receipt.
                            let mut reads = std::collections::HashMap::new();
                            for (original, call) in batch {
                                calls.pop_front();
                                count += 1;
                                let shared = matches!(call.name.as_str(), "file.read" | "file.grep" | "file.find").then(|| {
                                    reads.entry((call.name.clone(), call.arguments.clone()))
                                        .or_insert_with(|| Arc::new(tokio::sync::OnceCell::<(ToolOutput, ToolReceipt)>::new())).clone()
                                });
                                let execute = self.execute_call(&ctx, &sequence, call.clone(), start, batch_cancel.clone(), None);
                                pending.push(Box::pin(async move {
                                    let began = std::time::Instant::now();
                                    let (call, output, receipt) = match shared {
                                        Some(result) => {
                                            let mut executed = false;
                                            let (output, receipt) = result.get_or_init(|| async {
                                                executed = true;
                                                let (_, output, receipt) = execute.await;
                                                (output, receipt)
                                            }).await;
                                            let mut receipt = receipt.clone();
                                            if !executed && receipt.execution == ToolExecution::Dispatched {
                                                receipt.execution = ToolExecution::Reused;
                                            }
                                            (call, output.clone(), receipt)
                                        }
                                        None => execute.await,
                                    };
                                    (original, call, output, receipt, began.elapsed())
                                }));
                            }
                        }
                    }
                    let (original_call, call, mut output, tool_receipt, elapsed) = if !pending.is_empty() {
                        // Poll in this task: host task-local scope stays intact.
                        // Persist each completed receipt without waiting for a
                        // slower peer, and never drop peers on a handled error.
                        let (index, completed) = std::future::poll_fn(|cx| {
                            for (index, future) in pending.iter_mut().enumerate() {
                                if let Poll::Ready(result) = future.as_mut().poll(cx) {
                                    return Poll::Ready((index, result));
                                }
                            }
                            Poll::Pending
                        }).await;
                        drop(pending.swap_remove(index));
                        completed
                    } else {
                        let call = calls.pop_front().expect("a pending call or tool future");
                        let original_call = call.clone();
                        let mut call = call;
                        let mut denied = crate::arguments::prepare(&mut call, &admitted_tools)
                            .err().map(|error| error.before_execution(ToolRetry::CorrectArguments));
                        for policy in &self.registry.policies {
                            if denied.is_some() { break; }
                            let decision = tokio::select! { biased;
                                _=cancel.cancelled()=>Err(Error::new("cancelled")),
                                r=tokio::time::timeout(self.remaining(start)?, policy.before_tool(&ctx, &mut call))=>r.map_err(|_|Error::new("timeout")).and_then(|r|r)
                            };
                            self.trace(&ctx,"policy_before_tool",json!({"policy":policy.name(),"original":original_call,"effective":call,"error":decision.as_ref().err()})).await;
                            if let Err(error) = decision { denied = Some(error); break; }
                        }
                        if call.id != original_call.id { denied = Some(Error::new("policy_call_id_changed")); }
                        count += 1;
                        if self.limits.tool_calls != u32::MAX && count > u64::from(self.limits.tool_calls) { return Err(Error::new("tool_limit")); }
                        if cancel.is_cancelled() { return Err(Error::new("cancelled")); }
                        self.remaining(start)?;
                        if denied.is_none() && !admitted_tools.iter().any(|t| t.name == call.name) {
                            denied = Some(if tools.iter().any(|t| t.name == call.name) {
                                Error::new("tool_not_allowed").explain("This tool became available after this model request. Use its full schema in the next model turn.", json!({"reason":"available_next_turn"}))
                            } else {
                                self.tool_not_allowed(task, &call.name)
                            });
                        }
                        let effect_policy = dispatch_effect_policy(&self.registry, &call.name, &admitted_tools);
                        session.dispatches.push(session::ToolDispatch {
                            run_id: ctx.run_id.clone(),
                            original: original_call.clone(),
                            effective: call.clone(),
                            denied: denied.clone(),
                            effect_policy,
                        });
                        if self.user_input {
                            if !session.checkpoint_input(store, session_id, input_cursor, false).await? {
                                session.dispatches.pop();
                                calls.push_front(original_call);
                                skipped_for_user_input(&mut session, &mut report, calls);
                                session.checkpoint(store, session_id).await?;
                                continue 'rounds;
                            }
                        } else {
                            session.checkpoint(store,session_id).await?;
                        }
                        self.emit(&ctx,&sequence,"tool_started",json!({"call":call,"mutates":admitted_tools.iter().find(|t|t.name==call.name).map(|t|t.mutates)})).await?;
                        let began = std::time::Instant::now();
                        let progress = ToolProgress::default();
                        if call.name == "shell.run" {
                            progress.preparing_command();
                        }
                        let mut executed_receipt = None;
                        let mut rejection = None;
                        let output = if let Some(error) = denied {
                            rejection = Some(error.rejected.unwrap_or(ToolRetry::DoNotRetry));
                            ToolReceipt::error_output(&error, false)
                        } else if self.user_input && call.name == ASK_TOOL {
                            let ready = task.required_tool.as_ref().is_none_or(|name| {
                                report.observations.iter().any(|observation| {
                                    &observation.call.name == name && observation.output.changed
                                })
                            });
                            let question = if single_call && ready && original_call.name == ASK_TOOL {
                                ask_tool.execute(&ctx, call.arguments.clone(), cancel.clone()).await.ok()
                                    .and_then(|output| serde_json::from_value::<UserQuestion>(output.content["question"].clone()).ok())
                            } else { None };
                            let content = match &question {
                                Some(question) => json!({"state":"waiting_for_user","question":question}),
                                None => {
                                    rejection = Some(ToolRetry::CorrectArguments);
                                    json!({"error":"invalid_arguments","message":"Call session.ask_user alone with a valid question after completing any required tool."})
                                }
                            };
                            report.question = question;
                            ToolOutput { content, changed: false }
                        } else if self.timer_wait && call.name == WAIT_TOOL {
                            let ready = task.required_tool.as_ref().is_none_or(|name| {
                                report.observations.iter().any(|observation| {
                                    &observation.call.name == name && observation.output.changed
                                })
                            });
                            let wait = if single_call && ready && original_call.name == WAIT_TOOL {
                                wait_tool.execute(&ctx, call.arguments.clone(), cancel.clone()).await.ok()
                                    .and_then(|output| serde_json::from_value::<TimerWait>(output.content).ok())
                            } else { None };
                            let content = match &wait {
                                Some(timer) => json!({"state":"waiting","wake_at_ms":timer.wake_at_ms,"reason":timer.reason}),
                                None => {
                                    rejection = Some(ToolRetry::CorrectArguments);
                                    json!({"error":"invalid_arguments","message":"Call session.wait alone with valid arguments after completing any required tool."})
                                }
                            };
                            report.wait = wait;
                            ToolOutput { content, changed: false }
                        } else if progressive && call.name == "tool_load" {
                            Self::load_tools(&available_tools, &mut tools, &call.arguments)
                        } else if call.name == "skill_load" && !task.skills.is_empty() {
                            let object = call.arguments.as_object();
                            let valid_keys = object.is_some_and(|object| {
                                object.keys().all(|key| matches!(key.as_str(), "name" | "resource"))
                            });
                            let name = object.and_then(|object| object.get("name")).and_then(Value::as_str).unwrap_or("");
                            let resource = match object.and_then(|object| object.get("resource")) {
                                None => Ok(None),
                                Some(value) => value
                                    .as_str()
                                    .filter(|id| !id.trim().is_empty())
                                    .map(Some)
                                    .ok_or(()),
                            };
                            if !valid_keys || resource.is_err() {
                                rejection = Some(ToolRetry::CorrectArguments);
                                ToolOutput{content:json!({"error":"invalid_arguments","message":"Pass {\"name\":\"exact_skill_name\"} or {\"name\":\"exact_skill_name\",\"resource\":\"resource_id\"}.","available":task.skills}),changed:false}
                            } else if !task.skills.iter().any(|allowed| allowed == name) {
                                rejection = Some(ToolRetry::CorrectArguments);
                                ToolOutput{content:json!({"error":"unknown_skill","message":"Pass {\"name\":\"exact_skill_name\"} using one skill from the name enum.","available":task.skills}),changed:false}
                            } else if let Ok(Some(resource_id)) = resource {
                                let provider = self.registry.skills.get(name).ok_or_else(|| Error::new("unknown_skill"))?;
                                let allowed_resources = provider.resource_ids();
                                if !allowed_resources.iter().any(|id| id == resource_id) {
                                    rejection = Some(ToolRetry::CorrectArguments);
                                    ToolOutput{content:json!({"error":"unknown_capability_resource","message":"Pass a resource ID declared by this skill.","name":name,"resource":resource_id,"available_resources":allowed_resources}),changed:false}
                                } else {
                                    let text = tokio::select!{biased;
                                        _=cancel.cancelled()=>return Err(Error::new("cancelled")),
                                        r=tokio::time::timeout(self.remaining(start)?, provider.load_resource(resource_id, cancel.clone()))=>r.map_err(|_|Error::new("timeout"))?
                                    };
                                    match text {
                                        Ok(text) => ToolOutput{content:json!({"name":name,"resource":resource_id,"text":text}),changed:false},
                                        Err(error) => {
                                            rejection = Some(ToolRetry::DoNotRetry);
                                            ToolReceipt::error_output(&error, false)
                                        }
                                    }
                                }
                            } else {
                                let provider=self.registry.skills.get(name).ok_or_else(||Error::new("unknown_skill"))?;
                                let initial = provider.initial_tools();
                                let selected: Vec<_> = available_tools.iter().filter(|t| {
                                    initial.contains(&t.name) && !command_control(&t.name)
                                        && (!skill_management(&t.name) || name == "skill_creator")
                                }).cloned().collect();
                                let already_loaded = loaded_skills.contains(name) && selected.iter().all(|spec| tools.iter().any(|t| t.name == spec.name));
                                if already_loaded {
                                    ToolOutput{content:json!({"name":name,"already_loaded":true}),changed:false}
                                } else {
                                    let loaded=tokio::select!{biased;_=cancel.cancelled()=>return Err(Error::new("cancelled")),r=tokio::time::timeout(self.remaining(start)?,provider.load(cancel.clone()))=>r.map_err(|_|Error::new("timeout"))??};
                                    for spec in &selected {
                                        if !tools.iter().any(|t| t.name == spec.name) { tools.push(spec.clone()); }
                                    }
                                    let related = provider.tools();
                                    let remaining: Vec<_> = available_tools.iter().filter(|t| related.contains(&t.name) && !command_control(&t.name) && !skill_management(&t.name) && !tools.iter().any(|loaded| loaded.name == t.name)).cloned().collect();
                                    loaded_skills.insert(name.to_owned());
                                    self.emit(&ctx,&sequence,"skill_loaded",json!({"name":loaded.info.name,"revision":loaded.revision,"call_id":call.id,"tools":selected.iter().map(|t| &t.name).collect::<Vec<_>>()})).await?;
                                    ToolOutput{content:json!({"name":loaded.info.name,"revision":loaded.revision,"instructions":loaded.instructions,"loaded":selected.iter().map(|t| model_tool_name(&t.name)).collect::<Vec<_>>(),"available":Self::tool_catalog(remaining.iter())}),changed:false}
                                }
                            }
                        } else if !task.tools.contains(&call.name) || (progressive && !tools.iter().any(|t|t.name==call.name)) {
                            let error = self.tool_not_allowed(task, &call.name);
                            rejection = Some(ToolRetry::DoNotRetry);
                            ToolReceipt::error_output(&error, false)
                        } else {
                            let command_cancel = cancel.child_token();
                            let execution = self.execute_call(&ctx, &sequence, call.clone(), start, command_cancel.clone(), Some(&progress));
                            tokio::pin!(execution);
                            let (_, output, receipt) = tokio::select! {
                                biased;
                                result = &mut execution => result,
                                () = stop_command_on_update(store, model.as_ref(), &ctx, &call, input_cursor,
                                    &progress, |data| self.emit(&ctx, &sequence, "command_update", data)),
                                    if self.user_input && call.name == "shell.run" => {
                                    // Keep driving the command to a receipt, even if it had partial effects.
                                    command_cancel.cancel();
                                    let (call, mut output, mut receipt) = execution.await;
                                    if output.content["error"] == "cancelled" {
                                        receipt.retry = Some(ToolRetry::DoNotRetry);
                                        output.content["interrupted_by_update"] = json!(true);
                                        output.content["recovery"] = json!("The user interrupted this command. Check for partial effects before acting. Honor stop requests and do not replay it.");
                                    }
                                    (call, output, receipt)
                                }
                            };
                            executed_receipt = Some(receipt);
                            output
                        };
                        let receipt = executed_receipt.unwrap_or_else(|| ToolReceipt::from_output(
                            &output, ToolExecution::Dispatched, false, &progress, rejection,
                        ));
                        (original_call, call, output, receipt, began.elapsed())
                    };
                    let read_failed = matches!(call.name.as_str(), "web.search" | "web.read" | "file.read")
                        && output.content.get("error").is_some_and(Value::is_string);
                    if read_failed {
                        output.content["recovery"] = json!("Respect denials. Check the path or URL and try a different permitted source or format. If only the user can supply missing information, call session.ask_user alone when available. Do not invent evidence.");
                    }
                    let contract_error = output.content.get("error").and_then(Value::as_str)
                        .is_some_and(|code| matches!(code.split(':').next().unwrap_or(code).trim(),
                            "invalid_arguments" | "tool_not_allowed" | "unknown_skill" | "unknown_capability_resource"));
                    let redundant_load = matches!(call.name.as_str(), "skill_load" | "tool_load")
                        && output.content.get("already_loaded").and_then(Value::as_bool) == Some(true);
                    let code = output.content["error"].as_str();
                    // Apply the same stall limit to any tool that explicitly rejected
                    // the arguments or returned a non-retryable, effect-free failure.
                    let rejected = code.is_some()
                        && tool_receipt.effect == ant3_plugin_api::tool::ToolEffect::None
                        && matches!(tool_receipt.retry, Some(ToolRetry::CorrectArguments | ToolRetry::DoNotRetry));
                    if !output.changed && (contract_error || redundant_load || read_failed || rejected) {
                        // Timings and diagnostics may vary for the same failed operation.
                        let key = json!([call.name, call.arguments, code, output.content["details"]["status"]]).to_string();
                        let attempts = match &stalled_call {
                            Some((previous, attempts)) if previous == &key => attempts + 1,
                            _ => 1,
                        };
                        if attempts >= 2 {
                            output.content["recovery"] = json!("Repeated failure. Change the inputs or strategy, use another authorized source or report the gap. Do not repeat this operation.");
                        }
                        repeated_failure = attempts >= 3;
                        stalled_call = Some((key, attempts));
                    } else {
                        stalled_call = None;
                        repeated_failure = false;
                    }
                    if progressive && call.name == "shell.run"
                        && output.content["command_id"].is_string()
                        && matches!(tool_receipt.outcome, ant3_plugin_api::tool::ToolOutcome::Returned | ant3_plugin_api::tool::ToolOutcome::Running)
                    {
                        for control in available_tools.iter().filter(|spec| command_control(&spec.name)) {
                            if !tools.iter().any(|spec| spec.name == control.name) {
                                tools.push(control.clone());
                            }
                        }
                    }
                    let observation = Observation { call: original_call, output, receipt: Some(tool_receipt.clone()) };
                    report.observations.push(observation.clone());
                    session.turns.push(Turn::Tools(vec![observation.clone()]));
                    // Trace and DB use the same receipt. Keep telemetry out of model history.
                    let mut receipt = serde_json::to_value(&observation).map_err(|_| Error::new("protocol"))?;
                    receipt["metrics"] = json!({"elapsed_ms":elapsed.as_millis()});
                    if report.wait.is_some() || report.question.is_some() {
                        self.emit(&ctx,&sequence,"tool_completed",receipt).await?;
                        // Persist the timer and its receipt together at settlement.
                        return Ok(());
                    }
                    let recorded = async {
                        session.checkpoint(store,session_id).await?;
                        self.emit(&ctx,&sequence,"tool_completed",receipt).await?;
                        for policy in &self.registry.policies {
                            tokio::select! { biased;
                                _=cancel.cancelled()=>return Err(Error::new("cancelled")),
                                r=tokio::time::timeout(self.remaining(start)?, policy.after_tool(&ctx, &observation))=>r.map_err(|_|Error::new("timeout"))??
                            }
                        }
                        Ok::<_, Error>(())
                    }.await;
                    if let Err(error) = recorded {
                        batch_error.get_or_insert(error);
                        batch_cancel.cancel();
                    }
                    if pending.is_empty() && let Some(error) = batch_error.take() {
                        return Err(error);
                    }
                }
                // Settle every call in the batch before stopping, so persisted
                // history remains replayable and completed effects retain receipts.
                if repeated_failure {
                    return Err(Error::new("tool_limit").explain(crate::prompts::REPEATED_FAILURE.text, Value::Null));
                }
                if single_call && !self.user_input
                    && let Some(required) = &task.required_tool
                    && let Some(receipt) = report.observations.get(batch_start)
                    && &receipt.call.name == required && receipt.output.changed
                    && let Some(text) = self.registry.tools.get(required).and_then(|t| t.completion(receipt))
                {
                    report.output = Some(text);
                    return Ok(());
                }
                cycles = repetitions.record(&report.observations[batch_start..]);
            }
            Err(Error::new("round_limit"))
        }.await;
        report.error = result.err();
        if saw_usage {
            report.usage = Some(TokenUsage {
                input: total_input,
                output: total_output,
                cached_input: total_cached,
            });
        }
        report.generation_ms = u64::try_from(generation.as_millis()).unwrap_or(u64::MAX);
        session.settle_pending("not_completed_outcome_unknown");
        // An interrupted model call still streamed text the user may already
        // have read. Keep that prefix as the assistant's turn so the next
        // request neither contradicts nor forgets it; the failure stays in the
        // report and no tool call is invented. Settling first keeps every tool
        // result adjacent to the call it answers.
        if live_unreported && let Some(partial) = live.unfinished() {
            if !partial.text.trim().is_empty() {
                report.metadata["interrupted_model_draft"] = json!(partial.text);
            }
            session.turns.push(Turn::Assistant(partial));
        }
        report.execution_ms = Some(u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX));
        let model_retry_checkpoint = model_retry_checkpoint && !cancel.is_cancelled();
        if model_retry_checkpoint {
            report.metadata["model_retry_checkpoint"] = json!(true);
            if let Some(index) = undispatched_request {
                report.metadata["undispatched_request"] = json!(index);
            }
        }
        session.active_run = None;
        session.active_delivery = None;
        session.completed.insert(delivery, report.clone());
        if let Err(error) = session.checkpoint(store, session_id).await {
            report.wait = None;
            report.question = None;
            if model_retry_checkpoint {
                report.metadata = Value::Null;
            }
            report.error.get_or_insert(error);
        } else if model_retry_checkpoint {
            if !report.error.as_ref().is_some_and(|error| error.code == CapacityWait::ERROR_CODE) {
                let _ = self.emit(
                    &ctx,
                    &sequence,
                    "model_response_interrupted",
                    json!({"error":report.error}),
                ).await;
            }
            return Ok(report);
        } else if report.wait.is_some() || report.question.is_some() {
            // The host publishes the wait after committing its scheduler state.
            return Ok(report);
        }
        if let Err(error) = self
            .emit(
                &ctx,
                &sequence,
                "finished",
                json!({"error":report.error,"output":report.output,"wait":report.wait}),
            )
            .await
        {
            report.error.get_or_insert(error);
        }
        Ok(report)
    }
    fn parallel_allowed(&self, call: &Call, admitted: &[ToolSpec], task: &AgentProfile) -> bool {
        // Policies may depend on the previous receipt or rewrite a read into a
        // write. Preserve their sequential contract rather than speculate.
        self.registry.policies.is_empty()
            && !matches!(call.name.as_str(), "skill_load" | "tool_load")
            && task.tools.contains(&call.name)
            && admitted
                .iter()
                .any(|spec| spec.name == call.name && !spec.mutates)
            && self
                .registry
                .tools
                .get(&call.name)
                .is_some_and(|tool| !tool.spec().mutates && tool.parallel_safe())
    }
    async fn execute_call(
        &self,
        ctx: &Context,
        sequence: &tokio::sync::Mutex<u32>,
        call: Call,
        start: Instant,
        cancel: CancellationToken,
        progress: Option<&ToolProgress>,
    ) -> (Call, ToolOutput, ToolReceipt) {
        let local_progress = ToolProgress::default();
        let progress = progress.unwrap_or(&local_progress);
        let mut execution = ToolExecution::NotStarted;
        let mut mutating_dispatch = false;
        let result = async {
            if cancel.is_cancelled() {
                return Err(Error::new("cancelled"));
            }
            let tool = self
                .registry
                .tools
                .get(&call.name)
                .ok_or_else(|| Error::new("unknown_tool"))?;
            let child = cancel.child_token();
            let deadline = self.remaining(start)?;
            execution = ToolExecution::Dispatched;
            mutating_dispatch = tool.spec().mutates;
            let mut call_context = ctx.clone();
            call_context.call_id = call.id.clone();
            let future = tool.execute_with_progress(
                &call_context, call.arguments.clone(), child.clone(), progress,
            );
            let started = tokio::time::Instant::now();
            let mut interval =
                tokio::time::interval_at(started + Duration::from_secs(2), Duration::from_secs(2));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let deadline = tokio::time::sleep(deadline);
            tokio::pin!(future, deadline);
            let mut last_event = None;
            let mut last_bytes = 0;
            loop {
                tokio::select! {
                    biased;
                    result = &mut future => break result,
                    _ = &mut deadline => {
                        // Signal cancellation and keep driving the tool to its receipt.
                        child.cancel();
                        break future.await;
                    }
                    _ = interval.tick() => {
                        let now = tokio::time::Instant::now();
                        let output_bytes = progress.output_bytes();
                        if last_event.is_none_or(|at| now - at >= Duration::from_secs(30))
                            || output_bytes != last_bytes
                        {
                            last_bytes = output_bytes;
                            last_event = Some(now);
                            let data = json!({
                                "call": {"id":call.id,"name":call.name},
                                "elapsed_ms": (now - started).as_millis() as u64,
                                "output_bytes": output_bytes,
                            });
                            // Progress is advisory. A failing observer cannot replace a tool receipt.
                            let _ = tokio::time::timeout(
                                Duration::from_secs(1),
                                self.emit(ctx, sequence, "tool_progress", data),
                            ).await;
                        }
                    }
                }
            }
        }
        .await;
        let (output, receipt) = ToolReceipt::from_result(result, execution, mutating_dispatch, progress);
        (call, output, receipt)
    }
    fn remaining(&self, start: Instant) -> Result<Duration> {
        self.limits
            .timeout
            .checked_sub(start.elapsed())
            .ok_or_else(|| Error::new("timeout"))
    }
    fn load_tools(available: &[ToolSpec], active: &mut Vec<ToolSpec>, args: &Value) -> ToolOutput {
        let mut searchable: Vec<_> = available.iter()
            .filter(|tool| !command_control(&tool.name) && !skill_management(&tool.name))
            .collect();
        let result = |content| ToolOutput { content, changed: false };
        if args.as_object().is_some_and(|object| object.is_empty()) {
            return result(json!({"available":Self::tool_catalog(searchable),
                "active":active.iter().map(|tool| model_tool_name(&tool.name)).collect::<Vec<_>>()}));
        }
        let one_field = args.as_object().is_some_and(|object| object.len() == 1);
        if one_field && let Some(query) = args["query"].as_str().filter(|query| !query.trim().is_empty() && query.len() <= 200) {
            let query = query.trim().to_lowercase();
            let words: Vec<_> = query.split_whitespace().collect();
            let mut matches: Vec<_> = searchable.iter().filter_map(|tool| {
                let title = model_tool_name(&tool.name).replace('_', " ");
                let description = tool.description.to_lowercase();
                let score: usize = words.iter().map(|word| {
                    if title.contains(word) { 3 } else { usize::from(description.contains(word)) }
                }).sum();
                (score > 0 || model_tool_name(&tool.name) == query).then_some((score, *tool))
            }).collect();
            matches.sort_by(|(left, a), (right, b)| right.cmp(left).then_with(|| a.name.cmp(&b.name)));
            return result(json!({"matches":Self::tool_catalog(matches.into_iter().take(8).map(|(_, tool)| tool)),
                "message":"Load a matching function by its exact name. If there is no match, try a shorter query or list the available tools."}));
        }
        let names = args["names"].as_array().filter(|names| {
            one_field && !names.is_empty() && names.len() <= 8 && names.iter().all(Value::is_string)
        });
        let Some(names) = names else {
            return result(json!({"error":"invalid_arguments","message":crate::prompts::TOOL_BATCH_EMPTY.text}));
        };
        searchable.retain(|tool| names.iter().any(|name| name == model_tool_name(&tool.name)));
        if names.iter().any(|name| !searchable.iter().any(|tool| name == model_tool_name(&tool.name))) {
            return result(json!({"error":"tool_not_allowed","message":crate::prompts::TOOL_BATCH_EMPTY.text}));
        }
        let before = active.len();
        for tool in searchable {
            if !active.iter().any(|spec| spec.name == tool.name) {
                active.push(tool.clone());
            }
        }
        result(json!({"loaded":names,"already_loaded":before == active.len(),
            "message":"Call any of these functions directly on the next model turn."}))
    }

    fn tool_catalog<'a>(tools: impl IntoIterator<Item = &'a ToolSpec>) -> String {
        tools.into_iter()
            .map(|t| format!("{} [{}]: {}", model_tool_name(&t.name),
                if t.mutates { "write" } else { "read" }, ant3_plugin_api::tool::model_tool_mentions(&t.description)))
            .collect::<Vec<_>>()
            .join("
")
    }

    fn visible_skill_names(&self, session: &session::Session) -> BTreeSet<String> {
        let start = session.compaction.as_ref().map_or(0, |c| c.through);
        let mut names = BTreeSet::new();
        for turn in &session.turns[start..] {
            let Turn::Tools(items) = turn else { continue };
            for item in items {
                let content = &item.output.content;
                if item.call.name != "skill_load" || !content["instructions"].is_string() {
                    continue;
                }
                let Some(name) = content["name"].as_str() else {
                    continue;
                };
                let revision = self
                    .registry
                    .skills
                    .get(name)
                    .and_then(|skill| skill.cache_revision());
                if revision.is_none() || revision == content["revision"].as_str() {
                    names.insert(name.to_owned());
                }
            }
        }
        names
    }

    fn skill_receipts(turns: &[Turn]) -> impl Iterator<Item = (&str, &str)> {
        turns
            .iter()
            .filter_map(|turn| match turn {
                Turn::Tools(items) => Some(items),
                _ => None,
            })
            .flatten()
            .filter_map(|item| {
                let content = &item.output.content;
                if item.call.name != "skill_load" || !content.get("instructions")?.is_string() {
                    return None;
                }
                Some((content.get("name")?.as_str()?, item.call.id.as_str()))
            })
    }

    fn call_metadata(
        &self,
        session: &session::Session,
        session_id: &str,
        tools: &[ToolSpec],
        purpose: &str,
    ) -> Result<Value> {
        use sha2::{Digest, Sha256};
        let run_group = session.requests.last().and_then(|request| request.run_group.as_deref());
        let undispatched: BTreeSet<_> = session.completed.values()
            .filter_map(|report| report.metadata["undispatched_request"].as_u64()).collect();
        let previous = session
            .requests
            .iter()
            .enumerate()
            .rev()
            .skip(1)
            .find(|(index, request)| request.purpose.is_none()
                && request.run_group.as_deref() == run_group
                && !undispatched.contains(&(*index as u64)))
            .map(|(_, request)| request);
        let through = session.compaction.as_ref().map_or(0, |c| c.through);
        let previous_tools = previous.map(|r| {
            r.override_input
                .as_ref()
                .map_or(r.tools.as_slice(), |i| i.tools.as_slice())
        });
        let added = previous_tools.map_or(tools.len(), |old| {
            tools
                .iter()
                .filter(|tool| !old.iter().any(|old| old.name == tool.name))
                .count()
        });
        let encoded = serde_json::to_vec(tools).map_err(|_| Error::new("protocol"))?;
        let changed = previous_tools
            .is_some_and(|tools| serde_json::to_vec(tools).ok().as_ref() != Some(&encoded));
        let phase = if purpose == "compaction" {
            "compaction"
        } else if previous.is_none() {
            "cold_start"
        } else if previous
            .unwrap()
            .compaction
            .as_ref()
            .map_or(0, |c| c.through)
            != through
        {
            "post_compaction"
        } else if changed {
            "tools_changed"
        } else {
            "continuation"
        };
        let compaction_generation = session
            .events
            .iter()
            .filter_map(|e| e.compaction.as_ref().map(|c| c.through))
            .collect::<BTreeSet<_>>()
            .len();
        // Share routing within a host-selected scope. Standalone sessions retain
        // their original affinity across checkpoint restores and later turns.
        let cache_key = session.requests.first().map(|first| {
            let key = match &self.cache_scope {
                Some(scope) => format!("ant3:{purpose}:scope:{scope}"),
                None => format!("ant3:{purpose}:{}", first.run_id),
            };
            let hash = Sha256::digest(key);
            hash.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        });
        Ok(
            json!({"purpose":purpose,"session_id":session_id,"request_index":session.requests.len().saturating_sub(1),"prompt_cache_key":cache_key,"cache_phase":phase,"tools_added":added,"tools_changed":changed,
            "tool_count":tools.len(),"tool_schema_bytes":encoded.len(),"tool_fingerprint":Sha256::digest(&encoded).iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
            "compaction_generation":compaction_generation,"compaction_through":through}),
        )
    }
}

// An immediate update may change the target of a long-running command. Only
// the main loop consumes the input, after the outstanding call has a receipt.
async fn stop_command_on_update<F: Future<Output = Result<()>>>(
    store: &dyn session::SessionStore,
    model: &dyn Model,
    ctx: &Context,
    call: &Call,
    mut seen: i64,
    progress: &ToolProgress,
    notify: impl Fn(Value) -> F,
) {
    let started = Instant::now();
    let mut last_output = started;
    let mut bytes = 0;
    let mut poll = tokio::time::interval(Duration::from_millis(350));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pending = None;
    let mut sample = || {
        let output = progress.output_bytes();
        if output != bytes {
            bytes = output;
            last_output = Instant::now();
        }
        (bytes, last_output.elapsed().as_secs())
    };
    loop {
        if pending.is_none() {
            poll.tick().await;
        }
        let (bytes, quiet) = sample();
        let input = match pending.take() {
            Some(input) => input,
            None => match store.operator_input().await {
                Ok(input) => input,
                Err(_) => continue,
            },
        };
        if input.cursor <= seen || input.messages.is_empty() {
            continue;
        }
        seen = input.cursor;
        let status = json!({"id":call.id,"cursor":seen,"elapsed_secs":started.elapsed().as_secs(),
            "quiet_secs":quiet,"output_bytes":bytes});
        // Give the operator observable facts before waiting on inference. Do
        // not put shell arguments, stdout or the user's text on the timeline.
        let _ = notify(status.clone()).await;
        let request = ModelInput {
            system: crate::prompts::INTERRUPT_DECISION.text.into(),
            text: json!({"task":ctx.original_text,"running":call,"status":status,"updates":input.messages}).to_string(),
            tools: vec![],
            turns: vec![],
        };
        let live = LiveOutput::internal().with_max_output_tokens(256);
        let decision = CancellationToken::new();
        let _guard = decision.clone().drop_guard();
        let reply = tokio::time::timeout(
            Duration::from_secs(15),
            model.complete(request, &live, decision),
        );
        tokio::pin!(reply);
        loop {
            tokio::select! {
                result = &mut reply => {
                    if let Ok(Ok(reply)) = result
                        && reply.calls.is_empty()
                        && store.operator_input().await.is_ok_and(|latest| latest.cursor == seen)
                    {
                        let text = reply.text.trim();
                        if text == "STOP" {
                            return;
                        }
                        if let Some(answer) = text.strip_prefix("KEEP\n").map(str::trim)
                            && !answer.is_empty() && answer.len() <= 600 && answer.lines().count() == 1
                        {
                            let _ = notify(json!({"cursor":seen, "answer":answer})).await;
                        }
                    }
                    break;
                }
                _ = poll.tick() => {
                    sample();
                    if let Ok(latest) = store.operator_input().await && latest.cursor > seen {
                        pending = Some(latest);
                        break;
                    }
                }
            }
        }
    }
}

fn skipped_for_user_input(
    session: &mut session::Session,
    report: &mut Report,
    calls: VecDeque<Call>,
) {
    let observations: Vec<_> = calls.into_iter().map(|call| {
        let output = ToolOutput { content: json!({"error":"superseded_by_user_input","message":"This call was never dispatched. Replan using the user's latest instructions."}), changed: false };
        let receipt = ToolReceipt::from_output(&output, ToolExecution::NotStarted, false, &ToolProgress::default(), None);
        Observation { call, output, receipt: Some(receipt) }
    }).collect();
    report.observations.extend(observations.iter().cloned());
    session.turns.push(Turn::Tools(observations));
}
