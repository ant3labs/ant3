use ant3_cli::client::{Command, PlatformClient};
use ant3_platform::{
    domain::{Preset, Protocol},
    models::Models,
    store::Store,
};
use ant3_server::api::{App, router};
use ant3_cli::mcp::McpServer;
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::{io::AsyncReadExt, sync::Mutex};

struct Fixture {
    store: Store,
    root: PathBuf,
    port: u16,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    async fn new() -> Self {
        let root = std::env::temp_dir().join(format!("ant3-client-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let token = "a".repeat(64);
        std::fs::write(root.join("token"), &token).unwrap();
        let store = Store::memory().unwrap();
        store
            .publish(Preset {
                name: "worker".into(),
                version: "1".into(),
                purpose: "inspect".into(),
                objective: "report".into(),
                instructions: "inspect".into(),
                protocol: Protocol::Demo,
                plugin: None,
            })
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = router(App {
            store: store.clone(),
            token,
            cancellations: Arc::new(Mutex::new(HashMap::new())),
            models: Models::from_env(),
        });
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            store,
            root,
            port,
            server,
        }
    }
    fn client(&self) -> PlatformClient {
        PlatformClient::local(self.port, &self.root).unwrap()
    }
    async fn cli(&self, args: &[&str]) -> std::process::Output {
        self.terminal(&[&["--json"], args].concat()).await
    }

    async fn terminal(&self, args: &[&str]) -> std::process::Output {
        let args: Vec<_> = args.iter().map(|s| s.to_string()).collect();
        let port = self.port.to_string();
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            std::process::Command::new(env!("CARGO_BIN_EXE_ant3"))
                .args(&args)
                .env("LC_ALL", "C")
                .args(["--port", &port, "--data-dir"])
                .arg(root)
                .output()
                .unwrap()
        })
        .await
        .unwrap()
    }
}
#[tokio::test]
async fn cli_output_is_human_by_default_and_ai_mode_persists() {
    let f = Fixture::new().await;
    let empty = f.terminal(&["board", "list"]).await;
    assert!(empty.status.success(), "{:?}", empty);
    assert_eq!(empty.stdout, b"No tasks.\n");

    let title = "检查中文标题";
    let task = f.store.publish_board_task(
        &serde_json::from_value(json!({
            "title": title, "instructions": "Check terminal rendering.",
            "acceptance": "The table shows the task.",
        })).unwrap(),
        "cli-format",
    ).unwrap();
    let id = task["id"].as_str().unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let human = f.terminal(&["board", "list"]).await;
    assert!(human.status.success(), "{:?}", human);
    let table = String::from_utf8(human.stdout).unwrap();
    assert!(table.starts_with("Task ID"));
    assert!(table.contains(id) && table.contains(title));
    let detail = f.terminal(&["board", "show", id]).await;
    let detail = String::from_utf8(detail.stdout).unwrap();
    assert!(detail.starts_with("检查中文标题\nWaiting for assignment · "));
    assert!(detail.contains("Check terminal rendering."));
    assert!(!detail.contains("Energy") && !detail.contains("Route state"));

    let binary = env!("CARGO_BIN_EXE_ant3");
    let set = |args: &[&str]| std::process::Command::new(binary)
        .args(["--data-dir"]).arg(&f.root)
        .args(["set", "mode"]).args(args).output().unwrap();
    let json_once = f.terminal(&["board", "list", "--json"]).await;
    let value: Value = serde_json::from_slice(&json_once.stdout).unwrap();
    assert_eq!(value, f.client().execute(Command::BoardList).await.unwrap());
    let ai = set(&["ai"]);
    assert!(ai.status.success(), "{:?}", ai);
    assert_eq!(serde_json::from_slice::<Value>(&ai.stdout).unwrap()["mode"], "ai");
    assert_eq!(set(&[]).stdout, ai.stdout);
    assert_eq!(f.terminal(&["board", "list"]).await.stdout, json_once.stdout);
    assert_eq!(f.terminal(&["--human", "board", "list"]).await.stdout, table.as_bytes());
    let conflict = f.terminal(&["--json", "board", "list", "--human"]).await;
    assert!(!conflict.status.success(), "{:?}", conflict);
    assert!(conflict.stdout.is_empty());
    let human = set(&["human"]);
    assert!(human.status.success(), "{:?}", human);
    assert_eq!(human.stdout, b"Output mode: human\n");
    assert_eq!(f.terminal(&["board", "list"]).await.stdout, table.as_bytes());
}

