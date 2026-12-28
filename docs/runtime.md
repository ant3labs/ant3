# Ant³ runtime contracts

Detailed behavior and integration boundaries for the Rust runtime. Start with the [README](../README.md), [offline example](../plugins/harnesses/ant3-harness/examples/quickstart.rs), or [中文导读](runtime-guide.zh-CN.md).

## Composition

| Capability | Contract |
| --- | --- |
| Models | `Model`: portable request/reply, optional provider Token usage and opaque continuation; reports live deltas into `LiveOutput` |
| Inputs | `Source`: decode a channel event; networking belongs to the host |
| Presets | `AgentProfile`: instructions, authorized tools and selected skills |
| Tools | `Tool`: validate, execute, return a truthful result |
| Prompts | `PromptSection`: ordered, context-aware contributions; optional `InteractionPrinciples` |
| Skills/resources | `skills::Skill`, `FileBundle`: reloadable instructions and bounded resource reads |
| Services | `Registry::provide/service`: named, type-checked capabilities |
| Capability installation | `Registry::register`: transactional registration into a registry snapshot |
| Scheduled work | `work::WorkStore`: generic lease seam, implemented by the host |
| Execution | `AgentDriver`: replaceable loop; `Ant` implements it |
| Conversations | `SessionStore`: revision-fenced checkpoints carrying a small header and newly sealed events, messages, request snapshots and receipts |
| Developer Trace | `Ant::trace_events` collects in process; `TraceSink` receives the events |
| Observability | `Observer`: ordered run events, including tool arguments and outcomes |
| Interception | `Policy`: ordered request/call rewrite or denial; post-commit checks |
| Delivery | `Transport`: explicit host-authorized outbound message and external receipt |

The simplest host registers a source, model, optional tools/skills/prompts and a task, then calls `Ant::run_session`. `Ant::run` intentionally creates an isolated ephemeral conversation. A host that needs its own loop implements `AgentDriver`; channel identity and session-key policy belong to the host.

Consecutive authorized read calls in one model reply execute in batches of at most four when their implementations opt in with `Tool::parallel_safe()`. The default is sequential: `mutates=false` alone is not sufficient because reads can share browser state or extraction caches. Mutating tools, non-opted-in tools and skill/tool loading are ordering barriers; a registry with execution policies remains sequential to preserve rewrite and post-receipt semantics. Each batch's dispatches are checkpointed before execution, then receipts are checkpointed individually in completion order and correlated by call ID. Cancellation, deadlines, checkpoint errors and observer errors drain started calls before stopping; no new batch starts after a run-level failure. Concurrent futures stay in the caller's task so host task-local context is preserved. No persistent format change is required.

Normal model requests emit `model_progress` every 30 seconds while pending. Long calls emit `tool_progress` after two seconds, then when output counts change (at most once every two seconds) or after 30 seconds of silence. Tools can override `execute_with_progress` and report observed byte counts through `ToolProgress`. Tools that implement only `execute` still report elapsed time. These events contain timing and counts. The tool receipt still carries the output and remains authoritative.

The native Worker registers the `progressive-tools` service by default. Its ordinary entry catalog is the authorized intersection of `file.read`, `file.write`, `file.edit`, `shell.run`, `file.find`, and `file.grep`, with explicitly required tools and audit tools admitted when applicable. Web search, direct reading and browser access are deferred. The `deep_research` skill loads all three authorized Web capabilities and `source.catalog` together so the model can choose its path. `tool_load` publishes the exact authorized names as an enum. `tool_load({})` returns descriptions and currently active names; `tool_load({"names":[...]})` loads up to eight definitions for subsequent model requests. `skill_load` reads a relevant workflow and loads its declared authorized initial tools, including its resource reader. Tool loading never executes the loaded capability. The next model request carries the full schemas. If a proposed final reply immediately follows a successful named tool load, the Harness asks the model once to check whether the requested outcome requires using the visible tools. The Worker restores successful load receipts on resume of the same Run; a new Run starts with its entry catalog. Standalone hosts can choose their own entry list with the same service.

Installation functions passed to `Registry::register` must only register owned capabilities; registration is transactional, so a failing install leaves the previous registry intact. This does not roll back external effects or mutations inside shared objects. Rust `Arc`/`Drop` provide resource ownership; the runtime never unloads native code under a running future.

## Durable timer waits

