//! Storage-owned transaction control statements used by atomic domain commands.

use crate::PResult;
use rusqlite::Transaction;

pub fn savepoint(tx: &Transaction<'_>, name: &str) -> PResult<()> {
    tx.execute_batch(&format!("SAVEPOINT {name};"))?;
    Ok(())
}

pub fn release(tx: &Transaction<'_>, name: &str) -> PResult<()> {
    tx.execute_batch(&format!("RELEASE {name};"))?;
    Ok(())
}

pub fn rollback_to(tx: &Transaction<'_>, name: &str) -> PResult<()> {
    tx.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name};"))?;
    Ok(())
}
