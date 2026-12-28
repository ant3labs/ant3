//! Merge Workshop records against a consistent view of local state.
use crate::{settings::Settings, store::Store};
use ant3_storage::{
    PResult, now,
    repositories::workshop::{WorkshopRecordUpdate, WorkshopRecordWrite},
};
use serde_json::Value;

use crate::core_host::workshop::records::{Mutation, incoming, local_changes};
pub use crate::core_host::workshop::records::{Record, Records};

fn decode(rows: &[(String, String)]) -> PResult<Records> {
    rows.iter()
        .map(|(key, body)| Ok((key.clone(), serde_json::from_str(body)?)))
        .collect()
}

impl Store {
    pub fn sync_workshop_records(
        &self,
        workshop: &str,
        device: &str,
        peer: &Records,
    ) -> PResult<Records> {
        let defaults = Settings::default().to_json();
        for _ in 0..4 {
            let snapshot = self.database().workshop_record_snapshot(workshop)?;
            let mut settings = Settings::from_rows(&snapshot.settings)?.to_json();
            let mut local = Settings::SHARED
                .iter()
                .map(|&key| (format!("policy/{key}"), settings[key].clone()))
                .collect::<std::collections::HashMap<_, _>>();
            for (key, body) in &snapshot.local {
                local.insert(key.clone(), serde_json::from_str(body)?);
            }
            let mut stored = decode(&snapshot.stored)?;
            let changes = local_changes(&stored, local, &defaults, device);
            let mut updates = Vec::new();
            for (key, record) in &changes {
                updates.push(WorkshopRecordUpdate {
                    key,
                    body: serde_json::to_string(record)?,
                    write: WorkshopRecordWrite::RecordOnly,
                });
                stored.insert(key.clone(), record.clone());
            }
            for (key, record) in peer {
                let Some(mutation) = incoming(key, record, stored.get(key)) else {
                    continue;
                };
                let Some(write) = prepare_write(mutation, &record.value, &mut settings) else {
                    continue;
                };
                updates.push(WorkshopRecordUpdate {
                    key,
                    body: serde_json::to_string(record)?,
                    write,
                });
            }
            if let Some(stored) =
                self.database()
                    .merge_workshop_records(workshop, &snapshot, updates, now())?
            {
                return decode(&stored);
            }
        }
        Err(ant3_storage::error::fault(409, "workshop_records_changed"))
    }
}

fn prepare_write<'a>(
    mutation: Mutation<'a>,
    value: &Value,
    settings: &mut Value,
) -> Option<WorkshopRecordWrite<'a>> {
    Some(match mutation {
        Mutation::Policy(section) => {
            if !Settings::SHARED.contains(&section) {
                return None;
            }
            let mut next = settings.clone();
            next[section] = value.clone();
            let candidate = serde_json::from_value::<Settings>(next.clone()).ok()?;
            candidate.validate().ok()?;
            *settings = next;
            WorkshopRecordWrite::Policy {
                section,
                body: value.to_string(),
            }
        }
        Mutation::DeleteDocument(id) => WorkshopRecordWrite::DeleteDocument(id),
        Mutation::SaveDocument { id, name, text } => {
            WorkshopRecordWrite::SaveDocument { id, name, text }
        }
        Mutation::DeleteMemory { id, user, scope } => {
            WorkshopRecordWrite::DeleteMemory { id, user, scope }
        }
        Mutation::SaveMemory {
            id,
            kind,
            scope,
            name,
            text,
            observed,
            expires,
            corrected,
        } => WorkshopRecordWrite::SaveMemory {
            id,
            kind,
            scope,
            name,
            text,
            observed,
            expires,
            corrected,
        },
        Mutation::Preset { preset, body } => WorkshopRecordWrite::Preset {
            preset,
            instructions: body,
        },
        Mutation::Tombstone => WorkshopRecordWrite::RecordOnly,
    })
}
