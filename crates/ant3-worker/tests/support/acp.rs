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

#[test]
fn disabled_agent_is_visible_in_settings_but_cannot_execute() {
    let executors = AcpExecutors::parse(
        br#"[
            {"id":"legacy","command":"python3"},
            {"id":"custom","name":"My Codex","source":"codex-acp","accent":123,"enabled":false,"command":""}
        ]"#,
    )
    .unwrap();
    assert_eq!(executors.ids().collect::<Vec<_>>(), ["legacy"]);
    assert!(!executors.contains("custom"));
    assert_eq!(
        serde_json::to_value(executors.display()).unwrap(),
        json!([
            {"id":"legacy","name":"legacy","source":"legacy","accent":null},
            {"id":"custom","name":"My Codex","source":"codex-acp","accent":123}
        ])
    );
}

#[tokio::test]
async fn configured_executors_share_a_tool_and_keep_separate_run_sessions() {
    let workspace = Workspace::new();
    let store = Store::memory().unwrap();
    let config = executors();
    let first_run = config
        .tool(store.clone(), workspace.0.join("first"), None, None)
        .unwrap();
    let second_run = config
        .tool(store.clone(), workspace.0.join("second"), None, None)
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
                "SELECT count(*) FROM events WHERE subject=? AND kind='execution.text_delta'",
                [&context.event_id],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(count, 6);
}

#[tokio::test]
async fn acp_records_streaming_details_final_only_results_and_partial_errors() {
    let workspace = Workspace::new();
    let store = Store::memory().unwrap();
    let tool = executors().tool(store.clone(), workspace.0.join("fixture"), None, None).unwrap();
    let context = context();
    for (prompt, expected) in [("details", "已经完成"), ("final-only", "非流式结果")] {
        let result = tool.execute(&context, json!({"executor":"first","prompt":prompt}), CancellationToken::new()).await.unwrap();
        assert_eq!(result.content["output"], expected);
    }
    let error = tool.execute(&context, json!({"executor":"first","prompt":"turn-error"}), CancellationToken::new()).await.err().unwrap();
    assert_eq!(error.code, "acp_outcome_unknown");
    let events = store.events(0).unwrap();
    let emitted = |kind: &str, check: &dyn Fn(&Value) -> bool| {
        events.iter().any(|event| event["kind"] == kind && check(&event["data"]))
    };
    assert!(emitted("execution.text_delta", &|data| data["text"] == "完成" && data["offset"] == 6));
    assert!(emitted("execution.text_end", &|data| data["text"] == "思考" && data["stream"] == "thought"));
    assert!(emitted("execution.acp_update", &|data| data["update"]["entries"][0]["content"] == "检查输出"));
    assert!(emitted("execution.acp_update", &|data| data["update"]["rawOutput"]["ok"] == true));
    assert!(emitted("execution.acp_result", &|data| data["result"]["usage"]["outputTokens"] == 4));
    assert!(emitted("execution.acp_error", &|data| data["error"]["message"] == "fixture failure"));
    assert!(emitted("execution.text_end", &|data| data["text"] == "部分输出" && data["error"] == "acp_remote_error"));
}

