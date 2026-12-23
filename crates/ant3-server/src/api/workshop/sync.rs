use super::*;

use ant3_platform::collaboration::workshop::records::{Mutation, Record, Records};
fn records(
    store: &Store,
    group: &Group,
    incoming: Records,
) -> ant3_storage::error::PResult<Records> {
    let mut stored = Records::new();
    for (key, body) in store.workshop_records(&group.workshop)? {
        stored.insert(key, serde_json::from_str(&body)?);
    }
    let mut local = HashMap::new();
    for (key, value) in store.workshop_sections()? {
        local.insert(format!("policy/{key}"), value);
    }
    for (key, body) in store.workshop_current_records()? {
        let value = serde_json::from_str::<Value>(&body)?;
        local.insert(key, value);
    }
    let save = |key: &str, record: &Record| -> ant3_storage::error::PResult<()> {
        store.save_workshop_record(&group.workshop, key, &serde_json::to_string(record)?)
    };
    let defaults = ant3_platform::settings::Settings::default().to_json();
    for (key, rec) in ant3_platform::collaboration::workshop::records::local_changes(
        &stored,
        local,
        &defaults,
        &group.device,
    ) {
        save(&key, &rec)?;
        stored.insert(key, rec);
    }
    for (key, rec) in incoming {
        let Some(mutation) =
            ant3_platform::collaboration::workshop::records::incoming(&key, &rec, stored.get(&key))
        else {
            continue;
        };
        match mutation {
            Mutation::Policy(section) => {
                if !store.apply_workshop_section(section, &rec.value)? {
                    continue;
                }
            }
            Mutation::DeleteDocument(id) => {
                store.delete_colony_memory_document(id)?;
            }
            Mutation::SaveDocument { id, name, text } => {
                if !store.colony_memory_document_fits(id, name, text.len() + name.len())? {
                    continue;
                }
                store.upsert_colony_memory_document(id, name, text)?;
            }
            Mutation::DeleteMemory { id, user, scope } => {
                store.clear_learned_memory(id, user, scope)?;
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
            } => {
                if !store.upsert_learned_memory(
                    id, kind, scope, name, text, observed, expires, corrected,
                )? {
                    continue;
                }
            }
            Mutation::Preset { preset, body } => {
                if !store.save_preset_configuration(&key, body, preset, now())? {
                    continue;
                }
            }
            Mutation::Tombstone => {}
        }
        save(&key, &rec)?;
        stored.insert(key, rec);
    }
    Ok(stored)
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Cursor {
    #[serde(default)]
    activity: i64,
    tasks: HashMap<String, String>,
    version: i64,
    chat: i64,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Snapshot {
    #[serde(default)]
    knowledge: Vec<Value>,
    #[serde(default)]
    activity: Vec<participation::Activity>,
    #[serde(default)]
    offers: Vec<participation::Offer>,
    #[serde(default)]
    checkpoints: Vec<checkpoints::Checkpoint>,
    workshop: String,
    device: String,
    version: i64,
    board: Option<Value>,
    records: Records,
    messages: Vec<(i64, i64, String)>,
    #[serde(default)]
    presets: Vec<Value>,
    #[serde(default)]
    experience: Vec<(String, String, u32, u32, i64)>,
    #[serde(default)]
    capabilities: Value,
}
pub(crate) async fn snapshot(
    State(app): State<App>,
    Extension(group): Extension<Group>,
    Extension(member): Extension<Arc<Member>>,
    Json(cursor): Json<Cursor>,
) -> PResult<Json<Snapshot>> {
    let records = records(&app.store, &group, Records::new())?;
    let version = app.store.workshop_snapshot_version()?;
    let messages = app
        .store
        .workshop_messages_after(cursor.chat)?
        .into_iter()
        .map(|message| (message.seq, message.at, message.body))
        .collect::<Vec<_>>();
    let board = if cursor.version != version || version == 0 {
        let mut board = app.store.board_snapshot()?;
        participation::annotate(&app.store, &group, &mut board)?;
        board["swarm_pool"] = app.store.swarm_pool()?;
        board["artifacts"] = Value::Array(deliveries::local(Library::Files, &app.store)?);
        board["completed_work"] = Value::Array(deliveries::local(Library::Work, &app.store)?);
        ant3_platform::collaboration::workshop::mirrors::compress(&mut board, &cursor.tasks);
        Some(board)
    } else {
        None
    };
    let presets = {
        let mut items = vec![];
        for row in app.store.workshop_public_presets()? {
            let mut value: Value = serde_json::from_str(&row)?;
            if let Some(o) = value.as_object_mut() {
                o.retain(|k, v| {
                    !v.is_null()
                        && matches!(
                            k.as_str(),
                            "name"
                                | "version"
                                | "purpose"
                                | "objective"
                                | "instructions"
                                | "protocol"
                                | "parameters_schema"
                                | "parameter_defaults"
                                | "plugins"
                                | "plugin"
                        )
                });
                items.push(value);
            }
        }
        items
    };
    let experience = app.store.workshop_experience()?;
    let records = records
        .into_iter()
        .filter(|(k, r)| {
            shares(k, &member) && (!k.starts_with("project/") || r.author == group.device)
        })
        .collect();
    let knowledge = knowledge::authorized(&app.store, &member)?;
    let capabilities = capabilities(&app)?;
    Ok(Json(Snapshot {
        knowledge,
        activity: participation::activity(&app.store, &group, &member, cursor.activity)?,
        checkpoints: checkpoints::pending(&app.store, &group, &member)?,
        offers: participation::offers(&app.store, &group, &member.id)?
            .into_iter()
            .filter(|o| o.participants.contains(&member.id))
            .collect(),
        experience,
        presets,
        capabilities,
        workshop: group.workshop,
        device: group.device,
        version,
        board,
        records,
        messages,
    }))
}

impl Peer {
    pub(crate) async fn pull(&self, group: &Group, store: &Store) -> ServerResult<()> {
        let id = &self.member.id;
        let chat = store.workshop_chat_cursor(&group.workshop, id)?;
        let version = {
            let m = self.mirror.read().unwrap();
            if m.board.get("completed_work").is_some() {
                m.version
            } else {
                -1
            }
        };
        let tasks = self.mirror.read().unwrap().hashes.clone();
        let activity = store.workshop_activity_cursor(&group.workshop, id)?;
        let cursor = Cursor {
            activity,
            version,
            chat,
            tasks,
        };
        // A cold or disconnected mirror may need several deltas before it catches up.
        let timeout = if self.online() { 7 } else { 25 };
        let direct = async {
            self.request(reqwest::Method::POST, "/sync")
                .timeout(Duration::from_secs(timeout))
                .json(&cursor)
                .send()
                .await?
                .error_for_status()?
                .json::<Snapshot>()
                .await
        }
        .await;
        let mut snapshot = match direct {
            Ok(value) => value,
            Err(err) => match relay::call(group, self, relay::Call::Sync(cursor)).await {
                Ok((StatusCode::OK, value)) => serde_json::from_value(value)?,
                _ => return Err(err.into()),
            },
        };
        if snapshot.workshop != group.workshop || snapshot.device != *id {
            return Err("Workshop identity mismatch".into());
        }
        for definition in snapshot.presets {
            let missing = store.missing_preset_definition(
                definition["name"].as_str().unwrap_or_default(),
                definition["version"].as_str().unwrap_or_default(),
            )?;
            if missing {
                let _ = store.publish_definition(definition);
            }
        }
        if let Some(board) = snapshot.board.as_mut() {
            let mirror = self.mirror.read().unwrap();
            ant3_platform::collaboration::workshop::mirrors::expand(board, &mirror.board)?;
        }
        let body = snapshot
            .board
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        knowledge::replace(store, group, &self.member, &snapshot.knowledge)?;
        participation::import_activity(store, group, id, &snapshot.activity)?;
        snapshot.records.retain(|key, r| {
            shares(key, &self.member) && (!key.starts_with("project/") || r.author == *id)
        });
        records(store, group, snapshot.records)?;
        if let Some(value) = snapshot.capabilities.get("permissions") {
            let rights: ant3_platform::collaboration::workshop::roles::AntPermissions =
                serde_json::from_value(value.clone())?;
            store.save_workshop_permission_ceiling(id, &serde_json::to_string(&rights)?, now())?;
        }
        store.replace_workshop_experience(id, &snapshot.experience)?;
        for (seq, at, message_body) in snapshot.messages {
            let message: Value = serde_json::from_str(&message_body)?;
            store.import_workshop_chat_message(
                &group.workshop,
                id,
                seq,
                at,
                &message_body,
                message["reply_to"].as_i64(),
            )?;
        }
        if let Some(body) = body {
            store.save_workshop_mirror(&group.workshop, id, snapshot.version, &body)?;
        }
        for cp in snapshot.checkpoints {
            if let Err(e) = checkpoints::claim(store, group, &self.member, cp) {
                eprintln!("Workshop resume: {e}");
            }
        }
        for offer in &snapshot.offers {
            if let Err(err) = participation::claim(store, group, &self.member, offer) {
                eprintln!("Workshop claim: {err}");
            }
        }
        let mut mirror = self.mirror.write().unwrap();
        if let Some(board) = snapshot.board {
            mirror.replace(snapshot.version, board);
        }
        mirror.capabilities = snapshot.capabilities;
        mirror.last_seen = now();
        Ok(())
    }
}
