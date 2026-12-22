//! Small evidence checks can move between live peers without creating a run.
//! Ownership of side effects and acceptance remains with the original agent.
use super::*;

pub(super) fn list(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Vec<Value>> {
    Ok(ant3_storage::repositories::coverage::assist_rows(tx, root, start)?
        .into_iter().map(|(key, objective, taken_by)| json!({"key":key,"objective":objective,"taken_by":taken_by})).collect())
}
