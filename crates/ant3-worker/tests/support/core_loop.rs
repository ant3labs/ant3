use super::*;
use std::sync::Mutex as StdMutex;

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
        let warned = input.system.contains("identical results");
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
                shell_cwd: None,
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
        assert!(results[0]["history_preview"].is_string());
        assert_eq!(results[0]["digest"], results[4]["digest"]);
        for result in &results[4..] {
            assert_eq!(result["stdout"]["text"].as_str().unwrap().len(), 65536);
        }
        session.requests[6].compact_tool_history_v1 = false;
        let full = session.request_input(6).unwrap();
        let full_bytes = serde_json::to_vec(&full).unwrap().len();
        eprintln!("six reads: {} -> {} bytes", full_bytes, requests[6].len());
        assert!(requests[6].len() < full_bytes / 2);
        assert_eq!(full.text, compact.text);
        assert!(full_bytes >= 6 * 65536);
    }
}