A host that enables `Ant::with_timer_wait` exposes `session.wait`. The model calls it alone after its previous tools return. It accepts a delay of 5 seconds to 24 hours and a short reason for the operator. The kernel checkpoints the tool receipt and a report containing the wake deadline in the same session revision.

The platform parks the Run in SQLite, keeps its task claim and releases its worker slot. When the deadline is due, it claims the same Run and continues in the same session with a fresh delivery ID. Earlier outcomes remain in the conversation and in the final Run report. Recovery can park a completed timer receipt after a crash between the session checkpoint and the scheduler write. A resumed delivery without an admitted turn can be queued again. A running tool with an uncertain result still uses interrupted recovery. Cancellation clears a parked timer and preserves previous receipts.

## Model service admission

All model services share the process-local colony slot setting (`concurrency.max_concurrent_runs`, default 16). Managed services can specify a shared group and optionally cap that group's share of the total. With no override, each group inherits the configured total. Execution, integration, routing, titles, learning, compaction and inference probes acquire a slot through the authorized backend. The same setting bounds active Runs. Among eligible queued requests, integration and regular execution get earlier admission than auxiliary requests, with elapsed waiting time included in the order.

Preset classification runs alongside the control-plane tick, so Run lease recovery and task settlement continue while the classifier waits for capacity or a provider reply. A classifier result can create a Run only while the same task version and routing attempt are still active. Storage checks those conditions and creates the Run in one transaction.

Board settlement checks the terminal member, task version and latest invitation inside the mutation transaction. A stale decision leaves the member available for the next tick. A result awaiting audit leaves a durable follow-up. Audit creation and experience accounting commit together and a retry can resume the follow-up after interruption.

Provider capacity and rate-limit responses reduce the group's active ceiling and pause new admissions. The cooldown observes `Retry-After` when present, with minimums of five seconds for capacity and ten seconds for rate limits. Three consecutive successes after the cooldown restore one slot, up to the configured ceiling. Permits are released on completion, failure, cancellation or future drop. The queue and its adaptive state are local to the running host process.

A native Run that would spend more than five seconds waiting for capacity saves its session and parks with reason `model_capacity`. The existing lease transaction releases the worker slot. The persisted wait keeps the capacity group, queue timestamp and deadline. On re-claim, the Run continues without repeating confirmed tool operations or spending a provider recovery attempt on queue admission. Plain queue saturation is rechecked on a short timer. During a known cooldown the Run uses the cooldown deadline. External ACP model queues belong to their executors.

The native Worker records each admitted model call as `execution.model_attempt`, linked to its Run and request index. It records queue time separately from HTTP sends and the time to the first observed output. Providers can send multiple HTTP requests for one model call, and each send has its own timing. Usage and cache counters are populated from the provider reply when available. The task timeline shows reported usage separately from the terminal state. Private learning is bounded background work scheduled after the Run settles and carries separate usage.

### Task questions and operator updates

Native model runs can use `session.ask_user` to ask one question with up to five optional choices. Only the asking run parks. A reply targets its question ID and records the answer and wakeup in one transaction. The same run resumes with the answer and its existing receipts. Duplicate submissions share the original command receipt. On restart an answered turn can be queued again if no tool dispatch was recorded.

Task updates are persisted against the task root. The runtime merges new input before generation and checks its version together with the tool dispatch checkpoint. An update can cut short an in-flight model response. A tool already admitted runs to its receipt. Calls still awaiting dispatch are replanned against the update. The execution status endpoint reads recorded activity and can respond while a model or tool is still running.

## Conversation and recovery contract

