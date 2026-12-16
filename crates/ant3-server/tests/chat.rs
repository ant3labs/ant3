use ant3_platform::{board::PublishInput, domain::*, models::Models, store::Store};
use ant3_server::api::{App, router};
use serde_json::{Value, json};
use tower::ServiceExt;

fn fixture() -> (Store, Value, Value) {
    fixture_with_agent(None)
}

fn fixture_with_agent(executor: Option<&str>) -> (Store, Value, Value) {
    let store = Store::memory().unwrap();
    store
        .publish(Preset {
            name: "reader".into(),
            version: "1".into(),
            purpose: "Read".into(),
            objective: "Inspect".into(),
            instructions: "Inspect".into(),
            protocol: Protocol::Demo,
            plugin: None,
        })
        .unwrap();
    if let Some(executor) = executor {
        let mut configuration = store.preset_configuration("reader", "1").unwrap();
        configuration.agent_only = true;
        configuration.agent = Some(ant3_platform::presets::AgentChoice {
            executor: executor.into(), model: None, mcp_servers: Vec::new(),
        });
        store.update_preset_configuration("reader", "1", configuration).unwrap();
    }
    let task = store
        .publish_board_task(
            &PublishInput {
                title: "群聊任务".into(),
                instructions: executor.map_or("检查证据", |_| "stream-live").into(),
                acceptance: "返回依据".into(),
                verification: None,
                energy_budget: None,
            },
            "chat-task",
        )
        .unwrap();
    let run = store
        .provision_board_task(task["id"].as_str().unwrap(), "reader", "1", "test")
        .unwrap();
    (store, task, run)
}
fn id(v: &Value) -> &str {
    v["id"].as_str().or_else(|| v["run_id"].as_str()).unwrap()
}

