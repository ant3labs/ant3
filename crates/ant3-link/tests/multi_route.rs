use ant3_link::{AccessStore, Connector, Gateway, Invitation, PREFIX, Route, Routes};
use axum::{Json, Router, routing::get};
use reqwest::{Client, StatusCode};
use std::{
    net::SocketAddr,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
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
            Router::new()
                .route("/api/v1/board", get(|| async { Json("same workshop") }))
                .route(
                    "/api/v1/board/tasks",
                    axum::routing::post(|| async { StatusCode::CREATED }),
                )
                .route(
                    "/api/v1/board/tasks/example/review",
                    axum::routing::post(|| async { StatusCode::NO_CONTENT }),
                )
                .route(
                    "/api/v1/board/tasks/example/cancel",
                    axum::routing::post(|| async { StatusCode::NO_CONTENT }),
                ),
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
    let initial = format!("http://{primary}");
    let alternate = format!("http://{backup}");
    let routes = Routes::new([&initial]).unwrap();
    let link = access.create_invite(&routes, "", 1800).unwrap();
    let reopened = AccessStore::open(&dir.0).unwrap();
    for _ in 0..2 {
        let row = reopened.access_entries().unwrap().pop().unwrap();
        assert_eq!(row.invitation_url.as_deref(), Some(link.url.as_str()));
        assert!(!serde_json::to_string(&row).unwrap().contains(&link.code));
    }
    let invitation: Invitation = link.url.parse().unwrap();
    let clock = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    let paired_after = clock();
    let (pair, selected) = Connector::pair(&invitation, "test client".into())
        .await
        .unwrap();
    let paired_before = clock();
    assert_eq!(selected, format!("http://{primary}"));
    assert_eq!(pair.permissions, 3);
    assert!(
        reopened
            .access_entries()
            .unwrap()
            .iter()
            .all(|row| row.invitation_url.is_none())
    );
    let device = access
        .access_entries()
        .unwrap()
        .into_iter()
        .find(|entry| entry.client)
        .unwrap();
    let year_in_seconds = 365 * 24 * 60 * 60;
    assert!(
        (paired_after + year_in_seconds..=paired_before + year_in_seconds)
            .contains(&device.expires_at)
    );
    assert!(
        Connector::pair(&invitation, "second client".into())
            .await
            .is_err()
    );

    // The invitation has already been redeemed when the host adds its new route.
    let fake_dir = DataDir::new();
    let fake = Gateway::start(
        &[ephemeral],
        upstream_port,
        "b".repeat(64),
        AccessStore::open(&fake_dir.0).unwrap(),
        &runtime,
    )
    .unwrap();
    let wrong_host = format!("http://{}", fake.addresses()[0]);
    gateway
        .set_advertised_routes([&wrong_host, &alternate])
        .unwrap();
    let client = Client::new();
    let unauthenticated = client
        .get(format!("{initial}{PREFIX}/routes"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let cache = dir.0.join("client-routes.json");
    let connector = Connector::new(routes.clone(), Some(host.clone()))
        .unwrap()
        .with_discovery(pair.token.clone(), cache.clone());
    let endpoint = connector.endpoint().await.unwrap();
    assert_eq!(
        connector.discovered_routes(),
        vec![wrong_host, alternate.clone()]
    );
    let response = client
        .get(format!("{endpoint}{PREFIX}/api/v1/board"))
        .bearer_auth(&pair.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.json::<String>().await.unwrap(), "same workshop");
    for (path, status) in [
        ("tasks", StatusCode::CREATED),
        ("tasks/example/review", StatusCode::NO_CONTENT),
        ("tasks/example/cancel", StatusCode::NO_CONTENT),
        ("tasks/example/delete", StatusCode::FORBIDDEN),
    ] {
        let response = client
            .post(format!("{endpoint}{PREFIX}/api/v1/board/{path}"))
            .bearer_auth(&pair.token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }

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
    // Recreate the client after loss of the original route to exercise persisted discovery.
    let connector = Connector::new(routes, Some(host))
        .unwrap()
        .with_discovery(pair.token.clone(), cache);
    let fallback = connector.endpoint().await.unwrap();
    assert_eq!(fallback, alternate);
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
