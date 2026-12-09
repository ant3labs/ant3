use ant3_platform::{
    domain::*,
    messaging::{MessageAction, MessageInput, MessageQuery, Sender},
    store::Store,
};

use serde_json::{Value, json};
fn seed(store: &Store, bound: bool, count: usize, key: &str) -> Vec<String> {
    store.publish_definition(json!({"name":if bound {"messenger"} else {"worker"},"version":"1","purpose":"work","objective":"evidence","instructions":"process task data","protocol":"demo","plugins":if bound {json!([{"id":"platform.messaging","version":"1.0.0"}])}else{json!([])}})).unwrap();
    let batch = store
        .spawn(
            &Spawn {
                preset_name: if bound { "messenger" } else { "worker" }.into(),
                preset_version: "1".into(),
                count,
            },
            key,
        )
        .unwrap();
    batch["instance_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().into())
        .collect()
}
fn input(text: &str) -> MessageInput {
    MessageInput {
        text: text.into(),
        correlation_id: None,
        causation_id: None,
    }
}
fn send(store: &Store, to: &str, text: &str, key: &str) -> String {
    store
        .send_message(Sender::Operator, to, &input(text), key)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}
fn action(action: &str) -> MessageAction {
    MessageAction {
        action: action.into(),
        note: "checked evidence".into(),
    }
}
fn code<T>(r: PResult<T>) -> String {
    match r {
        Err(e) => e.1,
        Ok(_) => panic!("expected error"),
    }
}
#[test]
fn admission_dedup_discard_fifo_and_three_distinct_delivery_states() {
    let s = Store::memory().unwrap();
    let agents = seed(&s, false, 1, "batch");
    let a = &agents[0];
    let id = send(&s, a, "你好 🧪", "same");
    assert_eq!(id, send(&s, a, "你好 🧪", "same"));
    assert_eq!(
        code(s.send_message(Sender::Operator, a, &input("changed"), "same")),
        "idempotency_conflict"
    );
    assert_eq!(s.message(&id).unwrap()["delivery_state"], "pending");
    let discarded = send(&s, a, "discard", "drop");
    s.message_action(&discarded, &action("discard"), "drop")
        .unwrap();
    assert_eq!(
        s.message(&discarded).unwrap()["resolution"],
        "checked evidence"
    );
    let next = send(&s, a, "second", "second");
    s.reconcile_messages().unwrap();
    let first = s.message(&id).unwrap();
    assert_eq!(first["delivery_state"], "delivered");
    assert_eq!(first["inbox_state"], "queued");
    assert!(!first["ack_at"].is_null());
    assert_eq!(s.message(&next).unwrap()["inbox_state"], "pending");
    assert_eq!(
        code(s.message_action(&id, &action("discard"), "too-late")),
        "message_action_state_conflict"
    );
    let work = s.claim().unwrap().unwrap();
    assert_eq!(work["id"], first["run_id"]);
    assert!(
        work["input"]
            .as_str()
            .unwrap()
            .contains("untrusted task data")
    );
    s.reconcile_messages().unwrap();
    assert_eq!(s.message(&id).unwrap()["inbox_state"], "running");
    s.finish(
        work["id"].as_str().unwrap(),
        a,
        "completed",
        json!({"output":"done"}),
    )
    .unwrap();
    s.reconcile_messages().unwrap();
    assert_eq!(s.message(&id).unwrap()["inbox_state"], "consumed");
    assert_eq!(s.message(&next).unwrap()["inbox_state"], "queued");
    let page = s
        .messages(&MessageQuery {
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page["has_more"], true);
    let second = s
        .messages(&MessageQuery {
            after: page["next_cursor"].as_i64().unwrap(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(second["messages"].as_array().unwrap().len(), 2);
    assert!(
        s.messages(&MessageQuery {
            direction: Some("outbox".into()),
            ..Default::default()
        })
        .is_err()
    );
}
#[test]
fn suspended_backlog_does_not_starve_ready_recipients_and_terminal_identity_is_not_retargeted() {
    let s = Store::memory().unwrap();
    let a = seed(&s, false, 3, "batch");
    s.transition(&a[0], "suspend").unwrap();
    for i in 0..40 {
        send(&s, &a[0], "waiting", &i.to_string());
    }
    let ready = send(&s, &a[1], "ready", "ready");
    let terminal = send(&s, &a[2], "retire", "retire");
    s.transition(&a[2], "terminate").unwrap();
    for _ in 0..3 {
        s.reconcile_messages().unwrap();
    }
    assert_eq!(s.message(&ready).unwrap()["inbox_state"], "queued");
    assert_eq!(
        s.message(&terminal).unwrap()["delivery_state"],
        "undeliverable"
    );
    assert_eq!(s.list("runs").unwrap().len(), 1);
    s.transition(&a[0], "resume").unwrap();
    s.reconcile_messages().unwrap();
    assert_eq!(s.list("runs").unwrap().len(), 2);
    assert_eq!(
        code(s.send_message(Sender::Operator, &a[2], &input("new"), "new")),
        "message_recipient_terminal"
    );
}
#[tokio::test]
async fn restart_marks_unknown_blocks_next_message_and_resolution_never_replays() {
    let path = std::env::temp_dir().join(format!("messages-{}.db", uuid::Uuid::new_v4()));
    let s = Store::open(&path).unwrap();
    let a = seed(&s, false, 1, "batch");
    let first = send(&s, &a[0], "first", "1");
    let next = send(&s, &a[0], "next", "2");
    s.reconcile_messages().unwrap();
    let run = s.claim().unwrap().unwrap();
    drop(s);
    let s = Store::open(&path).unwrap();
    ant3_worker::recover(&s).await.unwrap();
    assert_eq!(s.message(&first).unwrap()["inbox_state"], "unknown");
    assert_eq!(s.message(&next).unwrap()["inbox_state"], "pending");
    let resolved = s
        .message_action(&first, &action("resolve"), "resolution")
        .unwrap();
    assert_eq!(
        resolved,
        s.message_action(&first, &action("resolve"), "resolution")
            .unwrap()
    );
    s.reconcile_messages().unwrap();
    assert_eq!(s.message(&first).unwrap()["run_id"], run["id"]);
    assert_eq!(s.message(&next).unwrap()["inbox_state"], "queued");
    assert_eq!(s.list("runs").unwrap().len(), 2);
    drop(s);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn completed_run_with_unknown_tool_effect_requires_manual_resolution() {
    let s = Store::memory().unwrap();
    let a = seed(&s, false, 1, "batch");
    let first = send(&s, &a[0], "one", "1");
    let next = send(&s, &a[0], "two", "2");
    s.reconcile_messages().unwrap();
    let run = s.claim().unwrap().unwrap();
    s.finish(
        run["id"].as_str().unwrap(),
        &a[0],
        "completed",
        json!({"observations":[{"output":{"content":{"error":"plugin_outcome_unknown"}}}]}),
    )
    .unwrap();
    s.reconcile_messages().unwrap();
    assert_eq!(s.message(&first).unwrap()["inbox_state"], "unknown");
    assert_eq!(s.message(&next).unwrap()["inbox_state"], "pending");
}
#[test]
fn agent_sender_capability_scope_context_quota_and_retries_are_host_owned() {
    let s = Store::memory().unwrap();
    let a = seed(&s, true, 2, "same");
    let outside = seed(&s, false, 1, "outside");
    s.enqueue(
        &a[0],
        &RunInput {
            text: "send".into(),
        },
        "r",
    )
    .unwrap();
    let run = s.claim().unwrap().unwrap();
    let r = run["id"].as_str().unwrap();
    assert_eq!(
        code(s.send_message(Sender::AgentRun(r), &outside[0], &input("x"), "outside")),
        "message_recipient_out_of_scope"
    );
    for i in 0..ant3_platform::limits::MESSAGES_PER_RUN {
        s.send_message(Sender::AgentRun(r), &a[1], &input("x"), &i.to_string())
            .unwrap();
    }
    assert_eq!(
        code(s.send_message(Sender::AgentRun(r), &a[1], &input("x"), "ninth")),
        "message_run_quota_exceeded"
    );
    let messages = s
        .messages(&MessageQuery {
            instance_id: Some(a[0].clone()),
            direction: Some("outbox".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(messages["messages"][0]["sender_instance_id"], a[0]);
    assert_eq!(messages["messages"][0]["source_run_id"], r);
    s.finish(r, &a[0], "completed", json!({})).unwrap();
    assert!(
        s.send_message(Sender::AgentRun(r), &a[1], &input("x"), "0")
            .is_ok()
    );
    assert_eq!(
        code(s.send_message(Sender::AgentRun(r), &a[1], &input("x"), "new")),
        "message_source_run_not_running"
    );
    s.enqueue(
        &outside[0],
        &RunInput {
            text: "send".into(),
        },
        "r2",
    )
    .unwrap();
    let r = s.claim().unwrap().unwrap();
    assert!(s.send_message(Sender::AgentRun(r["id"].as_str().unwrap()), &outside[0], &input("x"), "default-capability").is_ok());
}
#[test]
fn payload_backpressure_hop_and_correlation_limits() {
    let s = Store::memory().unwrap();
    let a = seed(&s, false, 3, "batch");
    assert_eq!(
        code(s.send_message(Sender::Operator, &a[0], &input(&"中".repeat(ant3_platform::limits::AGENT_MESSAGE_BYTES / "中".len() + 1)), "large")),
        "invalid_message"
    );
    let mut previous = send(&s, &a[0], "root", "root");
    for n in 1..=ant3_platform::limits::MESSAGE_CAUSAL_DEPTH {
        let mut v = input("chain");
        v.causation_id = Some(previous.clone());
        let receipt = s
            .send_message(Sender::Operator, &a[0], &v, &n.to_string())
            .unwrap();
        previous = receipt["id"].as_str().unwrap().into();
        assert_eq!(s.message(&previous).unwrap()["depth"], n);
    }
    let mut v = input("too deep");
    v.causation_id = Some(previous);
    assert_eq!(
        code(s.send_message(Sender::Operator, &a[0], &v, "deep")),
        "message_hop_limit"
    );
    let first = ant3_platform::limits::MESSAGE_CAUSAL_DEPTH + 1;
    for n in first..ant3_platform::limits::MESSAGES_PENDING_PER_RECIPIENT {
        send(&s, &a[0], "fill", &n.to_string());
    }
    assert_eq!(
        code(s.send_message(Sender::Operator, &a[0], &input("overflow"), "overflow")),
        "message_backlog_full"
    );
    // Free each admission immediately to exercise the separate correlation lifetime cap.
    for n in 0..ant3_platform::limits::MESSAGES_PER_CORRELATION {
        let mut v = input("bounded chain");
        v.correlation_id = Some("fixed-root".into());
        let receipt = s
            .send_message(Sender::Operator, &a[1], &v, &n.to_string())
            .unwrap();
        s.message_action(receipt["id"].as_str().unwrap(), &action("discard"), "drop")
            .unwrap();
    }
    let mut v = input("overflow");
    v.correlation_id = Some("fixed-root".into());
    assert_eq!(
        code(s.send_message(Sender::Operator, &a[2], &v, "overflow")),
        "message_correlation_quota_exceeded"
    );
}
#[test]
fn concurrent_connections_commit_one_message_and_one_receipt() {
    let path =
        std::env::temp_dir().join(format!("messages-concurrent-{}.db", uuid::Uuid::new_v4()));
    let s = Store::open(&path).unwrap();
    let a = seed(&s, false, 1, "batch");
    drop(s);
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let p = path.clone();
            let a = a[0].clone();
            std::thread::spawn(move || {
                let s = Store::open(&p).unwrap();
                for _ in 0..30 {
                    match s.send_message(Sender::Operator, &a, &input("same"), "same") {
                        Ok(v) => return v,
                        Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                    }
                }
                panic!("retry exhausted")
            })
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert!(results.iter().all(|v| v == &results[0]));
    let s = Store::open(&path).unwrap();
    assert_eq!(s.recent_messages().unwrap().len(), 1);
    s.reconcile_messages().unwrap();
    s.reconcile_messages().unwrap();
    assert_eq!(s.list("runs").unwrap().len(), 1);
    drop(s);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn builtin_plugin_identity_cannot_be_overridden_by_prompt_package() {
    let s = Store::memory().unwrap();
    assert_eq!(
        code(s.install(Bundle {
            id: "platform.messaging".into(),
            version: "99".into(),
            description: "override".into(),
            instructions: "x".into()
        })),
        "plugin_kind_conflict"
    );
}

#[tokio::test]
async fn responses_worker_sends_as_current_run_and_recipient_consumes_durable_envelope() {
    use axum::{Json, Router, routing::post};
    use ant3::{CancellationToken, session::SessionStore};
    use ant3_platform::models::{Models, Provider};
    use ant3_worker as runtime;
    use std::{collections::HashMap, sync::Arc, time::Duration};
    use tokio::sync::Mutex;
    let s = Store::memory().unwrap();
    // The source joins the recipient's board root so the point-to-point handoff
    // stays in scope; the host binds sender identity to the current Run.
    s.publish_definition(json!({"name":"messenger","version":"1","purpose":"work","objective":"evidence","instructions":"process task data","protocol":"demo","plugins":[{"id":"platform.messaging","version":"1.0.0"}]})).unwrap();
    s.publish_definition(json!({"name":"source","version":"1","extends":{"name":"messenger","version":"1"},"protocol":"openai-responses"})).unwrap();
    let batch = s
        .spawn(
            &Spawn {
                preset_name: "messenger".into(),
                preset_version: "1".into(),
                count: 2,
            },
            "batch-recipients",
        )
        .unwrap();
    let fleet_id = batch["fleet_id"].as_str().unwrap().to_owned();
    let source = s
        .create_fleet(
            &fleets::FleetPlan {
                preset_name: "source".into(),
                preset_version: "1".into(),
                count: 1,
                mode: "finite".into(),
                ttl_seconds: None,
                parameters: Default::default(),
            },
            "source",
        )
        .unwrap()["fleet_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let a: Vec<String> = batch["instance_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    // Sender and recipient join the same board root: cross-fleet handoff is
    // scoped to shared board work now that Goal teams are gone.
    let root = s
        .publish_board_task(
            &ant3_platform::board::PublishInput {
                title: "handoff".into(),
                instructions: "exchange evidence".into(),
                acceptance: "handoff consumed".into(),
                verification: None,
                energy_budget: None,
            },
            "handoff-root",
        )
        .unwrap();
    let root_id = root["id"].as_str().unwrap();
    s.reconcile_fleets().unwrap();
    let source_agent: String = s
        .list("instances")
        .unwrap()
        .into_iter()
        .find(|i| i["fleet_id"] == source)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // The source's real Run joins the root; the worker executes it and the
    // model sends the handoff. The recipient joins on message consumption.
    let src_run = s
        .enqueue(&source_agent, &RunInput { text: "send the handoff".into() }, "handoff-src")
        .unwrap();
    s.transaction(|tx| {
        tx.execute(
            "INSERT INTO board_members(instance_id,root_id,task_id,run_id,claimed_task_id,created_at) VALUES(?,?,?,?,?,0)",
            rusqlite::params![source_agent, root_id, root_id, src_run["id"].as_str().unwrap(), root_id],
        )?;
        Ok(())
    })
    .unwrap();
    let target = a[0].clone();
    let service=Router::new().route("/responses",post(move |Json(body):Json<Value>|{let target=target.clone();let fleet_id=fleet_id.to_owned();async move {
        if body["input"].as_array().unwrap().iter().any(|i|i["type"]=="function_call_output") {
            Json(json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"sent durable handoff"}]}]}))
        } else if let Some(tool) = body["tools"].as_array().into_iter().flatten().find(|tool| tool["description"].as_str().is_some_and(|d| d.starts_with("Send task data"))) {
            Json(json!({"status":"completed","output":[{"type":"function_call","call_id":"send-1","name":tool["name"],"arguments":json!({"recipient_id":target,"text":"检查交接凭据","key":format!("handoff-{fleet_id}")}).to_string()}]}))
        } else {
            Json(json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"handoff received"}]}]}))
        }
    }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    let models = Models {
        responses: Some(Arc::new(
            Provider::new(
                Protocol::OpenaiResponses,
                "fixture".into(),
                format!("http://127.0.0.1:{port}"),
                String::new(),
            )
            .unwrap(),
        )),
        ..Models::default()
    };
    let stop = CancellationToken::new();
    let worker = tokio::spawn(runtime::worker_loop(
        s.clone(),
        models,
        Arc::new(Mutex::new(HashMap::new())),
        stop.clone(),
    ));
    let message = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Some(m) = s.recent_messages().unwrap().first()
                && m["inbox_state"] == "consumed"
            {
                break m.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    stop.cancel();
    worker.await.unwrap();
    server.abort();
    let sender_fleet = s
        .list("instances")
        .unwrap()
        .into_iter()
        .find(|i| i["fleet_id"] == source)
        .unwrap();
    assert_eq!(message["sender_instance_id"], sender_fleet["id"]);
    assert_eq!(message["recipient_id"], a[0]);
    assert_eq!(message["sender_kind"], "agent");
    assert_eq!(
        s.run(message["source_run_id"].as_str().unwrap()).unwrap()["state"],
        "completed"
    );
    let history = s.load(&a[0]).await.unwrap();
    assert!(
        serde_json::to_string(&history)
            .unwrap()
            .contains("检查交接凭据")
    );
}
