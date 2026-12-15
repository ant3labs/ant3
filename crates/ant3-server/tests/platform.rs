use ant3::{
    CancellationToken, ModelInput, Turn,
    session::{Session, SessionStore},
};
use ant3_platform::{
    domain::*,
    models::{Models, Provider},
    store::Store,
};

use ant3_server::api::{App, router};
use ant3_worker as runtime;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tower::ServiceExt;

fn preset() -> Preset {
    Preset {
        name: "inspector".into(),
        version: "1.0.0".into(),
        purpose: "inspect".into(),
        objective: "count text with evidence".into(),
        instructions: "Inspect input text.".into(),
        protocol: Protocol::Demo,
        plugin: None,
    }
}
fn seeded() -> Store {
    let store = Store::memory().unwrap();
    store.publish(preset()).unwrap();
    store
}
fn spawn(store: &Store, count: usize, key: &str) -> Value {
    store
        .spawn(
            &Spawn {
                preset_name: "inspector".into(),
                preset_version: "1.0.0".into(),
                count,
            },
            key,
        )
        .unwrap()
}
fn input(text: &str) -> RunInput {
    RunInput { text: text.into() }
}
fn fault_code<T>(result: PResult<T>) -> String {
    match result {
        Err(error) => error.1,
        Ok(_) => panic!("expected failure"),
    }
}

