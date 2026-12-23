//! A terminal run can publish one immutable, explicitly authorized successor.
//! The successor inherits evidence and a logical identity, never a tool session.
use super::*;
pub(in crate::api) use ant3_platform::collaboration::workshop::checkpoints::{Checkpoint, Resume};

pub(in crate::api) async fn publish(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Resume>,
) -> PResult<Json<Value>> {
    let _core = app.store.require_core_operation()?;
    let key = handlers::key(&headers)?;
    input.task.validate()?;
    if !g.peers.iter().any(|p| p.member.id == input.device) {
        return Err(fault(400, "invalid_execution_device"));
    }
    let fingerprint = digest(&json!([id, input]));
    let receipt = if let Some(saved) =
        app.store
            .workshop_checkpoint(&g.workshop, key, &input.run_id)?
    {
        if saved.fingerprint != fingerprint {
            return Err(ant3_storage::error::fault(409, "checkpoint_already_assigned").into());
        }
        serde_json::from_str::<Checkpoint>(&saved.body)?
    } else {
        let terminal = app
            .store
            .terminal_workshop_run(&g.workshop, &id, &input.run_id)?
            .ok_or_else(|| ant3_storage::error::fault(409, "checkpoint_not_terminal"))?;
        let cp = Checkpoint::new(
            &g.device,
            id,
            input,
            terminal.agent,
            serde_json::from_str(&terminal.report)?,
            now(),
        );
        let body = cp.body()?;
        app.store.insert_workshop_checkpoint(
            &ant3_storage::repositories::workshop::WorkshopCheckpointInsert {
                workshop: &g.workshop,
                key,
                run: &cp.run_id,
                fingerprint: &fingerprint,
                target: &cp.target,
                expires: cp.expires,
                body: &body,
            },
        )?;
        cp
    };
    Ok(Json(
        json!({"agent_id":receipt.agent,"source_run_id":receipt.run_id,"device":receipt.target,"expires":receipt.expires}),
    ))
}

pub(super) fn pending(store: &Store, g: &Group, member: &Member) -> PResult<Vec<Checkpoint>> {
    store
        .pending_workshop_checkpoints(&g.workshop, &member.id, now())?
        .into_iter()
        .map(|body| serde_json::from_str(&body).map_err(Into::into))
        .collect()
}

pub(super) fn claim(store: &Store, g: &Group, peer: &Member, cp: Checkpoint) -> ServerResult<()> {
    if !cp.valid_for(&g.device, &peer.id, now()) {
        return Ok(());
    }
    if store.workshop_lineage_exists(&g.workshop, &cp.run_id)? {
        return Ok(());
    }
    let successor = cp.successor(&g.workshop);
    store.publish_successor(
        &successor.task,
        &successor.key,
        &g.workshop,
        &g.device,
        &successor.agent,
        &successor.evidence,
    )?;
    Ok(())
}

pub(super) fn annotate(store: &Store, g: &Group, board: &mut Value) -> PResult<()> {
    let links = store
        .workshop_lineage(&g.workshop)?
        .into_iter()
        .map(|record| (record.task, (record.agent, record.previous_run)))
        .collect::<HashMap<_, _>>();
    let identities = store
        .incarnated_agents()?
        .into_iter()
        .collect::<HashMap<_, _>>();
    let placements = store
        .workshop_placements()?
        .into_iter()
        .map(|placement| {
            (
                placement.run_id,
                (placement.worker_id, placement.generation, placement.remote),
            )
        })
        .collect::<HashMap<_, _>>();
    ant3_platform::collaboration::workshop::checkpoints::annotate(
        board,
        &g.device,
        &links,
        &identities,
        &placements,
    );
    Ok(())
}
