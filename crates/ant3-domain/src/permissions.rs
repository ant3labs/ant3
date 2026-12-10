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
#[serde(default, deny_unknown_fields)]
pub struct ExecutionPermissions {
    pub workspace_write: bool,
    pub shell: bool,
    pub external: bool,
}

impl Default for ExecutionPermissions {
    fn default() -> Self {
        Self {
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
            _ => true,
        }
    }
}