#[test]
fn immutable_presets_and_atomic_idempotent_batches() {
    let store = seeded();
    let mut changed = preset();
    changed.instructions = "different".into();
    assert_eq!(
        fault_code(store.publish(changed)),
        "preset_version_immutable"
    );
    let first = spawn(&store, 3, "batch");
    assert_eq!(first, spawn(&store, 3, "batch"));
    assert_eq!(store.list("instances").unwrap().len(), 3);
    assert_eq!(
        fault_code(store.spawn(
            &Spawn {
                preset_name: "inspector".into(),
                preset_version: "1.0.0".into(),
                count: 4
            },
            "batch"
        )),
        "idempotency_conflict"
    );
    assert_eq!(
        fault_code(store.spawn(
            &Spawn {
                preset_name: "inspector".into(),
                preset_version: "1.0.0".into(),
                count: ant3_platform::limits::INSTANCES
            },
            "too-many"
        )),
        "instance_quota_exceeded"
    );
    assert_eq!(store.list("instances").unwrap().len(), 3);
}
#[test]
fn prompt_plugin_snapshot_cannot_drift() {
    let store = seeded();
    let bundle = Bundle {
        id: "local.prompt".into(),
        version: "1".into(),
        description: "test".into(),
        instructions: "old instructions".into(),
    };
    store.install(bundle.clone()).unwrap();
    let mut p = preset();
    p.name = "bound".into();
    p.plugin = Some(PluginRef {
        id: bundle.id.clone(),
        version: bundle.version.clone(),
    });
    let old = store.publish(p).unwrap();
    let mut changed = bundle.clone();
    changed.instructions = "silently changed".into();
    assert_eq!(
        fault_code(store.install(changed.clone())),
        "plugin_version_immutable"
    );
    changed.version = "2".into();
    store.install(changed).unwrap();
    assert_eq!(old["plugin_snapshot"]["instructions"], "old instructions");
    assert_eq!(
        store
            .list("presets")
            .unwrap()
            .iter()
            .find(|p| p["name"] == "bound")
            .unwrap()["definition"],
        old
    );
}
#[test]
fn lifecycle_and_single_active_run_enforced() {
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    store.transition(agent, "suspend").unwrap();
    assert_eq!(
        fault_code(store.enqueue(agent, &input("hi"), "a")),
        "instance_not_ready"
    );
    store.transition(agent, "resume").unwrap();
    let run = store.enqueue(agent, &input("hi"), "a").unwrap();
    assert_eq!(run, store.enqueue(agent, &input("hi"), "a").unwrap());
    assert_eq!(
        fault_code(store.enqueue(agent, &input("different"), "a")),
        "idempotency_conflict"
    );
    assert_eq!(
        fault_code(store.enqueue(agent, &input("second"), "b")),
        "instance_not_ready"
    );
    assert_eq!(
        fault_code(store.transition(agent, "terminate")),
        "invalid_transition_or_instance_busy"
    );
    store.cancel(run["id"].as_str().unwrap()).unwrap();
    assert!(store.claim().unwrap().is_none());
    store.transition(agent, "terminate").unwrap();
    assert_eq!(
        fault_code(store.transition(agent, "resume")),
        "invalid_transition_or_instance_busy"
    );
}
#[tokio::test]
async fn sqlite_session_store_rejects_stale_writer_and_survives_reopen() {
    let path = std::env::temp_dir().join(format!("ant3-test-{}.sqlite", uuid::Uuid::new_v4()));
    let store = Store::open(&path).unwrap();
    let session = Session::default();
    store.save("s", 0, &session).await.unwrap();
    assert_eq!(
        store.save("s", 0, &session).await.unwrap_err().code,
        "session_conflict"
    );
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.load("s").await.unwrap().revision, 1);
    drop(store);
    let _ = std::fs::remove_file(path);
}
#[tokio::test]
async fn real_harness_execution_is_persisted_and_agents_are_independent() {
    let store = seeded();
    let batch = spawn(&store, 2, "batch");
    let agents = batch["instance_ids"].as_array().unwrap();
    let run = store
        .enqueue(agents[0].as_str().unwrap(), &input("Ant³"), "task")
        .unwrap();
    let stop = CancellationToken::new();
    let cancellations = Arc::new(Mutex::new(HashMap::new()));
    let worker = tokio::spawn(runtime::worker_loop(
        store.clone(),
        Models::default(),
        cancellations,
        stop.clone(),
    ));
    for _ in 0..100 {
        if store.list("runs").unwrap()[0]["state"] == "completed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    stop.cancel();
    worker.await.unwrap();
    let settled = store.list("runs").unwrap();
    assert_eq!(settled[0]["state"], "completed");
    assert_eq!(settled[0]["report"]["observations"], json!([]));
    assert!(
        settled[0]["report"]["output"]
            .as_str()
            .unwrap()
            .contains("Ant³")
    );
    assert_eq!(
        run,
        store
            .enqueue(agents[0].as_str().unwrap(), &input("Ant³"), "task")
            .unwrap()
    );
    let session = store.load(agents[0].as_str().unwrap()).await.unwrap();
    assert_eq!(session.requests.len(), 1);
    assert!(!session.events.is_empty());
    assert_eq!(
        store
            .load(agents[1].as_str().unwrap())
            .await
            .unwrap()
            .revision,
        0
    );
}
#[tokio::test]
async fn startup_recovery_does_not_replay_an_uncertain_run() {
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    store.enqueue(agent, &input("operation"), "run").unwrap();
    store.claim().unwrap().unwrap();
    runtime::recover(&store).await.unwrap();
    assert_eq!(store.list("runs").unwrap()[0]["state"], "interrupted");
    assert!(store.claim().unwrap().is_none());
    assert_eq!(store.list("instances").unwrap()[0]["state"], "ready");
}
#[tokio::test]
async fn recovery_preserves_known_receipt_after_platform_settlement_crash() {
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let run = store.enqueue(agent, &input("operation"), "run").unwrap();
    store.claim().unwrap().unwrap();
    let mut session = Session::default();
    session.completed.insert(
        serde_json::to_string(&("platform", run["id"].as_str().unwrap())).unwrap(),
        ant3::Report {
            wait: None,
                question: None,
            run_id: "kernel-uuid".into(),
            output: Some("known output".into()),
            error: None,
            observations: vec![],
            usage: None,
            generation_ms: 0,
            execution_ms: None,
        },
    );
    store.save(agent, 0, &session).await.unwrap();
    runtime::recover(&store).await.unwrap();
    let runs = store.list("runs").unwrap();
    assert_eq!(runs[0]["state"], "completed");
    assert_eq!(runs[0]["report"]["output"], "known output");
}
#[tokio::test]
async fn cancellation_drains_harness_and_releases_instance() {
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let run = store.enqueue(agent, &input("cancel me"), "run").unwrap();
    let id = run["id"].as_str().unwrap();
    let stop = CancellationToken::new();
    let cancellations = Arc::new(Mutex::new(HashMap::new()));
    let worker = tokio::spawn(runtime::worker_loop(
        store.clone(),
        Models::default(),
        cancellations.clone(),
        stop.clone(),
    ));
    for _ in 0..100 {
        if cancellations.lock().await.contains_key(id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    store.cancel(id).unwrap();
    if let Some(token) = cancellations.lock().await.get(id) {
        token.cancel();
    }
    for _ in 0..100 {
        if store.list("runs").unwrap()[0]["state"] == "cancelled" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.cancel();
    worker.await.unwrap();
    assert_eq!(store.list("runs").unwrap()[0]["state"], "cancelled");
    assert_eq!(store.list("instances").unwrap()[0]["state"], "ready");
    assert!(store.load(agent).await.unwrap().active_run.is_none());
}
fn model_input() -> ModelInput {
    ModelInput {
        system: "system".into(),
        text: "hello".into(),
        tools: vec![],
        turns: vec![],
    }
}
#[test]
fn three_protocols_map_tools_and_usage_without_claiming_truncated_success() {
    let chat = json!({"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"text.inspect","arguments":"{\"text\":\"hi\"}"}}]}}],"usage":{"prompt_tokens":10,"completion_tokens":3}});
    let reply = Provider::decode(&Protocol::OpenaiCompatible, chat.clone()).unwrap();
    assert_eq!(reply.calls[0].arguments["text"], "hi");
    assert_eq!(reply.usage.unwrap().input, 10);
    let mut truncated = chat;
    truncated["choices"][0]["finish_reason"] = json!("length");
    assert_eq!(
        Provider::decode(&Protocol::OpenaiCompatible, truncated)
            .err()
            .expect("expected provider failure")
            .code,
        "provider_incomplete"
    );
    let responses = json!({"status":"completed","output":[{"type":"reasoning","encrypted_content":"opaque"},{"type":"function_call","call_id":"c2","name":"text.inspect","arguments":"{\"text\":\"hi\"}"}],"usage":{"input_tokens":14,"output_tokens":4}});
    let reply = Provider::decode(&Protocol::OpenaiResponses, responses).unwrap();
    assert_eq!(reply.calls[0].id, "c2");
    assert_eq!(
        reply.continuation["output"][0]["encrypted_content"],
        "opaque"
    );
    let provider = Provider::new(
        Protocol::OpenaiResponses,
        "fixture".into(),
        "http://localhost/v1".into(),
        "secret".into(),
    )
    .unwrap();
    let mut request = model_input();
    request.turns.push(Turn::Assistant(reply));
    let body = provider.request(&request, 123);
    assert_eq!(body["input"][1]["encrypted_content"], "opaque");
    assert_eq!(body["max_output_tokens"], 123);
    assert!(!body.to_string().contains("secret"));
    let anthropic = json!({"stop_reason":"tool_use","content":[{"type":"tool_use","id":"a1","name":"text.inspect","input":{"text":"hi"}}],"usage":{"input_tokens":10,"output_tokens":3,"cache_read_input_tokens":20,"cache_creation_input_tokens":5}});
    let reply = Provider::decode(&Protocol::Anthropic, anthropic).unwrap();
    assert_eq!(reply.calls[0].id, "a1");
    assert_eq!(reply.usage.unwrap().input, 35);
}
#[test]
fn protocol_refusals_invalid_json_and_unsupported_blocks_are_explicit() {
    let bad = json!({"status":"completed","output":[{"type":"function_call","call_id":"1","name":"tool","arguments":"{"}]});
    assert_eq!(
        Provider::decode(&Protocol::OpenaiResponses, bad)
            .err()
            .expect("expected invalid tool JSON")
            .code,
        "invalid_tool_json"
    );
    let refusal = json!({"status":"completed","output":[{"type":"message","content":[{"type":"refusal","refusal":"no"}]}]});
    assert_eq!(
        Provider::decode(&Protocol::OpenaiResponses, refusal)
            .err()
            .expect("expected provider failure")
            .code,
        "provider_refusal"
    );
    assert!(
        Provider::new(
            Protocol::OpenaiResponses,
            "x".into(),
            "https://secret:password@example.com/v1".into(),
            "".into()
        )
        .is_err()
    );
}
#[test]
fn anthropic_merges_adjacent_context_and_preserves_tool_results() {
    let provider = Provider::new(
        Protocol::Anthropic,
        "fixture".into(),
        "http://localhost/v1".into(),
        "".into(),
    )
    .unwrap();
    let mut input = model_input();
    input.turns.push(Turn::Context(json!({"fact":"x"})));
    let body = provider.request(&input, 400);
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(body["messages"][0]["content"].as_array().unwrap().len(), 2);
}
#[tokio::test]
async fn api_auth_origin_and_csrf_boundaries() {
    let store = seeded();
    let app = router(App {
        store,
        token: "a".repeat(64),
        cancellations: Arc::new(Mutex::new(HashMap::new())),
        models: Models::default(),
    });
    let req = |path: &str, token: Option<&str>, origin: Option<&str>, host: &str| {
        let mut builder = axum::http::Request::builder()
            .uri(path)
            .header("Host", host);
        if let Some(token) = token {
            builder = builder.header("Authorization", format!("Bearer {token}"));
        }
        if let Some(origin) = origin {
            builder = builder.header("Origin", origin);
        }
        builder.body(axum::body::Body::empty()).unwrap()
    };
    assert_eq!(
        app.clone()
            .oneshot(req("/api/v1/snapshot", None, None, "127.0.0.1:7333"))
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        app.clone()
            .oneshot(req(
                "/api/v1/snapshot",
                Some(&"a".repeat(64)),
                None,
                "127.0.0.1:7333"
            ))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        app.clone()
            .oneshot(req(
                "/api/v1/snapshot",
                Some(&"a".repeat(64)),
                Some("https://evil.example"),
                "127.0.0.1:7333"
            ))
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        app.oneshot(req("/", None, None, "attacker.example"))
            .await
            .unwrap()
            .status(),
        403
    );
}
#[tokio::test]
async fn responses_cache_affinity_survives_turns_and_explicit_rejection() {
    use ant3::{
        AgentProfile, Ant, InboundEvent, Limits, Registry, Source, session::MemorySessionStore,
    };
    use axum::{Json, Router, http::StatusCode, routing::post};
    struct Input;
    impl Source for Input {
        fn name(&self) -> &str {
            "input"
        }
        fn decode(&self, _: &InboundEvent) -> ant3::Result<ant3::Request> {
            Ok(ant3::Request {
                task: "agent".into(),
                text: "same request".into(),
            })
        }
    }
    struct Stream(Provider);
    #[async_trait::async_trait]
    impl ant3::Model for Stream {
        async fn complete(
            &self,
            input: ModelInput,
            live: &ant3::LiveOutput,
            cancel: CancellationToken,
        ) -> ant3::Result<ant3::ModelReply> {
            self.0.complete_streamed(input, live, cancel).await
        }
    }
    let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = seen.clone();
    let service = Router::new().route("/responses",post(move |Json(body):Json<Value>| {
        let log = log.clone();
        async move {
            let mut log = log.lock().await;
            log.push(body);
            if log.len() == 6 {
                return (StatusCode::BAD_REQUEST, Json(json!({"error":{"message":"Unknown parameter: prompt_cache_key"}})));
            }
            (StatusCode::OK, Json(json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}],
                "usage":{"input_tokens":2048,"output_tokens":1,"input_tokens_details":{"cached_tokens":1024}}})))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let provider =
        Provider::new(Protocol::OpenaiResponses, "fixture".into(), base, "".into()).unwrap();
    let mut registry = Registry::default();
    registry.source(Arc::new(Input)).unwrap();
    registry
        .model("fixture", Arc::new(Stream(provider)))
        .unwrap();
    registry
        .task(AgentProfile {
            name: "agent".into(),
            instructions: "Stable".into(),
            tools: vec![],
            required_tool: None,
            skills: vec![],
        })
        .unwrap();
    let harness = Ant::new(
        registry,
        Limits {
            rounds: 2,
            tool_calls: 2,
            timeout: Duration::from_secs(5),
        },
    )
    .with_provider_managed_context();
    let store = MemorySessionStore::default();
    let mut harness = harness;
    for (index, session) in ["a", "a", "b", "ant-1", "ant-2", "ant-3", "ant-3"].iter().enumerate() {
        harness = harness.with_cache_scope(match index {
            3 | 4 => Some("root-one"),
            5 | 6 => Some("root-two"),
            _ => None,
        });
        let report = harness
            .run_session(
                &store,
                session,
                InboundEvent {
                    source: "input".into(),
                    id: index.to_string(),
                    payload: Value::Null,
                },
                "fixture",
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(report.usage.unwrap().cached_input, Some(1024));
    }
    let sent = seen.lock().await;
    assert_eq!(sent.len(), 8);
    assert_eq!(sent[0]["stream"], true);
    assert_eq!(sent[0]["prompt_cache_key"].as_str().unwrap().len(), 64);
    assert_eq!(sent[0]["prompt_cache_key"], sent[1]["prompt_cache_key"]);
    assert_eq!(sent[0]["input"][0], sent[1]["input"][0]);
    assert_ne!(sent[0]["prompt_cache_key"], sent[2]["prompt_cache_key"]);
    assert_eq!(sent[3]["prompt_cache_key"], sent[4]["prompt_cache_key"]);
    assert_ne!(sent[4]["prompt_cache_key"], sent[5]["prompt_cache_key"]);
    assert_eq!(sent[4]["input"].as_array().unwrap().len(), 1);
    let mut retry = sent[5].clone();
    retry.as_object_mut().unwrap().remove("prompt_cache_key");
    assert_eq!(sent[6], retry);
    assert!(sent[7].get("prompt_cache_key").is_none());
    server.abort();
}

#[tokio::test]
async fn provider_posts_real_http_with_expected_tool_protocol() {
    use axum::{Json, Router, routing::post};
    let service=Router::new().route("/v1/responses",post(|Json(body):Json<Value>|async move{
        assert_eq!(body["model"],"fixture");assert_eq!(body["store"],false);
        Json(json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"fixture reply"}]}]}))
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let provider = Provider::new(
        Protocol::OpenaiResponses,
        "fixture".into(),
        format!("http://127.0.0.1:{port}/v1"),
        "".into(),
    )
    .unwrap();
    use ant3::Model;
    let reply = provider
        .complete(
            model_input(),
            &ant3::LiveOutput::default(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(reply.text, "fixture reply");
    assert!(reply.usage.is_none());
    server.abort();
}

#[tokio::test]
async fn qualified_tool_names_are_aliased_on_wire_and_restored_in_core() {
    use ant3::{Model, ToolSpec};
    use axum::{Json, Router, routing::post};
    let service=Router::new().route("/v1/responses",post(|Json(body):Json<Value>|async move{
        let name=body["tools"][0]["name"].as_str().unwrap();
        assert!(name.bytes().all(|b|b.is_ascii_alphanumeric()||b"_-".contains(&b)));
        assert_ne!(name,"text.inspect");
        Json(json!({"status":"completed","output":[{"type":"function_call","call_id":"wire-call","name":name,"arguments":"{\"text\":\"hi\"}"}]}))
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let provider = Provider::new(
        Protocol::OpenaiResponses,
        "fixture".into(),
        format!("http://127.0.0.1:{port}/v1"),
        "".into(),
    )
    .unwrap();
    let mut input = model_input();
    input.tools.push(ToolSpec {
        name: "text.inspect".into(),
        description: "Inspect text".into(),
        parameters: json!({"type":"object"}),
        mutates: false,
    });
    let reply = provider
        .complete(
            input,
            &ant3::LiveOutput::default(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(reply.calls[0].name, "text.inspect");
    assert_ne!(reply.continuation["output"][0]["name"], "text.inspect");
    server.abort();
}

#[test]
fn all_provider_requests_include_the_first_user_text_once() {
    for protocol in [
        Protocol::OpenaiCompatible,
        Protocol::OpenaiResponses,
        Protocol::Anthropic,
    ] {
        let provider = Provider::new(
            protocol.clone(),
            "fixture".into(),
            "http://localhost/v1".into(),
            "".into(),
        )
        .unwrap();
        let request = provider.request(&model_input(), 128);
        let expected = match protocol {
            Protocol::OpenaiCompatible => &request["messages"][1]["content"],
            Protocol::OpenaiResponses => &request["input"][0]["content"],
            Protocol::Anthropic => &request["messages"][0]["content"][0]["text"],
            Protocol::Demo | Protocol::CodexCli => unreachable!(),
        };
        assert_eq!(expected, "hello");
    }
}

#[test]
fn simultaneous_claims_have_one_owner() {
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    store.enqueue(agent, &input("one claim"), "run").unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut handles = vec![];
    for _ in 0..2 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            store.claim().unwrap()
        }));
    }
    barrier.wait();
    let claimed = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .filter(Option::is_some)
        .count();
    assert_eq!(claimed, 1);
}
#[tokio::test]
async fn recovery_clears_a_crashed_active_harness_without_losing_receipts() {
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let run = store.enqueue(agent, &input("crashed"), "run").unwrap();
    store.claim().unwrap();
    let session = Session {
        active_run: Some("kernel-active".into()),
        active_delivery: Some(
            serde_json::to_string(&("platform", run["id"].as_str().unwrap())).unwrap(),
        ),
        ..Session::default()
    };
    store.save(agent, 0, &session).await.unwrap();
    runtime::recover(&store).await.unwrap();
    let recovered = store.load(agent).await.unwrap();
    assert!(recovered.active_run.is_none());
    assert_eq!(store.list("runs").unwrap()[0]["state"], "interrupted");
    assert!(store.claim().unwrap().is_none());
}
#[tokio::test]
async fn provider_error_messages_redact_credentials() {
    use ant3::Model;
    use axum::{Json, Router, http::StatusCode, routing::post};
    let service = Router::new().route(
        "/v1/responses",
        post(|| async {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":{"message":"invalid fixture-secret-key in request"}})),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let provider = Provider::new(
        Protocol::OpenaiResponses,
        "fixture".into(),
        format!("http://127.0.0.1:{port}/v1"),
        "fixture-secret-key".into(),
    )
    .unwrap();
    let error = provider
        .complete(
            model_input(),
            &ant3::LiveOutput::default(),
            CancellationToken::new(),
        )
        .await
        .err()
        .expect("expected rejected request");
    assert_eq!(error.code, "provider_http_400");
    assert!(error.message.unwrap().contains("[redacted]"));
    server.abort();
}

#[tokio::test]
async fn changed_model_identity_cannot_reuse_provider_history() {
    use ant3::session::RequestRecord;
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let session = Session {
        turns: vec![Turn::User("old input".into())],
        requests: vec![RequestRecord {
            compact_tool_history_v1: false,
            compact_tool_history_v2: false,
            compact_web_history_v1: false,
            compact_web_history_v2: false,
            compact_web_history_v3: false,
            stable_web_history: false,
            lean_web_history: false,
            purpose: None,
            override_input: None,
            run_id: "old".into(),
            model: "selected".into(),
            model_metadata: json!({"protocol":"different-model"}),
            system: "old".into(),
            tools: vec![],
            history_start: 0,
            history_end: 1,
            compaction: None,
        }],
        ..Session::default()
    };
    store.save(agent, 0, &session).await.unwrap();
    store.enqueue(agent, &input("new input"), "new").unwrap();
    let stop = CancellationToken::new();
    let worker = tokio::spawn(runtime::worker_loop(
        store.clone(),
        Models::default(),
        Arc::new(Mutex::new(HashMap::new())),
        stop.clone(),
    ));
    for _ in 0..100 {
        if store.list("runs").unwrap()[0]["state"] == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.cancel();
    worker.await.unwrap();
    assert_eq!(
        store.list("runs").unwrap()[0]["report"]["error"]["code"],
        "model_profile_changed_create_new_instance"
    );
    assert_eq!(store.load(agent).await.unwrap().requests.len(), 1);
}

#[tokio::test]
async fn recovery_preserves_a_known_cancelled_receipt() {
    let store = seeded();
    let batch = spawn(&store, 1, "batch");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let run = store
        .enqueue(agent, &input("cancelled before platform commit"), "run")
        .unwrap();
    store.claim().unwrap();
    let mut session = Session::default();
    session.completed.insert(
        serde_json::to_string(&("platform", run["id"].as_str().unwrap())).unwrap(),
        ant3::Report {
            wait: None,
                question: None,
            run_id: "kernel-cancelled".into(),
            output: None,
            error: Some(ant3::Error::new("cancelled")),
            observations: vec![],
            usage: None,
            generation_ms: 0,
            execution_ms: None,
        },
    );
    store.save(agent, 0, &session).await.unwrap();
    runtime::recover(&store).await.unwrap();
    assert_eq!(store.list("runs").unwrap()[0]["state"], "cancelled");
}

#[test]
fn drain_preserves_accepted_work_and_rejects_new_work() {
    let store = seeded();
    let batch = spawn(&store, 1, "drain");
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let queued = store
        .enqueue(agent, &input("accepted"), "before-drain")
        .unwrap();
    assert_eq!(
        store.transition(agent, "drain").unwrap()["state"],
        "draining"
    );
    assert!(
        store
            .enqueue(agent, &input("rejected"), "after-drain")
            .is_err()
    );
    assert_eq!(
        store.transition(agent, "drain").unwrap()["state"],
        "draining"
    );
    assert_eq!(store.claim().unwrap().unwrap()["id"], queued["id"]);
    store
        .finish(
            queued["id"].as_str().unwrap(),
            agent,
            "completed",
            json!({"output":"retained"}),
        )
        .unwrap();
    assert_eq!(store.list("instances").unwrap()[0]["state"], "terminated");
    assert_eq!(
        store.run(queued["id"].as_str().unwrap()).unwrap()["report"]["output"],
        "retained"
    );
    assert!(store.transition(agent, "resume").is_err());
}

#[test]
fn ttl_is_idempotent_cancels_queue_and_releases_quota() {
    let store = seeded();
    let request = Spawn {
        preset_name: "inspector".into(),
        preset_version: "1.0.0".into(),
        count: ant3_platform::limits::INSTANCES,
    };
    let batch = store.spawn_with_ttl(&request, "ttl", Some(60)).unwrap();
    assert_eq!(
        store.spawn_with_ttl(&request, "ttl", Some(60)).unwrap(),
        batch
    );
    assert_eq!(
        store
            .spawn_with_ttl(&request, "ttl", Some(61))
            .unwrap_err()
            .1,
        "idempotency_conflict"
    );
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let queued = store.enqueue(agent, &input("queued"), "ttl-run").unwrap();
    store
        .transaction(|tx| {
            tx.execute(
                "UPDATE instances SET expires_at=0 WHERE expires_at IS NOT NULL",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        store
            .enqueue(
                batch["instance_ids"][1].as_str().unwrap(),
                &input("late"),
                "late"
            )
            .is_err()
    );
    assert!(store.claim().unwrap().is_none());
    assert_eq!(
        store.run(queued["id"].as_str().unwrap()).unwrap()["state"],
        "cancelled"
    );
    assert!(
        store
            .list("instances")
            .unwrap()
            .iter()
            .all(|a| a["state"] == "terminated")
    );
    assert_eq!(
        spawn(&store, ant3_platform::limits::INSTANCES, "replacement")["count"],
        ant3_platform::limits::INSTANCES
    );
    assert_eq!(
        store
            .spawn_with_ttl(&request, "invalid", Some(0))
            .unwrap_err()
            .1,
        "invalid_ttl"
    );
}

#[test]
fn expiry_requests_running_cancellation_without_fabricating_outcome() {
    let store = seeded();
    let batch = store
        .spawn_with_ttl(
            &Spawn {
                preset_name: "inspector".into(),
                preset_version: "1.0.0".into(),
                count: 1,
            },
            "running-ttl",
            Some(60),
        )
        .unwrap();
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let run = store.enqueue(agent, &input("running"), "running").unwrap();
    let id = run["id"].as_str().unwrap();
    store.claim().unwrap().unwrap();
    store
        .transaction(|tx| {
            tx.execute(
                "UPDATE instances SET expires_at=0 WHERE expires_at IS NOT NULL",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    store.reconcile_lifecycle().unwrap();
    assert!(store.cancel_requested(id).unwrap());
    assert_eq!(store.run(id).unwrap()["state"], "running");
    assert_eq!(store.list("instances").unwrap()[0]["state"], "draining");
    // Completion may win a cancellation race; retain the actual receipt.
    store
        .finish(
            id,
            agent,
            "completed",
            json!({"output":"completed before cancellation"}),
        )
        .unwrap();
    assert_eq!(store.list("instances").unwrap()[0]["state"], "terminated");
    assert_eq!(store.run(id).unwrap()["state"], "completed");
}

#[tokio::test]
async fn durable_expiry_reaches_live_worker_cancellation() {
    let store = seeded();
    let batch = store
        .spawn_with_ttl(
            &Spawn {
                preset_name: "inspector".into(),
                preset_version: "1.0.0".into(),
                count: 1,
            },
            "worker-ttl",
            Some(60),
        )
        .unwrap();
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let run = store
        .enqueue(agent, &input("expire during model call"), "work")
        .unwrap();
    let id = run["id"].as_str().unwrap();
    let stop = CancellationToken::new();
    let cancellations = Arc::new(Mutex::new(HashMap::new()));
    let worker = tokio::spawn(runtime::worker_loop(
        store.clone(),
        Models::default(),
        cancellations.clone(),
        stop.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !cancellations.lock().await.contains_key(id) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        store
            .transaction(|tx| {
                tx.execute(
                    "UPDATE instances SET expires_at=0 WHERE expires_at IS NOT NULL",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        while store.run(id).unwrap()["state"] == "running" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    stop.cancel();
    worker.await.unwrap();
    assert_eq!(store.run(id).unwrap()["state"], "cancelled");
    assert_eq!(store.list("instances").unwrap()[0]["state"], "terminated");
    assert!(store.load(agent).await.unwrap().active_run.is_none());
}

#[test]
fn ttl_survives_database_reopen_and_reconciles_overdue_queue() {
    let path = std::env::temp_dir().join(format!("ant3-ttl-{}.sqlite", uuid::Uuid::new_v4()));
    let store = Store::open(&path).unwrap();
    store.publish(preset()).unwrap();
    let batch = store
        .spawn_with_ttl(
            &Spawn {
                preset_name: "inspector".into(),
                preset_version: "1.0.0".into(),
                count: 1,
            },
            "persist-ttl",
            Some(60),
        )
        .unwrap();
    let agent = batch["instance_ids"][0].as_str().unwrap();
    let run = store
        .enqueue(agent, &input("survive reopen"), "run")
        .unwrap();
    store
        .transaction(|tx| {
            tx.execute(
                "UPDATE instances SET expires_at=0 WHERE expires_at IS NOT NULL",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    store.reconcile_lifecycle().unwrap();
    assert_eq!(store.list("instances").unwrap()[0]["state"], "terminated");
    assert_eq!(
        store.run(run["id"].as_str().unwrap()).unwrap()["state"],
        "cancelled"
    );
    assert_eq!(
        store
            .spawn_with_ttl(
                &Spawn {
                    preset_name: "inspector".into(),
                    preset_version: "1.0.0".into(),
                    count: 1
                },
                "persist-ttl",
                Some(60)
            )
            .unwrap(),
        batch
    );
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn timer_receipt_survives_restart_and_resume_claim_is_recovered() {
    let root = std::env::temp_dir().join(format!("ant3-timer-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let cleanup = Cleanup(root);
    let path = cleanup.0.join("ant3.db");
    let store = Store::open(&path).unwrap();
    store.publish(preset()).unwrap();
    let agents = spawn(&store, 2, "batch");
    let agent = agents["instance_ids"][0].as_str().unwrap();
    let other = agents["instance_ids"][1].as_str().unwrap();
    let run = store
        .enqueue(agent, &input("wait for job 123"), "timer")
        .unwrap();
    let run = run["id"].as_str().unwrap();
    assert_eq!(store.claim().unwrap().unwrap()["id"], run);
    let delivery = serde_json::to_string(&("platform", run)).unwrap();
    let mut session = Session::default();
    session.inputs.insert(delivery.clone(), "request".into());
    let first_receipt = json!({
        "run_id":"initial", "wait":{"wake_at_ms":now()+60_000,"reason":"Job 123 is pending"},
        "observations":[{"call":{"id":"submit","name":"submit","arguments":{}},"output":{"changed":true,"content":{"job_id":123}}}],
        "generation_ms":30,"execution_ms":40
    });
    session
        .completed
        .insert(delivery, serde_json::from_value(first_receipt).unwrap());
    store.save(agent, 0, &session).await.unwrap();
    drop(store);

    // The first process stopped after writing the session but before parking the Run.
    let store = Store::open(&path).unwrap();
    runtime::recover(&store).await.unwrap();
    assert_eq!(store.run(run).unwrap()["state"], "waiting");
    assert!(store.claim().unwrap().is_none());
    let other_run = store.enqueue(other, &input("other work"), "other").unwrap();
    assert_eq!(store.claim().unwrap().unwrap()["id"], other_run["id"]);
    store
        .finish(
            other_run["id"].as_str().unwrap(),
            other,
            "completed",
            json!({"output":"done"}),
        )
        .unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE run_waits SET wake_at=0 WHERE run_id=?", [run])
        .unwrap();
    assert_eq!(store.claim().unwrap().unwrap()["resume_count"], 1);
    drop(store);

    // A second process stopped after claiming, before admitting the resumed turn.
    let store = Store::open(&path).unwrap();
    runtime::recover(&store).await.unwrap();
    let resumed = store.claim().unwrap().unwrap();
    assert_eq!(resumed["id"], run);
    assert_eq!(resumed["resume_count"], 1);
    store.finish(run, agent, "completed", json!({
        "output":"Job 123 finished", "observations":[{"call":{"id":"read","name":"status"},"output":{"content":{"status":"done"}}}],
        "generation_ms":20, "execution_ms":25
    })).unwrap();
    let settled = store.run(run).unwrap();
    assert_eq!(settled["state"], "completed");
    assert_eq!(
        settled["report"]["observations"][0]["output"]["content"]["job_id"],
        123
    );
    assert_eq!(
        settled["report"]["observations"][1]["output"]["content"]["status"],
        "done"
    );
    assert_eq!(settled["report"]["execution_ms"], 65);
    assert!(store.claim().unwrap().is_none());
}

#[test]
fn cancelling_a_parked_timer_keeps_its_receipts_and_removes_the_wakeup() {
    let store = seeded();
    let agents = spawn(&store, 1, "cancel-wait");
    let agent = agents["instance_ids"][0].as_str().unwrap();
    let run = store
        .enqueue(agent, &input("wait for an existing operation"), "wait")
        .unwrap();
    let run = run["id"].as_str().unwrap();
    store.claim().unwrap().unwrap();
    store
        .finish(
            run,
            agent,
            "completed",
            json!({
                "wait":{"wake_at_ms":now()+60_000,"reason":"Wait for output"},
                "observations":[{"output":{"content":{"operation":"existing"}}}]
            }),
        )
        .unwrap();
    assert_eq!(store.cancel(run).unwrap()["state"], "cancelled");
    let report = store.run(run).unwrap();
    assert!(report["report"]["wait"].is_null());
    assert_eq!(
        report["report"]["observations"][0]["output"]["content"]["operation"],
        "existing"
    );
    assert!(store.claim().unwrap().is_none());
    assert_eq!(store.list("instances").unwrap()[0]["state"], "ready");
}

#[test]
fn run_lease_has_one_owner_across_database_connections() {
    let file = std::env::temp_dir().join(format!("ant3-lease-{}.db", uuid::Uuid::new_v4()));
    let store = Store::open(&file).unwrap();
    store.publish(preset()).unwrap();
    let agent = spawn(&store, 1, "lease")["instance_ids"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let run = store.enqueue(&agent, &input("one owner"), "lease").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let barrier = Arc::new(std::sync::Barrier::new(2));
    let claimers = ["mac-worker", "linux-worker"].map(|worker| {
        let connection = Store::open(&file).unwrap();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            barrier.wait();
            connection.claim_run_lease(worker, Duration::from_secs(30)).unwrap()
        })
    });
    let mut claims = claimers.into_iter().filter_map(|task| task.join().unwrap());
    let winner = claims.next().unwrap();
    assert_eq!(winner.lease.run_id, run);
    assert!(claims.next().is_none());
    assert_eq!(fault_code(store.finish(&run, &agent, "completed", json!({}))), "run_lease_required");
    store.begin_run_dispatch(&winner.lease).unwrap();
    store
        .finish_run_lease(&winner.lease, "completed", json!({"output":"once"}))
        .unwrap();
    assert_eq!(store.run(&run).unwrap()["report"]["output"], "once");
    drop(store);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn only_undispatched_runs_are_reclaimed_after_a_worker_disconnect() {
    let store = seeded();
    let instance = spawn(&store, 1, "lease")["instance_ids"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let run = store.enqueue(&instance, &input("write once"), "lease").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let duration = Duration::from_secs(30);
    let first = store.claim_run_lease("mac-worker", duration).unwrap().unwrap();
    let expire = || {
        store.transaction(|tx| {
            tx.execute("UPDATE run_leases SET expires_at=0 WHERE run_id=?", [&run])?;
            Ok(())
        }).unwrap();
    };

    expire();
    let second = store.claim_run_lease("linux-worker", duration).unwrap().unwrap();
    assert_eq!(second.lease.run_id, run);
    assert_eq!(fault_code(store.begin_run_dispatch(&first.lease)), "run_lease_lost");
    assert_eq!(fault_code(store.renew_run_lease(&first.lease, duration)), "run_lease_lost");
    assert_eq!(
        fault_code(store.finish_run_lease(&first.lease, "completed", json!({"output":"late"}))),
        "run_lease_lost"
    );

    store.begin_run_dispatch(&second.lease).unwrap();
    store.renew_run_lease(&second.lease, duration).unwrap();
    assert_eq!(fault_code(store.begin_run_dispatch(&second.lease)), "run_already_dispatched");
    expire();
    assert_eq!(
        fault_code(store.finish_run_lease(&second.lease, "completed", json!({"output":"too late"}))),
        "run_lease_lost"
    );
    store.recover_expired_run_leases().unwrap();
    assert!(store.claim_run_lease("third-worker", duration).unwrap().is_none());
    let settled = store.run(&run).unwrap();
    assert_eq!(settled["state"], "interrupted");
    assert_eq!(settled["report"]["error"]["code"], "interrupted_outcome_unknown");
}

#[tokio::test]
async fn expired_execution_cannot_commit_events_sessions_or_artifacts() {
    use ant3::session::{Session, SessionStore};
    use ant3_platform::workspaces::{PublishInput, WriteInput};

    let store = seeded();
    let ids = spawn(&store, 1, "fence");
    let agent = ids["instance_ids"][0].as_str().unwrap();
    store.enqueue(agent, &input("publish evidence"), "fence").unwrap();
    let claimed = store.claim_run_lease("worker", Duration::from_secs(30)).unwrap().unwrap();
    let run = claimed.lease.run_id.clone();
    let execution = store.for_execution(claimed.lease.clone());
    assert_eq!(
        fault_code(execution.record("execution.started", &run, json!({}))),
        "run_dispatch_required"
    );
    store.begin_run_dispatch(&claimed.lease).unwrap();
    execution.record("execution.started", &run, json!({})).unwrap();
    execution.save(agent, 0, &Session::default()).await.unwrap();
    let expire = || {
        store.transaction(|tx| {
            tx.execute("UPDATE run_leases SET expires_at=0 WHERE run_id=?", [&run])?;
            Ok(())
        })
    };
    let output = PublishInput { name: "evidence".into(), path: Some("test.txt".into()), value: None };
    // The file callback runs outside the database lock, so another writer can
    // expire the lease while the artifact is being read.
    assert_eq!(
        fault_code(execution.publish_workspace_artifact(&run, &output, "publish", |_, _| {
            expire()?;
            Ok(b"evidence".to_vec())
        })),
        "run_lease_lost"
    );
    assert_eq!(
        execution.save(agent, 1, &Session::default()).await.unwrap_err().code,
        "run_lease_lost"
    );
    assert_eq!(
        execution.checkpoint_operator_input(&run, agent, 1, &Session::default(), 0, false).unwrap_err().code,
        "run_lease_lost"
    );
    assert_eq!(
        fault_code(execution.record("execution.finished", &run, json!({}))),
        "run_lease_lost"
    );
    let write = WriteInput { path: "test.txt".into(), content: "test".into() };
    assert_eq!(
        fault_code(execution.workspace_write(&run, &write, "write", |_| panic!("expired write ran"))),
        "run_lease_lost"
    );
    assert_eq!(store.load(agent).await.unwrap().revision, 1);
    assert_eq!(store.workspace_artifacts().unwrap()["artifacts"], json!([]));
}