#[tokio::test]
async fn cli_can_copy_a_legacy_task_id_without_its_prefix() {
    let fixture = Fixture::new().await;
    let bare = "0123456789abcdef0123456789abcdef";
    let legacy = format!("task_{bare}");
    fixture.store.transaction(|tx| {
        tx.execute(
            "INSERT INTO board_tasks(id,root_id,title,instructions,acceptance,state,depth,created_at)
             VALUES (?1,?1,'Disk cleanup','Check disk usage','Report findings','pending',0,1)",
            [&legacy],
        )?;
        Ok(())
    }).unwrap();

    let table = fixture.terminal(&["board", "list"]).await;
    let table = String::from_utf8(table.stdout).unwrap();
    assert!(table.contains(bare) && !table.contains(&legacy));
    let show = fixture.terminal(&["board", "show", bare]).await;
    assert!(show.status.success(), "{show:?}");
    let show_old = fixture.terminal(&["board", "show", &legacy]).await;
    assert_eq!(show.stdout, show_old.stdout);
    let cancellation = fixture.cli(&["board", "cancel", bare]).await;
    assert!(cancellation.status.success(), "{cancellation:?}");
    let task: Value = serde_json::from_slice(&cancellation.stdout).unwrap();
    assert_eq!(task["state"], "cancelled");
    assert_eq!(task["id"], legacy);
    let follow_up = fixture.store.publish_board_task(
        &serde_json::from_value(json!({
            "title":"Follow up",
            "instructions":format!("[原任务时间线](ant3-task:{bare})\n\nCheck the earlier findings."),
            "acceptance":"Report findings",
        })).unwrap(),
        "legacy-follow-up",
    ).unwrap();
    let prompt = fixture.store.board_conversation_context(follow_up["id"].as_str().unwrap())
        .unwrap().prompt(48_000);
    assert!(prompt.contains(&format!("\"task_id\":\"{legacy}\"")));
}