- User messages, complete assistant replies (including tool calls/continuation), and every tool result are persisted. A normal assistant question followed by a normal user message is a multi-turn interaction; no clarification state machine is required.
- Each admitted request records its prompt, tool schemas, model registration key and history range. `Session::request_input` reconstructs the exact harness-level request. Model adapters own SDK-specific translation; the harness owns history compaction.
- Tools receive errors as model-visible observations, including optional explanations and structured details. Unknown/disallowed calls cannot execute. Malformed tool JSON and empty model replies each allow one corrective generation within the existing round/deadline budget; completed tool effects are retained.
- The native Worker saves the session and parks a board Run for a recoverable model failure. It can resume the same Run up to five times, with delays of 5, 10, 20, 40 and 80 seconds. Provider `Retry-After` and capacity cooldown can extend the delay. The operator can resume early or send new instructions to wake the Run. Every scheduled retry is recorded. Uncertain tool effects require inspection, and authentication, permission and policy errors are reported directly.
- A tool rejected before execution records no effect. Recovery also recognizes older Core receipts whose tool and error identify a confirmed preflight rejection. Unresolved dispatches and effects still require inspection, regardless of when they occurred.
- After the retry budget is exhausted, the Run settles as failed and keeps its recorded results. The board records unresolved swarm work and lets outstanding work finish before assembling the available evidence if the root Run fails. Partial delivery keeps the failure visible.
- When a root Run is interrupted, the board saves any draft excerpt, completed child results, notes and published files as a partial delivery in the same transaction that settles the task and cancels outstanding work. Any text streamed before the model failure remains in the session.
- A delivery is scoped by session plus source/event ID. A duplicate settled delivery returns its report; changed content under that ID conflicts. A new intentional attempt needs a new event ID. This prevents re-running writes while preserving the original outcome.
- Stores must atomically compare revisions. A session with a live owner rejects another run. The host must establish exclusive ownership and prove an old run is stopped before calling `recover_interrupted`; a timestamp alone is insufficient.
- `Session.events` holds immutable checkpoint deltas: turns, admitted requests, effective tool dispatches, state and receipts. `replay(cursor)` has no side effects; `fork(cursor)` accepts settled boundaries and starts at revision zero. `compact(through, summary)` also supports host-supplied summaries at settled boundaries. Compaction only changes future projections, retaining original events and exact historical requests.
- The first `seal()` after loading validates the whole event log once; later checkpoints inspect only the suffix added since the previous seal. After that first validation the immutable event log is authoritative; in-memory rewrites of sealed prefix fields are not detected again until reload. A checkpoint carries only the small header (`format_version`, external Harness handles) and the newly sealed events since the previous persisted count; the full Session is neither serialized nor rewritten across the Worker/Harness store boundary. A store compares the expected revision and appends events atomically. The SQLite host keeps a small session header with the revision and non-history fields and appends each sealed event as an immutable `session_events` row. There is no legacy single-document session format; the storage upgrade clears prior sessions and runtime state while keeping model, settings, plugin, credential, memory, knowledge, and skill configuration. The database uses WAL with `synchronous=FULL` so committed receipts survive host power loss.
- Recovery preserves known receipts, marks missing tool results as outcome-unknown, and never automatically replays an uncertain operation. Exactly-once external effects require tool-side idempotency/transactions. The runtime cannot make an arbitrary remote write atomic with its checkpoint.
- Cancellation and deadlines signal tools cooperatively, but started tool futures are drained rather than dropped. Tool implementations must honor cancellation and settle; arbitrary in-process code cannot be forcibly killed safely.
- A model call that is cancelled or times out keeps the text it had already streamed: those deltas become the assistant's turn (no continuation, no tool call) when the run settles. Fragments are accumulated in memory, not checkpointed individually; a process crash before settlement can lose them. The run itself still fails and is never reported as success. Adapters must report through `LiveOutput` only what they would be willing to persist; a host that streams credentials must scrub before reporting.

Memory stores are supplied for embeddings/tests. Durable stores implement the same traits; durable adapters belong to the host, not this crate. Checkpoints carry `Session::format_version`; a store that meets a newer value must refuse it (`Session::ensure_supported`) rather than reinterpret fields it does not know, which is what makes a shared cloud store safe to roll forward.

Policies run in registration order. `before_step` can rewrite a request but cannot add unauthorized tool schemas; `before_tool` can rewrite a call but must preserve its ID. The original call and effective dispatch are both retained. `after_tool` receives an immutable, already-durable receipt: returning an error stops subsequent work without denying an effect that already happened. Tool-side validation remains mandatory.

`Registry::deliver` is explicit and never called automatically after a model reply. The host claims its delivery ledger and binds credentials/recipient context in a `Transport` adapter first. Unknown sends are not retried by the framework; recovery and durable delivery state belong to that host ledger.

## Scope

Native Rust plugin composition, instruction/resource bundles and automatic semantic context compaction are supported. Dynamic native library unloading, Node/Cordis plugin execution, MCP transports, provider SDKs and application-specific approval UIs are separate adapters/capabilities. Adding a normal tool or skill does not require changing the loop.

## Context budget

