use super::*;

#[test]
fn pdf_phrase_preserves_original_offsets_across_layout_whitespace() {
    let mut source = page(source_url("https://example.org/p.pdf",None).unwrap(),
        "前言 limited  \n\u{a0}shipments 尾 limited\tshipments");
    let query = json!({"find":"limited shipments"});
    assert_eq!(source.page(&query).unwrap()["found"],false);
    source.pdf = Some(Arc::from(&b"%PDF-"[..]));
    let first = source.page(&query).unwrap();
    assert_eq!(first["found"],true);
    let start = first["match_byte"].as_u64().unwrap() as usize;
    let end = first["next_match_byte"].as_u64().unwrap() as usize;
    assert_eq!(&source.text[start..end],"limited  \n\u{a0}shipments");
    let second = source.page(&json!({"find":"limited shipments","byte_offset":end})).unwrap();
    assert_eq!(second["match_byte"],source.text.rfind("limited").unwrap());
    assert_eq!(second["next_match_byte"],source.text.len());
    assert_eq!(source.page(&json!({"find":"limited shipments","byte_offset":source.text.len()})).unwrap()["found"],false);
}

#[test]
fn legacy_web_text_needs_an_explicit_encoding() {
    let (raw, _, _) = encoding_rs::GBK.encode("内容核验");
    assert!(decode_page(raw.to_vec(), "text/plain", false).is_err());
    assert_eq!(decode_page(raw.to_vec(), "text/html; charset=gb2312", false).unwrap(), "内容核验");
    let mut html = b"<META charset='GBK'>".to_vec();
    html.extend_from_slice(&raw);
    assert!(decode_page(html, "text/html", false).unwrap().ends_with("内容核验"));
    assert_eq!(decode_page(vec![65,0xe4,0xb8], "text/plain", true).unwrap(), "A");
}

#[test]
fn redirect_hints_do_not_forward_queries_or_authorize_new_hosts() {
    let url = source_url("https://example.org/a",None).unwrap();
    assert_eq!(redirect_hint(&url,"//www.example.org/b?token=secret#private").as_deref(),Some("https://www.example.org/b"));
    for target in ["/b","http://example.org","https://127.0.0.1","https://host.local/","https://a:b@other.org"] {
        assert!(redirect_hint(&url,target).is_none());
    }
}

