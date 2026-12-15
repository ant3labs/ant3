use super::*;
fn ctx() -> Context {
    Context {
        run_id: "run".into(),
        source: "test".into(),
        event_id: "e".into(),
        task: "test".into(),
        original_text: String::new(),
        metadata: Value::Null,
    }
}
async fn call(tool: &dyn Tool, args: Value) -> Result<ToolOutput> {
    tool.execute(&ctx(), args, CancellationToken::new()).await
}

#[tokio::test]
async fn render_act_verify_and_attach_only_to_the_originating_run() {
    let frames = Frames::default();
    let browser = browser::Browser::new(frames.clone());
    let html = r#"<html><body><input id="title"><button id="save">Save</button><p id="status">empty</p><script>
    document.getElementById("save").addEventListener("click",()=>{document.getElementById("status").textContent="saved "+document.getElementById("title").value;});
    </script></body></html>"#;
    let page = call(
        &browser,
        json!({"action":"open","html":html,"width":480,"height":320}),
    )
    .await
    .unwrap()
    .content;
    let old = &page["elements"][1]["ref"];
    assert!(old.is_string(), "{page}");
    let updated = call(
        &browser,
        json!({"action":"fill","selector":"#title","value":"draft"}),
    )
    .await
    .unwrap()
    .content;
    assert_eq!(updated["elements"][0]["value"], "draft");
    assert!(
        call(&browser, json!({"action":"click","element_ref":old}))
            .await
            .is_err()
    );
    let result = call(
        &browser,
        json!({"action":"click","element_ref":updated["elements"][1]["ref"]}),
    )
    .await
    .unwrap();
    assert!(result.changed);
    let check = call(&browser, json!({"action":"extract","selector":"#status"}))
        .await
        .unwrap()
        .content;
    assert_eq!(check["rows"][0]["text"], "saved draft");
    let output = call(&browser, json!({"action":"screenshot"}))
        .await
        .unwrap();
    assert!(output.content["frame_id"].is_string());
    assert!(!output.content.to_string().contains("iVBOR"));
    let call_info = Call {
        name: "browser".into(),
        id: "frame".into(),
        arguments: json!({"action":"screenshot"}),
    };
    let mut input = ModelInput {
        system: String::new(),
        text: String::new(),
        tools: vec![],
        turns: vec![Turn::Tools(vec![Observation {
            call: call_info,
            output,
        }])],
    };
    Frames::default().attach(&mut input);
    assert_eq!(input.turns.len(), 1);
    frames.attach(&mut input);
    let Turn::Context(v) = &input.turns[1] else {
        panic!()
    };
    assert_eq!(v["call_id"], "frame");
    assert!(v["ant3_image"].as_str().unwrap().starts_with("iVBOR"));
    call(&browser, json!({"action":"close"})).await.unwrap();
    assert!(call(&browser, json!({"action":"snapshot"})).await.is_err());
}
#[tokio::test]
async fn restricted_inputs_and_cancellation() {
    let b = browser::Browser::new(Frames::default());
    for url in [
        "file:///etc/hosts",
        "https://user:pw@example.com/",
        "javascript:alert(1)",
    ] {
        assert!(call(&b, json!({"action":"open","url":url})).await.is_err())
    }
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(
        b.execute(&ctx(), json!({"action":"open","html":"x"}), cancel)
            .await
            .is_err()
    );
    for name in ["computer_use", "browser"] {
        let mut p = permissions::ExecutionPermissions::default();
        assert!(permissions::ApprovalMode::Ask.asks_for(name));
        assert!(permissions::ApprovalMode::Auto.asks_for(name));
        assert!(p.allows(name));
        p.external = false;
        assert!(!p.allows(name));
    }
}
#[cfg(all(target_os = "macos", feature = "desktop"))]
#[tokio::test]
async fn desktop_catalog_and_missing_observation() {
    let desktop = desktop::Desktop::new(Frames::default());
    let status = call(&desktop, json!({"action":"permissions"}))
        .await
        .unwrap();
    assert!(status.content["accessibility"].is_boolean());
    assert!(status.content["screen_recording"].is_boolean());
    eprintln!("CUA test process permissions: {}", status.content);
    let spec = call(
        &desktop,
        json!({"action":"describe","tool":"get_window_state"}),
    )
    .await
    .unwrap();
    assert_eq!(spec.content["tools"][0]["name"], "get_window_state");
    assert!(
        call(
            &desktop,
            json!({"action":"click","arguments":{"pid":1,"window_id":1}})
        )
        .await
        .is_err()
    );
    call(&desktop, json!({"action":"close"})).await.unwrap();
}

#[tokio::test]
#[ignore = "requires outbound HTTPS"]
async fn public_browser_page() {
    let browser = browser::Browser::new(Frames::default());
    let result = call(
        &browser,
        json!({"action":"open","url":"https://example.com/"}),
    )
    .await
    .unwrap();
    assert_eq!(result.content["status"],200);
    assert_eq!(result.content["title"],"Example Domain");
    let body = result.content["text"].as_str().unwrap();
    assert!(body.contains("documentation"));
    assert!(!body.contains("svg{display"));
}

#[tokio::test]
async fn render_timed_svg_and_check_region_without_network() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let tools = files::tools(Frames::default(), &Store::memory().unwrap(), root.clone());
    if tools.is_empty() {return}
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("sample.svg"),r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200"><circle cy="50" r="15"><animate attributeName="cx" from="20" to="320" dur="1s" repeatCount="indefinite"/></circle></svg>"#).unwrap();
    let tool = tools.iter().find(|t| t.spec().name=="render_preview").unwrap();
    let reply=call(tool.as_ref(),json!({"path":"sample.svg","times_ms":[0,500,500]})).await.unwrap().content;
    std::fs::remove_dir_all(root).unwrap();
    assert!(reply["frame_id"].is_string(),"{reply}");
    assert!(reply["differences"][0]["changed_pixels"].as_i64().unwrap()>100);
    assert_eq!(reply["differences"][1]["changed_pixels"],0);
}

#[tokio::test]
async fn tabs_hold_independent_state_and_download_without_overwriting() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&root).unwrap();
    let browser = browser::Browser::new(Frames::default()).with_store(Store::memory().unwrap(),root.clone());
    let a=call(&browser,json!({"action":"open","html":"<p>first</p>"})).await.unwrap().content;
    let b=call(&browser,json!({"action":"new_tab","html":"<a href='data:text/plain;base64,aGk='>download</a>"})).await.unwrap().content;
    assert_ne!(a["tab_id"],b["tab_id"]);
    let download=json!({"action":"download","selector":"a","path":"a.txt"});
    call(&browser,download.clone()).await.unwrap();
    assert!(call(&browser,download).await.is_err());
    assert_eq!(std::fs::read(root.join("a.txt")).unwrap(),b"hi");
    let verify=json!({"action":"verify","selector":"p","expected":"first"});
    assert!(call(&browser,verify.clone()).await.is_err());
    call(&browser,json!({"action":"session","tab_id":a["tab_id"]})).await.unwrap();
    assert_eq!(call(&browser,verify).await.unwrap().content["verified"],true);
    assert!(call(&browser,json!({"action":"upload","path":"a.txt","selector":"input","origin":"https://example.org"})).await.is_err());
    std::fs::remove_dir_all(root).unwrap();
}