async fn initialize(server: &mut McpServer) {
    assert_eq!(server.handle(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}})).await.unwrap()["result"]["protocolVersion"], "2025-11-25");
    assert!(
        server
            .handle(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await
            .is_none()
    );
}
async fn call(server: &mut McpServer, tool: &str, args: Value) -> Value {
    server.handle(json!({"jsonrpc":"2.0","id":"call","method":"tools/call","params":{"name":tool,"arguments":args}})).await.unwrap()
}
fn fleet_args() -> Value {
    json!({"plan":{"preset_name":"worker","preset_version":"1","count":2,"mode":"maintain"},"key":"shared-create"})
}
#[tokio::test]
async fn mcp_and_http_share_fleet_receipts_conflicts_and_operations() {
    let f = Fixture::new().await;
    let mut mcp = McpServer::new(f.client(), true);
    initialize(&mut mcp).await;
    let receipt = call(&mut mcp, "fleets_create", fleet_args()).await;
    assert_eq!(receipt["result"]["isError"], false);
    let receipt = &receipt["result"]["structuredContent"];
    let command = serde_json::from_value(
        json!({"tool":"fleets_create","plan":fleet_args()["plan"],"key":"shared-create"}),
    )
    .unwrap();
    assert_eq!(&f.client().execute(command).await.unwrap(), receipt);
    assert_eq!(f.store.list("instances").unwrap().len(), 0);
    f.store.reconcile_fleets().unwrap();
    let id = receipt["fleet_id"].as_str().unwrap().to_owned();
    let view = f
        .client()
        .execute(Command::FleetsShow { id: id.clone() })
        .await
        .unwrap();
    assert_eq!(view["current_count"], 2);
    let operation = call(
        &mut mcp,
        "operations_show",
        json!({"id":receipt["operation_id"]}),
    )
    .await;
    assert_eq!(
        operation["result"]["structuredContent"]["state"],
        "completed"
    );
    let mut conflict = fleet_args();
    conflict["plan"]["count"] = json!(3);
    let failure = call(&mut mcp, "fleets_create", conflict).await;
    assert_eq!(failure["result"]["isError"], true);
    assert!(failure.to_string().contains("idempotency_conflict"));
    let stale = call(
        &mut mcp,
        "fleets_scale",
        json!({"id":id,"expected_revision":99,"count":3,"key":"stale"}),
    )
    .await;
    assert_eq!(stale["result"]["isError"], true);
    assert_eq!(f.store.fleet(&id).unwrap()["desired_count"], 2);
}
#[tokio::test]
async fn read_only_mcp_hides_writes_and_rejects_argument_tool_override() {
    let f = Fixture::new().await;
    let mut mcp = McpServer::new(f.client(), false);
    initialize(&mut mcp).await;
    let catalog = mcp
        .handle(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .await
        .unwrap();
    let tools = catalog["result"]["tools"].as_array().unwrap();
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
    assert!(!tools.iter().any(|t| t["name"] == "fleets_create"));
    assert_eq!(
        call(&mut mcp, "fleets_create", fleet_args()).await["error"]["code"],
        -32602
    );
    assert_eq!(
        call(&mut mcp, "snapshot", json!({"tool":"fleets_create"})).await["error"]["code"],
        -32602
    );
    assert_eq!(
        call(&mut mcp, "snapshot", json!({"unexpected":true})).await["error"]["code"],
        -32602
    );
    assert!(f.store.fleets().unwrap().is_empty());
    assert_eq!(
        call(&mut mcp, "presets_list", json!({})).await["result"]["structuredContent"]["presets"]
            [0]["name"],
        "worker"
    );
}
#[tokio::test]
async fn protocol_lifecycle_and_bad_requests_produce_json_rpc_errors() {
    let f = Fixture::new().await;
    let mut mcp = McpServer::new(f.client(), true);
    assert_eq!(
        mcp.handle(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
            .await
            .unwrap()["error"]["code"],
        -32600
    );
    assert_eq!(
        mcp.handle(json!([])).await.unwrap()["error"]["code"],
        -32600
    );
    assert_eq!(
        mcp.handle(json!({"jsonrpc":"2.0","id":{},"method":"ping"}))
            .await
            .unwrap()["error"]["code"],
        -32600
    );
    initialize(&mut mcp).await;
    assert_eq!(
        mcp.handle(json!({"jsonrpc":"2.0","id":7,"method":"unknown"}))
            .await
            .unwrap()["error"]["code"],
        -32601
    );
    assert_eq!(
        call(&mut mcp, "fleets_show", json!({"id":"../snapshot"})).await["result"]["isError"],
        true
    );
    assert_eq!(
        call(&mut mcp, "fleets_show", json!({"id":".."})).await["result"]["isError"],
        true
    );
    assert_eq!(
        call(&mut mcp, "events_list", json!({"after":-1})).await["error"]["code"],
        -32602
    );
    for version in ["2024-11-05", "future-version"] {
        let mut adapter = McpServer::new(f.client(), false);
        let reply = adapter.handle(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":version}})).await.unwrap();
        assert_eq!(
            reply["result"]["protocolVersion"],
            if version == "future-version" {
                "2025-11-25"
            } else {
                version
            }
        );
        adapter
            .handle(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        let reply = call(&mut adapter, "presets_list", json!({})).await;
        assert_eq!(
            reply["result"].get("structuredContent").is_some(),
            version != "2024-11-05"
        );
        assert_eq!(reply["result"]["content"][0]["type"], "text");
    }
}
#[tokio::test]
async fn stdio_framing_preserves_ids_and_does_not_reply_to_notifications() {
    let f = Fixture::new().await;
    let mut mcp = McpServer::new(f.client(), false);
    let input = b"bad json\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\"}\n{\"jsonrpc\":\"2.0\",\"id\":\"p\",\"method\":\"ping\"}\n";
    let mut output = Vec::new();
    mcp.serve(&input[..], &mut output).await.unwrap();
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["error"]["code"], -32700);
    assert_eq!(lines[1], json!({"jsonrpc":"2.0","id":"p","result":{}}));
    let oversized = vec![b' '; ant3_domain::limits::MCP_FRAME_BYTES as usize + 1];
    assert!(
        mcp.serve(&oversized[..], Vec::new())
            .await
            .unwrap_err()
            .to_string()
            .contains("exceeds")
    );
}
#[tokio::test]
async fn wrong_auth_and_bad_ids_do_not_expose_local_credentials() {
    let f = Fixture::new().await;
    std::fs::write(f.root.join("token"), "b".repeat(64)).unwrap();
    let error = f
        .client()
        .execute(Command::Snapshot)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("401: authentication_required"));
    assert!(!error.contains(&"b".repeat(64)));
    std::fs::write(f.root.join("token"), "not a token").unwrap();
    assert!(PlatformClient::local(f.port, &f.root).is_err());
}
#[tokio::test]
async fn cli_creates_inspects_and_terminates_the_same_mcp_fleet() {
    let f = Fixture::new().await;
    let plan = f.root.join("fleet.json");
    std::fs::write(&plan, fleet_args()["plan"].to_string()).unwrap();
    let args = [
        "fleets",
        "create",
        "--file",
        plan.to_str().unwrap(),
        "--key",
        "shared-create",
    ];
    let output = f.cli(&args).await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut mcp = McpServer::new(f.client(), true);
    initialize(&mut mcp).await;
    assert_eq!(
        call(&mut mcp, "fleets_create", fleet_args()).await["result"]["structuredContent"],
        receipt
    );
    f.store.reconcile_fleets().unwrap();
    let id = receipt["fleet_id"].as_str().unwrap();
    let output = f.cli(&["fleets", "show", id]).await;
    let view: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(view["current_count"], 2);
    let output = f
        .cli(&[
            "fleets",
            "terminate",
            id,
            "--expected-revision",
            "1",
            "--key",
            "stop",
        ])
        .await;
    assert!(output.status.success());
    f.store.reconcile_fleets().unwrap();
    assert_eq!(
        call(&mut mcp, "fleets_show", json!({"id":id})).await["result"]["structuredContent"]["state"],
        "terminated"
    );
    let output = f.cli(&["fleets", "show", "../snapshot"]).await;
    assert!(!output.status.success());
}
#[tokio::test]
async fn cli_mcp_subprocess_emits_only_protocol_on_stdout() {
    let f = Fixture::new().await;
    let port = f.port.to_string();
    let root = f.root.clone();
    let output = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ant3"))
            .args(["mcp", "serve", "--port", &port, "--data-dir"])
            .arg(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n")
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"jsonrpc":"2.0","id":1,"result":{}})
    );
    assert!(output.stderr.is_empty());
}
#[tokio::test]
async fn transport_flushes_each_response_before_eof() {
    use tokio::io::AsyncWriteExt;
    let f = Fixture::new().await;
    let (mut peer, stream) = tokio::io::duplex(4096);
    let (reader, writer) = tokio::io::split(stream);
    let mut server = McpServer::new(f.client(), false);
    let task = tokio::spawn(async move {
        server
            .serve(tokio::io::BufReader::new(reader), writer)
            .await
    });
    peer.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n")
        .await
        .unwrap();
    let mut result = vec![0u8; 100];
    let count = tokio::time::timeout(std::time::Duration::from_secs(2), peer.read(&mut result))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&result[..count]).unwrap()["id"],
        9
    );
    drop(peer);
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn inherited_parameterized_presets_use_one_contract_across_cli_mcp_and_http() {
    let f = Fixture::new().await;
    let definition = json!({"name":"derived","version":"1","extends":{"name":"worker","version":"1"},"objective":"Inspect {{topic}}","plugins":[],"parameters_schema":{"type":"object","properties":{"topic":{"type":"string","minLength":1}},"required":["topic"],"additionalProperties":false}});
    let path = f.root.join("derived.json");
    std::fs::write(&path, definition.to_string()).unwrap();
    let output = f
        .cli(&["presets", "publish", "--file", path.to_str().unwrap()])
        .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let published: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(published["instructions"], "inspect");
    assert_eq!(published["extends"]["name"], "worker");
    let mut mcp = McpServer::new(f.client(), true);
    initialize(&mut mcp).await;
    let replay = call(&mut mcp, "presets_publish", json!({"preset":definition})).await;
    assert_eq!(replay["result"]["structuredContent"], published);
    let bad=call(&mut mcp,"fleets_create",json!({"plan":{"preset_name":"derived","preset_version":"1","count":1,"parameters":{"extra":"wrong"}},"key":"parameterized"})).await;
    assert_eq!(bad["result"]["isError"], true);
    assert_eq!(f.store.capacity().unwrap()["reserved"], 0);
    let plan = json!({"preset_name":"derived","preset_version":"1","count":1,"parameters":{"topic":"Ant³"}});
    let accepted = call(
        &mut mcp,
        "fleets_create",
        json!({"plan":plan,"key":"parameterized"}),
    )
    .await;
    assert_eq!(accepted["result"]["isError"], false);
    let path = f.root.join("fleet.json");
    std::fs::write(&path, plan.to_string()).unwrap();
    let output = f
        .cli(&[
            "fleets",
            "create",
            "--file",
            path.to_str().unwrap(),
            "--key",
            "parameterized",
        ])
        .await;
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        accepted["result"]["structuredContent"]
    );
    f.store.reconcile_fleets().unwrap();
    let instances = f.store.list("instances").unwrap();
    assert_eq!(instances[0]["snapshot"]["objective"], "Inspect Ant³");
    let mut typo = definition.clone();
    typo["typo"] = true.into();
    assert!(
        f.client()
            .execute(Command::PresetsPublish { preset: typo })
            .await
            .is_err()
    );
}