#[test]
fn ranking_survives_reopen_without_reseeding_observations() {
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("ant3.db");
    {
        let store = Store::open(&path).unwrap();
        store
            .observe_site("docs.example.org", "readable", None)
            .unwrap();
        store
            .observe_site("docs.example.org", "useful", Some("technical"))
            .unwrap();
        store.observe_site("cn.bing.com", "timeout", None).unwrap();
    }
    {
        let store = Store::open(&path).unwrap();
        let sources = store.information_sources(&json!({})).unwrap();
        assert_eq!(sources["sources"].as_array().unwrap().len(), 18);
        assert_eq!(sources["sources"][0]["domain"], "docs.example.org");
        let next = search::endpoints(&store, &json!({"query":"test"}), None).unwrap();
        assert_ne!(next[0].host, "cn.bing.com");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
fn action(name: &'static str) -> Action {
    Action {
        store: Store::memory().unwrap(),
        run: "test".into(),
        root: std::env::temp_dir(),
        name,
        sessions: Default::default(),
        sources: Default::default(),
        useful: Default::default(),
    }
}
fn page(url: reqwest::Url, text: &str) -> WebSource {
    WebSource {
        pdf:None,
        resolved_url: None,
        markdown: Default::default(),
        url: url.into(),
        text: text.into(),
        media: "text/html".into(),
        eligible: false,
        api_query_digest: None,
        incomplete: false,
        digest: ant3_platform::workspaces::digest(text.as_bytes()),
    }
}

#[tokio::test]
async fn fallback_pinning_and_cooldown() {
    let tool = action("web_search");
    let query = json!({"query":"北京 & abc #1"});
    let fake = async |url: reqwest::Url, _: Option<&str>| {
        if url.domain() == Some("cn.bing.com") {
            return Err(Error::new("web_timeout"));
        }
        assert_eq!(url.query_pairs().next().unwrap().1, "北京 & abc #1");
        Ok(page(
            url,
            "<div class='g'><a href='https://example.org/a'><h3>Result</h3></a><p>Text</p></div>",
        ))
    };
    let result = tool
        .request_with(&query, CancellationToken::new(), fake)
        .await
        .unwrap();
    assert_eq!(result["attempts"][0]["error"], "web_timeout");
    assert_eq!(result["results"][0]["url"], "https://example.org/a");
    assert_eq!(result["results"][0]["snippet"], "Text");
    let next = search::endpoints(&tool.store, &query, None).unwrap();
    assert_eq!(next[0].host, result["engine"]);
    let err = tool
        .request_with(
            &json!({"query":"abc","engine":"cn.bing.com"}),
            CancellationToken::new(),
            fake,
        )
        .await
        .err()
        .unwrap();
    assert_eq!(err.details["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(blocked("<form id='challenge-form'>"), Some("challenge"));
    let custom =
        search::endpoints(&tool.store, &query, Some("https://engine.org/".into())).unwrap();
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0].host, "engine.org");
}

#[tokio::test]
async fn passages_share_one_document_until_refresh() {
    use ant3_platform::board::PublishInput;
    let mut tool = action("web_fetch");
    let store = &tool.store;
    store.seed_builtin_presets(&Protocol::Demo).unwrap();
    let task = store
        .publish_board_task(
            &PublishInput {
                title: "Test".into(),
                instructions: "Collect evidence".into(),
                acceptance: "Cite it".into(),
                verification: None,
                energy_budget: None,
            },
            "new",
        )
        .unwrap();
    let id = task["id"].as_str().unwrap();
    let (name, version) = AntKind::Soldier.preset();
    store
        .provision_board_task(id, name, version, "test")
        .unwrap();
    tool.run = store.claim().unwrap().unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    store.claim_board_task(&tool.run, id).unwrap();
    let url = "https://example.org/report";
    let first = tool
        .request_with(
            &json!({"url":url,"find":"first","max_bytes":512}),
            CancellationToken::new(),
            async |url, _| {
                Ok(page(
                    url,
                    &format!("<p>first {} last</p>", "x".repeat(2000)),
                ))
            },
        )
        .await
        .unwrap();
    assert_eq!(first["truncated"], true);
    let next = tool
        .request_with(
            &json!({"url":url,"find":"last","max_bytes":512}),
            CancellationToken::new(),
            async |_, _| panic!("repeated network fetch"),
        )
        .await
        .unwrap();
    assert_eq!(next["digest"], first["digest"]);
    assert_eq!(next["reuse_scope"], "run");
    assert!(next["reused_at"].is_number() && next["found"] == true);
    let fresh = tool
        .request_with(
            &json!({"url":url,"refresh":true}),
            CancellationToken::new(),
            async |url, _| Ok(page(url, "<p>new version</p>")),
        )
        .await
        .unwrap();
    assert_ne!(fresh["digest"], first["digest"]);
    assert!(fresh["reused_at"].is_null());
}

#[tokio::test]
async fn unrelated_results_fall_back_and_repeated_leads_prompt_synthesis() {
    let tool = action("web_search");
    let fake = async |url: reqwest::Url, _: Option<&str>| {
        let title = if url.domain() == Some("cn.bing.com") {
            "Unrelated"
        } else {
            "月球探测器"
        };
        Ok(page(
            url,
            &format!("<div class='g'><a href='https://example.org/a'><h3>{title}</h3></a></div>"),
        ))
    };
    let query = json!({"query":"月球探测器 轨道"});
    let result = tool
        .request_with(&query, CancellationToken::new(), fake)
        .await
        .unwrap();
    assert_eq!(result["attempts"][0]["outcome"], "weak_match");
    assert_eq!(result["results"][0]["title"], "月球探测器");
    assert_eq!(result["new_urls"], 1);
    for i in 0..2 {
        let pinned = tool
            .request_with(
                &json!({"query":"quartz","engine":"cn.bing.com"}),
                CancellationToken::new(),
                fake,
            )
            .await
            .unwrap();
        assert_eq!(pinned["attempts"].as_array().unwrap().len(), 1);
        assert_eq!(pinned["weak_match"], true);
        assert_eq!(pinned["guidance"].is_string(), i == 1);
    }
}

#[tokio::test]
async fn observed_digest_survives_body_eviction_without_trusting_new_labels() {
    let tool = action("web_fetch");
    let mut first = Value::Null;
    for i in 0..12 {
        let result = tool
            .request_with(
                &json!({"url":format!("https://example.org/{i}")}),
                CancellationToken::new(),
                async |url, _| Ok(page(url, &format!("<p>Document {i}</p>"))),
            )
            .await
            .unwrap();
        if i == 0 {
            first = result["digest"].clone();
        }
    }
    assert_eq!(tool.sources.lock().await.len(), 8);
    let receipt = tool
        .record_source(&json!({"digest":first,"topics":["invented"]}))
        .await
        .unwrap();
    assert_eq!(receipt["domain"], "example.org");
    assert!(
        !tool
            .store
            .information_sources(&json!({}))
            .unwrap()
            .to_string()
            .contains("invented")
    );
}

#[tokio::test]
async fn readable_origins_and_feedback_are_bounded_to_real_observations() {
    let tool = action("web_fetch");
    let body = "<article><style>nope</style><h1>Evidence</h1><a href='/read'>source</a></article>";
    let args = json!({"url":"https://docs.example.org/private?q=secret"});
    let receipt = tool
        .request_with(&args, CancellationToken::new(), async |url, _| {
            Ok(page(url, body))
        })
        .await
        .unwrap();
    let text = receipt["text"].as_str().unwrap();
    assert!(text.contains("https://docs.example.org/read") && !text.contains("nope"));
    assert!(tool.record_source(&json!({"digest":"fake"})).await.is_err());
    let bare = receipt["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap()
        .to_uppercase();
    assert!(
        tool.record_source(&json!({"digest":"0".repeat(64)}))
            .await
            .is_err()
    );
    assert!(tool.record_source(&json!({"digest":&bare[..8]})).await.is_err());
    let feedback = json!({"digest":&bare[..43],"kind":"technical",
        "topics":["source","secret","https://docs.example.org","source"]});
    tool.record_source(&feedback).await.unwrap();
    tool.record_source(&feedback).await.unwrap();
    let list = tool
        .store
        .information_sources(&json!({"kind":"technical"}))
        .unwrap();
    let first = &list["sources"][0];
    assert_eq!(first["domain"], "docs.example.org");
    assert_eq!(first["useful"], 1);
    assert_eq!(first["topics"], json!(["source"]));
    assert!(!list.to_string().contains("secret"));
    assert!(!list.to_string().contains("Evidence"));
}

#[test]
fn local_candidates_rank_relevant_origins_and_demote_recent_failures() {
    let store = Store::memory().unwrap();
    let candidates = store.source_candidates("研究开源许可证").unwrap();
    assert_eq!(candidates[0][0], "github.com");
    assert_eq!(candidates.len(), 8);
    store.observe_site("github.com", "timeout", None).unwrap();
    let candidates = store.source_candidates("研究开源许可证").unwrap();
    assert_eq!(candidates.last().unwrap()[0], "github.com");
    for i in 0..60 {
        let host = format!("site{i}.example.org");
        store.observe_site(&host, "readable", None).unwrap();
        store.mark_useful_site(&host, None, &["开源"]).unwrap();
    }
    let candidates = store.source_candidates("site59.example.org 开源").unwrap();
    assert_eq!(candidates[0][0], "site59.example.org");
    assert_eq!(candidates.len(), 12);
    assert_eq!(
        candidates
            .iter()
            .filter(|entry| entry[6] == "builtin")
            .count(),
        8
    );
    store
        .mark_useful_site("site59.example.org", None, &["AI"])
        .unwrap();
    assert_eq!(
        store.source_candidates("查一下AI研究").unwrap()[0][0],
        "site59.example.org"
    );
    assert_eq!(store.source_candidates("email").unwrap().len(), 8);
    assert_eq!(
        store.source_candidates("开源").unwrap()[0][0],
        "site59.example.org"
    );
    assert_eq!(store.source_candidates("无关").unwrap().len(), 8);
}

#[test]
fn deepseek_search_follows_provider_schema_and_keeps_results_bounded() {
    let url = reqwest::Url::parse("https://api.deepseek.com/v1/tools/search").unwrap();
    let request = api::request(&reqwest::Client::new(), url.clone(), "DeepSeek V4 发布", "example_key")
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(request.method(), reqwest::Method::POST);
    assert_eq!(request.headers()["authorization"], "Bearer example_key");
    assert_eq!(request.headers()["content-type"], "application/json");
    let body: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(body, json!({"query":"DeepSeek V4 发布","count":12,"need_content":false}));

    let mut doc = page(
        url,
        r#"{"results":[{"rerank_score":2.4,"title":"DeepSeek V4 发布","url":"https://example.com/deepseek-v4","snippet":"DeepSeek V4 已上线","summary":"较长摘要","content":"","site_name":"Example News","site_icon":null,"date":"2026-06-01T00:00:00+00:00","authority":3},{"rerank_score":1.0,"title":"No snippet","url":"https://example.org/b","snippet":"  ","summary":"Fallback summary","content":"Body","site_name":null,"site_icon":null,"date":null,"authority":-1},{"title":"bad","url":"file:///x"}]}"#,
    );
    doc.media = "application/json".into();
    doc.api_query_digest = Some("abc".into());
    let result = view(&doc, &json!({"byte_offset":0}), true).unwrap();
    let rows = result["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["snippet"], "DeepSeek V4 已上线");
    assert_eq!(rows[1]["snippet"], "Fallback summary");
    assert!(!result.to_string().contains("authority"));
}

#[test]
fn deepseek_model_service_supplies_search_endpoint_and_key_without_exposing_it() {
    let store = Store::memory().unwrap();
    assert_eq!(
        api::resolve_endpoint(&store, None).unwrap_err().code,
        "search_api_not_configured"
    );
    store
        .save_model_service(ant3_platform::store::ModelServiceInput {
            id: None,
            protocol: Protocol::OpenaiResponses,
            name: "DeepSeek 官方".into(),
            base_url: "https://api.deepseek.com".into(),
            models: vec!["deepseek-flash".into()],
            default_model: Some("deepseek-flash".into()),
            api_key: Some("deepseek-test-key".into()),
        })
        .unwrap();
    let url = api::resolve_endpoint(&store, None).unwrap();
    assert_eq!(url.as_str(), "https://api.deepseek.com/v1/tools/search");
    assert_eq!(
        api::resolve_token(&store, &url, None).unwrap(),
        "deepseek-test-key"
    );
    assert_eq!(
        api::resolve_token(&store, &url, Some("env-key".into())).unwrap(),
        "env-key"
    );
    let custom = reqwest::Url::parse("https://engine.org/v1/search").unwrap();
    assert_eq!(
        api::resolve_token(&store, &custom, None).unwrap_err().code,
        "missing_search_api_key"
    );
    assert!(
        !serde_json::to_string(&store.model_services().unwrap())
            .unwrap()
            .contains("deepseek-test-key")
    );
}

#[test]
fn commercial_adapter_keeps_credentials_and_raw_fields_out_of_results() {
    let url = reqwest::Url::parse("https://engine.org/v1/search").unwrap();
    let request = api::request(&reqwest::Client::new(), url, "topic", "example_key")
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(request.method(), reqwest::Method::POST);
    assert_eq!(request.headers()["authorization"], "Bearer example_key");
    assert!(!request.url().as_str().contains("example_key"));
    let mut doc = page(
        request.url().clone(),
        r#"{"private":"hidden","data":{"results":[{"title":"Example","url":"https://example.org/","content":"Example text"},{"title":"bad","url":"file:///x"}]}}"#,
    );
    doc.media = "application/json".into();
    doc.api_query_digest = Some("abc".into());
    let result = view(&doc, &json!({"byte_offset":0}), true).unwrap();
    assert_eq!(result["results"].as_array().unwrap().len(), 1);
    assert_eq!(result["results"][0]["snippet"], "Example text");
    assert!(!result.to_string().contains("hidden"));
}

#[test]
fn missing_pages_suggest_only_relevant_discovered_same_origin_links() {
    let mut research = Research::default();
    research.assess(&mut json!({"results":[{"url":"https://example.org/archive/results-2025"},
        {"url":"https://example.org/results"},{"url":"https://other.org/results"},
        {"url":"https://example.org/jobs"}]}));
    let mut error=Error::new("web_http_error").explain("missing",json!({"status":404}));
    research.recover_link("https://example.org/results",&mut error);
    assert_eq!(error.details["untrusted_discovered_links"],json!(["https://example.org/archive/results-2025"]));
}

#[test]
fn research_pressure_narrows_new_reads_and_recovers_after_useful_results() {
    let mut research = Research::default();
    let find = json!({"find":"目标"});
    assert_eq!(research.default_limit(&find),3072);
    research.passage(&mut json!({"digest":"d","start_byte":0,"end_byte":65536,"text":"x".repeat(65536)}));
    assert_eq!(research.default_limit(&find),1536);
    assert_eq!(research.default_limit(&json!({"byte_offset":120})),6144);
    for _ in 0..6 { research.record_yield(false); }
    research.record_yield(true);
    let mut leads = json!({"results":[{"url":"https://a.org"}]});
    research.assess(&mut leads);
    assert!(leads["guidance"].is_string());
    for _ in 0..3 { research.record_yield(true); }
    assert!(!research.diminishing());
}

#[test]
fn duplicate_passages_and_misses_advise_stopping_until_evidence_changes() {
    let mut research = Research::default();
    let mut fresh = json!({"digest":"d","start_byte":0,"end_byte":20});
    research.passage(&mut fresh);
    research.passage(&mut fresh);
    assert!(fresh["guidance"].is_null());
    let mut miss = json!({"digest":"d","found":false});
    research.passage(&mut miss);
    assert!(miss["guidance"].is_string());
    let mut next = json!({"digest":"d","start_byte":20,"end_byte":40});
    research.passage(&mut next);
    assert!(next["guidance"].is_null());
}

#[test]
fn redirected_page_uses_final_base_and_keeps_character_boundaries() {
    let mut doc = page(
        reqwest::Url::parse("https://example.org/start").unwrap(),
        "<p>中文<a href='source'>evidence</a></p>",
    );
    doc.resolved_url = Some("https://example.org/news/article".into());
    let result = view(&doc, &json!({"byte_offset":1}), false).unwrap();
    assert_eq!(result["start_byte"], 0);
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .contains("https://example.org/news/source")
    );
    assert!(view(&doc, &json!({"byte_offset":90000}), false).is_err());
    assert!(doc.markdown.get().is_some());
}

#[tokio::test]
async fn pdf_text_and_bytes_survive_a_retry_without_network() {
    use ant3_platform::board::PublishInput;
    let mut tool = action("web_fetch");
    let store = &tool.store;
    store.seed_builtin_presets(&Protocol::Demo).unwrap();
    let task = store.publish_board_task(&PublishInput {
        title: "inspect".into(), instructions: "check public evidence".into(),
        acceptance: "verify".into(), verification: None, energy_budget: None,
    }, "retry").unwrap();
    let id = task["id"].as_str().unwrap();
    let start = || {
        let (name, version) = AntKind::Worker.preset();
        store.provision_board_task(id, name, version, "live evidence").unwrap();
        let run = store.claim().unwrap().unwrap();
        store.claim_board_task(run["id"].as_str().unwrap(), id).unwrap();
        run
    };
    let first = start();
    tool.run = first["id"].as_str().unwrap().into();
    let url = "https://example.org/annual.pdf";
    let original = tool.request_with(&json!({"url":url}), CancellationToken::new(),
        async |url, _| {
            let mut src=page(url,"one document with a finding");
            src.media="application/pdf".into();
            src.pdf=Some(Arc::from(&b"%PDF-1.4"[..]));
            Ok(src)
        }).await.unwrap();
    store.finish(&tool.run,first["instance_id"].as_str().unwrap(),"failed",json!({"error":{"code":"model_error"}})).unwrap();
    store.reconcile_board().unwrap();
    let retry=start();
    tool.run=retry["id"].as_str().unwrap().into();
    tool.sources=Default::default();
    let next=tool.request_with(&json!({"url":url,"expected_digest":original["digest"],"find":"finding"}),
        CancellationToken::new(),async |_,_|panic!("unnecessary network access")).await.unwrap();
    assert_eq!(next["reuse_scope"],"peer");
    assert_eq!(next["found"],true);
    assert_eq!(next["pdf_bytes"],8);
}

#[test]
fn a_single_matching_row_does_not_mask_unrelated_results_or_wrong_site() {
    let rows = vec![json!({"url":"https://site.org/a","title":"Orchid Tower"}),
        json!({"url":"https://other.org/b","title":"Orchid plants"}),
        json!({"url":"https://other.org/c","title":"Orchid garden"}),
        json!({"url":"https://other.org/d","title":"Orchid care"})];
    assert!(search::weak_match(search::relevance("Orchid Tower documentation", &rows),rows.len()));
    assert_eq!(search::relevance("site:example.com Orchid Tower", &rows[..1]),0);
    assert_eq!(search::relevance("site:site.org Orchid Tower", &rows[..1]),1);
}

fn deepseek_store() -> Store {
    let store = Store::memory().unwrap();
    store
        .save_model_service(ant3_platform::store::ModelServiceInput {
            id: None,
            protocol: Protocol::OpenaiResponses,
            name: "DeepSeek 官方".into(),
            base_url: "https://api.deepseek.com".into(),
            models: vec!["deepseek-flash".into()],
            default_model: Some("deepseek-flash".into()),
            api_key: Some("deepseek-test-key".into()),
        })
        .unwrap();
    store
}

#[test]
fn deepseek_engine_name_and_legacy_alias_select_search_api() {
    let store = deepseek_store();
    for engine in ["deepseek", "DeepSeek", "deepseek search", "deepseek-search", "api"] {
        let targets = search::endpoints(
            &store,
            &json!({"query":"今日新闻","engine":engine}),
            None,
        )
        .unwrap();
        assert_eq!(targets.len(), 1, "{engine}");
        assert_eq!(targets[0].host, "api.deepseek.com", "{engine}");
        assert_eq!(
            targets[0].url.as_str(),
            "https://api.deepseek.com/v1/tools/search"
        );
    }
    let error = search::endpoints(
        &Store::memory().unwrap(),
        &json!({"query":"x","engine":"deepseek"}),
        None,
    )
    .unwrap_err();
    assert_eq!(error.code, "search_api_not_configured");
}

#[tokio::test]
async fn deepseek_engine_uses_single_api_path_without_builtin_fallback() {
    let tool = action("web_search");
    tool.store
        .save_model_service(ant3_platform::store::ModelServiceInput {
            id: None,
            protocol: Protocol::OpenaiResponses,
            name: "DeepSeek 官方".into(),
            base_url: "https://api.deepseek.com".into(),
            models: vec!["deepseek-flash".into()],
            default_model: Some("deepseek-flash".into()),
            api_key: Some("deepseek-test-key".into()),
        })
        .unwrap();
    let result = tool
        .request_with(
            &json!({"query":"今日新闻","engine":"deepseek"}),
            CancellationToken::new(),
            async |url, api_query| {
                assert_eq!(url.as_str(), "https://api.deepseek.com/v1/tools/search");
                assert_eq!(api_query, Some("今日新闻"));
                let mut doc = page(
                    url,
                    r#"{"results":[{"title":"今日新闻","url":"https://example.org/news","snippet":"摘要"}]}"#,
                );
                doc.media = "application/json".into();
                doc.api_query_digest = Some("digest".into());
                Ok(doc)
            },
        )
        .await
        .unwrap();
    assert_eq!(result["engine"], "api.deepseek.com");
    assert_eq!(result["results"][0]["url"], "https://example.org/news");
    assert_eq!(result["results"][0]["snippet"], "摘要");
}

#[test]
fn web_search_engine_uses_quality_source_library_search_templates() {
    let store = Store::memory().unwrap();
    for (engine, host, key) in [
        ("github.com", "github.com", "q"),
        ("www.zhihu.com", "zhihu.com", "q"),
        ("news.google.com", "news.google.com", "q"),
        ("so.toutiao.com", "so.toutiao.com", "keyword"),
    ] {
        let targets = search::endpoints(
            &store,
            &json!({"query":"quartz & ore","engine":engine}),
            None,
        )
        .unwrap();
        assert_eq!(targets.len(), 1, "{engine}");
        assert_eq!(targets[0].host, host, "{engine}");
        assert!(targets[0].url.domain().is_some_and(|domain| {
            domain == host || domain.ends_with(&format!(".{host}"))
        }));
        assert!(targets[0].url.query_pairs().any(|(name, value)| {
            name == key && value == "quartz & ore"
        }), "{engine}: {}", targets[0].url);
        assert!(!targets[0].url.as_str().contains("{query}"));
    }
    let auto = search::endpoints(&store, &json!({"query":"quartz"}), None).unwrap();
    assert!(auto.len() <= 3);
    assert!(auto.iter().all(|target| {
        !matches!(target.host.as_str(), "github.com" | "zhihu.com" | "news.google.com")
    }));
    assert_eq!(
        search::endpoints(
            &store,
            &json!({"query":"x","engine":"example.org"}),
            None,
        )
        .unwrap_err()
        .code,
        "unknown_search_engine"
    );
}

#[test]
fn web_search_spec_exposes_search_paths_and_provider_choice() {
    let tool = action("web_search");
    let spec = tool.spec();
    let description = spec.description.as_str();
    assert!(description.contains("built-in providers"));
    assert!(description.contains("information_sources"));
    assert!(description.contains("browser"));
    assert!(description.contains("web_fetch"));
    assert!(!description.contains("only when authorized"));
    assert!(!description.contains("deepseek"));
    let engine = spec.parameters["properties"]["engine"]["description"]
        .as_str()
        .unwrap();
    assert!(engine.contains("search_template"));
    assert!(!engine.contains("only when authorized"));
    assert!(!engine.contains("deepseek"));
    tool.store
        .save_model_service(ant3_platform::store::ModelServiceInput {
            id: None,
            protocol: Protocol::OpenaiResponses,
            name: "DeepSeek 官方".into(),
            base_url: "https://api.deepseek.com".into(),
            models: vec!["deepseek-flash".into()],
            default_model: Some("deepseek-flash".into()),
            api_key: Some("deepseek-test-key".into()),
        })
        .unwrap();
    let configured = tool.spec();
    assert!(configured.description.contains("engine to \"deepseek\""));
    assert!(
        configured.parameters["properties"]["engine"]["description"]
            .as_str()
            .unwrap()
            .contains("\"deepseek\"")
    );
}
