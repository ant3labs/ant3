//! Opt-in preservation and task handoff for published artifacts. Each verified
//! chunk is committed separately so a retry only requests missing pieces.
use super::*;
use ant3_platform::{board::AttachmentInput, workspaces::digest as checksum};
use axum::body::Bytes;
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

async fn transfer(store: &Store, g: &Group, id: &str) -> PResult<(Value, Vec<u8>, usize)> {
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
    let mut content = Vec::new();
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
        content.extend_from_slice(&data);
    }
    if checksum(&content) != digest {
        store.transaction(|tx| {
            tx.execute(
                "DELETE FROM workshop_chunks WHERE workshop=? AND artifact=? AND digest=?",
                params![g.workshop, id, digest],
            )?;
            Ok(())
        })?;
        return Err(fault(409, "workspace_artifact_integrity"));
    }
    Ok((metadata, content, reused))
}

pub(in crate::api) async fn preserve(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let (meta, bytes, reused) = transfer(&app.store, &g, &id).await?;
    Ok(Json(
        json!({"artifact":id,"bytes":bytes.len(),"digest":meta["digest"],"reused_bytes":reused,"verified":true}),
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
    let (meta, content, _) = transfer(&app.store, &g, &id).await?;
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
