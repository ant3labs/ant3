//! Opt-in preservation and task handoff for published artifacts. Each verified
//! chunk is committed separately so a retry only requests missing pieces.
use super::*;
use ant3_platform::{board::AttachmentInput, workspaces::digest as checksum};
use axum::body::Bytes;
use sha2::{Digest, Sha256};
const CHUNK: usize = 1024 * 1024;

#[derive(Deserialize)]
pub(in crate::api) struct Part {
    offset: usize,
    digest: String,
}

pub(super) async fn part(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(query): Query<Part>,
) -> PResult<Response> {
    if !query.offset.is_multiple_of(CHUNK)
        || query.offset >= ant3_domain::limits::WORKSPACE_ARTIFACT_BYTES
    {
        return Err(fault(400, "invalid_artifact_offset"));
    }
    let data=app.store.transaction(|tx|{
        tx.query_row("SELECT substr(CAST(content AS BLOB),?,?) FROM workspace_artifacts WHERE id=? AND digest=?",
            params![query.offset+1,CHUNK,id,query.digest],|row|row.get::<_,Vec<u8>>(0)).optional()?.ok_or_else(||ant3_platform::domain::fault(404,"workspace_artifact_not_found"))
    })?;
    Ok((
        [
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (header::ETAG, checksum(&data)),
        ],
        Bytes::from(data),
    )
        .into_response())
}

fn cached(
    store: &Store,
    g: &Group,
    id: &str,
    digest: &str,
    offset: usize,
) -> PResult<Option<Vec<u8>>> {
    Ok(store.transaction(|tx|Ok(tx.query_row("SELECT body FROM workshop_chunks WHERE workshop=? AND artifact=? AND digest=? AND offset=?",params![g.workshop,id,digest,offset],|r|r.get(0)).optional()?))?)
}

fn manifest(g: &Group, id: &str) -> PResult<Value> {
    let peer = g
        .owner(id)
        .ok_or_else(|| fault(404, "unknown_workshop_artifact"))?;
    let mirror = peer.mirror.read().unwrap();
    let file = mirror.board["artifacts"]
        .as_array()
        .and_then(|files| files.iter().find(|f| f["id"] == id))
        .ok_or_else(|| fault(404, "unknown_workshop_artifact"))?;
    Ok(file.clone())
}

async fn transfer(
    store: &Store,
    g: &Group,
    id: &str,
    materialize: bool,
) -> PResult<(Value, Vec<u8>, usize)> {
    let metadata = manifest(g, id)?;
    let peer = g
        .owner(id)
        .ok_or_else(|| fault(404, "unknown_workshop_artifact"))?;
    let digest = metadata["digest"]
        .as_str()
        .ok_or_else(|| fault(409, "missing_digest"))?;
    let size = metadata["bytes"]
        .as_u64()
        .filter(|n| *n <= ant3_domain::limits::WORKSPACE_ARTIFACT_BYTES as u64)
        .ok_or_else(|| fault(413, "file_too_large"))? as usize;
    let mut hash = Sha256::new();
    let mut content = if materialize {
        Vec::with_capacity(size)
    } else {
        vec![]
    };
    let mut reused = 0;
    for offset in (0..size).step_by(CHUNK) {
        let data = if let Some(bytes) = cached(store, g, id, digest, offset)? {
            reused += bytes.len();
            bytes
        } else {
            let response = peer
                .request(reqwest::Method::GET, &format!("/part/{id}"))
                .query(&[
                    ("offset", offset.to_string()),
                    ("digest", digest.to_owned()),
                ])
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|_| fault(503, "workshop_source_unreachable"))?;
            let expected = response
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            if response.content_length() != Some((size - offset).min(CHUNK) as u64) {
                return Err(fault(409, "invalid_chunk_size"));
            }
            let bytes = response
                .bytes()
                .await
                .map_err(|_| fault(503, "workshop_chunk_interrupted"))?;
            if checksum(&bytes) != expected {
                return Err(fault(409, "invalid_chunk_digest"));
            }
            store.transaction(|tx|{
                tx.execute("INSERT OR REPLACE INTO workshop_chunks(workshop,artifact,digest,offset,body) VALUES(?,?,?,?,?)",
                    params![g.workshop,id,digest,offset,bytes.as_ref()])?;
                Ok(())
            })?;
            bytes.to_vec()
        };
        hash.update(&data);
        if materialize {
            content.extend_from_slice(&data);
        }
    }
    let actual = hash
        .finalize()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    if format!("sha256:{actual}") != digest {
        store.transaction(|tx| {
            tx.execute(
                "DELETE FROM workshop_replicas WHERE workshop=? AND artifact=? AND digest=?",
                params![g.workshop, id, digest],
            )?;
            tx.execute(
                "DELETE FROM workshop_chunks WHERE workshop=? AND artifact=? AND digest=?",
                params![g.workshop, id, digest],
            )?;
            Ok(())
        })?;
        return Err(fault(409, "workspace_artifact_integrity"));
    }
    store.transaction(|tx|{
        tx.execute("INSERT OR REPLACE INTO workshop_replicas(workshop,source,artifact,digest,bytes,verified_at) VALUES(?,?,?,?,?,?)",params![g.workshop,peer.member.id,id,digest,size,now()])?;
        Ok(())
    })?;
    Ok((metadata, content, reused))
}

