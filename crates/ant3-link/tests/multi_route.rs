use ant3_link::{AccessStore, Connector, Gateway, Invitation, PREFIX, Permissions, Route, Routes};
use axum::{Json, Router, routing::get};
use reqwest::{Client, StatusCode};
use std::{net::SocketAddr, path::PathBuf, time::Duration};
use tokio::runtime::Handle;

struct DataDir(PathBuf);

impl DataDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("ant3-link-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for DataDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn invitations_preserve_order_and_validate_route_options() {
    let host = uuid::Uuid::new_v4().to_string();
    let routes = Routes::new([
        "ssh://ant3@example.test:2222?port=17344",
        "http://100.64.1.2:7344",
        "https://relay.example.test",
    ])
    .unwrap();
    let link = routes.invitation(&host, &"a".repeat(64)).unwrap();
    let parsed: Invitation = link.parse().unwrap();
    assert_eq!(parsed.routes, routes);
    assert_eq!(parsed.host_id.as_deref(), Some(host.as_str()));
    for invalid in [
        "http://example.test",
        "http://100.128.1.2:7344",
        "ssh://ant:password@example.test",
        "ssh://-invalid@example.test",
        "ssh://example.test?proxy=invalid",
    ] {
        assert!(Route::new(invalid).is_err(), "{invalid}");
    }
}

#[tokio::test]
async fn pairing_survives_route_changes_and_revocation_applies_to_all_routes() {
    let dir = DataDir::new();
    let access = AccessStore::open(&dir.0).unwrap();
    let host = access.host_id().to_owned();
    assert_eq!(AccessStore::open(&dir.0).unwrap().host_id(), host);
    let runtime = Handle::current();
    let ephemeral: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let local = tokio::net::TcpListener::bind(ephemeral).await.unwrap();
    let upstream_port = local.local_addr().unwrap().port();
    let upstream = tokio::spawn(async move {
        axum::serve(
            local,
            Router::new().route("/api/v1/board", get(|| async { Json("same workshop") })),
        )
        .await
        .unwrap();
    });
    let mut gateway = Gateway::start(
        &[ephemeral, ephemeral],
        upstream_port,
        "b".repeat(64),
        access.clone(),
        &runtime,
    )
    .unwrap();
    let [primary, backup] = gateway.addresses() else {
        panic!("expected two listeners")
    };
    let (primary, backup) = (*primary, *backup);
    let routes = Routes::new([format!("http://{primary}"), format!("http://{backup}")]).unwrap();
    let link = access
        .create_invite(&routes, "", Permissions::default(), 300)
        .unwrap();
    let invitation: Invitation = link.url.parse().unwrap();
    let (pair, selected) = Connector::pair(&invitation, "test client".into())
        .await
        .unwrap();
    assert_eq!(selected, format!("http://{primary}"));
    assert!(
        Connector::pair(&invitation, "second client".into())
            .await
            .is_err()
    );

    let connector = Connector::new(routes, Some(host)).unwrap();
    let client = Client::new();
    let endpoint = connector.endpoint().await.unwrap();
    let response = client
        .get(format!("{endpoint}{PREFIX}/api/v1/board"))
        .bearer_auth(&pair.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.json::<String>().await.unwrap(), "same workshop");
    let response = client
        .post(format!("{endpoint}{PREFIX}/api/v1/board/tasks"))
        .bearer_auth(&pair.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    gateway.rebind(&[backup]).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while client
            .get(format!("{endpoint}{PREFIX}/identity"))
            .send()
            .await
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    connector.invalidate(&endpoint).await;
    let fallback = connector.endpoint().await.unwrap();
    assert_eq!(fallback, format!("http://{backup}"));
    let response = client
        .get(format!("{fallback}{PREFIX}/session"))
        .bearer_auth(&pair.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    gateway.rebind(&[primary, backup]).unwrap();
    connector.invalidate(&fallback).await;
    assert_eq!(connector.endpoint().await.unwrap(), endpoint);
    let device = access.access_entries().unwrap().pop().unwrap();
    access.revoke_access(&device.id, true).unwrap();
    for path in [fallback, endpoint] {
        let response = client
            .get(format!("{path}{PREFIX}/session"))
            .bearer_auth(&pair.token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    upstream.abort();
}
