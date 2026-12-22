//! Isolated multi-device coordination contracts.
//!
//! This crate intentionally has no dependency on Storage, Platform, Worker,
//! Server, Link, Core, or any network transport. It is a development line for
//! the future distributed Workshop implementation and is not registered in the
//! default execution chain.

pub mod deliveries;
pub mod dispatch;
pub mod handoff;
pub mod leases;
pub mod membership;
pub mod protocol;
pub mod remote_worker;
pub mod replication;
pub mod topology;
pub mod transfers;
