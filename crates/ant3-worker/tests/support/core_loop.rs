use super::*;
use std::sync::Mutex as StdMutex;

#[tokio::test]
async fn identical_parallel_reads_execute_once_but_keep_all_receipts() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Reads(AtomicUsize);
    #[async_trait::async_trait]
    impl Tool for Reads {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "read".into(),
                description: String::new(),
                parameters: json!({"type":"object"}),
                mutates: false,
            }
        }
        fn parallel_safe(&self) -> bool {
            true
        }
        async fn execute(
            &self,
            _: &Context,
            args: Value,
            _: CancellationToken,
        ) -> Result<ToolOutput> {
            self.0.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Ok(ToolOutput {
                content: args,
                changed: false,
            })
        }
    }
    struct Batch;
    #[async_trait::async_trait]
    impl Model for Batch {
        async fn complete(
            &self,
            input: ModelInput,
            _: &LiveOutput,
            _: CancellationToken,
        ) -> Result<ModelReply> {
            let done = input.turns.iter().any(|t| matches!(t, Turn::Tools(_)));
            let calls = if done {
                vec![]
            } else {
                ["a", "b", "a"]
                    .iter()
                    .enumerate()
                    .map(|(i, path)| Call {
                        id: format!("read-{i}"),
                        name: "read".into(),
                        arguments: json!({"path":path}),
                    })
                    .collect()
            };
            Ok(ModelReply {
                text: "ok".into(),
                calls,
                usage: None,
                continuation: Value::Null,
                reasoning: None,
            })
        }
    }
    let reads = Arc::new(Reads(AtomicUsize::new(0)));
    let mut registry = Registry::default();
    registry
        .source(Arc::new(super::runner::InputSource))
        .unwrap();
    registry.model("reader", Arc::new(Batch)).unwrap();
    registry.tool(reads.clone()).unwrap();
    registry
        .task(AgentProfile {
            name: "agent".into(),
            instructions: "Inspect files".into(),
            tools: vec!["read".into()],
            required_tool: None,
            skills: vec![],
        })
        .unwrap();
    let report = Ant::new(
        registry,
        Limits {
            rounds: 2,
            tool_calls: 4,
            timeout: Duration::from_secs(10),
        },
    )
    .run_session(
        &Store::memory().unwrap(),
        "batch",
        InboundEvent {
            source: "platform".into(),
            id: "batch".into(),
            payload: json!({"text":"Read the files."}),
        },
        "reader",
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(reads.0.load(Ordering::SeqCst), 2);
    assert_eq!(report.observations.len(), 3);
    for (i, path) in ["a", "b", "a"].into_iter().enumerate() {
        let item = report
            .observations
            .iter()
            .find(|o| o.call.id == format!("read-{i}"))
            .unwrap();
        assert_eq!(item.output.content["path"], path);
    }
}

#[derive(Default)]
struct Reader {
    recover: bool,
    requests: StdMutex<Vec<Vec<u8>>>,
}

#[async_trait::async_trait]
impl Model for Reader {
    async fn complete(
        &self,
        input: ModelInput,
        _: &LiveOutput,
        _: CancellationToken,
    ) -> Result<ModelReply> {
        let mut requests = self.requests.lock().unwrap();
        requests.push(serde_json::to_vec(&input).unwrap());
        let step = requests.len();
        let warned = input.turns.iter().any(|turn| matches!(turn,
            Turn::Context(v) if v["execution_feedback"].as_str().is_some_and(|s| s.contains("identical results"))));
        assert_eq!(warned, step >= 7);
        let mut reply = ModelReply {
            text: String::new(),
            calls: Vec::new(),
            usage: None,
            continuation: Value::Null,
            reasoning: None,
        };
        if warned && self.recover {
            reply.text = "Recovered using earlier evidence.".into();
        } else {
            reply.calls.push(Call {
                id: format!("read-{step}"),
                name: "read".into(),
                arguments: json!({"path":format!("{}.rs",step%2)}),
            });
        }
        Ok(reply)
    }
}

