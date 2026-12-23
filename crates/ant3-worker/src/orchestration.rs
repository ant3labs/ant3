//! Built-in Core orchestration adapter.
//!
//! Worker consumes these optional Core extension modules through one local
//! adapter. The generic Plugin API remains free of Board or swarm concepts.
pub(crate) use ant3_core::{algorithms, board, limits, protocol, research, roles, tools};