#[test]
fn conversation_projects_existing_tasks_and_distinct_members_without_changing_claims() {
    let (store, task, run) = fixture();
    let work = store.claim().unwrap().unwrap();
    store.claim_board_task(id(&work), id(&task)).unwrap();
    store
        .update_board_progress(id(&work), "已经找到证据", "progress")
        .unwrap();
    store
        .record(
            "execution.text_delta",
            id(&work),
            json!({"generation":"g1","offset":0,"text":"蚂蚁"}),
        )
        .unwrap();
    store
        .record(
            "execution.model_completed",
            id(&work),
            json!({"data":{"text":"蚂蚁成果","reasoning":"private reasoning"}}),
        )
        .unwrap();
    store
        .record(
            "execution.tool_started",
            id(&work),
            json!({"data":{"name":"web.fetch","arguments":{"secret":"hidden"}}}),
        )
        .unwrap();
    store
        .record(
            "execution.command_started",
            id(&work),
            json!({"command":"git status --short"}),
        )
        .unwrap();
    store
        .record(
            "execution.tool_progress",
            id(&work),
            json!({"data":{
                "id":"call-1","name":"bash","elapsed_ms":2000,"output_bytes":128,
                "stdout":"private command output"
            }}),
        )
        .unwrap();
    store.record("execution.tool_completed", id(&work), json!({"data": {
        "call": {"id": "call-1", "name": "bash", "arguments": {"command": "pwd"}},
        "output": {"changed": false, "content": {"stdout": "/workspace", "exit_code": 0}}
    }})).unwrap();
    let acp_update = json!({"executor":"fixture","update":{"sessionUpdate":"tool_call_update","status":"completed","rawOutput":{"status":"ok"}}});
    store.record("execution.acp_update", id(&work), acp_update.clone()).unwrap();
    let feed = store.chat_events(Some(id(&task)), None, None).unwrap();
    let events = feed["events"].as_array().unwrap();
    assert!(
        events.iter().any(
            |e| e["kind"] == "board.progress_updated" && e["data"]["message"] == "已经找到证据"
        )
    );
    let text = events
        .iter()
        .find(|e| e["kind"] == "execution.text_delta")
        .unwrap();
    assert_eq!(text["root_id"], task["id"]);
    assert_eq!(text["instance_id"], run["instance_id"]);
    assert!(events.iter().any(|event| event["kind"] == "execution.acp_update" && event["data"]["update"] == acp_update["update"] && event["data"]["summary"] == "fixture · 工具执行 · 已完成"));
    let shell = events.iter().find(|event| event["kind"] == "execution.tool_completed").unwrap();
    let action = &shell["data"]["presentation"];
    assert_eq!(action["kind"], "command");
    assert_eq!(action["group"], "harness/call-1");
    assert_eq!(action["status"], "completed");
    assert_eq!(action["sections"][0]["text"], "pwd");
    assert_eq!(action["sections"][1]["text"], "/workspace");
    assert!(!feed.to_string().contains("private reasoning"));
    assert!(!feed.to_string().contains("hidden"));
    let milestones = store
        .chat_activity(Some(id(&task)), None, None, true)
        .unwrap();
    let milestones = milestones["events"].as_array().unwrap();
    assert!(milestones.iter().any(|e| {
        e["kind"] == "execution.command_started" && e["data"]["command"] == "git status --short"
    }));
    assert!(milestones.iter().any(|event| {
        event["kind"] == "execution.tool_progress"
            && event["data"]["id"] == "call-1"
            && event["data"]["name"] == "bash"
            && event["data"]["elapsed_ms"] == 2000
            && event["data"]["output_bytes"] == 128
            && event["data"]["presentation"]["group"] == "harness/call-1"
            && event["data"]["presentation"]["status"] == "running"
    }));
    assert!(
        !milestones
            .iter()
            .any(|e| e.to_string().contains("private command output"))
    );
    assert!(
        milestones
            .iter()
            .all(|e| e["kind"] != "execution.text_delta")
    );
    let cursor = feed["cursor"].as_i64().unwrap();
    store
        .record(
            "execution.text_delta",
            id(&work),
            json!({"generation":"g1","offset":6,"text":"继续"}),
        )
        .unwrap();
    let next = store
        .chat_events(Some(id(&task)), Some(cursor), None)
        .unwrap();
    assert_eq!(next["events"].as_array().unwrap().len(), 1);
    assert!(
        store
            .chat_events(Some("unrelated-root"), None, None)
            .unwrap()["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.board_task(id(&task)).unwrap()["run_id"], work["id"]);
}

#[test]
fn history_pages_do_not_lose_or_repeat_events() {
    let (store, task, run) = fixture();
    for n in 0..215 {
        store
            .record(
                "execution.text_delta",
                id(&run),
                json!({"generation":"g","offset":n,"text":"x"}),
            )
            .unwrap();
    }
    let latest = store.chat_events(Some(id(&task)), None, None).unwrap();
    assert_eq!(latest["has_more"], true);
    let boundary = latest["events"][0]["seq"].as_i64().unwrap();
    let older = store
        .chat_events(Some(id(&task)), None, Some(boundary))
        .unwrap();
    let all = older["events"]
        .as_array()
        .unwrap()
        .iter()
        .chain(latest["events"].as_array().unwrap());
    let seqs = all.map(|e| e["seq"].as_i64().unwrap()).collect::<Vec<_>>();
    assert!(seqs.windows(2).all(|p| p[0] < p[1]));
    assert_eq!(seqs.len(), 216);
    let offsets: Vec<_> = older["events"]
        .as_array()
        .unwrap()
        .iter()
        .chain(latest["events"].as_array().unwrap())
        .filter(|event| event["kind"] == "execution.text_delta")
        .map(|event| event["data"]["offset"].as_i64().unwrap())
        .collect();
    assert_eq!(offsets, (0..215).collect::<Vec<_>>());
}

#[tokio::test]
async fn stream_is_authenticated_and_resumes_from_last_event_id() {
    let (store, task, run) = fixture();
    let first = store.chat_events(None, None, None).unwrap()["cursor"]
        .as_i64()
        .unwrap();
    store
        .record(
            "execution.text_delta",
            id(&run),
            json!({"generation":"g","offset":0,"text":"实时"}),
        )
        .unwrap();
    let token = "a".repeat(64);
    let stop = ant3::CancellationToken::new();
    let app = router(App {
        store,
        token: token.clone(),
        cancellations: Default::default(),
        models: Models::default(),
    })
    .layer(axum::Extension(stop.clone()));
    let request = |auth: bool| {
        let mut r = axum::http::Request::builder()
            .uri(format!("/api/chat/stream?root_id={}&after=0", id(&task)))
            .header("Host", "127.0.0.1:3000")
            .header("Last-Event-ID", first.to_string());
        if auth {
            r = r.header("Authorization", format!("Bearer {token}"));
        }
        r.body(axum::body::Body::empty()).unwrap()
    };
    assert_eq!(
        app.clone().oneshot(request(false)).await.unwrap().status(),
        401
    );
    let response = app.oneshot(request(true)).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let mut stream = response.into_body().into_data_stream();
    use futures_util::StreamExt;
    let chunk = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = String::from_utf8(chunk.to_vec()).unwrap();
    assert!(text.contains("execution.text_delta"));
    assert!(text.contains("实时"));
    assert!(!text.contains("board.task_published"));
    stop.cancel();
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn provider_publishes_text_before_completion_and_preserves_it_on_cancellation() {
    use ant3::{CancellationToken, LiveOutput, ModelInput};
    use ant3_platform::models::Provider;
    use std::{convert::Infallible, time::Duration};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint=axum::Router::new().route("/v1/chat/completions",axum::routing::post(|axum::Json(body):axum::Json<Value>| async move {
        assert_eq!(body["stream"],true);
        let chunks=futures_util::stream::unfold(0,|n|async move {
            if n>1 {return None;}
            let text=if n==0 {"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"蚂蚁正在工作\"},\"finish_reason\":null}]}\n\n".to_string()}
            else {tokio::time::sleep(Duration::from_millis(250)).await;"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":6}}\n\ndata: [DONE]\n\n".to_string()};
            Some((Ok::<_,Infallible>(text),n+1))
        });
        ([("content-type","text/event-stream")],axum::body::Body::from_stream(chunks))
    }));
    let server = tokio::spawn(async move {
        axum::serve(listener, endpoint).await.unwrap();
    });
    let provider = Provider::new(
        Protocol::OpenaiCompatible,
        "fixture".into(),
        format!("http://{address}/v1"),
        String::new(),
    )
    .unwrap();
    for cancel_early in [false, true] {
        let live = LiveOutput::default();
        let cancel = CancellationToken::new();
        let completion = provider.complete_streamed(
            ModelInput {
                system: "test".into(),
                text: "test".into(),
                tools: vec![],
                turns: vec![],
            },
            &live,
            cancel.clone(),
        );
        tokio::pin!(completion);
        tokio::select! {
            _=&mut completion=>panic!("reply completed before the delayed terminal frame"),
            _=tokio::time::sleep(Duration::from_millis(100))=>{},
        }
        assert_eq!(live.text_so_far(), "蚂蚁正在工作");
        if cancel_early {
            cancel.cancel();
            assert_eq!(completion.await.err().unwrap().code, "cancelled");
        } else {
            let reply = completion.await.unwrap();
            assert_eq!(reply.text, "蚂蚁正在工作");
            assert_eq!(reply.usage.unwrap().input, 12);
        }
        assert_eq!(live.text_so_far(), "蚂蚁正在工作");
    }
    server.abort();
}

#[tokio::test]
#[ignore = "takes 62 seconds to cross the former HTTP total-request deadline"]
async fn active_stream_survives_sixty_seconds_and_has_room_for_a_long_result() {
    use ant3::{CancellationToken, LiveOutput, ModelInput};
    use ant3_platform::models::Provider;
    use std::{convert::Infallible, time::Duration};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = axum::Router::new().route("/v1/chat/completions", axum::routing::post(
        |axum::Json(body): axum::Json<Value>| async move {
            assert_eq!(body["max_completion_tokens"], 8192);
            let chunks = futures_util::stream::unfold(0, |n| async move {
                if n > 7 { return None; }
                let frame = if n < 7 {
                    if n > 0 { tokio::time::sleep(Duration::from_secs(10)).await; }
                    format!("data: {}\n\n", json!({"choices":[{"delta":{"content":"文".repeat(2048)}}]}))
                } else {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                };
                Some((Ok::<_, Infallible>(frame), n + 1))
            });
            ([("content-type", "text/event-stream")], axum::body::Body::from_stream(chunks))
        }
    ));
    let server = tokio::spawn(async move {
        axum::serve(listener, endpoint).await.unwrap();
    });
    let provider = Provider::new(
        Protocol::OpenaiCompatible,
        "fixture".into(),
        format!("http://{address}/v1"),
        String::new(),
    )
    .unwrap();
    let live = LiveOutput::default();
    let reply = provider
        .complete_streamed(
            ModelInput {
                system: "test".into(),
                text: "test".into(),
                tools: vec![],
                turns: vec![],
            },
            &live,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(reply.text, "文".repeat(7 * 2048));
    assert_eq!(live.text_so_far(), reply.text);
    server.abort();
}

#[tokio::test]
async fn mobile_sync_resumes_a_multi_page_conversation_and_refreshes_a_stale_cursor() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };

    let (store, task, _) = fixture();
    let token = "a".repeat(64);
    let app = router(App {
        store: store.clone(),
        token: token.clone(),
        cancellations: Default::default(),
        models: Models::default(),
    });
    let get = |path: String| {
        let app = app.clone();
        let token = token.clone();
        async move {
            let response = app
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .header("Host", "127.0.0.1:3000")
                        .header("Authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            serde_json::from_slice::<Value>(
                &to_bytes(response.into_body(), 1024 * 1024).await.unwrap(),
            )
            .unwrap()
        }
    };

    let initial = get("/api/v1/board?mobile_sync=true&task_delta=true".into()).await;
    assert!(initial["task_order"].is_null());
    assert!(initial["board"]["tasks"][0].get("trace").is_none());
    let version = initial["board_version"].as_str().unwrap();
    let cursor = initial["conversation"]["newest_seq"].as_i64().unwrap();
    assert_eq!(initial["board"]["tasks"][0]["id"], task["id"]);

    let mut sequences = Vec::new();
    for index in 0..105 {
        let entry = store
            .post_channel_message(&format!("mobile-{index}"), "新消息", None)
            .unwrap();
        sequences.push(entry["seq"].as_i64().unwrap());
    }

    let sync_path = |cursor: i64| {
        format!("/api/v1/board?mobile_sync=true&board_version={version}&after={cursor}")
    };
    let first = get(sync_path(cursor)).await;
    assert!(first["board"].is_null());
    assert_eq!(first["conversation"]["incremental"], true);
    assert_eq!(first["conversation"]["has_more"], true);
    assert_eq!(first["conversation"]["oldest_seq"], sequences[0]);
    assert_eq!(first["conversation"]["newest_seq"], sequences[99]);

    let second = get(sync_path(sequences[99])).await;
    assert_eq!(second["conversation"]["has_more"], false);
    assert_eq!(second["conversation"]["oldest_seq"], sequences[100]);
    assert_eq!(second["conversation"]["newest_seq"], sequences[104]);

    let empty = get(sync_path(sequences[104])).await;
    assert_eq!(empty["conversation"]["messages"], json!([]));

    let reset = get(sync_path(i64::MAX)).await;
    assert_eq!(reset["conversation"]["incremental"], false);
    assert_eq!(reset["conversation"]["newest_seq"], sequences[104]);

    let added = store.publish_board_task(&PublishInput {
        title: "Another task".into(),
        instructions: "Inspect".into(),
        acceptance: "Report".into(),
        verification: None,
        energy_budget: None,
    }, "mobile-added").unwrap();
    let delta = get(format!("{}&task_delta=true", sync_path(sequences[104]))).await;
    let full = get("/api/v1/board?mobile_sync=true&task_delta=true&board_version=expired".into()).await;
    assert!(full["task_order"].is_null());
    assert_eq!(delta["board_version"], full["board_version"]);
    let tasks = full["board"]["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(delta["task_order"], json!(tasks.iter().map(id).collect::<Vec<_>>()));
    assert_eq!(delta["board"]["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(delta["board"]["tasks"][0]["id"], added["id"]);

    let history = get(format!("/api/chat/history?root_id={}&after=0", id(&task))).await;
    assert_eq!(history["incremental"], true);
    assert!(!history["events"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn publishes_maximum_utf8_task_through_the_http_body_limit() {
    use ant3_platform::limits;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };

    let (store, _, _) = fixture();
    let token = "a".repeat(64);
    let app = router(App {
        store: store.clone(),
        token: token.clone(),
        cancellations: Default::default(),
        models: Models::default(),
    });
    let mut instructions = "中".repeat(limits::TASK_INSTRUCTIONS_BYTES / "中".len());
    instructions.push_str(&"x".repeat(limits::TASK_INSTRUCTIONS_BYTES - instructions.len()));
    let publish = |instructions: &str, key: &str| {
        let payload = json!({
            "title": "Long task",
            "instructions": instructions,
            "acceptance": "a".repeat(limits::TASK_ACCEPTANCE_BYTES),
        }).to_string();
        assert!(payload.len() > 128 * 1024);
        app.clone().oneshot(
            Request::post("/api/v1/board/tasks")
                .header("Host", "127.0.0.1:3000")
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .header("Idempotency-Key", key)
                .body(Body::from(payload))
                .unwrap(),
        )
    };
    let accepted = publish(&instructions, "long-task").await.unwrap();
    assert_eq!(accepted.status(), StatusCode::CREATED);
    let body = to_bytes(accepted.into_body(), limits::HTTP_JSON_BYTES).await.unwrap();
    let task: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(task["instructions"], instructions);
    instructions.push('x');
    let rejected = publish(&instructions, "too-long-task").await.unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn acp_activity_reaches_the_task_stream_before_the_agent_finishes() {
    use ant3::CancellationToken;
    use ant3_link::{AccessStore, Connector, Gateway, Routes};
    use ant3_worker::AcpExecutors;
    use futures_util::StreamExt;
    use std::{path::Path, time::Duration};

    let (store, task, _run) = fixture_with_agent(Some("fixture"));
    let task_id = id(&task);
    let root = std::env::temp_dir().join(format!("ant3-acp-stream-{}", uuid::Uuid::new_v4()));
    store.set_workspace_root(&root).unwrap();
    let workspace = root.join(format!(".tmp/task-{task_id}"));
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ant3-worker/tests/fixtures/acp.py");
    let executors = AcpExecutors::parse(&serde_json::to_vec(&json!([{
        "id": "fixture", "command": "python3", "args": [fixture_path, "stream"]
    }])).unwrap()).unwrap();
    let token = "a".repeat(64);
    let app = router(App {
        store: store.clone(),
        token: token.clone(),
        cancellations: Default::default(),
        models: Models::default(),
    });
    let local = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = local.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(local, app).await.unwrap() });
    let access = AccessStore::open(&root).unwrap();
    let gateway = Gateway::start(
        &["127.0.0.1:0".parse().unwrap()], address.port(), token.clone(),
        access.clone(), &tokio::runtime::Handle::current(),
    ).unwrap();
    let pairing = access.create_invite(
        &Routes::new([format!("http://{}", gateway.addresses()[0])]).unwrap(), "", 60,
    ).unwrap();
    let (paired, route) = Connector::pair(&pairing.url.parse().unwrap(), "iPhone fixture".into()).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let stream = async |endpoint: &str, token: &str, language: &str| {
        let response = client
            .get(format!("{endpoint}/api/chat/stream?root_id={task_id}"))
            .header("accept-language", language)
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-language"], language);
        response.bytes_stream()
    };
    let mut desktop = Box::pin(stream(&format!("http://{address}"), &token, "zh-Hans").await);
    let mut phone = Box::pin(stream(&format!("{route}{}", ant3_link::PREFIX), &paired.token, "en").await);
    let shutdown = CancellationToken::new();
    let execution = tokio::spawn(ant3_worker::worker_loop_with_acp(
        store.clone(), Models::default(), Default::default(), shutdown.clone(),
        executors,
    ));
    for (stream, title) in [(&mut desktop, "正在运行 fixture"), (&mut phone, "Running fixture")] {
        let progress = tokio::time::timeout(Duration::from_secs(5), async {
            let mut progress = String::new();
            while let Some(chunk) = stream.next().await {
                progress.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
                if progress.contains(title) && progress.contains("检查进度") && progress.contains("先检查再回答") {
                    return progress;
                }
            }
            panic!("chat stream ended before the ACP update arrived");
        }).await.unwrap();
        assert!(progress.contains("execution.text_delta") && progress.contains("execution.acp_update"));
        assert!(progress.contains("\"presentation\""));
        assert!(!progress.contains("execution.acp_result"));
    }
    assert_eq!(std::fs::read(root.join("acp-result.txt")).unwrap(),b"ready");
    std::fs::write(root.join("concurrent.txt"),"untouched").unwrap();
    std::fs::write(workspace.join("finish-fixture"), "").unwrap();
    for stream in [&mut desktop, &mut phone] {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut output = String::new();
            while let Some(chunk) = stream.next().await {
                output.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
                if output.contains("execution.text_end") && output.contains("正在完成") {
                    return;
                }
            }
            panic!("chat stream ended before the final ACP text arrived");
        }).await.unwrap();
    }
    drop(desktop);
    drop(phone);
    drop(gateway);
    server.abort();
    shutdown.cancel();
    execution.await.unwrap();
    assert_eq!(std::fs::read(root.join("acp-result.txt")).unwrap(),b"ready");
    let changes=store.workspace_changes(Some(task_id),None,None).unwrap();
    assert_eq!(changes["changes"],json!([]));
    assert_eq!(std::fs::read(root.join("concurrent.txt")).unwrap(),b"untouched");
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn language_is_scoped_to_each_request_and_preserves_the_event_payload() {
    use axum::{body::{Body, to_bytes}, http::Request};
    let (store, task, _) = fixture();
    store.seed_builtin_presets(&Protocol::Demo).unwrap();
    let work = store.claim().unwrap().unwrap();
    store.claim_board_task(id(&work), id(&task)).unwrap();
    store.record("execution.command_started", id(&work), json!({"command":"echo 运行命令"})).unwrap();
    let app = router(App {
        store, token: "test".into(), cancellations: Default::default(), models: Models::default(),
    });
    let get = async |url: &str, language: &str, token: &str| {
        let request = Request::builder().uri(url).header("host", "localhost")
            .header("authorization", format!("Bearer {token}"))
            .header("accept-language", language).body(Body::empty()).unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let history = format!("/api/chat/history?root_id={}&after=0", id(&task));
    let (en, zh) = tokio::join!(get(&history, "fr;q=0.1, en-US", "test"), get(&history, "", "test"));
    assert_eq!(en["cursor"], zh["cursor"]);
    for (page, title, label) in [(en, "Run command", "Command"), (zh, "运行命令", "命令")] {
        let event = page["events"].as_array().unwrap().iter().find(|e| e["kind"] == "execution.command_started").unwrap();
        let action = &event["data"]["presentation"];
        assert_eq!(action["title"], title);
        assert_eq!(action["sections"][0]["label"], label);
        assert_eq!(action["sections"][0]["text"], "echo 运行命令");
    }
    let status = get(&format!("/api/v1/board/tasks/{}/interaction", id(&task)), "en", "test").await;
    let summary = status["summary"].as_str().unwrap();
    assert!(summary.contains("Tool results: 0") && summary.contains("群聊任务"));
    let catalog = get("/api/v1/settings/catalog", "en", "test").await;
    assert!(catalog["presets"].as_array().unwrap().iter().any(|p| p["definition"]["purpose"] == "Queen: the colony’s base preset."));
    let error = get(&history, "es", "invalid").await;
    assert_eq!(error["error"]["code"], "authentication_required");
    assert_eq!(error["error"]["message"], "Se requiere autenticación.");
}

#[tokio::test]
async fn client_contract_matches_task_and_history_responses() {
    use axum::{body::{Body, to_bytes}, http::Request};
    use std::{env, fs, time::Duration};

    let (store, task, run) = fixture();
    let task_id = id(&task);
    let run_id = id(&run);
    let token = "a".repeat(64);
    let app = router(App {
        store: store.clone(),
        token: token.clone(),
        cancellations: Default::default(),
        models: Models::default(),
    });
    let request = |method: &'static str, path: String, payload: Option<Value>| {
        let app = app.clone();
        let token = token.clone();
        async move {
            let mut request = Request::builder()
                .method(method)
                .uri(path)
                .header("Host", "127.0.0.1:7333")
                .header("Authorization", format!("Bearer {token}"));
            let body = match payload {
                Some(payload) => {
                    request = request
                        .header("Content-Type", "application/json")
                        .header("Idempotency-Key", "chat-task");
                    Body::from(payload.to_string())
                }
                None => Body::empty(),
            };
            let response = app.oneshot(request.body(body).unwrap()).await.unwrap();
            assert!(response.status().is_success(), "{}", response.status());
            serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 1_000_000).await.unwrap())
                .unwrap()
        }
    };

    let publication = json!({
        "title": task["title"],
        "instructions": task["instructions"],
        "acceptance": task["acceptance"],
    });
    for _ in 0..2 {
        let response = request("POST", "/api/v1/board/tasks".into(), Some(publication.clone())).await;
        assert_eq!(response["id"], task_id);
    }

    let claimed = store.claim_run_lease("contract-worker", Duration::from_secs(30))
        .unwrap().unwrap();
    assert_eq!(claimed.lease.run_id, run_id);
    store.begin_run_dispatch(&claimed.lease).unwrap();
    store.claim_board_task(run_id, task_id).unwrap();

    let history_path = format!("/api/chat/history?root_id={task_id}");
    let initial = request("GET", history_path.clone(), None).await;
    let cursor = initial["cursor"].as_i64().unwrap();
    for (kind, body) in [
        ("execution.text_delta", json!({"generation":"g","text":"已经","offset":0})),
        ("execution.text_delta", json!({"generation":"g","text":"完成","offset":6})),
        ("execution.text_end", json!({"generation":"g","text":"已经完成"})),
        ("execution.model_completed", json!({"data":{"text":"已经完成"}})),
    ] {
        store.record(kind, run_id, body).unwrap();
    }
    let incremental = request("GET", format!("{history_path}&after={cursor}"), None).await;
    assert_eq!(incremental["incremental"], true);
    assert_eq!(incremental["has_more"], false);
    let rows = incremental["events"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(incremental["cursor"], rows[3]["seq"]);
    assert!(rows.windows(2).all(|pair| pair[0]["seq"].as_i64() < pair[1]["seq"].as_i64()));

    store.finish_run_lease(&claimed.lease, "completed", json!({"output":"已经完成"})).unwrap();
    store.reconcile_board().unwrap();
    let result = request("GET", format!("/api/v1/board/tasks/{task_id}"), None).await;
    assert_eq!(result["state"], "completed");
    assert_eq!(result["review_state"], "pending");
    assert_eq!(result["result"]["output"], "已经完成");

    // Stabilize generated identifiers, sequence numbers and times. Preserve
    // the API fields read by both client projections.
    let events = rows.iter().enumerate().map(|(index, event)| {
        assert_eq!(event["root_id"], task_id);
        assert_eq!(event["run_id"], run_id);
        json!({
            "seq": index + 1, "at": index + 1, "kind": event["kind"],
            "root_id": "root", "run_id": "run", "data": event["data"],
        })
    }).collect::<Vec<_>>();
    let sample = json!({
        "task": {
            "id": "root", "root_id": "root", "run_id": "run", "title": result["title"],
            "instructions": result["instructions"], "state": result["state"],
            "review_state": result["review_state"], "result": result["result"],
            "created_at": 1, "finished_at": 9,
        },
        "history": {
            "events": events, "cursor": rows.len(), "has_more": incremental["has_more"],
            "incremental": incremental["incremental"],
        },
        "expected": {"status":"待验收", "text":"已经完成", "first_sequence":1, "cursor":4},
    });
    if let Some(path) = env::var_os("ANT3_GENERATE_CLIENT_CONTRACT") {
        fs::write(path, format!("{}\n", serde_json::to_string_pretty(&sample).unwrap())).unwrap();
    }
    if let Some(path) = env::var_os("ANT3_CHECK_CLIENT_CONTRACT") {
        let fixture: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(sample, fixture, "shared/runtime-contract.json has drifted from runtime HTTP");
    }
}
