use ant3::{CancellationToken, LiveOutput, Model, ModelInput, ModelReply};
use ant3_platform::{
    board::PublishInput,
    domain::*,
    models::{Models, Provider},
    routing::Router,
    store::Store,
};

use ant3_server::api::{App, router};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

struct Classifier {
    calls: Arc<AtomicUsize>,
    invalid: bool,
}
struct ContextClassifier;
#[async_trait::async_trait]
impl Model for ContextClassifier {
    async fn complete(
        &self,
        input: ModelInput,
        _: &LiveOutput,
        _: CancellationToken,
    ) -> ant3::Result<ModelReply> {
        let body: Value = serde_json::from_str(&input.text).unwrap();
        assert_eq!(
            body["task"]["shared_context"][0]["instructions"],
            "Original source material lives here"
        );
        Ok(ModelReply{text:json!({"preset_name":"writer","preset_version":"1","reason":"shared source material is available"}).to_string(),calls:vec![],usage:None,continuation:Value::Null,reasoning:None})
    }
}
#[async_trait::async_trait]
impl Model for Classifier {
    async fn complete(
        &self,
        input: ModelInput,
        _: &LiveOutput,
        _: CancellationToken,
    ) -> ant3::Result<ModelReply> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let data: Value = serde_json::from_str(&input.text).unwrap();
        let name = if self.invalid {
            "invented"
        } else if data["task"]["title"] == "review" {
            "reviewer"
        } else {
            "writer"
        };
        Ok(ModelReply {
            text:
                json!({"preset_name":name,"preset_version":"1","reason":"matches task capability"})
                    .to_string(),
            calls: vec![],
            usage: None,
            continuation: Value::Null,
            reasoning: None,
        })
    }
}
fn input(title: &str) -> PublishInput {
    PublishInput {
        title: title.into(),
        instructions: "Analyze supplied text".into(),
        acceptance: "Show evidence".into(),
        verification: None,
        energy_budget: None,
    }
}
fn setup() -> (Store, Models) {
    let store = Store::memory().unwrap();
    for name in ["writer", "reviewer"] {
        store
            .publish(Preset {
                name: name.into(),
                version: "1".into(),
                purpose: name.into(),
                objective: "Analyze supplied evidence".into(),
                instructions: "Work on the claimed task".into(),
                protocol: Protocol::OpenaiCompatible,
                plugin: None,
            })
            .unwrap();
    }
    let models = Models {
        compatible: Some(Arc::new(
            Provider::new(
                Protocol::OpenaiCompatible,
                "test-worker".into(),
                "http://127.0.0.1:1/v1".into(),
                String::new(),
            )
            .unwrap(),
        )),
        ..Default::default()
    };
    (store, models)
}
#[test]
fn clarified_weather_lookup_transfers_once_and_preserves_the_answer() {
    use ant3_platform::{presets::Configuration, scheduling::interaction::TaskInput};
    let (store, models) = setup();
    store.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
    store.set_workspace_root(std::env::temp_dir().as_path()).unwrap();
    let (name, version) = AntKind::Queen.preset();
    store.update_preset_configuration(name,version,Configuration {
        tools:Some(vec![]), ..Default::default()
    }).unwrap();
    let mut request = input("Clarify city");
    request.instructions = "Ask which city, then check the weather".into();
    let task = store.publish_board_task(&request,"weather").unwrap();
    let id = task["id"].as_str().unwrap();
    store.provision_board_task(id,name,version,"test").unwrap();
    let queen = store.claim().unwrap().unwrap();
    let run = queen["id"].as_str().unwrap();
    let agent = queen["instance_id"].as_str().unwrap();
    store.claim_board_task(run,id).unwrap();
    store.finish(run,agent,"completed",json!({"question":{"prompt":"Which city?","choices":[]}})).unwrap();
    let question = store.board_task(id).unwrap()["questions"][0]["id"].as_str().unwrap().to_owned();
    store.post_task_input(id,&TaskInput {text:"上海".into(),run_id:None,question_id:Some(question)},"answer").unwrap();
    assert_eq!(store.claim().unwrap().unwrap()["user_answered"],true);
    assert!(!store.transfer_answered_lookup(run,&Models::default()).unwrap());
    assert!(store.transfer_answered_lookup(run,&models).unwrap());
    assert!(!store.transfer_answered_lookup(run,&models).unwrap());
    store.finish(run,agent,"completed",json!({"transferred":true})).unwrap();
    store.reconcile_board().unwrap();
    let worker = store.claim().unwrap().unwrap();
    assert_eq!(worker["snapshot"]["ant_kind"],"worker");
    store.claim_board_task(worker["id"].as_str().unwrap(),id).unwrap();
    let prompt = store.execution_prompt(&store.board_task(id).unwrap()).unwrap();
    for part in ["Which city?", "上海", "check the weather"] {
        assert!(prompt.contains(part),"{prompt}");
    }
    assert!(store.claim().unwrap().is_none());
}

