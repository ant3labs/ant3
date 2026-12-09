//! Compile-time limits for the Ant³ runtime.
//! Changes take effect after rebuilding. Limits with different names apply to
//! different operations, even when their default values are equal.

// Scheduling capacity
pub const INSTANCES: usize = 1_024;
pub const WORKERS: usize = 64;
/// Open root tasks, including completed tasks awaiting acceptance.
pub const BOARD_ACTIVE_ROOTS: usize = 256;
/// Maximum split depth below a root task.
pub const BOARD_SPLIT_DEPTH: usize = 6;
/// Maximum children created in one split.
pub const BOARD_SPLIT_CHILDREN: usize = 128;
pub const REWORK_CHAIN_LIMIT: usize = 8;
pub const REWORK_COOLDOWN_BASE_MS: i64 = 60_000;
pub const REWORK_COOLDOWN_MAX_MS: i64 = 900_000;
pub const SELF_SELECT_POOL_MAX: usize = 64;
pub const IDLE_BURN_PER_MIN: i64 = 0;
pub const POOR_PRESET_FAILURES: u32 = 3;
pub const TRACE_HALF_LIFE_MS: i64 = 30 * 60 * 1000;
pub const TRACE_MAX_STRENGTH: f64 = 100.0;
pub const TRACE_PERCEPTION_THRESHOLD: f64 = 1.0;
pub const TRACE_MAX_HALF_LIFE_MINUTES: i64 = 1_440;
pub const TRACE_STRENGTH_CONFIG_MAX: f64 = 10_000.0;
pub const AUDIT_AUTO_REWORKS: usize = 4;
pub const AUDIT_EVIDENCE_PAGE_CHARS: usize = 24_000;
pub const AUDIT_DEADLINE_MS: i64 = 900_000;
pub const AUDIT_ATTEMPTS: i64 = 8;
pub const FLEET_MAX_TTL_SECONDS: u64 = 365 * 24 * 60 * 60;
pub const BOARD_NOTES_PER_ROOT: usize = 256;
pub const BOARD_NOTES_PER_RUN: usize = 32;
pub const BOARD_TRACES_PER_ROOT: usize = 8_192;
pub const BOARD_TRACES_PER_RUN: usize = 512;

// Task and conversation input
pub const TITLE_GENERATION_INPUT_BYTES: usize = 8_000;
pub const PROCESS_PLUGIN_DESCRIPTION_BYTES: usize = 8_000;
pub const PROCESS_PLUGIN_INSTRUCTIONS_BYTES: usize = 64 * 1024;
pub const TASK_TITLE_BYTES: usize = 512;
pub const TASK_INSTRUCTIONS_BYTES: usize = 128 * 1024;
pub const TASK_ACCEPTANCE_BYTES: usize = 64 * 1024;
pub const TASK_REVIEW_FEEDBACK_BYTES: usize = 64 * 1024;
pub const CHAT_MESSAGE_BYTES: usize = 64 * 1024;
pub const CHAT_COMMAND_KEY_BYTES: usize = 128;
pub const TASK_REPLY_BYTES: usize = 64 * 1024;
pub const RUN_INPUT_BYTES: usize = 256 * 1024;
pub const ROUTING_REASON_BYTES: usize = 2_000;
pub const TASK_PROGRESS_BYTES: usize = 8_000;
pub const BOARD_NOTE_BYTES: usize = 16 * 1024;
pub const BOARD_NOTE_SUPPORT: usize = 16;
pub const BOARD_TRACE_NOTE_BYTES: usize = 2_000;
pub const COMMAND_KEY_BYTES: usize = 160;
pub const AUDIT_EVIDENCE_BYTES: usize = 256 * 1024;
pub const AUDIT_INPUT_BYTES: usize = 2 * 1024 * 1024;
pub const REWORK_FEEDBACK_CONTEXT_BYTES: usize = TASK_REVIEW_FEEDBACK_BYTES;
pub const AUDIT_REASON_BYTES: usize = 8_000;

