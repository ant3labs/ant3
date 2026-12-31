//! Execution permission contract shared by the runtime and plugins.
use serde::{Deserialize, Serialize};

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
            "file.write"
            | "file.edit"
            | "file.patch"
            | "workspace.file.write"
            | "workspace.artifact.import"
            | "media.export"
            | "image.create"
            | "document.export"
            => self == Self::Ask,
            "schedule.change"
            | "skill.save"
            | "source.manage"
            | "workspace.artifact.publish"
            | "workspace.temporary.publish" => {
                matches!(self, Self::Ask | Self::AcceptEdits)
            }
            "web.read" | "web.search" => matches!(self, Self::Ask | Self::AcceptEdits),
            "shell.run" | "shell.output" | "shell.input" | "shell.stop" | "shell.start" | "shell.session" | "browser" | "computer_use" => {
                self != Self::FullAccess
            }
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
            "browser" | "computer_use" => self.allows_external(),
            _ => match crate::execution::Configuration::workspace_category(tool) {
                Some("write" | "edit") => self.workspace_write,
                Some("bash") => self.shell && self.workspace_write,
                _ => true,
            },
        }
    }
}

pub fn queen_tool(name: &str, workspace_tool: bool) -> bool {
    workspace_tool
        || matches!(
            name,
            "session.plan.update"
                | "workspace.artifact.publish"
                | "ant3.board.list"
                | "ant3.board.claim"
                | "ant3.delivery.submit"
                | "ant3.board.result"
        )
}
