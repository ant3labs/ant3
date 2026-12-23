//! Opt-in preservation and task handoff for published artifacts. Each verified
//! chunk is committed separately so a retry only requests missing pieces.
use super::*;
use ant3_platform::board::PreservedAttachment;
use ant3_platform::collaboration::workshop::transfers::{
    self, CHUNK, Chunk, TransferHost, checksum,
};
use axum::body::Bytes;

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
    transfers::validate_offset(query.offset)?;
    let data = app
        .store
        .workspace_artifact_chunk(&id, &query.digest, query.offset, CHUNK)?;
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
    Ok(
        store.cached_workshop_chunk(&ant3_storage::repositories::workshop::WorkshopChunkKey {
            workshop: &g.workshop,
            artifact: id,
            digest,
            offset,
        })?,
    )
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

struct ArtifactHost<'a> {
    store: &'a Store,
    group: &'a Group,
    peer: &'a Peer,
    id: &'a str,
}

#[async_trait::async_trait]
impl TransferHost for ArtifactHost<'_> {
    fn cached(
        &self,
        digest: &str,
        offset: usize,
    ) -> ant3_plugin_api::error::PResult<Option<Vec<u8>>> {
        self.store
            .cached_workshop_chunk(&ant3_storage::repositories::workshop::WorkshopChunkKey {
                workshop: &self.group.workshop,
                artifact: self.id,
                digest,
                offset,
            })
            .map_err(Into::into)
    }

    async fn fetch(
        &self,
        digest: &str,
        offset: usize,
        size: usize,
    ) -> ant3_plugin_api::error::PResult<Chunk> {
        use ant3_plugin_api::error::fault;
        let response = self
            .peer
            .request(reqwest::Method::GET, &format!("/part/{}", self.id))
            .query(&[
                ("offset", offset.to_string()),
                ("digest", digest.to_owned()),
            ])
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(|_| fault(503, "workshop_source_unreachable"))?;
        let expected = response
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        if response.content_length() != Some(size as u64) {
            return Err(fault(409, "invalid_chunk_size"));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|_| fault(503, "workshop_chunk_interrupted"))?;
        Ok(Chunk {
            bytes: bytes.to_vec(),
            digest: expected,
        })
    }

    fn save(
        &self,
        digest: &str,
        offset: usize,
        chunk: &Chunk,
    ) -> ant3_plugin_api::error::PResult<()> {
        self.store
            .save_workshop_chunk(
                &ant3_storage::repositories::workshop::WorkshopChunkKey {
                    workshop: &self.group.workshop,
                    artifact: self.id,
                    digest,
                    offset,
                },
                &chunk.bytes,
                &chunk.digest,
            )
            .map_err(Into::into)
    }

    fn discard(&self, digest: &str) -> ant3_plugin_api::error::PResult<()> {
        self.store
            .discard_workshop_artifact(&ant3_storage::repositories::workshop::WorkshopChunkKey {
                workshop: &self.group.workshop,
                artifact: self.id,
                digest,
                offset: 0,
            })
            .map_err(Into::into)
    }

    fn complete(&self, digest: &str, size: usize) -> ant3_plugin_api::error::PResult<()> {
        self.store
            .save_workshop_replica(
                &self.group.workshop,
                &self.peer.member.id,
                self.id,
                digest,
                size,
                now(),
            )
            .map_err(Into::into)
    }
}

async fn transfer(store: &Store, g: &Group, id: &str) -> PResult<(Value, usize)> {
    let _core = store.require_core_operation()?;
    let metadata = manifest(g, id)?;
    let peer = g
        .owner(id)
        .ok_or_else(|| fault(404, "unknown_workshop_artifact"))?;
    let host = ArtifactHost {
        store,
        group: g,
        peer,
        id,
    };
    let reused = transfers::preserve(&host, &metadata).await?;
    Ok((metadata, reused))
}

pub(in crate::api) async fn preserve(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let (meta, reused) = transfer(&app.store, &g, &id).await?;
    Ok(Json(
        json!({"artifact":id,"bytes":meta["bytes"],"digest":meta["digest"],"reused_bytes":reused,"verified":true}),
    ))
}

pub(in crate::api) async fn handoff(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<ant3_platform::collaboration::workshop::board::PublishInput>,
) -> PResult<Json<Value>> {
    let key = handlers::key(&headers)?;
    input.validate()?;
    let (meta, _) = transfer(&app.store, &g, &id).await?;
    let file = PreservedAttachment {
        workshop: &g.workshop,
        artifact: &id,
        digest: meta["digest"]
            .as_str()
            .ok_or_else(|| fault(409, "missing_digest"))?,
        name: meta["name"].as_str().unwrap_or("artifact"),
        media_type: meta["media_type"]
            .as_str()
            .unwrap_or("application/octet-stream"),
    };
    Ok(Json(app.store.publish_preserved_task(&input, key, file)?))
}

pub(super) fn offline(store: &Store, g: &Group, id: &str) -> Option<Response> {
    let meta = manifest(g, id).ok()?;
    let (digest, size) = transfers::metadata(&meta).ok()?;
    let parts = transfers::offline_plan(&meta, |digest, offset| {
        cached(store, g, id, digest, offset).ok().flatten()
    })?;
    let (store, group, id, digest) = (store.clone(), g.clone(), id.to_owned(), digest.to_owned());
    let stream = futures_util::stream::iter(parts.into_iter().map(move |(offset, expected)| {
        let data = cached(&store, &group, &id, &digest, offset)
            .ok()
            .flatten()
            .filter(|data| transfers::verified_chunk(data, expected))
            .ok_or_else(|| std::io::Error::other("workspace_artifact_integrity"))?;
        Ok::<_, std::io::Error>(Bytes::from(data))
    }));
    Some(
        (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
                (header::CONTENT_DISPOSITION, "attachment".to_owned()),
                (header::CONTENT_LENGTH, size.to_string()),
                (header::CACHE_CONTROL, "no-store".to_owned()),
            ],
            Body::from_stream(stream),
        )
            .into_response(),
    )
}

// Preserve only published, completed contributions to tasks led here. Never
// recursively copy every peer library. Retry missing chunks on the next pass.
pub(super) async fn preserve_next(store: &Store, g: &Group) -> PResult<()> {
    let candidate = store.next_workshop_artifact(&g.workshop, &g.device)?;
    let candidate = candidate.filter(|id| g.owner(id).is_some_and(Peer::online));
    if let Some(id) = candidate {
        transfer(store, g, &id).await?;
    }
    Ok(())
}
pub(super) async fn maintain(store: Store, g: Group, stop: ant3_plugin_api::CancellationToken) {
    let work = async {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if !store.core_enabled().unwrap_or(false) {
                continue;
            }
            if let Err(e) = preserve_next(&store, &g).await {
                eprintln!("Workshop preserve: {e:?}");
            }
        }
    };
    tokio::select! {_=stop.cancelled()=>{},_=work=>{}}
}
