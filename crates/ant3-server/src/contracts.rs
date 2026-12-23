//! Types and validation shared with clients of the daemon's HTTP interface.
pub mod board {
    pub use ant3_platform::collaboration::workshop::board::{
        BoardVerification, PublishInput, ReviewDecision, ReviewInput, TaskRequest, task_id_suffix,
        task_reference,
    };
}
pub mod collaboration {
    pub use ant3_platform::collaboration::workshop::preferences::{
        Dimension, GROUPS, Group, Preferences, ReviewLevel,
    };
}
pub mod identity {
    pub use ant3_plugin_api::identity::{IDENTIFIER_BYTES, id_suffix, valid_name};
}
pub mod messaging {
    pub use ant3_platform::collaboration::workshop::messaging::{
        MessageAction, MessageInput, MessageQuery,
    };
}
pub mod presets {
    pub use ant3_platform::collaboration::workshop::roles::{AntKind, skill_options};
    pub use ant3_plugin_api::execution::{AgentChoice, Configuration, ModelChoice};
}
pub mod permissions {
    pub use ant3_platform::settings::AntPermissions;
    pub use ant3_plugin_api::permissions::ApprovalMode;
}
pub mod limits {
    pub use ant3_platform::collaboration::workshop::limits::{
        BOARD_ACTIVE_ROOTS, TASK_INSTRUCTIONS_BYTES, TASK_PROGRESS_BYTES, TASK_REPLY_BYTES,
        TASK_REVIEW_FEEDBACK_BYTES,
    };
    pub use ant3_platform::limits::{
        ATTACHMENT_NAME_BYTES, CHAT_EVENT_PAGE, TASK_ATTACHMENT_COUNT, TASK_ATTACHMENT_TOTAL_BYTES,
    };
    pub use ant3_plugin_api::workspace::WORKSPACE_ARTIFACT_BYTES;
}
pub use ant3_platform::fleets::{FleetAction, FleetPlan};
pub use ant3_platform::limits::{
    FLEET_MAX_TTL_SECONDS, TASK_ATTACHMENT_COUNT, TASK_ATTACHMENT_TOTAL_BYTES,
};
