//! Map plugin policy error codes to bounded HTTP/storage faults.
use ant3_storage::error::Fault;

pub(crate) fn plugin_fault(code: impl Into<String>) -> Fault {
    let code = code.into();
    let status = match code.as_str() {
        "invalid_colony_memory_name"
        | "colony_memory_too_large"
        | "colony_memory_limit"
        | "invalid_colony_memory_id"
        | "invalid_colony_search"
        | "invalid_knowledge_title"
        | "invalid_knowledge_text"
        | "invalid_knowledge_id"
        | "invalid_knowledge" => 400,
        "memory_read_only" => 403,
        "knowledge_not_found" => 404,
        "knowledge_changed" | "colony_memory_changed" | "colony_memory_name_taken" => 409,
        _ => 500,
    };
    Fault(status, code)
}
