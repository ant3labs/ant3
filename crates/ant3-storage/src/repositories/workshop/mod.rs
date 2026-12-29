//! Storage-owned persistence for the distributed workshop adapter.
//!
//! Workshop coordination is an application concern, while the durable command
//! log and its SQLite representation belong to Storage.  The API in this file
//! deliberately returns values and domain-neutral records so callers never
//! need a connection, transaction, or SQL statement.

use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};
use sha2::{Digest as _, Sha256};

pub(crate) mod conversation;

pub type WorkshopExperience = (String, String, u32, u32, i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOwner {
    pub fingerprint: String,
    pub owner: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopCheckpointRecord {
    pub fingerprint: String,
    pub body: String,
}

pub struct WorkshopCheckpointInsert<'a> {
    pub workshop: &'a str,
    pub key: &'a str,
    pub run: &'a str,
    pub fingerprint: &'a str,
    pub target: &'a str,
    pub expires: i64,
    pub body: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopTerminalRun {
    pub agent: String,
    pub report: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopLineageRecord {
    pub task: String,
    pub agent: String,
    pub previous_run: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopPlacement {
    pub run_id: String,
    pub worker_id: String,
    pub generation: i64,
    pub remote: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopOfferRecord {
    pub root: String,
    pub members: String,
    pub input: String,
    pub expires: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopParticipationRecord {
    pub task: String,
    pub root: String,
    pub members: String,
    pub expires: i64,
}

pub struct WorkshopChunkKey<'a> {
    pub workshop: &'a str,
    pub artifact: &'a str,
    pub digest: &'a str,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct WorkshopMessage {
    pub seq: i64,
    pub at: i64,
    pub body: String,
}

pub struct WorkshopKnowledgeRow<'a> {
    pub topic: &'a str,
    pub aspect: &'a str,
    pub body: &'a str,
    pub seen: i64,
}

#[derive(Clone, Debug)]
pub struct WorkshopSettlementRow {
    pub root: String,
    pub task: String,
    pub instance: Option<String>,
    pub run: Option<String>,
    pub state: String,
    pub output: Option<String>,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct WorkshopActivityRow {
    pub seq: i64,
    pub at: i64,
    pub root: String,
    pub task: String,
    pub run: String,
    pub instance: String,
    pub preset: String,
    pub kind: String,
    pub body: String,
}

mod activity;
mod artifacts;
mod commands;
mod coordination;
mod knowledge;
mod memory;
pub use memory::{WorkshopRecordSnapshot, WorkshopRecordUpdate, WorkshopRecordWrite};
pub mod participation;