#[tokio::test]
async fn cancellation_reaches_executor_and_disconnect_has_unknown_outcome() {
    let workspace = Workspace::new();
    std::fs::create_dir(&workspace.0).unwrap();
    let config = executors();
    let executor = &config.0["first"];
    let mut session = Session::open(executor, &workspace.0.canonicalize().unwrap(), None, None, None, None, None)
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

    let mut session = Session::open(executor, &workspace.0.canonicalize().unwrap(), None, None, None, None, None)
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
async fn a_configured_external_agent_runs_without_a_model_or_classifier() {
    use crate::Models;
    use ant3_platform::{
        board::PublishInput,
        domain::{AntKind, Protocol},
        routing::Router,
    };

    let workspace = Workspace::new();
    let mut store = Store::memory().unwrap();
    store.set_workspace_root(&workspace.0).unwrap();
    let history_path = workspace.0.join("desktop.db");
    store.set_imported_history_path(history_path.clone());
    store
        .seed_builtin_presets(&Protocol::OpenaiCompatible)
        .unwrap();
    let (name, version) = AntKind::Worker.preset();
    store
        .update_preset_configuration(
            name,
            version,
            ant3_platform::presets::Configuration {
                instructions: Some("ACP-only fixture instructions".into()),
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
    let task = store
        .publish_board_task(
            &PublishInput {
                title: "Task with a configured ACP Agent".into(),
                instructions: "Complete the fixture".into(),
                acceptance: "Return the fixture result".into(),
                verification: None,
                energy_budget: None,
            },
            "acp-only-task",
        )
        .unwrap();
    let task_id = task["id"].as_str().unwrap();
    assert_eq!(task["collaboration"], true);
    let acp = executors();
    let models = Models::default();
    let router = Router::from_env(&models)
        .unwrap()
        .with_shared_tool(acp.capability());
    let catalog = router.catalog(&store, &models).unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0]["agent_only"], true);

    let mut harness_models = Models::default();
    harness_models
        .set_provider(ant3_models::Provider::new(
            Protocol::OpenaiCompatible,
            "harness-model".into(),
            "http://127.0.0.1:1/v1".into(),
            String::new(),
        ).unwrap())
        .unwrap();
    let default_catalog = router.catalog(&store, &harness_models).unwrap();
    assert_eq!(
        default_catalog.iter().find(|entry| entry["ant_kind"] == "worker").unwrap()["agent_only"],
        false
    );
    let mut preferred = store.preset_configuration(name, version).unwrap();
    preferred.agent_only = true;
    store.update_preset_configuration(name, version, preferred).unwrap();
    let preferred_catalog = router.catalog(&store, &harness_models).unwrap();
    assert_eq!(
        preferred_catalog.iter().find(|entry| entry["ant_kind"] == "worker").unwrap()["agent_only"],
        true
    );

    // Keep the default preference for execution. With no model provider, ACP is selected.
    let mut default = store.preset_configuration(name, version).unwrap();
    default.agent_only = false;
    store.update_preset_configuration(name, version, default).unwrap();
    router
        .route_pending(&store, &models, CancellationToken::new())
        .await
        .unwrap();
    let work = store.claim().unwrap().unwrap();
    let run = work["id"].as_str().unwrap();
    let agent = work["instance_id"].as_str().unwrap();
    let report = crate::runner::execute(
        &store,
        &models,
        &work,
        CancellationToken::new(),
        &acp,
    )
    .await
    .unwrap();
    let output = report["output"].as_str().unwrap();
    assert!(output.starts_with("first: ACP-only fixture instructions"));
    assert!(output.contains("Complete the fixture"));
    assert!(!output.contains("platform.board"));

    let folder = workspace.0.join("shared");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("colony-fixture.txt"), "test").unwrap();
    crate::colony_index::add_colony_folders(&store, vec![folder]).unwrap();
    let shutdown = CancellationToken::new();
    let indexer = tokio::spawn(crate::colony_index::index_colony_folders(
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
        run,
        SelectedRequest {
            choice: AgentChoice { executor: "memory".into(), model: None, mcp_servers: vec![] },
            mode: None,
            prompt: "Find the indexed fixture".into(),
        },
        CancellationToken::new(),
    ).await.unwrap();
    assert_eq!(from_memory.content["output"], "colony-fixture.txt");

    assert!(crate::colony_memory::History::new(&store, run).is_none());
    let desktop = Store::open(&history_path).unwrap();
    desktop.transaction(|tx| {
        tx.execute_batch(
            r#"CREATE TABLE agent_imported_sessions (provider_id TEXT, source TEXT, session_id TEXT,
                 project TEXT, modified_at INTEGER, title TEXT, messages TEXT);
               INSERT INTO agent_imported_sessions VALUES
                 ('local', 'codex', 'phone-1', '/work/phone', 1, 'Pair the phone',
                  '[{"role":"User","text":"继续手机配对"},{"role":"Assistant","text":"Run a device smoke test."}]');
               INSERT INTO agent_imported_sessions VALUES
                 ('', 'claude', 'tablet-1', '/work/tablet', 2, 'Pair the tablet',
                  '[{"role":"User","text":"继续平板配对"}]');"#,
        )?;
        Ok(())
    }).unwrap();
    let history = crate::colony_memory::History::new(&store, run).unwrap();
    let hits = crate::plugins::tool(history.capability()).execute(&context(), json!({"query":"配对"}), CancellationToken::new())
        .await.unwrap().content;
    assert_eq!(hits["matches"].as_array().unwrap().len(), 2);
    assert_eq!(hits["matches"][0]["session"]["source"], "claude");
    assert!(!history.capability().spec().mutates);
    let from_history = acp.run_selected(
        store.clone(), workspace.0.join(agent),
        run,
        SelectedRequest {
            choice: AgentChoice { executor: "memory".into(), model: None, mcp_servers: vec![] },
            mode: None,
            prompt: "Resume the pairing task".into(),
        },
        CancellationToken::new(),
    ).await.unwrap();
    assert_eq!(from_history.content["output"], "Run a device smoke test.");

    store.finish(run, agent, "completed", report).unwrap();
    assert!(crate::plugins::tool(history.capability()).execute(&context(), json!({"query":"配对"}), CancellationToken::new()).await.is_err());
    store.reconcile_board_with_soldier(false).unwrap();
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
}
