//! Platform-owned Workshop protocol facade.
//!
//! Server uses these stable collaboration operations for HTTP and transport
//! adaptation. The pure projection and protocol implementations remain owned
//! by the Core orchestrator and are exposed here through the control-plane
//! boundary.

pub mod board {
    pub use ant3_plugin_api::orchestrator::board::*;
}

pub mod roles {
    pub use ant3_plugin_api::orchestrator::roles::*;
}

pub mod messaging {
    pub use ant3_plugin_api::orchestrator::messaging::*;
}

pub mod limits {
    pub use ant3_plugin_api::orchestrator::limits::*;
}

pub mod mirrors {
    pub use ant3_core::workshop::mirrors::*;
}

pub mod records {
    pub use ant3_core::workshop::records::*;
}

pub mod dispatch {
    pub use ant3_core::workshop::dispatch::*;
}

pub mod checkpoints {
    pub use ant3_core::workshop::checkpoints::*;
}

pub mod deliveries {
    pub use ant3_core::workshop::deliveries::*;
}

pub mod projection {
    pub use ant3_core::workshop::projection::*;
}

pub mod transfers {
    pub use ant3_core::workshop::transfers::*;
}
