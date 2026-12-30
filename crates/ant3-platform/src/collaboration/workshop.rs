//! Platform-owned Workshop protocol facade.
//!
//! Server uses these stable collaboration operations for HTTP and transport
//! adaptation. The pure projection and protocol implementations remain owned
//! by the Core orchestrator and are exposed here through the control-plane
//! boundary.

pub mod board {
    pub use crate::core_host::board::*;
}

pub mod preferences {
    pub use crate::core_host::collaboration::{Dimension, GROUPS, Group, Preferences, ReviewLevel};
}

pub mod roles {
    pub use crate::core_host::roles::*;
}

pub mod messaging {
    pub use crate::core_host::messaging::*;
}

pub mod limits {
    pub use crate::core_host::limits::*;
}

pub mod mirrors {
    pub use crate::core_host::workshop::mirrors::*;
}

pub mod records;

pub mod dispatch {
    pub use crate::core_host::workshop::dispatch::*;
}

pub mod checkpoints {
    pub use crate::core_host::workshop::checkpoints::*;
}

pub mod deliveries {
    pub use crate::core_host::workshop::deliveries::*;
}

pub mod projection {
    pub use crate::core_host::workshop::projection::*;
}

pub mod transfers {
    pub use crate::core_host::workshop::transfers::*;
}

pub mod dispatch_orchestrator;
pub mod remote_scheduler;