// Agent messaging
pub const AGENT_MESSAGE_BYTES: usize = 32 * 1024;
pub const MESSAGE_DISPOSITION_BYTES: usize = 16 * 1024;
pub const MESSAGES_PER_RUN: i64 = 512;
pub const MESSAGE_CAUSAL_DEPTH: i64 = 64;
pub const MESSAGES_PENDING_TOTAL: i64 = 16_384;
pub const MESSAGES_PENDING_PER_RECIPIENT: i64 = 512;
pub const MESSAGES_PER_CORRELATION: i64 = 4_096;

// Attachments and files
pub const TASK_ATTACHMENT_COUNT: usize = 32;
pub const TASK_ATTACHMENT_TOTAL_BYTES: usize = 256 * 1024 * 1024;
pub const WORKSPACE_TEXT_BYTES: usize = 8 * 1024 * 1024;
pub const WORKSPACE_ARTIFACT_BYTES: usize = 256 * 1024 * 1024;
pub const ATTACHMENT_NAME_BYTES: usize = 255;
pub const ATTACHMENT_MEDIA_TYPE_BYTES: usize = 127;
pub const COLONY_DIRECTORY_ROOTS: usize = 512;
pub const COLONY_INDEX_ENTRIES: usize = 250_000;
pub const COLONY_INDEX_PAGE: usize = 32;
pub const COLONY_SEARCH_QUERY_BYTES: usize = 8_192;

// Transport
pub const TASK_MULTIPART_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const HTTP_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const TASK_MULTIPART_OVERHEAD_BYTES: usize = TASK_MULTIPART_JSON_BYTES + 128 * 1024;
pub const SHARED_JSON_BYTES: usize = HTTP_JSON_BYTES;
pub const SHARED_CONNECT_SECONDS: u64 = 2;
pub const SHARED_READ_SECONDS: u64 = 120;
pub const CLI_INPUT_BYTES: usize = HTTP_JSON_BYTES;
pub const MCP_FRAME_BYTES: u64 = 4 * 1024 * 1024;
pub const MODEL_CONNECT_SECONDS: u64 = 15;
pub const MODEL_READ_SECONDS: u64 = 300;
pub const MODEL_REQUEST_SECONDS: u64 = 1_800;
pub const ROUTING_REQUEST_SECONDS: u64 = 20;

// Device sharing
pub const PAIRING_ROUTES: usize = 8;
pub const ROUTE_ENDPOINT_BYTES: usize = 512;
pub const DISCOVERED_ROUTES: usize = 8;
pub const DEVICE_SESSION_SECONDS: i64 = 365 * 24 * 60 * 60;
pub const PAIRING_INVITE_MIN_SECONDS: i64 = 60;
pub const PAIRING_INVITE_MAX_SECONDS: i64 = 3_600;
pub const PAIRING_LINK_BYTES: usize = 8_192;

// Presets and model services
pub const IDENTIFIER_BYTES: usize = 80;
pub const PRESET_PURPOSE_BYTES: usize = 8_000;
pub const PRESET_OBJECTIVE_BYTES: usize = 32_000;
pub const PRESET_INSTRUCTIONS_BYTES: usize = 128 * 1024;
pub const PROMPT_BUNDLE_DESCRIPTION_BYTES: usize = 8_000;
pub const PROMPT_BUNDLE_INSTRUCTIONS_BYTES: usize = 64 * 1024;
pub const PRESET_PARAMETER_COUNT: usize = 64;
pub const PRESET_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;
pub const PRESET_PARAMETERS_BYTES: usize = 128 * 1024;
pub const PRESET_PLUGIN_INSTRUCTIONS_BYTES: usize = 256 * 1024;
pub const PRESET_TOOL_COUNT: usize = 128;
pub const PRESET_PLUGIN_COUNT: usize = 32;
pub const PRESET_AGENT_MODEL_BYTES: usize = 256;
pub const PRESET_AGENT_MCP_SERVERS: usize = 16;
pub const PRESET_WORKER_CONFIG_BYTES: usize = 256 * 1024;
pub const MODEL_SERVICE_MODELS: usize = 4_000;
pub const MODEL_SERVICE_MODEL_BYTES: usize = 300;
pub const PRESET_INHERITANCE_DEPTH: usize = 32;