#[tokio::test]
async fn repeated_reads_warn_then_recover_or_stop_with_replayable_receipts() {
    for recover in [true, false] {
        let store = Store::memory().unwrap();
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&root).unwrap();
        for n in 0..2 {
            std::fs::write(root.join(format!("{n}.rs")), "x".repeat(65536)).unwrap();
        }
        let model = Arc::new(Reader {
            recover,
            ..Default::default()
        });
        let mut registry = Registry::default();
        registry
            .source(Arc::new(super::runner::InputSource))
            .unwrap();
        registry.model("reader", model.clone()).unwrap();
        registry
            .tool(Arc::new(super::local::LocalTool {
                name: "read",
                store: store.clone(),
                workspace: root.clone(),
                cache: Default::default(), shell_cwd: None,
            }))
            .unwrap();
        registry
            .task(AgentProfile {
                name: "agent".into(),
                instructions: "Inspect the files".into(),
                tools: vec!["read".into()],
                required_tool: None,
                skills: vec![],
            })
            .unwrap();
        let report = Ant::new(
            registry,
            Limits {
                rounds: 12,
                tool_calls: 12,
                timeout: Duration::from_secs(20),
            },
        )
        .with_provider_managed_context()
        .with_compact_tool_history()
        .run_session(
            &store,
            "loop",
            InboundEvent {
                source: "platform".into(),
                id: "loop".into(),
                payload: json!({"text":"Inspect these files."}),
            },
            "reader",
            CancellationToken::new(),
        )
        .await
        .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        if recover {
            assert!(report.error.is_none());
            assert_eq!(report.observations.len(), 6);
        } else {
            assert_eq!(
                report.error.unwrap().details["reason"],
                "repeated_tool_cycle"
            );
            assert_eq!(report.observations.len(), 10);
        }
        let mut session = store.load("loop").await.unwrap();
        let requests = model.requests.lock().unwrap();
        assert_eq!(session.requests.len(), requests.len());
        for (index, sent) in requests.iter().enumerate() {
            let replay = session.request_input(index).unwrap();
            assert_eq!(&serde_json::to_vec(&replay).unwrap(), sent);
            if index > 0 {
                let previous = session.request_input(index - 1).unwrap();
                assert_eq!(previous.system, replay.system);
                assert_eq!(json!(previous.turns), json!(replay.turns[..previous.turns.len()]));
            }
        }
        let compact = session.request_input(6).unwrap();
        let results: Vec<_> = compact
            .turns
            .iter()
            .filter_map(|turn| match turn {
                Turn::Tools(items) => Some(&items[0].output.content),
                _ => None,
            })
            .collect();
        assert_eq!(results[0]["stdout"]["text"].as_str().unwrap().len(), 65536);
        assert_eq!(results[0]["digest"], results[4]["digest"]);
        for (index, result) in results[2..].iter().enumerate() {
            assert_eq!(result["same_output_as_call"], format!("read-{}", 1 + index % 2));
            assert!(result.get("stdout").is_none());
        }
        session.requests[6].compact_tool_history_v2 = false;
        session.requests[6].compact_tool_history_v1 = true;
        let legacy = session.request_input(6).unwrap();
        assert!(json!(legacy.turns).to_string().contains("history_preview"));
        session.requests[6].compact_tool_history_v1 = false;
        let full = session.request_input(6).unwrap();
        let full_bytes = serde_json::to_vec(&full).unwrap().len();
        eprintln!("six reads: raw {}, v1 {}, v2 {} bytes", full_bytes, serde_json::to_vec(&legacy).unwrap().len(), requests[6].len());
        assert!(requests[6].len() < full_bytes / 2);
        assert_eq!(full.text, compact.text);
        assert!(full_bytes >= 6 * 65536);
    }
}
