//! Execution permissions shared by the runtime and its clients.
use crate::AntKind;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AntPermissions {
    pub queen: ExecutionPermissions,
    pub worker: ExecutionPermissions,
    pub soldier: ExecutionPermissions,
}

impl AntPermissions {
    pub fn resolved(mut self) -> Self {
        for rights in [&mut self.queen, &mut self.worker, &mut self.soldier] {
            rights.mode = Some(rights.approval_mode());
        }
        self
    }

    pub fn for_kind(&self, kind: AntKind) -> ExecutionPermissions {
        match kind {
            AntKind::Queen => self.queen,
            AntKind::Worker => self.worker,
            AntKind::Soldier => self.soldier,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    Ask,
    AcceptEdits,
    Auto,
    FullAccess,
}

impl ApprovalMode {
    pub fn asks_for(self, tool: &str) -> bool {
        match tool {
            "write" | "edit" | "apply_patch" | "platform.workspace.write" | "media_export" | "image_create" | "document_export" | "information_source_record" => self == Self::Ask,
            "platform.schedule.change" | "platform.skill.save" | "platform.workspace.publish" => matches!(self, Self::Ask | Self::AcceptEdits),
            "web_fetch" | "web_search" => matches!(self, Self::Ask | Self::AcceptEdits),
            "bash" | "exec_command" | "write_stdin" | "external.acp" | "browser"
            | "computer_use" => self != Self::FullAccess,
            _ => false,
        }
    }

    pub fn asks_for_action(self, tool: &str, action: Option<&str>) -> bool {
        if self == Self::Auto
            && matches!(
                (tool, action),
                ("browser", Some("snapshot" | "extract" | "screenshot"))
                    | ("computer_use", Some("permissions" | "describe"))
            )
        {
            return false;
        }
        self.asks_for(tool)
    }

    pub fn accepts_acp(self, kind: &str) -> bool {
        match self {
            Self::Ask => false,
            Self::AcceptEdits => kind == "edit",
            Self::Auto => matches!(kind, "read" | "search" | "think" | "edit"),
            Self::FullAccess => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExecutionPermissions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<ApprovalMode>,
    pub workspace_write: bool,
    pub shell: bool,
    pub external: bool,
}

impl Default for ExecutionPermissions {
    fn default() -> Self {
        Self {
            mode: None,
            workspace_write: true,
            shell: true,
            external: true,
        }
    }
}

impl ExecutionPermissions {
    /// Old clients stored capability limits only. Never infer full access from them.
    pub fn approval_mode(self) -> ApprovalMode {
        self.mode.unwrap_or(if !self.workspace_write {
            ApprovalMode::Ask
        } else if !self.shell {
            ApprovalMode::AcceptEdits
        } else {
            ApprovalMode::Auto
        })
    }

    pub fn intersect(self, other: Self) -> Self {
        use ApprovalMode::*;
        let mode = match (self.approval_mode(), other.approval_mode()) {
            (Ask, _) | (_, Ask) => Ask,
            (AcceptEdits, _) | (_, AcceptEdits) => AcceptEdits,
            (Auto, _) | (_, Auto) => Auto,
            _ => FullAccess,
        };
        Self {
            mode: Some(mode),
            workspace_write: self.workspace_write && other.workspace_write,
            shell: self.shell && other.shell,
            external: self.external && other.external,
        }
    }

    pub fn allows_external(self) -> bool {
        self.workspace_write && self.shell && self.external
    }

    pub fn allows(self, tool: &str) -> bool {
        match tool {
            "write" | "edit" | "platform.workspace.write" | "platform.workspace.publish" => {
                self.workspace_write
            }
            "bash" => self.shell && self.workspace_write,
            "browser" | "computer_use" => self.allows_external(),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_observes_but_does_not_authorize_input_or_unknown_actions() {
        for (tool, read, change) in [
            ("browser", "snapshot", "click"),
            ("browser", "extract", "fill"),
            ("browser", "screenshot", "open"),
            ("computer_use", "describe", "type_text"),
            ("computer_use", "permissions", "click"),
        ] {
            assert!(!ApprovalMode::Auto.asks_for_action(tool, Some(read)));
            assert!(ApprovalMode::Auto.asks_for_action(tool, Some(change)));
            assert!(ApprovalMode::Auto.asks_for_action(tool, None));
            assert!(ApprovalMode::Auto.asks_for_action(tool, Some("unknown")));
            assert!(ApprovalMode::Ask.asks_for_action(tool, Some(read)));
            assert!(!ApprovalMode::FullAccess.asks_for_action(tool, Some(change)));
        }
        assert!(ApprovalMode::Auto.asks_for_action("bash", Some("snapshot")));
    }
}