// Energy settings
pub const ENERGY_DEFAULT: i64 = 100_000_000;
pub const ENERGY_MAX: i64 = 1_000_000_000_000;
pub const ENERGY_RESERVE: i64 = 0;
pub const ENERGY_UNKNOWN_COST: i64 = 1_500;
pub const ENERGY_ACCEPT_REFUND: i64 = 4_000;
pub const ENERGY_COMPLETE_REFUND: i64 = 500;
pub const TOKENS_PER_ENERGY: i64 = 1;
pub const MAX_COLONY_BUDGET: i64 = 1_073_741_824;
pub const COLONY_BUDGET_DEFAULT: i64 = 200_000;
pub const ENERGY_ADJUSTMENT_MAX: i64 = 1_000_000;

// Model execution and context
pub const CONVERSATION_RECENT_TURNS: usize = 12;
pub const CONVERSATION_OLDER_EXCERPTS: usize = 24;
pub const CONVERSATION_PROMPT_BYTES: usize = 96_000;
pub const REWORK_PREVIOUS_OUTPUT_BYTES: usize = 32_000;
pub const CONTEXT_WINDOW_TOKENS: usize = 128_000;
pub const CONTEXT_TRIGGER_PERCENT: usize = 80;
pub const CONTEXT_TARGET_PERCENT: usize = 60;
pub const CONTEXT_SUMMARY_TOKENS: usize = 8_192;
pub const CONTEXT_OUTPUT_RESERVE_TOKENS: usize = 8_192;
pub const CONTEXT_KEEP_RECENT_EXCHANGES: usize = 2;
pub const ENGINE_ROUNDS: u32 = 256;
pub const ENGINE_TOOL_CALLS: u32 = 1_024;
pub const ENGINE_TIMEOUT_SECONDS: u64 = 3_600;
pub const RUN_WAIT_MIN_SECONDS: i64 = 5;
pub const RUN_WAIT_REASON_CHARS: usize = 240;
pub const RUN_WAIT_MAX_SECONDS: i64 = 7 * 24 * 60 * 60;

// External executors
pub const ACP_SESSIONS_PER_RUN: usize = 16;
pub const ACP_PROMPT_BYTES: usize = 1024 * 1024;
pub const ACP_TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3_600);
pub const ACP_FRAME_BYTES: u64 = 8 * 1024 * 1024;
pub const ACP_OUTPUT_BYTES: usize = 256 * 1024;
pub const CODEX_TASK_BYTES: usize = 1024 * 1024;
pub const COMMAND_OUTPUT_BYTES: usize = 512 * 1024;
pub const CODEX_TIMEOUT_SECONDS: u64 = 3_600;

// Process plugins
pub const PLUGIN_FRAME_BYTES: u64 = 128 * 1024;
pub const PLUGIN_FILES: usize = 128;
pub const PLUGIN_TOOLS: usize = 32;
pub const PLUGIN_SCHEMA_PROPERTIES: usize = 64;
pub const PLUGIN_PROGRESS_BYTES: usize = 2_000;
pub const PLUGIN_SCHEMA_DEPTH: usize = 16;
pub const PLUGIN_SCHEMA_NODES: usize = 512;
pub const PLUGIN_PACKAGE_BYTES: usize = 32 * 1024 * 1024;
pub const PLUGIN_MANIFEST_BYTES: u64 = 512 * 1024;
pub const PLUGIN_PROGRESS_COUNT: usize = 64;
pub const PLUGIN_CONCURRENT_PROCESSES: usize = 8;
pub const PLUGIN_SLOT_TIMEOUT_SECONDS: u64 = 2;

// History and pagination
pub const TRACE_EVENT_CAPACITY: usize = 50_000;
pub const BOARD_TOOL_PAGE: usize = 64;
pub const BOARD_RESULT_PAGE_CHARS: usize = 64_000;
pub const BOARD_RESULT_DEFAULT_PAGE_CHARS: usize = 16_000;
pub const BOARD_RECENT_REVIEWS: usize = 64;
pub const BOARD_SNAPSHOT_ROOTS: usize = 400;
pub const SNAPSHOT_RUNS: usize = 400;
pub const SNAPSHOT_COLLECTION: usize = 1_024;
pub const CHAT_MESSAGE_PAGE: usize = 100;
pub const CHAT_EVENT_PAGE: usize = 200;
pub const MESSAGE_DEFAULT_PAGE: usize = 50;
pub const MESSAGE_MAX_PAGE: usize = 400;