The harness kernel always owns context budgeting and compaction. Hosts provide configuration, not behavior switches: `Settings.context` supplies `default_window_tokens`, `trigger_percent`, `target_percent`, `summary_tokens`, `output_reserve_tokens`, and `keep_recent_exchanges`; each model service can override the raw limits through `context_window_tokens` and `max_output_tokens`. Model adapters report only `ModelContextLimits` through `Model::context_limits()`. The kernel derives and validates the effective `ContextBudget` from those values.

Output limits come from the individual call first, then the model service's configured `max_output_tokens`. With neither value, the OpenAI-compatible and Responses adapters omit the limit and use the service default. For Anthropic's required `max_tokens` field the adapter uses its own 8,192-token fallback.

Every model round checks `used_tokens / window_tokens`. The latest matching model reply's `usage.input + usage.output` is the baseline; cached input is already included, and earlier calls are not accumulated. New content and growing instructions/schemas are estimated at serialized UTF-8 bytes / 3. Without matching usage (first request, changed model, or freshly compacted history), the full input uses that estimate. This is an occupancy heuristic, not exact tokenization or billing. `context_usage` traces record the count, percentage and effective budget.

The kernel also applies one current deterministic projection to every historical request: older `file.read`/`file.grep`/`file.find`/`shell.run` receipts are shortened once they exceed the retained window, web receipts are compacted with stable previews, identical payloads become references, and model-facing web digests are removed. Raw receipts stay immutable in the session. There is no per-request projection policy flag and no legacy projection replay; old session checkpoints are cleared by the storage upgrade instead of being reinterpreted.

The trigger and target must satisfy `0 < target_percent < trigger_percent < 100`; output reservation must cover normal replies and compaction, and summary limits are capped by the output reservation. Retention may prevent reaching the target. If the remaining input still fits, execution continues; truncated summaries are rejected. Settings and model service options are host concerns.

The same registered model summarizes older complete exchanges, including during a long tool loop. Parallel calls and their receipts stay together. The current user request is retained verbatim; retained native continuations are untouched. Summaries merge prior summaries, preserve known outcomes and uncertainty, and are labeled untrusted historical context rather than fresh instructions or authorization.

Internal requests have `purpose="compaction"`, are checkpointed before dispatch, pass through `before_step` policies with no tools, and use the same model/budget wrapper, cancellation and run deadline. Adapters must honor `LiveOutput::is_internal()` and `max_output_tokens()` and never publish these outputs to chat observers. Summary usage contributes to billed run totals, not to the next conversation's occupancy baseline; compaction trace events record boundaries, counts, reply and errors. Valid summaries are revision-fenced in the session checkpoint and survive reopen without changing chat history.

Failed, cancelled, empty, oversized or tool-calling summaries are rejected without replacing the prior projection. No provider retry, tool execution or destructive truncation is performed. If the current request, schemas, a single indivisible exchange, or the retained suffix cannot fit, the run returns `context_limit`; a summary that fails to reduce input returns `compaction_no_progress`. The host can choose a larger appropriate budget or fetch smaller tool results. Raw checkpoint storage still grows with history unless retention is enabled; this feature bounds model context, not archival storage. Optional `Settings.retention` cleanup removes terminal-run `execution.text_delta` fragments and sessions of terminated instances after configured days; both default to keep forever. Cleanup runs in bounded batches with `PRAGMA optimize` and a passive WAL checkpoint after deletions. `/health` reads database, WAL, event and session row counters over a separate read-only connection plus the configured database size warning flag.

## Developer Trace

Trace is owned by the harness: every run records its ordered events in a bounded in-process buffer, so no plugin, sink or host setup is needed to read recent events with `Ant::trace_events`. Older events are evicted when the buffer fills. Attach a `TraceSink` (`Registry::trace`) when the host must persist or forward them; recording stays best-effort with a bounded sink deadline, and diagnostic failures never invalidate business receipts. Conversation checkpoints remain authoritative regardless of trace persistence.

Events are handed over verbatim — model input, tool arguments and tool output. The harness ships no viewer and no storage: a host renders, stores or ships them however it likes, and owns escaping untrusted payloads in whatever medium it chooses, plus retention and locality. Model adapters must keep credentials out of `Model::metadata` and their returned continuations; hosts must filter sensitive content before emitting it.

Trace events may carry a generic correlation ID to group host scheduling/budget events with model execution. The standalone package still has no SQLite, channel, person or calendar dependency.
