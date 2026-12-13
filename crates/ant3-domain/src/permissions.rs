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
            "write" | "edit" | "apply_patch" | "platform.workspace.write" => self == Self::Ask,
            "platform.workspace.publish" => matches!(self, Self::Ask | Self::AcceptEdits),
            "bash" | "exec_command" | "write_stdin" | "external.acp" | "web_fetch" | "web_search"
            | "browser" | "computer_use" => self != Self::FullAccess,
            _ => false,
        }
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