#[test]
fn unconfigured_models_have_no_demo_fallback() {
    let router = Router::from_env(&Models::default()).unwrap();
    assert_eq!(router.describe()["mode"], "unconfigured");
    assert!(
        Models::default()
            .describe()
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["protocol"] != "demo")
    );
}
#[test]
fn classifier_catalog_includes_injected_board_capabilities_and_preset_constraints() {
    let (store, models) = setup();
    let router = Router::with_model(Arc::new(Classifier {
        calls: Default::default(),
        invalid: false,
    }));
    for preset in router.catalog(&store, &models).unwrap() {
        assert_eq!(preset["instructions"], "Work on the claimed task");
        let names = preset["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert!(!names.contains(&"platform.board.claim"));
        assert!(names.contains(&"platform.board.split"));
        assert!(names.contains(&"platform.board.result"));
        assert!(!names.contains(&"text.inspect"));
    }
}
#[tokio::test]
async fn builtin_roles_filter_tools_and_leave_work_pending_until_model_is_configured() {
    let (store, models) = setup();
    store
        .seed_builtin_presets(&Protocol::OpenaiCompatible)
        .unwrap();
    store
        .set_workspace_root(std::env::temp_dir().as_path())
        .unwrap();
    let router = Router::with_model(Arc::new(Classifier {
        calls: Default::default(),
        invalid: false,
    }));
    let catalog = router.catalog(&store, &models).unwrap();
    let queen = catalog.iter().find(|p| p["ant_kind"] == "queen").unwrap();
    let tools = queen["capabilities"].as_array().unwrap();
    for required in ["bash","exec_command","write_stdin","find","grep","apply_patch","web_fetch","web_search"] {
        assert!(tools.iter().any(|tool| tool["name"] == required), "{required}");
    }
    assert!(tools.iter().any(|tool| tool["name"] == "platform.workspace.publish"));
    assert!(
        tools
            .iter()
            .all(|tool| AntKind::queen_tool(tool["name"].as_str().unwrap()))
    );
    let soldier = catalog.iter().find(|p| p["ant_kind"] == "soldier").unwrap();
    let worker = catalog.iter().find(|p| p["ant_kind"] == "worker").unwrap();
    assert_eq!(soldier["capabilities"], worker["capabilities"]);
    assert!(soldier["capabilities"].as_array().unwrap().iter().all(|tool|
        !tool["name"].as_str().unwrap().starts_with("platform.board.audit.")));

    let models = Models::default();
    let router = Router::from_env(&models).unwrap();
    let task = store
        .publish_board_task(&input("ordinary work"), "ordinary-work")
        .unwrap();
    router
        .route_pending(&store, &models, CancellationToken::new())
        .await
        .unwrap();
    let task = store.board_task(task["id"].as_str().unwrap()).unwrap();
    assert!(task["preset_name"].is_null());
    assert!(task["run_id"].is_null());
    assert_eq!(task["state"], "pending");
    assert_eq!(
        store.board_routing_status().unwrap()[0]["error"],
        if ant3_worker::test_model_enabled() {
            "board_no_eligible_preset"
        } else {
            "model_not_configured"
        }
    );
}

#[tokio::test]
async fn worker_uses_saved_execution_model_without_classifying_after_reopen() {
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("ant3-router-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let db = dir.join("ant3.db");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let store = Store::open(&db).unwrap();
    store
        .save_model_provider(
            Protocol::OpenaiCompatible,
            "saved-model".into(),
            base_url,
            None,
        )
        .unwrap();
    store.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
    store
        .publish_board_task(&input("resume routing"), "resume-routing")
        .unwrap();
    drop(store);

    let store = Store::open(&db).unwrap();
    let stop = CancellationToken::new();
    let worker = tokio::spawn(ant3_worker::worker_loop(
        store.clone(),
        Models::default(),
        Default::default(),
        stop.clone(),
    ));
    let request = tokio::time::timeout(Duration::from_secs(3), listener.accept()).await;
    stop.cancel();
    worker.await.unwrap();
    let routing = store.board_routing_status().unwrap();
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(routing[0]["model"]["mode"], "direct");
    assert_eq!(routing[0]["model"]["preset_name"], "worker-ant");
    assert!(request.is_ok_and(|connection| connection.is_ok()));
}

#[tokio::test]
async fn configured_work_ant_starts_once_without_a_classifier() {
    let (store, models) = setup();
    store.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let router = Router::with_model(Arc::new(Classifier { calls: calls.clone(), invalid: true }));
    assert_eq!(store.settings().unwrap()["default_work_ant"], "worker-ant");
    for invalid in ["default-ant", "unknown"] {
        assert!(store.update_settings(json!({"default_work_ant":invalid})).is_err());
    }
    for (index, (ant, enabled)) in [
        ("worker-ant", true), ("queen-ant", true), ("worker-ant", false),
        ("soldier-ant", true), ("soldier-ant", false),
    ].into_iter().enumerate() {
        store.update_settings(json!({"default_work_ant":ant, "collaboration":enabled})).unwrap();
        if ant == "soldier-ant" {
            store.transaction(|tx| {
                tx.execute("UPDATE presets SET retired=1 WHERE name='worker-ant'", [])?;
                Ok(())
            }).unwrap();
        }
        let task = store.publish_board_task(&input("start immediately"), &format!("direct-{index}")).unwrap();
        router.dispatch_roots(&store, &models).unwrap();
        router.route_pending(&store, &models, CancellationToken::new()).await.unwrap();
        let task = store.board_task(task["id"].as_str().unwrap()).unwrap();
        assert_eq!(task["preset_name"], ant);
        assert_eq!(task["collaboration"], enabled);
        assert_eq!(store.list("instances").unwrap().len(), index + 1);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn workspace_commands_respect_role_permissions_and_preset_selection() {
    use ant3_platform::presets::Configuration;
    use ant3_platform::domain::permissions::{ApprovalMode, ExecutionPermissions};
    let all = Configuration::default();
    let files = Configuration { tools:Some(vec!["read".into(),"edit".into()]), ..Default::default() };
    for name in ["bash","exec_command","write_stdin"] {
        for kind in AntKind::ALL.map(Some) {
            assert!(all.allows_tool(kind,Default::default(),name));
            assert!(!files.allows_tool(kind,Default::default(),name));
            assert!(!all.allows_tool(kind,ExecutionPermissions { shell:false, ..Default::default() },name));
            assert!(!all.allows_tool(kind,ExecutionPermissions { workspace_write:false, ..Default::default() },name));
        }
        for mode in [ApprovalMode::Ask,ApprovalMode::AcceptEdits,ApprovalMode::Auto,ApprovalMode::FullAccess] {
            assert_eq!(mode.asks_for(name),mode != ApprovalMode::FullAccess);
        }
    }
    assert!(!AntKind::queen_tool("platform.board.split"));
}

#[test]
fn old_queen_gets_new_guidance_without_overwriting_custom_instructions() {
    let (store, _) = setup();
    store.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
    let (name, version) = AntKind::Queen.preset();
    store.transaction(|tx| {
        tx.execute("UPDATE presets SET body=json_set(body,'$.instructions',?1,'$.objective',?2) WHERE name=?3",
            ["Read, write or edit text within your own workspace. Keep work within the supplied scope and report the result.",
             "使用实例工作区的基础读写能力完成简单请求。",name])?;
        Ok(())
    }).unwrap();
    for custom in [false,true] {
        if custom {
            store.update_preset_configuration(name,version,ant3_platform::presets::Configuration {
                instructions:Some("Use only project documents".into()), ..Default::default()
            }).unwrap();
        }
        let task = store.publish_board_task(&input("check"), if custom {"custom"} else {"original"}).unwrap();
        store.provision_board_task(task["id"].as_str().unwrap(),name,version,"test").unwrap();
        let run = store.claim().unwrap().unwrap();
        let instructions = run["snapshot"]["instructions"].as_str().unwrap();
        if custom {
            assert_eq!(instructions,"Use only project documents");
        } else {
            assert!(instructions.contains("Choose the permitted tools"));
        }
    }
}

#[test]
fn queen_rename_preserves_configuration_and_historical_identity() {
    let store = Store::memory().unwrap();
    store.transaction(|tx| {
        tx.execute_batch(r#"
            INSERT INTO presets(name,version,body,created_at)
            VALUES ('default-ant','2.0.0','{"name":"default-ant","version":"2.0.0"}',1);
            INSERT INTO settings(key,value,updated_at)
            VALUES ('preset-configuration:default-ant@2.0.0','{"skills":["writing"]}',1);
        "#)?;
        Ok(())
    }).unwrap();
    for _ in 0..2 {
        store.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
    }
    let presets = store.list("presets").unwrap();
    assert_eq!(presets.len(), 3);
    let queen = presets.iter().find(|row| row["name"] == "queen-ant").unwrap();
    assert_eq!(queen["definition"]["name"], "queen-ant");
    assert_eq!(queen["configuration"]["skills"][0], "writing");
    assert_eq!(AntKind::from_preset("default-ant", "2.0.0"), Some(AntKind::Queen));
    assert_eq!(AntKind::from_preset("default-ant", "1.0.0"), None);
}

#[tokio::test]
async fn classifier_selects_different_presets_but_does_not_claim() {
    let (store, models) = setup();
    let a = store.publish_board_task(&input("write"), "write").unwrap();
    let b = store
        .publish_board_task(&input("review"), "review")
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let classifier = Router::with_model(Arc::new(Classifier {
        calls: calls.clone(),
        invalid: false,
    }));
    let cancel = CancellationToken::new();
    let (one, two) = tokio::join!(
        classifier.route_pending(&store, &models, cancel.clone()),
        classifier.route_pending(&store, &models, cancel)
    );
    one.unwrap();
    two.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let a = store.board_task(a["id"].as_str().unwrap()).unwrap();
    let b = store.board_task(b["id"].as_str().unwrap()).unwrap();
    assert_eq!(a["preset_name"], "writer");
    assert_eq!(b["preset_name"], "reviewer");
    assert_eq!(a["state"], "pending");
    assert!(a["instance_id"].is_null());
    assert_eq!(store.list("instances").unwrap().len(), 2);
}
#[tokio::test]
async fn child_routing_sees_the_same_ancestor_material_as_workers() {
    let (store, models) = setup();
    let mut root_input = input("root");
    root_input.instructions = "Original source material lives here".into();
    let root = store.publish_board_task(&root_input, "root").unwrap();
    let root_id = root["id"].as_str().unwrap();
    store
        .provision_board_task(root_id, "writer", "1", "initial work")
        .unwrap();
    let run = store.claim().unwrap().unwrap();
    let run_id = run["id"].as_str().unwrap();
    store.claim_board_task(run_id, root_id).unwrap();
    store
        .split_board_task(
            run_id,
            &ant3_platform::board::SplitInput {
                tasks: vec![input("analyze the source above")],
            },
            "split",
        )
        .unwrap();
    store
        .finish(
            run_id,
            run["instance_id"].as_str().unwrap(),
            "completed",
            json!({"output":"split"}),
        )
        .unwrap();
    store.reconcile_board().unwrap();
    Router::with_model(Arc::new(ContextClassifier))
        .route_pending(&store, &models, CancellationToken::new())
        .await
        .unwrap();
    assert!(store.board_pending().unwrap().is_empty());
    assert_eq!(
        store.board_snapshot().unwrap()["agents"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
#[tokio::test]
async fn linked_reply_selects_the_original_child_and_replays_once() {
    use axum::{body::Body, http::Request};
    let (store, models) = setup();
    let root = store.publish_board_task(&input("root"), "root").unwrap();
    let root_id = root["id"].as_str().unwrap();
    let start = |task: &str, name: &str| {
        store
            .provision_board_task(task, name, "1", "fixture")
            .unwrap();
        let run = store.claim().unwrap().unwrap();
        store
            .claim_board_task(run["id"].as_str().unwrap(), task)
            .unwrap();
        run
    };
    let finish = |run: &Value, output: &str| {
        store
            .finish(
                run["id"].as_str().unwrap(),
                run["instance_id"].as_str().unwrap(),
                "completed",
                json!({"output": output}),
            )
            .unwrap();
        store.reconcile_board().unwrap();
    };
    let splitter = start(root_id, "writer");
    let split = store
        .split_board_task(
            splitter["id"].as_str().unwrap(),
            &ant3_platform::board::SplitInput {
                tasks: vec![input("inspect")],
            },
            "split",
        )
        .unwrap();
    finish(&splitter, "split");
    let child = start(split["task_ids"][0].as_str().unwrap(), "reviewer");
    finish(&child, "child evidence");
    finish(&start(root_id, "writer"), "final summary");

    let app = router(App {
        store: store.clone(),
        token: "test-token".into(),
        cancellations: Default::default(),
        models,
    });
    let post = |key: &str, instance: &Value| {
        let body = json!({
            "instructions": format!("[原任务时间线](ant3-task:{root_id})\n\nExplain the details"),
            "acceptance": "Show evidence", "reply_to_instance_id": instance,
        });
        app.clone().oneshot(
            Request::post("/api/v1/board/tasks")
                .header("Host", "localhost")
                .header("Authorization", "Bearer test-token")
                .header("Idempotency-Key", key)
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    assert_eq!(
        post("invalid", &json!("0".repeat(32)))
            .await
            .unwrap()
            .status(),
        400
    );
    for _ in 0..2 {
        let response = post("reply", &child["instance_id"]).await.unwrap();
        assert_eq!(response.status(), 201);
        let bytes = axum::body::to_bytes(response.into_body(), 100_000)
            .await
            .unwrap();
        let task: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(task["preset_name"], "reviewer");
        let context = store
            .board_conversation_context(task["id"].as_str().unwrap())
            .unwrap();
        let prompt = context.prompt(48_000);
        let snapshot: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
        let target = &snapshot["referenced_task"]["reply_to"];
        assert_eq!(target["instance_id"], child["instance_id"]);
        assert_eq!(target["reply"], "child evidence");
    }
    assert_eq!(
        post("reply", &splitter["instance_id"])
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(store.board_snapshot().unwrap()["roots_total"], 2);
    assert!(store.claim().unwrap().is_some());
    assert!(store.claim().unwrap().is_none());
    let body = json!({"continue_task_id": root_id, "instructions": "Explain this again",
                      "acceptance": "Show evidence"});
    for _ in 0..2 {
        let response = app.clone().oneshot(
            Request::post("/api/v1/board/tasks")
                .header("Host", "localhost")
                .header("Authorization", "Bearer test-token")
                .header("Idempotency-Key", "continue")
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string())).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), 201);
        let bytes = axum::body::to_bytes(response.into_body(), 100_000).await.unwrap();
        let task: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(task["id"], root_id);
        assert_eq!(task["instructions"], "Explain this again");
        assert_eq!(task["state"], "pending");
    }
    assert_eq!(store.board_snapshot().unwrap()["roots_total"], 2);
}

#[tokio::test]
async fn invalid_decision_keeps_work_pending_and_backs_off() {
    let (store, models) = setup();
    let task = store.publish_board_task(&input("write"), "write").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let classifier = Router::with_model(Arc::new(Classifier {
        calls: calls.clone(),
        invalid: true,
    }));
    for _ in 0..2 {
        classifier
            .route_pending(&store, &models, CancellationToken::new())
            .await
            .unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(store.list("instances").unwrap().is_empty());
    assert_eq!(
        store.board_task(task["id"].as_str().unwrap()).unwrap()["state"],
        "pending"
    );
    assert_eq!(
        store.board_routing_status().unwrap()[0]["error"],
        "routing_selection_not_allowed"
    );
}
#[tokio::test]
async fn unavailable_worker_model_is_never_selected() {
    let (store, _) = setup();
    store.publish_board_task(&input("write"), "write").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let classifier = Router::with_model(Arc::new(Classifier {
        calls: calls.clone(),
        invalid: false,
    }));
    classifier
        .route_pending(&store, &Models::default(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(store.list("instances").unwrap().is_empty());
    assert_eq!(
        store.board_routing_status().unwrap()[0]["error"],
        "board_no_eligible_preset"
    );
}
#[tokio::test]
async fn shutdown_and_cancelled_tasks_never_start_agents() {
    let (store, models) = setup();
    let task = store.publish_board_task(&input("write"), "write").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let classifier = Router::with_model(Arc::new(Classifier {
        calls: calls.clone(),
        invalid: false,
    }));
    let cancel = CancellationToken::new();
    cancel.cancel();
    classifier
        .route_pending(&store, &models, cancel)
        .await
        .unwrap();
    store
        .cancel_board_task(task["id"].as_str().unwrap())
        .unwrap();
    classifier
        .route_pending(&store, &models, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(store.list("instances").unwrap().is_empty());
}
#[tokio::test]
async fn a_new_worker_starts_with_ownership_and_the_frozen_main_conversation() {
    use axum::{Json, body::Body, http::Request, routing::post};
    use std::time::Duration;

    let (store, _) = setup();
    store
        .update_settings(json!({"collaboration":true}))
        .unwrap();
    let model_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model_url = format!("http://{}/v1", model_listener.local_addr().unwrap());
    let (observed, mut prompts) = tokio::sync::mpsc::unbounded_channel();
    let model_app = axum::Router::new().route("/v1/chat/completions", post(move |Json(request): Json<Value>| {
        let observed = observed.clone();
        async move {
            assert!(request["tools"].as_array().unwrap().iter().all(|tool| {
                !tool["function"]["name"].as_str().unwrap_or_default().starts_with("ant3_platform_board_claim_")
            }));
            let messages = request["messages"].to_string();
            let answer = if messages.contains("按刚才结果继续") {
                "继续检查 TestService 的网络，保留先别重启的限制。"
            } else {
                "TestService 的进程仍存活，已经排除进程退出。"
            };
            observed.send(messages).unwrap();
            let chunk = json!({"choices":[{"index":0,"delta":{"content":answer},"finish_reason":"stop"}]});
            ([("content-type", "text/event-stream")], format!("data: {chunk}\n\ndata: [DONE]\n\n"))
        }
    }));
    let model = tokio::spawn(async move { axum::serve(model_listener, model_app).await.unwrap() });
    let models = Models {
        compatible: Some(Arc::new(
            Provider::new(
                Protocol::OpenaiCompatible,
                "fixture".into(),
                model_url,
                String::new(),
            )
            .unwrap(),
        )),
        ..Default::default()
    };
    let app = router(App {
        store: store.clone(),
        token: "test-token".into(),
        cancellations: Default::default(),
        models: models.clone(),
    });
    let publish = |key: &'static str, instructions: String| {
        let app = app.clone();
        async move {
            let mut task = input("write");
            task.instructions = instructions;
            let response = app
                .oneshot(
                    Request::post("/api/v1/board/tasks")
                        .header("Host", "localhost")
                        .header("Authorization", "Bearer test-token")
                        .header("Idempotency-Key", key)
                        .header("Content-Type", "application/json")
                        .body(Body::from(serde_json::to_vec(&task).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), 201);
            let body = axum::body::to_bytes(response.into_body(), 100_000)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            body["id"].as_str().unwrap().to_owned()
        }
    };
    let first = publish("mac-first", "检查 TestService 的超时，先别重启。".into()).await;
    let run = |task: String| {
        let store = store.clone();
        let models = models.clone();
        async move {
            store
                .provision_board_task(&task, "writer", "1", "fixture")
                .unwrap();
            let stop = CancellationToken::new();
            let worker = tokio::spawn(ant3_worker::worker_loop_with_router(
                store.clone(),
                models,
                Default::default(),
                stop.clone(),
                Router::for_tests(),
            ));
            let outcome = tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let result = store.board_task(&task).unwrap();
                    if ["completed", "failed", "blocked"]
                        .contains(&result["state"].as_str().unwrap())
                    {
                        break result;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            })
            .await;
            stop.cancel();
            worker.await.unwrap();
            let outcome = outcome.unwrap();
            assert_eq!(outcome["state"], "completed", "{outcome}");
            let events = store.events(0).unwrap();
            let claimed = events
                .iter()
                .find(|event| event["kind"] == "board.task_claimed" && event["subject"] == task)
                .unwrap();
            let model_calls: Vec<_> = events
                .iter()
                .filter(|event| {
                    event["kind"] == "execution.model_started"
                        && event["subject"] == outcome["run_id"]
                })
                .collect();
            assert_eq!(model_calls.len(), 1);
            assert!(claimed["seq"].as_i64().unwrap() < model_calls[0]["seq"].as_i64().unwrap());
            outcome
        }
    };
    let first_result = run(first.clone()).await;
    assert!(!prompts.recv().await.unwrap().contains("recent_turns"));
    assert!(
        first_result["result"]["output"]
            .as_str()
            .unwrap()
            .contains("已经排除进程退出")
    );

    let second = publish("iphone-next", "按刚才结果继续".into()).await;
    let frozen = store
        .board_conversation_context(&second)
        .unwrap()
        .prompt(48_000);
    store
        .transaction(|tx| {
            tx.execute(
                "UPDATE board_tasks SET result=? WHERE id=?",
                rusqlite::params![json!({"output":"后来修改的结论"}).to_string(), &first],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        publish("iphone-next", "按刚才结果继续".into()).await,
        second
    );
    assert_eq!(
        store
            .board_conversation_context(&second)
            .unwrap()
            .prompt(48_000),
        frozen
    );
    let second_result = run(second).await;
    let sent = prompts.recv().await.unwrap();
    assert_ne!(second_result["instance_id"], first_result["instance_id"]);
    assert!(
        sent.contains("TestService")
            && sent.contains("先别重启")
            && sent.contains("已经排除进程退出")
    );
    assert!(!sent.contains("后来修改的结论"));

    let quoted = publish(
        "iphone-reply",
        format!("[原任务时间线](ant3-task:{first})\n\n补充一个问题"),
    )
    .await;
    let snapshot = store
        .board_conversation_context(&quoted)
        .unwrap()
        .prompt(48_000);
    let snapshot: Value = serde_json::from_str(snapshot.lines().last().unwrap()).unwrap();
    assert_eq!(snapshot["referenced_task"]["task_id"], first);
    assert_eq!(snapshot["referenced_task"]["reply"], "后来修改的结论");
    assert_ne!(snapshot["recent_turns"][0]["task_id"], first);
    model.abort();
}

#[tokio::test]
async fn published_titles_are_shared_by_task_detail_board_and_mobile_sync() {
    use axum::{Json, body::Body, http::Request, routing::post};
    use std::time::Duration;

    let (store, _) = setup();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed = attempts.clone();
    let model_can_reply = Arc::new(tokio::sync::Semaphore::new(0));
    let gate = model_can_reply.clone();
    let model = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |Json(input): Json<Value>| {
            observed.fetch_add(1, Ordering::SeqCst);
            let gate = gate.clone();
            async move {
                assert!(input["messages"].to_string().contains("检查同步"));
                gate.acquire().await.unwrap().forget();
                Json(json!({"choices": [{"finish_reason": "stop", "message": {"content": "排查同步失败"}}]}))
            }
        }),
    );
    let model = tokio::spawn(async move { axum::serve(listener, model).await.unwrap() });
    let models = Models {
        compatible: Some(Arc::new(
            Provider::new(
                Protocol::OpenaiCompatible,
                "fixture".into(),
                base,
                String::new(),
            )
            .unwrap(),
        )),
        ..Default::default()
    };
    let stop_titles = CancellationToken::new();
    let titles = tokio::spawn(ant3_worker::generate_board_titles(
        store.clone(),
        models.clone(),
        stop_titles.clone(),
    ));
    let app = router(App {
        store: store.clone(),
        token: "test-token".into(),
        cancellations: Default::default(),
        models,
    });
    let instructions = "请帮我检查同步失败的原因。具体日志见下文，记得给出验证步骤。";
    let body = json!({"instructions": instructions, "acceptance": "提供复核步骤"});
    let request = |method: &str, path: &str, body: Body| {
        Request::builder()
            .method(method)
            .uri(path)
            .header("Host", "localhost")
            .header("Authorization", "Bearer test-token")
            .header("Idempotency-Key", "auto-title")
            .header("Content-Type", "application/json")
            .body(body)
            .unwrap()
    };
    let send = |request: Request<Body>| {
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            assert!(response.status().is_success(), "{}", response.status());
            let bytes = axum::body::to_bytes(response.into_body(), 200_000)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let publish = || request("POST", "/api/v1/board/tasks", Body::from(body.to_string()));
    let created = tokio::time::timeout(Duration::from_secs(1), send(publish()))
        .await.unwrap();
    assert_eq!(created["title"], "检查同步失败的原因");
    assert_eq!(created["instructions"], instructions);
    assert_eq!(send(publish()).await, created);
    let id = created["id"].as_str().unwrap();
    model_can_reply.add_permits(1);
    tokio::time::timeout(Duration::from_secs(2), async {
        while store.board_task(id).unwrap()["title"] != "排查同步失败" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(send(publish()).await, created);
    let detail = send(request(
        "GET",
        &format!("/api/v1/board/tasks/{id}"),
        Body::empty(),
    ))
    .await;
    let board = send(request(
        "GET",
        "/api/v1/board?mobile_sync=true",
        Body::empty(),
    ))
    .await;
    assert_eq!(detail["title"], "排查同步失败");
    assert_eq!(board["board"]["tasks"][0]["title"], detail["title"]);
    assert_eq!(board["conversation"]["tasks"][0]["title"], detail["title"]);
    let activity = store.chat_activity(Some(id), None, None, true).unwrap();
    assert!(activity["events"].as_array().unwrap().iter().any(|event|
        event["kind"] == "board.task_title_updated"));
    assert!(store.next_board_title().unwrap().is_none());
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    stop_titles.cancel();
    titles.await.unwrap();
    model.abort();
}

#[tokio::test]
async fn paired_upload_preserves_binary_attachments_through_worker_staging() {
    use ant3_link::{AccessStore, Connector, Gateway, Routes};
    use std::net::SocketAddr;

    let (store, models) = setup();
    let dir = std::env::temp_dir().join(format!("ant3-task-upload-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    store.set_workspace_root(&dir.join("workspaces")).unwrap();
    let upstream_token = "b".repeat(64);
    let app = router(App {
        store: store.clone(),
        token: upstream_token.clone(),
        cancellations: Default::default(),
        models,
    });
    let listen: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let upstream = tokio::net::TcpListener::bind(listen).await.unwrap();
    let port = upstream.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(upstream, app).await.unwrap() });
    let access = AccessStore::open(&dir).unwrap();
    let gateway = Gateway::start(
        &[listen],
        port,
        upstream_token.clone(),
        access.clone(),
        &tokio::runtime::Handle::current(),
    )
    .unwrap();
    let origin = format!("http://{}", gateway.addresses()[0]);
    let invite = access
        .create_invite(&Routes::new([&origin]).unwrap(), "", 1800)
        .unwrap();
    let (pair, _) = Connector::pair(&invite.url.parse().unwrap(), "attachment test".into())
        .await
        .unwrap();
    let task = serde_json::to_string(&input("write")).unwrap();
    let files = [
        ("资料.pdf", "application/pdf", vec![0, 255, 1]),
        ("image.png", "image/png", vec![1, 0, 2]),
        ("clip.mov", "video/quicktime", vec![128; 256 * 1024]),
        ("voice.wav", "audio/wav", vec![3, 0, 4]),
    ];
    let mut body =
        format!("--attachment-test\r\nContent-Disposition: form-data; name=\"task\"\r\n\r\n{task}")
            .into_bytes();
    for (name, media_type, bytes) in &files {
        body.extend_from_slice(format!(
            "\r\n--attachment-test\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"{name}\"\r\nContent-Type: {media_type}\r\n\r\n",
        ).as_bytes());
        body.extend_from_slice(bytes);
    }
    body.extend_from_slice(b"\r\n--attachment-test--\r\n");
    let client = reqwest::Client::new();
    let mut desktop_task = input("write");
    desktop_task.instructions = "Mac 工作坊约束：检查期间保持服务运行。".into();
    let desktop = client
        .post(format!("http://127.0.0.1:{port}/api/v1/board/tasks"))
        .bearer_auth(&upstream_token)
        .header("Idempotency-Key", "desktop-first")
        .json(&desktop_task)
        .send()
        .await
        .unwrap();
    assert_eq!(desktop.status(), 201);
    let url = format!("{origin}/ant3-share/api/v1/board/tasks/with-attachments");
    let post = |token: &str, body: Vec<u8>| {
        client
            .post(&url)
            .bearer_auth(token)
            .header("Idempotency-Key", "attachment-test")
            .header(
                "Content-Type",
                "multipart/form-data; boundary=attachment-test",
            )
            .body(body)
    };
    assert_eq!(
        post("invalid", body.clone()).send().await.unwrap().status(),
        401
    );
    let first = post(&pair.token, body.clone()).send().await.unwrap();
    let status = first.status();
    let created: Value = first.json().await.unwrap();
    assert_eq!(status, 201, "{created}");
    assert_eq!(
        created["attachments"].as_array().unwrap().len(),
        files.len()
    );
    let replay: Value = post(&pair.token, body.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay["id"], created["id"]);
    let byte = body.iter().position(|&byte| byte == 255).unwrap();
    body[byte] = 254;
    assert_eq!(post(&pair.token, body).send().await.unwrap().status(), 409);

    let task = created["id"].as_str().unwrap();
    let context = store.board_conversation_context(task).unwrap();
    assert!(context.prompt(4000).contains("检查期间保持服务运行"));
    let provisioned = store
        .provision_board_task(task, "writer", "1", "upload test")
        .unwrap();
    let run = provisioned["run_id"].as_str().unwrap();
    let work = store.claim().unwrap().unwrap();
    assert_eq!(work["id"],run);
    store.claim_board_task(run,task).unwrap();
    let workspace = dir.join("workspaces");
    let prompt = ant3_worker::workspaces::prepare_board_attachments(&store, run).unwrap();
    assert_eq!(ant3_worker::workspaces::prepare_board_attachments(&store, run).unwrap(), prompt);
    let paths: Vec<String> = prompt
        .lines()
        .filter_map(|line| {
            let (path, _) = line.strip_prefix("- ")?.rsplit_once(" (")?;
            serde_json::from_str(path).ok()
        })
        .collect();
    assert_eq!(paths.len(), files.len());
    assert!(paths.iter().all(|p|p.starts_with(&format!(".tmp/task-{task}/"))));
    assert!(!workspace.join(".ant3").exists());
    for (position, (name, media_type, bytes)) in files.iter().enumerate() {
        assert_eq!(created["attachments"][position]["name"], *name);
        assert_eq!(created["attachments"][position]["media_type"], *media_type);
        assert_eq!(
            std::fs::read(workspace.join(&paths[position])).unwrap(),
            *bytes
        );
        let url = format!("{origin}/ant3-share/api/v1/board/tasks/{task}?attachment={position}");
        let fetched = client
            .get(&url)
            .bearer_auth(&pair.token)
            .send()
            .await
            .unwrap();
        assert_eq!(fetched.status(), 200);
        assert_eq!(fetched.bytes().await.unwrap().as_ref(), *bytes);
    }
    drop(gateway);
    server.abort();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn board_api_auth_admission_idempotency_and_cancel() {
    let store = Store::memory().unwrap();
    let app = router(App {
        store: store.clone(),
        token: "test-token".into(),
        cancellations: Default::default(),
        models: Models::default(),
    });
    let request = |auth: bool, body: Value| {
        let mut r = axum::http::Request::builder()
            .method("POST")
            .uri("/api/v1/board/tasks")
            .header("Host", "localhost")
            .header("Content-Type", "application/json")
            .header("Idempotency-Key", "same");
        if auth {
            r = r.header("Authorization", "Bearer test-token");
        }
        r.body(axum::body::Body::from(body.to_string())).unwrap()
    };
    let body = serde_json::to_value(input("write")).unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request(false, body.clone()))
            .await
            .unwrap()
            .status(),
        401
    );
    let response = app
        .clone()
        .oneshot(request(true, body.clone()))
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    let created: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 100000)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(created["instance_id"].is_null());
    assert!(created["preset_name"].is_null());
    assert_eq!(
        app.clone()
            .oneshot(request(true, body.clone()))
            .await
            .unwrap()
            .status(),
        201
    );
    let mut wrong = body.clone();
    wrong["instance_id"] = json!("agent-x");
    assert_eq!(
        app.clone()
            .oneshot(request(true, wrong))
            .await
            .unwrap()
            .status(),
        422
    );
    let mut changed = body;
    changed["title"] = json!("different");
    assert_eq!(
        app.clone()
            .oneshot(request(true, changed))
            .await
            .unwrap()
            .status(),
        409
    );
    let response = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/board/tasks/{}/cancel",
                    created["id"].as_str().unwrap()
                ))
                .header("Host", "localhost")
                .header("Authorization", "Bearer test-token")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        store.board_task(created["id"].as_str().unwrap()).unwrap()["state"],
        "cancelled"
    );
}

#[tokio::test]
async fn default_dispatch_respects_the_self_selection_boundary() {
    let (store,models)=setup();
    store.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
    store.update_settings(json!({"self_select":{"enabled":true},"collaboration":true})).unwrap();
    let shared=store.publish_board_task(&input("shared"),"shared").unwrap();
    store.update_settings(json!({"collaboration":false})).unwrap();
    let solo=store.publish_board_task(&input("solo"),"solo").unwrap();
    let router=Router::with_model(Arc::new(Classifier{calls:Arc::new(AtomicUsize::new(0)),invalid:true}));
    router.dispatch_roots(&store,&models).unwrap();
    assert_eq!(store.board_task(shared["id"].as_str().unwrap()).unwrap()["route_state"],"unassigned");
    assert_eq!(store.board_task(solo["id"].as_str().unwrap()).unwrap()["preset_name"],"worker-ant");
}
