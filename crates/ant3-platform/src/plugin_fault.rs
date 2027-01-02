//! Map plugin policy error codes to bounded HTTP/storage faults.
use ant3_storage::error::Fault;

pub(crate) fn plugin_fault(code: impl Into<String>) -> Fault {
    let code = code.into();
    let status = match code.as_str() {
        "invalid_memory_title"
        | "invalid_memory_id"
        | "invalid_memory_origin"
        | "memory_text_required"
        | "memory_too_large"
        | "memory_limit_exceeded"
        | "invalid_colony_search"
        | "invalid_knowledge_source"
        | "invalid_knowledge_title"
        | "invalid_knowledge_text"
        | "invalid_knowledge_id"
        | "invalid_knowledge" => 400,
        "memory_scope_forbidden" | "knowledge_scope_forbidden" => 403,
        "memory_not_found" | "knowledge_not_found" => 404,
        "knowledge_changed"
        | "knowledge_protected_by_manual"
        | "memory_changed"
        | "memory_title_taken"
        | "memory_protected_by_manual" => 409,
        _ => 500,
    };
    Fault(status, code)
}