pub(in crate::api) async fn preserve(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let (meta, _, reused) = transfer(&app.store, &g, &id, false).await?;
    Ok(Json(
        json!({"artifact":id,"bytes":meta["bytes"],"digest":meta["digest"],"reused_bytes":reused,"verified":true}),
    ))
}

pub(in crate::api) async fn handoff(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<ant3_domain::board::PublishInput>,
) -> PResult<Json<Value>> {
    let key = handlers::key(&headers)?;
    input.validate()?;
    let (meta, content, _) = transfer(&app.store, &g, &id, true).await?;
    let file = AttachmentInput {
        name: meta["name"].as_str().unwrap_or("artifact").into(),
        media_type: meta["media_type"]
            .as_str()
            .unwrap_or("application/octet-stream")
            .into(),
        content,
    };
    Ok(Json(app.store.publish_board_task_with_attachments(
        &input,
        key,
        &[file],
    )?))
}

pub(super) fn offline(store: &Store, g: &Group, id: &str) -> Option<Response> {
    let meta = manifest(g, id).ok()?;
    let size = meta["bytes"].as_u64()? as usize;
    if size > ant3_domain::limits::WORKSPACE_ARTIFACT_BYTES {
        return None;
    }
    let digest = meta["digest"].as_str()?;
    let mut bytes = vec![];
    for offset in (0..size).step_by(CHUNK) {
        bytes.extend(cached(store, g, id, digest, offset).ok()??);
    }
    if bytes.len() != size || checksum(&bytes) != digest {
        return None;
    }
    Some(
        (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, "attachment"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
    )
}

// Preserve only published, completed contributions to tasks led here. Never
// recursively copy every peer library. Retry missing chunks on the next pass.
pub(super) async fn preserve_next(store: &Store, g: &Group) -> PResult<()> {
    let candidate=store.transaction(|tx|{
        let mut q=tx.prepare(
            "SELECT f.value FROM workshop_mirrors m
             JOIN json_each(m.body,'$.artifacts') f
             JOIN json_each(m.body,'$.tasks') t ON json_extract(f.value,'$.root_id')=json_extract(t.value,'$.id')
             WHERE m.workshop=? AND json_extract(t.value,'$.state')='completed'
               AND json_extract(f.value,'$.source_state')='completed'
               AND (EXISTS (SELECT 1 FROM workshop_participation p,json_each(p.members) member
                           WHERE p.workshop=m.workshop AND p.root=p.task
                             AND p.root=json_extract(t.value,'$.participation_root') AND member.value=m.peer)
                    OR (json_extract(t.value,'$.review_state')='accepted'
                            AND json_extract(t.value,'$.colony_progress.total')>0
                            AND EXISTS (SELECT 1 FROM json_each(m.body,'$.tasks') contribution
                                WHERE json_extract(contribution.value,'$.root_id')=json_extract(t.value,'$.id')
                                  AND json_extract(contribution.value,'$.execution_device')=?)))
               AND NOT EXISTS(SELECT 1 FROM workshop_replicas r WHERE r.workshop=m.workshop
                 AND r.artifact=json_extract(f.value,'$.id') AND r.digest=json_extract(f.value,'$.digest'))
             ORDER BY json_extract(f.value,'$.created_at') DESC LIMIT 32")?;
        for row in q.query_map(params![g.workshop,g.device],|r|r.get::<_,String>(0))? {
            let item:Value=serde_json::from_str(&row?)?;
            if let Some(id)=item["id"].as_str() && ant3_domain::id_suffix(id,"").is_some() && g.owner(id).is_some_and(Peer::online){
                return Ok(Some(id.to_owned()));
            }
        }
        Ok(None)
    })?;
    if let Some(id) = candidate {
        transfer(store, g, &id, false).await?;
    }
    Ok(())
}
pub(super) async fn maintain(store: Store, g: Group, stop: ant3::CancellationToken) {
    let work = async {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if let Err(e) = preserve_next(&store, &g).await {
                eprintln!("Workshop preserve: {e:?}");
            }
        }
    };
    tokio::select! {_=stop.cancelled()=>{},_=work=>{}}
}
