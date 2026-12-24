//! SQL operations for Run queue state and read models.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub type ClaimCandidate = (
    String,
    String,
    Option<String>,
    String,
    String,
    u32,
    String,
    Option<String>,
    bool,
    Option<String>,
    Option<i64>,
);

mod claims;
mod read_models;
mod settlement;
mod startup;
mod state;

pub use claims::*;
pub use read_models::*;
pub use settlement::*;
pub use startup::*;
pub use state::*;
