//! Request types exposed through the daemon's public HTTP interface.
pub mod board {
    pub use ant3_platform::collaboration::workshop::board::{
        BoardVerification, PublishInput, ReviewDecision, ReviewInput, TaskRequest, task_id_suffix,
        task_reference,
    };
}
pub mod messaging {
    pub use ant3_platform::collaboration::workshop::messaging::{
        MessageAction, MessageInput, MessageQuery,
    };
}
pub use ant3_platform::fleets::{FleetAction, FleetPlan};
pub use ant3_platform::limits::{
    FLEET_MAX_TTL_SECONDS, TASK_ATTACHMENT_COUNT, TASK_ATTACHMENT_TOTAL_BYTES,
};
