//! Per-goal obligations survive owner handoffs, never a new user request.
//! An opportunity is an obligation even when opened by a peer or an older client.
use super::*;

pub use ant3_core::protocol::board::{Area, CoverageStatus};

pub(super) fn view(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Value> {
    let rows = ant3_storage::repositories::coverage::view_rows(tx, root, start)?;
    Ok(ant3_core::workshop::coverage::summary(rows))
}

pub(crate) fn current(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    view(
        tx,
        root,
        ant3_storage::repositories::board_workshop::cycle(tx, root)?,
    )
}

pub(super) use ant3_core::workshop::coverage::compact;