#[tokio::test]
async fn durable_messages_share_http_cli_mcp_identity_idempotency_and_readonly_guards() {
    use ant3_platform::{domain::Spawn, messaging::MessageInput};
    let f = Fixture::new().await;
    let agent = f
        .store
        .spawn(
            &Spawn {
                preset_name: "worker".into(),
                preset_version: "1".into(),
                count: 1,
            },
            "messages",
        )
        .unwrap()["instance_ids"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let input = json!({"text":"跨入口消息 🧪"});
    let path = f.root.join("message.json");
    std::fs::write(&path, input.to_string()).unwrap();
    let output = f
        .cli(&[
            "messages",
            "send",
            &agent,
            "--file",
            path.to_str().unwrap(),
            "--key",
            "same-message",
        ])
        .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    let replay = f
        .client()
        .execute(Command::MessagesSend {
            id: agent.clone(),
            input: serde_json::from_value::<MessageInput>(input.clone()).unwrap(),
            key: "same-message".into(),
        })
        .await
        .unwrap();
    assert_eq!(receipt, replay);
    let mut mcp = McpServer::new(f.client(), true);
    initialize(&mut mcp).await;
    assert_eq!(
        call(
            &mut mcp,
            "messages_send",
            json!({"id":agent,"input":input,"key":"same-message"})
        )
        .await["result"]["structuredContent"],
        receipt
    );
    let id = receipt["id"].as_str().unwrap();
    assert_eq!(
        call(&mut mcp, "messages_show", json!({"id":id})).await["result"]["structuredContent"]["sender_kind"],
        "operator"
    );
    let list = call(
        &mut mcp,
        "messages_list",
        json!({"instance_id":agent,"direction":"inbox","limit":1}),
    )
    .await;
    assert_eq!(list["result"]["structuredContent"]["messages"][0]["id"], id);
    let mut readonly = McpServer::new(f.client(), false);
    initialize(&mut readonly).await;
    assert_eq!(
        call(
            &mut readonly,
            "messages_send",
            json!({"id":agent,"input":input,"key":"write"})
        )
        .await["error"]["code"],
        -32602
    );
    assert_eq!(
        call(
            &mut readonly,
            "messages_action",
            json!({"id":id,"action":"discard","note":"x","key":"write"})
        )
        .await["error"]["code"],
        -32602
    );
    let http = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{}", f.port);
    assert_eq!(
        http.get(format!("{base}/api/v1/messages"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let response = http
        .post(format!("{base}/api/v1/agent-instances/{agent}/messages"))
        .bearer_auth("a".repeat(64))
        .header("Idempotency-Key", "spoof")
        .json(&json!({"text":"spoof","sender_kind":"agent","source_run_id":"fake"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 422);
    let discarded = call(
        &mut mcp,
        "messages_action",
        json!({"id":id,"action":"discard","note":"operator checked","key":"discard"}),
    )
    .await;
    assert_eq!(
        discarded["result"]["structuredContent"]["delivery_state"],
        "discarded"
    );
    assert_eq!(f.store.recent_messages().unwrap().len(), 1);
}

#[tokio::test]
async fn board_review_via_cli_and_http_preserves_feedback_and_rejects_unauthenticated_requests() {
    let f = Fixture::new().await;
    let task = f
        .store
        .publish_board_task(
            &ant3_domain::board::PublishInput {
                title: "human review".into(),
                instructions: "inspect evidence".into(),
                acceptance: "cite sources".into(),
        verification: None,
        energy_budget: None,
    },
            "review-task",
        )
        .unwrap();
    let task_id = task["id"].as_str().unwrap();
    f.store
        .provision_board_task(task_id, "worker", "1", "test")
        .unwrap();
    let run = f.store.claim().unwrap().unwrap();
    let run_id = run["id"].as_str().unwrap();
    f.store.claim_board_task(run_id, task_id).unwrap();
    f.store
        .finish(
            run_id,
            run["instance_id"].as_str().unwrap(),
            "completed",
            json!({"output":"evidence"}),
        )
        .unwrap();
    f.store.reconcile_board().unwrap();
    let review =
        json!({"run_id":run_id,"decision":"changes_requested","feedback":"include source dates"});
    let path = f.root.join("review.json");
    std::fs::write(&path, review.to_string()).unwrap();
    let cli = f
        .cli(&[
            "board",
            "review",
            task_id,
            "--file",
            path.to_str().unwrap(),
            "--key",
            "review-cli",
        ])
        .await;
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let reopened: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(reopened["review_state"], "changes_requested");
    assert_eq!(reopened["reviews"][0]["feedback"], "include source dates");
    let repeated = f
        .client()
        .execute(
            serde_json::from_value(
                json!({"tool":"board_review","id":task_id,"input":review,"key":"review-cli"}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(repeated, reopened);
    let unauthorized = reqwest::Client::new()
        .post(format!(
            "http://127.0.0.1:{}/api/v1/board/tasks/{task_id}/review",
            f.port
        ))
        .header("Idempotency-Key", "unauthorized")
        .json(&review)
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), 401);
    assert_eq!(f.store.board_task(task_id).unwrap()["state"], "pending");
}

#[tokio::test]
async fn worker_cli_joins_and_answers_a_portable_child() {
    use ant3_link::{AccessStore, Gateway, Routes};
    use ant3_platform::board::{PublishInput, SplitInput};
    use axum::{Json, Router, routing::post};
    use std::{io::Write, process::{Command as Process, Stdio}, time::Duration};

    let fixture = Fixture::new().await;
    let gateway = Gateway::start(
        &["127.0.0.1:0".parse().unwrap()],
        fixture.port, "a".repeat(64), AccessStore::open(&fixture.root).unwrap(),
        &tokio::runtime::Handle::current(),
    ).unwrap();
    let access = AccessStore::open(&fixture.root).unwrap();
    let routes = Routes::new([format!("http://{}", gateway.addresses()[0])]).unwrap();
    let invitation = access.create_worker_invite(&routes, "CLI test", 60).unwrap();

    let model = Router::new().route("/v1/chat/completions", post(|Json(body): Json<Value>| async move {
        assert!(body["messages"].to_string().contains("Portable child"));
        Json(json!({"choices":[{"message":{"content":"Answer from the execution device"},"finish_reason":"stop"}]}))
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let model_server = tokio::spawn(async move { axum::serve(listener, model).await.unwrap() });

    let store = &fixture.store;
    let task = |title: &str| PublishInput {
        title: title.into(), instructions: "Read the supplied prompt".into(),
        acceptance: "Return evidence".into(), verification: None, energy_budget: None,
    };
    let root = store.publish_board_task(&task("Owner board"), "root").unwrap();
    let root = root["id"].as_str().unwrap();
    store.provision_board_task(root, "worker", "1", "test").unwrap();
    let run = store.claim().unwrap().unwrap();
    let run_id = run["id"].as_str().unwrap();
    store.claim_board_task(run_id, root).unwrap();
    let split = store.split_board_task_with_portability(
        run_id, &SplitInput { tasks: vec![task("Portable child")] }, "split", &[0],
    ).unwrap();
    store.finish(run_id, run["instance_id"].as_str().unwrap(), "completed", json!({})).unwrap();
    store.reconcile_board().unwrap();
    let child = split["task_ids"][0].as_str().unwrap();
    store.provision_board_task(child, "worker", "1", "test").unwrap();

    let data = fixture.root.join("execution-device");
    let executable = env!("CARGO_BIN_EXE_ant3");
    let join_data = data.clone();
    tokio::task::spawn_blocking(move || {
        let mut process = Process::new(executable)
            .args(["worker", "join", "--data-dir"])
            .arg(join_data).stdin(Stdio::piped()).spawn().unwrap();
        writeln!(process.stdin.take().unwrap(), "{}", invitation.url).unwrap();
        assert!(process.wait().unwrap().success());
    }).await.unwrap();

    let worker_command = |operation: &str| {
        let data = data.clone();
        let operation = operation.to_owned();
        tokio::task::spawn_blocking(move || {
            let output = Process::new(executable)
                .args(["--json", "worker", &operation, "--data-dir"])
                .arg(data)
                .output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let value: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(value.get("token").is_none());
            value
        })
    };
    assert_eq!(worker_command("status").await.unwrap()["session"], "accepted");

    let mut worker = Process::new(executable)
        .args(["worker", "run", "--data-dir"]).arg(&data)
        .env("ANT3_OPENAI_COMPATIBLE_MODEL", "test-worker")
        .env("ANT3_OPENAI_COMPATIBLE_BASE_URL", model_url)
        .env("ANT3_OPENAI_COMPATIBLE_API_KEY", "mock")
        .env_remove("ANT3_OPENAI_RESPONSES_MODEL")
        .env_remove("ANT3_ANTHROPIC_MODEL")
        .spawn().unwrap();
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            store.reconcile_board().unwrap();
            let task = store.board_task(child).unwrap();
            if task["state"] == "completed" {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }).await;
    let _ = worker.kill();
    let _ = worker.wait();
    model_server.abort();
    let task = result.unwrap();
    assert_eq!(task["root_id"], root);
    assert_eq!(task["result"]["output"], "Answer from the execution device");
    assert_eq!(worker_command("leave").await.unwrap()["paired"], false);
    assert_eq!(worker_command("status").await.unwrap()["paired"], false);
    assert!(access.access_entries().unwrap().is_empty());

}

#[tokio::test]
async fn cli_publishes_and_retrieves_task_files() {
    let fixture = Fixture::new().await;
    let task_file = fixture.root.join("task.json");
    let attachment = fixture.root.join("input.dat");
    let downloaded = fixture.root.join("downloaded.dat");
    let bytes = [0, 42, 127, 255];
    std::fs::write(&task_file, json!({
        "title":"CLI attachment test", "instructions":"Inspect the file", "acceptance":"Return evidence"
    }).to_string()).unwrap();
    std::fs::write(&attachment, bytes).unwrap();
    let publish = [
        "board", "publish", "--file", task_file.to_str().unwrap(), "--key", "attachment",
        "--attach", attachment.to_str().unwrap(),
    ];
    let created = fixture.cli(&publish).await;
    assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
    let task: Value = serde_json::from_slice(&created.stdout).unwrap();
    let id = task["id"].as_str().unwrap();
    let retried = fixture.cli(&publish).await;
    assert_eq!(retried.stdout, created.stdout);
    let output = fixture.cli(&[
        "board", "attachment", id, "--position", "0", "--output", downloaded.to_str().unwrap(),
    ]).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(std::fs::read(&downloaded).unwrap(), bytes);
    let output = fixture.cli(&[
        "board", "attachment", id, "--position", "0", "--output", downloaded.to_str().unwrap(),
    ]).await;
    assert!(!output.status.success());
    assert_eq!(std::fs::read(&downloaded).unwrap(), bytes);
}

#[tokio::test]
async fn cli_configures_a_model_and_lists_and_downloads_a_delivery() {
    let fixture = Fixture::new().await;
    let config = fixture.root.join("model.json");
    std::fs::write(&config, json!({
        "protocol":"openai-compatible", "name":"CLI fixture",
        "base_url":"http://127.0.0.1:1/v1", "models":["fixture"],
        "api_key":"fixture-secret"
    }).to_string()).unwrap();

    let json_cli = |args: Vec<String>| {
        let f = &fixture;
        async move {
            let args = args.iter().map(String::as_str).collect::<Vec<_>>();
            let output = f.cli(&args).await;
            assert!(output.status.success(), "{args:?} {}", String::from_utf8_lossy(&output.stderr));
            assert!(!String::from_utf8_lossy(&output.stdout).contains("fixture-secret"));
            serde_json::from_slice::<Value>(&output.stdout).unwrap()
        }
    };
    let saved = json_cli(vec!["models".into(), "save".into(), "--file".into(), config.to_str().unwrap().into()]).await;
    let id = saved["model_services"][0]["id"].as_str().unwrap();
    let listed = json_cli(vec!["models".into(), "list".into()]).await;
    assert_eq!(listed["model_services"][0]["name"], "CLI fixture");
    assert!(json_cli(vec!["models".into(), "remove".into(), id.into()]).await["model_services"].as_array().unwrap().is_empty());

    let store = &fixture.store;
    let task = store.publish_board_task(&serde_json::from_value(json!({
        "title":"CLI delivery test", "instructions":"Produce a report", "acceptance":"Evidence"
    })).unwrap(), "delivery").unwrap();
    let task_id = task["id"].as_str().unwrap();
    store.provision_board_task(task_id, "worker", "1", "test").unwrap();
    let run = store.claim().unwrap().unwrap();
    let run_id = run["id"].as_str().unwrap();
    store.claim_board_task(run_id, task_id).unwrap();
    let artifact = store.publish_workspace_artifact(
        run_id, &serde_json::from_value(json!({"name":"report","value":{"ok":true}})).unwrap(),
        "report", |_, _| unreachable!(),
    ).unwrap();
    let artifact_id = artifact["id"].as_str().unwrap();
    store.finish(run_id, run["instance_id"].as_str().unwrap(), "completed", json!({})).unwrap();
    store.reconcile_board().unwrap();
    assert_eq!(json_cli(vec!["deliveries".into(), "work".into()]).await["items"][0]["id"], task_id);
    assert_eq!(json_cli(vec!["deliveries".into(), "files".into()]).await["items"][0]["id"], artifact_id);
    let downloaded = fixture.root.join("report.json");
    json_cli(vec!["deliveries".into(), "download".into(), artifact_id.into(), "--output".into(), downloaded.to_str().unwrap().into()]).await;
    assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(downloaded).unwrap()).unwrap(), json!({"ok":true}));
}
