use ant3_plugins::{CancellationToken, Capability, Output, Registry, Spec};
use serde_json::{Value, json};

fn spec(name: &str, mutates: bool) -> Spec {
    Spec {
        name: name.into(),
        description: "Read the supplied value".into(),
        parameters: json!({"type": "object"}),
        mutates,
        parallel_safe: !mutates,
    }
}

fn echo() -> Capability {
    Capability::new(spec("test.echo", false), |arguments, _| async move {
        Ok(Output::read(arguments))
    })
}

#[tokio::test]
async fn capabilities_run_in_an_independent_registry() {
    let mut registry = Registry::default();
    registry.register(echo()).unwrap();
    let other = Capability::new(spec("test.echo", false), |_, _| async {
        Ok(Output::read(Value::Null))
    });
    assert_eq!(registry.register(other).unwrap_err(), "duplicate_tool_name");

    let cancel = CancellationToken::new();
    let output = registry
        .invoke("test.echo", json!({"value": 7}), cancel.clone())
        .await
        .unwrap();
    assert_eq!(output.content, json!({"value": 7}));
    assert!(!output.changed);
    assert_eq!(
        registry
            .invoke("test.missing", json!({}), cancel.clone())
            .await
            .err()
            .as_deref(),
        Some("unknown_tool")
    );
    cancel.cancel();
    assert_eq!(
        registry
            .invoke("test.echo", json!({}), cancel)
            .await
            .err()
            .as_deref(),
        Some("cancelled")
    );
}

#[tokio::test]
async fn read_cancellation_and_write_receipts_have_distinct_semantics() {
    let read = Capability::new(spec("test.read", false), |_, cancel| async move {
        cancel.cancel();
        std::future::pending().await
    });
    assert_eq!(
        read.invoke(json!({}), CancellationToken::new())
            .await
            .err()
            .as_deref(),
        Some("cancelled")
    );

    let write = Capability::new(spec("test.write", true), |_, cancel| async move {
        cancel.cancel();
        Ok(Output {
            content: json!({"saved": true}),
            changed: true,
        })
    });
    let output = write
        .invoke(json!({}), CancellationToken::new())
        .await
        .unwrap();
    assert!(output.changed);
    assert_eq!(output.content, json!({"saved": true}));
}

#[cfg(feature = "mcp")]
#[tokio::test]
async fn mcp_exports_only_selected_read_capabilities_and_revokes_the_session() {
    use ant3_plugins::mcp::Bridge;

    let mut tools = Registry::default();
    tools.register(echo().named("echo")).unwrap();
    let bridge = Bridge::start("example", tools).await.unwrap();
    let endpoint = bridge.url().to_owned();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    let request = |method: &str, params: Value| {
        http.post(&endpoint)
            .json(&json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params}))
    };
    let list: Value = request("tools/list", json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["result"]["tools"][0]["name"], "echo");
    assert_eq!(
        list["result"]["tools"][0]["annotations"]["readOnlyHint"],
        true
    );
    let call = request(
        "tools/call",
        json!({"name":"echo","arguments":{"value":42}}),
    );
    let result: Value = call
        .try_clone()
        .unwrap()
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["result"]["content"][0]["text"], r#"{"value":42}"#);

    drop(bridge);
    if let Ok(response) = call.send().await {
        assert_eq!(response.status(), reqwest::StatusCode::GONE);
    }

    let mut tools = Registry::default();
    tools
        .register(Capability::new(spec("write", true), |_, _| async {
            Ok(Output::read(Value::Null))
        }))
        .unwrap();
    assert!(Bridge::start("example", tools).await.is_err());
}
