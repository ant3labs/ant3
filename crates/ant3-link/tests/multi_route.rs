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
fn migrates_platform_and_sharing_without_restoring_revoked_devices() {
    let dir = DataDir::new();
    let platform = dir.0.join("platform.sqlite");
    let db = rusqlite::Connection::open(&platform).unwrap();
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA user_version=35;
         CREATE TABLE task_history (id INTEGER);
         INSERT INTO task_history VALUES (42);",
    )
    .unwrap();
    drop(db);
    assert!(dir.0.join("platform.sqlite-wal").is_file());

    let legacy = rusqlite::Connection::open(dir.0.join("sharing.sqlite")).unwrap();
    legacy
        .execute_batch(
            "CREATE TABLE identity (id INTEGER PRIMARY KEY, host_id TEXT NOT NULL, imported_desktop INTEGER NOT NULL);
             INSERT INTO identity VALUES (1, 'existing-host', 1);
             CREATE TABLE pairing_links (id TEXT PRIMARY KEY, secret_hash TEXT UNIQUE,
                 expires_at INTEGER, label TEXT, permissions INTEGER);
             CREATE TABLE paired_clients (id TEXT PRIMARY KEY, name TEXT, secret_hash TEXT UNIQUE,
                 expires_at INTEGER, permissions INTEGER, last_seen INTEGER);
             INSERT INTO paired_clients VALUES ('existing-device', 'Phone', 'hash', 4102444800, 3, 23);
             CREATE TABLE route_identity (id INTEGER PRIMARY KEY, seed BLOB NOT NULL);
             INSERT INTO route_identity VALUES (1, zeroblob(32));",
        )
        .unwrap();
    drop(legacy);

    let daemon = std::fs::File::create(dir.0.join("daemon.lock")).unwrap();
    daemon.lock().unwrap();
    assert!(AccessStore::open(&dir.0).is_err());
    drop(daemon);
    assert!(platform.exists());

    let access = AccessStore::open(&dir.0).unwrap();
    assert!(!platform.exists());
    assert_eq!(access.host_id(), "existing-host");
    let entries = access.access_entries().unwrap();
    assert_eq!(entries[0].id, "existing-device");
    assert_eq!(entries[0].last_seen, Some(23));
    assert_eq!(entries[0].device_type, None);
    let db = ant3_storage::database::open(&dir.0).unwrap();
    for (sql, expected) in [
        ("PRAGMA user_version", 35),
        ("SELECT id FROM task_history", 42),
        ("SELECT length(seed) FROM route_identity", 32),
    ] {
        assert_eq!(
            db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap(),
            expected
        );
    }
    access.revoke_access("existing-device", true).unwrap();
    let reopened = AccessStore::open(&dir.0).unwrap();
    assert!(reopened.access_entries().unwrap().is_empty());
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
                .route("/api/v1/board", get(|uri: axum::http::Uri| async move {
                    Json("same workshop".repeat(if uri.query() == Some("large") { 8000 } else { 1 }))
                }))
                .route("/api/v1/swarm/pool", get(|| async {
                    Json(serde_json::json!({"enabled":true,"peers":[]}))
                }))
                .route(
                    "/api/v1/presets/worker-ant/1.0.0/configuration",
                    axum::routing::patch(|Json(body): Json<serde_json::Value>| async move { Json(body) }),
                )
                .route(
                    "/api/v1/colony/environment/folders/browse",
                    axum::routing::post(|Json(body): Json<serde_json::Value>| async move { Json(body) }),
                )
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
    let legacy = access.create_invite(&routes, "Laptop", 1800).unwrap();
    let client = Client::new();
    let old: ant3_link::PairResponse = client
        .post(format!("{initial}{PREFIX}/pair"))
        .json(&serde_json::json!({"code":legacy.code,"name":"Phone"}))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let entry = || access.access_entries().unwrap().pop().unwrap();
    assert_eq!(entry().device_type, None);
    let configuration = format!("{initial}{PREFIX}/api/v1/presets/worker-ant/1.0.0/configuration");
    let patch = serde_json::json!({"execution":{"tools":["read"]}});
    let forwarded: serde_json::Value = client.patch(configuration).bearer_auth(&old.token)
        .json(&patch).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(forwarded, patch);
    let browse = format!("{initial}{PREFIX}/api/v1/colony/environment/folders/browse");
    let folder = serde_json::json!({"path":"/项目 + 1"});
    let result: serde_json::Value = client.post(&browse).bearer_auth(&old.token)
        .json(&folder).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(result, folder);
    assert_eq!(client.get(&browse).bearer_auth(&old.token).send().await.unwrap().status(), StatusCode::FORBIDDEN);
    for (reported, expected) in [("unexpected", None), ("ios", Some("ios")), ("linux", Some("ios"))] {
        client.get(format!("{initial}{PREFIX}/api/v1/board"))
            .bearer_auth(&old.token)
            .header(ant3_link::DEVICE_TYPE_HEADER, reported)
            .send().await.unwrap().error_for_status().unwrap();
        assert_eq!(entry().device_type.as_deref(), expected);
    }
    assert_eq!(entry().name.as_deref(), Some("Laptop"));
    access.revoke_access(&entry().id, true).unwrap();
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
    let discovered: Vec<_> = (1..=12).map(|n| format!("http://10.1.0.{n}:7344")).collect();
    gateway.set_advertised_routes(&discovered).unwrap();
    let (pair, selected) = Connector::pair(&invitation, "test client".into())
        .await
        .unwrap();
    let paired_before = clock();
    assert_eq!(selected, format!("http://{primary}"));
    assert_eq!(pair.permissions, 3);
    assert_eq!(pair.route_catalog.as_ref().unwrap().routes, discovered);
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
    assert_eq!(device.device_type.as_deref(), Some(ant3_link::device_kind()));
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

    let cache = ant3_storage::database::path(&dir.0);
    ant3_storage::database::open(&dir.0)
        .unwrap()
        .execute_batch(
            "CREATE TABLE linked_environments (id TEXT PRIMARY KEY, route_catalog TEXT);
         INSERT INTO linked_environments(id) VALUES ('client');",
        )
        .unwrap();
    let connector = Connector::new(routes.clone(), Some(host.clone()))
        .unwrap()
        .with_discovery(pair.token.clone(), cache.clone(), "client".into());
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

    let pool = format!("{endpoint}{PREFIX}/api/v1/swarm/pool");
    let response = client.get(&pool).bearer_auth(&pair.token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.json::<serde_json::Value>().await.unwrap()["peers"], serde_json::json!([]));
    assert_eq!(client.get(&pool).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert_eq!(client.post(&pool).bearer_auth(&pair.token).send().await.unwrap().status(), StatusCode::FORBIDDEN);

    for (query, encoding, compressed) in [
        ("?large", "gzip", true),
        ("?large", "identity", false),
        ("", "gzip", false),
    ] {
        let response = client.get(format!("{endpoint}{PREFIX}/api/v1/board{query}"))
            .bearer_auth(&pair.token)
            .header("accept-encoding", encoding)
            .send().await.unwrap().error_for_status().unwrap();
        if compressed {
            assert_eq!(response.headers()["content-encoding"], "gzip");
            assert!(response.bytes().await.unwrap().len() < 1024);
        } else {
            assert!(!response.headers().contains_key("content-encoding"));
            let count = if query.is_empty() { 1 } else { 8000 };
            assert_eq!(response.json::<String>().await.unwrap(), "same workshop".repeat(count));
        }
    }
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

    let probe = client.get(format!("{endpoint}{PREFIX}/identity"))
        .header("x-ant3-probe", "12AB45CD").send().await.unwrap();
    assert_eq!(probe.headers()["x-ant3-probe"], "12AB45CD");
    assert!(probe.headers()["x-ant3-gateway-ms"].to_str().unwrap().parse::<u64>().is_ok());
    let untrusted = client.get(format!("{endpoint}{PREFIX}/identity"))
        .header("x-ant3-probe", "not-an-id").send().await.unwrap();
    assert!(!untrusted.headers().contains_key("x-ant3-probe"));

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
    let connector = Connector::new(routes, Some(host)).unwrap().with_discovery(
        pair.token.clone(),
        cache,
        "client".into(),
    );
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

#[tokio::test]
async fn a_failed_bind_does_not_block_other_sharing_addresses() {
    let dir = DataDir::new();
    let access = AccessStore::open(&dir.0).unwrap();
    let addresses = [0, 1].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
    let [primary, secondary] = addresses
        .each_ref()
        .map(|socket| socket.local_addr().unwrap());
    drop(addresses);
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_address = busy.local_addr().unwrap();
    let desired = [primary, busy_address, secondary];
    let options = |discovered| ant3_link::ShareOptions {
        addresses: &desired,
        advertised: &[],
        relay: None,
        discovered,
    };
    assert!(ant3_link::Sharing::start(
        options(false), 1, "a".repeat(64), access.clone(), &Handle::current(),
    ).is_err());
    let mut sharing = ant3_link::Sharing::start(
        options(true), 1, "a".repeat(64), access, &Handle::current(),
    ).unwrap();
    assert!(!sharing.gateway().listens_on(&desired));
    assert!(sharing.rebind(&[primary], &["ftp://example.test".into()], None).is_err());
    assert!(sharing.gateway().addresses().contains(&secondary));
    let client = Client::new();
    for address in [primary, secondary] {
        let response = client
            .get(format!("http://{address}{PREFIX}/identity"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    drop(busy);
    sharing.refresh_listeners(&desired).unwrap();
    assert!(sharing.gateway().listens_on(&desired));
}

#[tokio::test]
async fn slow_identity_is_usable_and_does_not_block_a_fast_alternative() {
    async fn serve(delay: Duration) -> String {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let app = Router::new().route(
            "/ant3-share/identity",
            get(move || async move {
                tokio::time::sleep(delay).await;
                Json(serde_json::json!({"host_id": "workshop"}))
            }),
        );
        tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        format!("http://{address}")
    }

    let slow = serve(Duration::from_millis(1200)).await;
    let fast = serve(Duration::ZERO).await;
    let single = Connector::new(Routes::new([&slow]).unwrap(), Some("workshop".into())).unwrap();
    // Desktop callers resolve routes inside tasks on a multithreaded runtime.
    let endpoint = tokio::spawn(async move { single.endpoint().await }).await.unwrap();
    assert_eq!(endpoint.unwrap(), slow);
    let both = Connector::new(Routes::new([&slow, &fast]).unwrap(), Some("workshop".into())).unwrap();
    let winner = tokio::time::timeout(Duration::from_secs(1), both.endpoint()).await.unwrap();
    assert_eq!(winner.unwrap(), fast);
}
