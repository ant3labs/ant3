//! A paired member may carry an opaque packet across a broken direct link.
//! Only the original pair can read it. The forwarder cannot choose a URL or
//! change the caller's project permissions. Only idempotent operations qualify.
use super::*;
use axum::body::Bytes;
use futures_util::{StreamExt, stream::FuturesUnordered};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize)]
pub(super) enum Call {
    Sync(Cursor),
    Artifact { id: String, download: bool },
    Reserve(dispatch::Proposal),
    Publish { key: String, task: Value },
}
fn key(secret: &str) -> ServerResult<aead::LessSafeKey> {
    let mut hash = Sha256::new();
    hash.update(b"ant3-workshop-relay-v1");
    hash.update(secret);
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &hash.finalize())
            .map_err(|_| "relay key")?,
    ))
}
fn seal(secret: &str, context: &[u8], mut data: Vec<u8>) -> ServerResult<Vec<u8>> {
    let mut nonce = [0; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "relay nonce")?;
    key(secret)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(context),
            &mut data,
        )
        .map_err(|_| "relay seal")?;
    let mut packet = nonce.to_vec();
    packet.extend(data);
    Ok(packet)
}
fn open(secret: &str, context: &[u8], mut packet: Vec<u8>) -> ServerResult<Vec<u8>> {
    let nonce = packet.get(..12).ok_or("relay nonce")?.try_into()?;
    Ok(key(secret)?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(context),
            &mut packet[12..],
        )
        .map_err(|_| "relay authentication")?
        .to_vec())
}

pub(super) async fn call(g: &Group, dest: &Peer, op: Call) -> ServerResult<(StatusCode, Value)> {
    let plain = exchange(g, dest, op).await?;
    let (status, value): (u16, Value) = serde_json::from_slice(&plain)?;
    Ok((StatusCode::from_u16(status)?, value))
}

async fn exchange(g: &Group, dest: &Peer, op: Call) -> ServerResult<Vec<u8>> {
    let context = serde_json::to_vec(&(&g.workshop, &g.device, &dest.member.id))?;
    let secret = &dest.member.secret;
    let packet = Bytes::from(seal(secret, &context, serde_json::to_vec(&(now(), op))?)?);
    let binding = Sha256::digest(&packet);
    let mut calls = FuturesUnordered::new();
    for via in g
        .peers
        .iter()
        .filter(|p| p.member.id != dest.member.id && p.online())
    {
        let req = via
            .request(
                reqwest::Method::POST,
                &format!("/forward/{}", dest.member.id),
            )
            .body(packet.clone())
            .timeout(Duration::from_secs(9));
        calls.push(async move { req.send().await?.error_for_status()?.bytes().await });
    }
    while let Some(result) = calls.next().await {
        if let Ok(data) = result
            && let Ok(plain) = open(secret, &binding, data.to_vec())
        {
            return Ok(plain);
        }
    }
    Err("workshop relay unavailable".into())
}
pub(super) async fn artifact(
    g: &Group,
    dest: &Peer,
    id: String,
    download: bool,
) -> ServerResult<Response> {
    let packet = exchange(g, dest, Call::Artifact { id, download }).await?;
    let status = StatusCode::from_u16(u16::from_be_bytes(
        packet.get(..2).ok_or("short relay response")?.try_into()?,
    ))?;
    let mut reply = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store");
    if download && status.is_success() {
        reply = reply
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_DISPOSITION, "attachment");
    } else {
        reply = reply.header(header::CONTENT_TYPE, "application/json");
    }
    Ok(reply.body(Body::from(Bytes::from(packet).slice(2..)))?)
}
pub(super) async fn forward(
    Extension(g): Extension<Group>,
    Extension(sender): Extension<Arc<Member>>,
    Path(id): Path<String>,
    data: Bytes,
) -> Result<Bytes, StatusCode> {
    let dest = g
        .peers
        .iter()
        .find(|p| p.member.id == id && id != sender.id)
        .ok_or(StatusCode::NOT_FOUND)?;
    dest.request(reqwest::Method::POST, &format!("/receive/{}", sender.id))
        .timeout(Duration::from_secs(8))
        .body(data)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| StatusCode::BAD_GATEWAY)?
        .bytes()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)
}
pub(super) async fn receive(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Extension(stop): Extension<ant3::CancellationToken>,
    Path(id): Path<String>,
    data: Bytes,
) -> Result<Bytes, StatusCode> {
    let sender = g
        .peers
        .iter()
        .find(|p| p.member.id == id)
        .ok_or(StatusCode::UNAUTHORIZED)?
        .member
        .clone();
    let context = serde_json::to_vec(&(&g.workshop, &sender.id, &g.device)).unwrap();
    let plain =
        open(&sender.secret, &context, data.to_vec()).map_err(|_| StatusCode::UNAUTHORIZED)?;
    let (at, call): (i64, Call) =
        serde_json::from_slice(&plain).map_err(|_| StatusCode::BAD_REQUEST)?;
    if now().abs_diff(at) > 60_000 {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let response = match call {
        Call::Artifact { id, download } => {
            let reply = handlers::workspace_artifact(
                State(app),
                Path(id),
                Query(handlers::ArtifactQuery {
                    download: Some(download),
                }),
            )
            .await
            .into_response();
            let status = reply.status();
            let body = axum::body::to_bytes(reply.into_body(), 64 * 1024 * 1024)
                .await
                .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
            let mut plain = Vec::with_capacity(body.len() + 2);
            plain.extend(status.as_u16().to_be_bytes());
            plain.extend(body);
            return seal(&sender.secret, &Sha256::digest(&data), plain)
                .map(Bytes::from)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
        }
        Call::Sync(cursor) => snapshot(
            State(app),
            Extension(g),
            Extension(sender.clone()),
            Json(cursor),
        )
        .await
        .into_response(),
        Call::Reserve(p) => dispatch::reserve(State(app), Extension(g), Json(p))
            .await
            .into_response(),
        Call::Publish { key, task } => {
            let mut headers = HeaderMap::new();
            headers.insert(
                "idempotency-key",
                key.parse().map_err(|_| StatusCode::BAD_REQUEST)?,
            );
            let input = serde_json::from_value(task).map_err(|_| StatusCode::BAD_REQUEST)?;
            handlers::board_create(State(app), Some(Extension(stop)), headers, Json(input))
                .await
                .into_response()
        }
    };
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_GATEWAY)?;
    let plain = serde_json::to_vec(&(status, value)).map_err(|_| StatusCode::BAD_GATEWAY)?;
    seal(&sender.secret, &Sha256::digest(&data), plain)
        .map(Bytes::from)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[test]
fn relays_cannot_change_the_origin_or_substitute_a_reply() {
    let mut bytes = seal("pair", b"from A to B", b"test".to_vec()).unwrap();
    assert!(open("other", b"from A to B", bytes.clone()).is_err());
    assert!(open("pair", b"from B to A", bytes.clone()).is_err());
    assert_eq!(
        open("pair", b"from A to B", bytes.clone()).unwrap(),
        b"test"
    );
    bytes[13] ^= 1;
    assert!(open("pair", b"from A to B", bytes).is_err());
}
