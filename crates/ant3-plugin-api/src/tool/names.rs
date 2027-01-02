//! Stable names for the model's tool directory. Execution uses the registered name.

pub fn model_tool_name(registered: &str) -> &str {
    match registered {
        "file.read" => "read_file",
        "file.write" => "write_file",
        "file.edit" => "edit_file",
        "file.find" => "find",
        "file.grep" => "grep",
        "shell.run" if cfg!(windows) => "powershell",
        "shell.run" => "bash",
        "shell.output" => "read_output",
        "shell.input" => "write_stdin",
        "shell.stop" => "stop_command",
        "web.search" => "web_search",
        "web.read" => "web_fetch",
        "source.catalog" => "search_sources",
        "source.manage" => "update_source_catalog",
        "document.read" => "read_document",
        "document.preview" => "preview_document",
        "document.export" => "export_document",
        "data.analyze" => "analyze_data",
        "image.inspect" => "inspect_image",
        "image.create" => "create_image",
        "media.inspect" => "inspect_media",
        "media.export" => "export_media",
        "knowledge.search" => "search_knowledge",
        "knowledge.read" => "read_knowledge",
        "knowledge.save" => "save_knowledge",
        "memory.search" => "search_memory",
        "memory.read" => "read_memory",
        "memory.save" => "save_memory",
        "history.lookup" => "search_history",
        "workspace.artifact.publish" | "workspace.temporary.publish" => "publish_artifact",
        "workspace.artifact.list" => "list_artifacts",
        "workspace.artifact.read" => "read_artifact",
        "workspace.artifact.import" => "import_artifact",
        "session.plan.update" => "update_plan",
        "session.ask_user" => "ask_user",
        "session.wait" => "wait_for_timer",
        "workshop.background_task" => "start_background_task",
        "schedule.list" => "list_schedules",
        "schedule.change" => "change_schedule",
        "skill.list" => "list_skills",
        "skill.save" => "save_skill",
        "skill_load" => "load_skill",
        "tool_load" => "tool_search",
        "ant3.board.list" => "ant3_list_tasks",
        "ant3.board.result" => "ant3_read_task_results",
        "ant3.board.split" => "ant3_delegate_tasks",
        "ant3.board.claim" => "ant3_claim_task",
        "ant3.board.progress" => "ant3_report_progress",
        "ant3.swarm.manage" => "ant3_manage_swarm",
        "ant3.message.send" => "ant3_send_agent_message",
        "ant3.note.list" => "ant3_list_notes",
        "ant3.note.save" => "ant3_save_note",
        "ant3.delivery.submit" => "ant3_submit_delivery",
        "ant3.trace.list" => "ant3_list_traces",
        "ant3.trace.add" => "ant3_add_trace",
        "ant3.audit.read" => "ant3_read_audit_evidence",
        "ant3.audit.submit" => "ant3_submit_audit_verdict",
        _ => registered,
    }
}

/// Present registered names in trusted tool guidance without changing stored data.
pub fn model_tool_mentions(text: &str) -> String {
    let is_name_char = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-');
    let mut projected = String::with_capacity(text.len());
    let mut start = 0;
    for (offset, ch) in text.char_indices().filter(|(_, ch)| !is_name_char(*ch)) {
        let token = &text[start..offset];
        let name = token.trim_end_matches('.');
        projected.push_str(model_tool_name(name));
        projected.push_str(&token[name.len()..]);
        projected.push(ch);
        start = offset + ch.len_utf8();
    }
    let token = &text[start..];
    let name = token.trim_end_matches('.');
    projected.push_str(model_tool_name(name));
    projected.push_str(&token[name.len()..]);
    projected
}
