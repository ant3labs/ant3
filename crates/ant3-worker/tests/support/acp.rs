use super::*;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/acp.py");

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("ant3-acp-{}", uuid::Uuid::new_v4())))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn context() -> Context {
    Context {
        run_id: "model-run".into(),
        source: "platform".into(),
        event_id: "platform-run".into(),
        task: "agent".into(),
        original_text: String::new(),
        metadata: Value::Null,
    }
}

fn executors() -> AcpExecutors {
    AcpExecutors::parse(
        &serde_json::to_vec(&json!([
            {"id":"first","command":"python3","args":[FIXTURE,"first"],"auth_method":"fixture"},
            {"id":"second","command":"python3","args":[FIXTURE,"second"]},
            {"id":"memory","command":"python3","args":[FIXTURE,"memory"]}
        ]))
        .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn configured_executors_share_a_tool_and_keep_separate_run_sessions() {
    let workspace = Workspace::new();
    let store = Store::memory().unwrap();
    let config = executors();
    let first_run = config
        .tool(store.clone(), workspace.0.join("first"), None)
        .unwrap();
    let second_run = config
        .tool(store.clone(), workspace.0.join("second"), None)
        .unwrap();
    let cancel = CancellationToken::new();
    let context = context();
    assert_eq!(
        first_run.spec().parameters["properties"]["executor"]["enum"],
        json!(["first", "memory", "second"])
    );
    let first = first_run
        .execute(
            &context,
            json!({"executor":"first","prompt":"one"}),
            cancel.clone(),
        )
        .await
        .unwrap();
    assert_eq!(first.content["output"], "first: one");
    let session = &first.content["session_id"];
    let follow_up = json!({"executor":"first","prompt":"two","session_id":session});
    assert_eq!(
        second_run
            .execute(&context, follow_up.clone(), cancel.clone())
            .await
            .err()
            .unwrap()
            .code,
        "acp_session_not_found"
    );
    let next = first_run
        .execute(&context, follow_up, cancel.clone())
        .await
        .unwrap();
    assert_eq!(next.content["session_id"], *session);
    assert_eq!(next.content["output"], "first: one, two");
    assert_eq!(
        first_run
            .execute(
                &context,
                json!({"executor":"second","prompt":"two","session_id":session}),
                cancel.clone()
            )
            .await
            .err()
            .unwrap()
            .code,
        "acp_session_not_found"
    );
    let other = first_run
        .execute(
            &context,
            json!({"executor":"second","prompt":"three"}),
            cancel,
        )
        .await
        .unwrap();
    assert_eq!(other.content["output"], "second: three");
    assert_eq!(other.content["stop_reason"], "end_turn");

    let count: i64 = store
        .transaction(|tx| {
            Ok(tx.query_row(
                "SELECT count(*) FROM events WHERE subject=? AND kind='execution.acp_progress'",
                [&context.event_id],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn cancellation_reaches_executor_and_disconnect_has_unknown_outcome() {
    let workspace = Workspace::new();
    std::fs::create_dir(&workspace.0).unwrap();
    let config = executors();
    let executor = &config.0["first"];
    let mut session = Session::open(executor, &workspace.0.canonicalize().unwrap(), None, None, None)
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let outcome = session
        .turn("wait", cancel.clone(), Duration::from_secs(2), |_| {
            cancel.cancel();
            Ok(())
        })
        .await;
    assert!(matches!(outcome, Err(transport::TurnError::Cancelled)));

    let mut session = Session::open(executor, &workspace.0.canonicalize().unwrap(), None, None, None)
        .await
        .unwrap();
    let outcome = session
        .turn(
            "disconnect",
            CancellationToken::new(),
            Duration::from_secs(2),
            |_| Ok(()),
        )
        .await;
    assert!(matches!(
        outcome,
        Err(transport::TurnError::Unknown("acp_disconnected"))
    ));
}

#[tokio::test]
async fn single_ant_mode_routes_and_completes_with_one_configured_executor() {
    use crate::Models;
    use ant3_platform::{
        board::PublishInput,
        domain::{AntKind, Protocol},
        routing::Router,
    };

    let workspace = Workspace::new();
    let store = Store::memory().unwrap();
    store.set_workspace_root(&workspace.0).unwrap();
    store
        .seed_builtin_presets(&Protocol::OpenaiCompatible)
        .unwrap();
    let (name, version) = AntKind::Worker.preset();
    store
        .update_preset_configuration(
            name,
            version,
            ant3_platform::presets::Configuration {
                instructions: Some("Single-ant fixture instructions".into()),
                agent_only: true,
                agent: Some(AgentChoice {
                    executor: "first".into(),
                    model: None,
                    mcp_servers: vec![],
                }),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(store.settings().unwrap()["collaboration"], true);
    store
        .update_settings(json!({"collaboration":false}))
        .unwrap();
    let task = store
        .publish_board_task(
            &PublishInput {
                title: "Solo task".into(),
                instructions: "Complete the fixture".into(),
                acceptance: "Return the fixture result".into(),
                verification: None,
                energy_budget: None,
            },
            "solo-task",
        )
        .unwrap();
    let task_id = task["id"].as_str().unwrap();
    assert_eq!(task["collaboration"], false);
    store
        .update_settings(json!({"collaboration":true}))
        .unwrap();

    let acp = executors();
    let unconfigured = Models::default();
    let router = Router::from_env(&unconfigured)
        .unwrap()
        .with_shared_tool(acp.capability());
    assert!(router.catalog(&store, &unconfigured, false).unwrap().is_empty());

    let mut models = Models::default();
    models
        .set_provider(ant3_models::Provider::new(
            Protocol::OpenaiCompatible,
            "harness-model".into(),
            "http://127.0.0.1:1/v1".into(),
            String::new(),
        ).unwrap())
        .unwrap();
    let router = Router::from_env(&models)
        .unwrap()
        .with_shared_tool(acp.capability());
    router
        .route_pending(&store, &models, false, CancellationToken::new())
        .await
        .unwrap();
    let work = store.claim().unwrap().unwrap();
    let run = work["id"].as_str().unwrap();
    let agent = work["instance_id"].as_str().unwrap();
    let plugins = ant3_platform::plugins::ProcessHost::disabled(store.clone());
    let error = crate::runner::execute(
        &store,
        &unconfigured,
        &work,
        CancellationToken::new(),
        &plugins,
        &acp,
    )
    .await
    .unwrap_err();
    assert_eq!(error.1, "model_not_configured");

    let report = crate::runner::execute(
        &store,
        &models,
        &work,
        CancellationToken::new(),
        &plugins,
        &acp,
    )
    .await
    .unwrap();
    let output = report["output"].as_str().unwrap();
    assert!(output.starts_with("first: Single-ant fixture instructions"));
    assert!(output.contains("Complete the fixture"));
    assert!(!output.contains("platform.board"));

    let folder = workspace.0.join("shared");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("colony-fixture.txt"), "test").unwrap();
    store.add_colony_folders(vec![folder]).unwrap();
    let shutdown = CancellationToken::new();
    let indexer = tokio::spawn(ant3_platform::colony_environment::index_colony_folders(
        store.clone(), shutdown.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while store.colony_folders().unwrap()[0].state != "ready" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    shutdown.cancel();
    indexer.await.unwrap();
    let from_memory = acp.run_selected(
        store.clone(), workspace.0.join(agent),
        AgentChoice { executor: "memory".into(), model: None, mcp_servers: vec![] },
        run, "Find the indexed fixture".into(), CancellationToken::new(),
    ).await.unwrap();
    assert_eq!(from_memory.content["output"], "colony-fixture.txt");

    store.finish(run, agent, "completed", report).unwrap();
    store.reconcile_board_with_soldier(true).unwrap();
    let board = store.board_snapshot().unwrap();
    assert_eq!(board["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(board["agents"].as_array().unwrap().len(), 1);
    assert_eq!(board["tasks"][0]["state"], "completed");
    assert!(
        store.board_audits(task_id).unwrap()["audits"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        store.board_traces(task_id).unwrap()["traces"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
