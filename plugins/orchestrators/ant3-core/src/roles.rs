//! Colony roles and their capability policy.
use ant3_plugin_api::permissions::ExecutionPermissions;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AntKind {
    Queen,
    Worker,
    Soldier,
}

impl AntKind {
    pub const ALL: [Self; 3] = [Self::Queen, Self::Worker, Self::Soldier];
    pub const LEGACY_DEFAULT: (&str, &str) = ("default-ant", "1.0.0");
    pub const LEGACY_QUEEN: (&str, &str) = ("default-ant", "2.0.0");

    pub const fn preset(self) -> (&'static str, &'static str) {
        match self {
            Self::Queen => ("queen-ant", "2.0.0"),
            Self::Worker => ("worker-ant", "1.0.0"),
            Self::Soldier => ("soldier-ant", "1.0.0"),
        }
    }

    pub fn from_preset(name: &str, version: &str) -> Option<Self> {
        if (name, version) == Self::LEGACY_QUEEN {
            return Some(Self::Queen);
        }
        Self::ALL
            .into_iter()
            .find(|kind| kind.preset() == (name, version))
    }

    pub fn takes_ordinary_work(name: &str, version: &str) -> bool {
        Self::from_preset(name, version) != Some(Self::Queen)
            && (name, version) != Self::LEGACY_DEFAULT
    }

    pub fn queen_tool(name: &str, workspace_tool: bool) -> bool {
        workspace_tool
            || matches!(
                name,
                "update_plan"
                    | "platform.workspace.publish"
                    | "platform.board.read"
                    | "platform.board.claim"
                    | "platform.board.delivery"
                    | "platform.board.result"
            )
    }
}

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

pub fn skill_options(kind: Option<AntKind>) -> &'static [&'static str] {
    // Collaboration excludes queens. Independent review is reserved for soldiers.
    const ALL: &[&str] = &[
        "deep_research",
        "browser_operation",
        "desktop_operation",
        "programming",
        "visual_design",
        "animation",
        "documents",
        "data_analysis",
        "file_management",
        "verification",
        "task_scheduling",
        "skill_creator",
        "collaboration",
        "review",
    ];
    match kind {
        Some(AntKind::Queen) => &ALL[..ALL.len() - 2],
        Some(AntKind::Soldier) => ALL,
        _ => &ALL[..ALL.len() - 1],
    }
}
