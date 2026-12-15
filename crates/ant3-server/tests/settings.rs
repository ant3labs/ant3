use ant3_platform::{
    board::PublishInput,
    store::Store,
};
use serde_json::json;

#[test]
fn settings_defaults_merge_partial_updates_and_reload() {
    let store = Store::memory().unwrap();
    let defaults = store.settings().unwrap();
    assert_eq!(defaults["traces"]["half_life_minutes"], 30);
    assert_eq!(defaults["traces"]["max_strength"], 100.0);
    assert_eq!(defaults["self_select"]["pool_max"], 64);
    assert!(defaults["self_select"].get("colony_budget").is_none());
    assert_eq!(defaults["energy"]["default_budget"], 100_000_000);

    let updated = store
        .update_settings(json!({"traces":{"perception_threshold":2.5},"self_select":{"pool_max":12}}))
        .unwrap();
    assert_eq!(updated["traces"]["perception_threshold"], 2.5);
    assert_eq!(updated["traces"]["half_life_minutes"], 30);
    assert_eq!(updated["self_select"]["pool_max"], 12);
    assert_eq!(updated["energy"]["accept_refund"], 4_000);
    assert_eq!(store.settings().unwrap(), updated);
    assert_eq!(store.settings_config().unwrap().self_select.pool_max, 12);
}

#[test]
fn invalid_settings_are_rejected_without_changing_stored_values() {
    let store = Store::memory().unwrap();
    for patch in [
        json!({"self_select":{"pool_max":0}}),
        json!({"self_select":{"idle_burn_per_min":-1}}),
        json!({"traces":{"half_life_minutes":0}}),
        json!({"traces":{"perception_threshold":101.0}}),
        json!({"energy":{"tokens_per_energy":0}}),
        json!({"unknown_section":{}}),
    ] {
        assert_eq!(
            store.update_settings(patch).unwrap_err().1,
            "invalid_settings"
        );
    }
    let unchanged = store.settings().unwrap();
    assert_eq!(unchanged["self_select"]["pool_max"], 64);
    assert_eq!(unchanged["traces"]["half_life_minutes"], 30);
}

#[test]
fn saved_settings_drive_new_pools_and_trace_views() {
    let store = Store::memory().unwrap();
    store
        .update_settings(json!({
            "energy":{"default_budget":5_000},
            "traces":{"half_life_minutes":1,"max_strength":40.0}
        }))
        .unwrap();
    let task = store
        .publish_board_task(
            &PublishInput {
                title: "configured".into(),
                instructions: "inspect".into(),
                acceptance: "evidence".into(),
                verification: None,
                energy_budget: None,
            },
            "root",
        )
        .unwrap();
    assert_eq!(task["energy"]["budget"], 5_000);
    let traces = store.board_traces(task["id"].as_str().unwrap()).unwrap();
    assert_eq!(traces["half_life_ms"], 60_000);
    assert_eq!(traces["max_strength"], 40.0);
}

#[test]
fn retired_fields_cannot_be_silently_saved() {
    let store=Store::memory().unwrap();
    for patch in [json!({"self_select":{"colony_budget":1}}),json!({"energy":{"reserve":0}}),json!({"energy":{"tokens_per_energy":1}}),json!({"self_select":{"idle_burn_per_min":0}})] {
        assert!(store.update_settings(patch).is_err());
    }
}

#[test]
fn collaboration_preferences_merge_per_dimension_and_clear_to_automatic() {
    use ant3_domain::collaboration::GROUPS;
    assert_eq!(GROUPS.len(), 6);
    assert_eq!(GROUPS.iter().flat_map(|g| g.dimensions).map(|row| row.id).collect::<std::collections::BTreeSet<_>>().len(), 24);
    let store = Store::memory().unwrap();
    let guidance = || store.settings_config().unwrap().collaboration_preferences.guidance();
    assert!(guidance().is_empty());
    let patch = |options| store.update_settings(json!({"collaboration_preferences":options}));
    patch(json!({"goals":["shared","local"]})).unwrap();
    patch(json!({"quality":["peer"]})).unwrap();
    assert!(guidance().contains("共同目标、局部目标"));
    assert!(patch(json!({"quality":["shared"]})).is_err());
    assert!(patch(json!({"unknown":[]})).is_err());
    patch(json!({"goals":[]})).unwrap();
    assert!(!guidance().contains("目标组织"));
    assert!(guidance().contains("互审"));
    patch(json!({"quality":[]})).unwrap();
    assert!(guidance().is_empty());
}

#[tokio::test]
async fn startup_models_are_selectable_and_import_without_sending_keys() {
    use ant3_domain::{Protocol, presets::ModelChoice};
    use ant3_models::{Models, Provider};
    use ant3_server::api::{App, router};
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use serde_json::Value;
    use tower::ServiceExt;

    let mut store = Store::memory().unwrap();
    let mut models = Models::default();
    for (protocol, model) in [
        (Protocol::OpenaiCompatible, "chat"),
        (Protocol::OpenaiResponses, "terra"),
    ] {
        models
            .set_provider(
                Provider::new(
                    protocol,
                    model.into(),
                    "https://example.org/v1".into(),
                    "test-secret".into(),
                )
                .unwrap(),
            )
            .unwrap();
    }
    store.set_startup_models(&models);
    store
        .seed_builtin_presets(&Protocol::OpenaiResponses)
        .unwrap();
    let app = router(App {
        store: store.clone(),
        models: models.clone(),
        token: "test".into(),
        cancellations: Default::default(),
    });
    let request = async |method: &str, path: &str, body: Value| {
        let req = Request::builder()
            .method(method)
            .uri(format!("/api/v1/{path}"))
            .header("host", "localhost")
            .header("authorization", "Bearer test")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(req).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("test-secret"));
        assert!(status.is_success(), "{status}: {bytes:?}");
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let catalog = request("GET", "settings/catalog", Value::Null).await;
    assert_eq!(catalog["model_services"], json!([]));
    let services = catalog["effective_model_services"].as_array().unwrap();
    assert_eq!(services.len(), 2);
    assert_eq!(
        services.iter().find(|s| s["is_default"] == true).unwrap()["default_model"],
        "terra"
    );
    let chat = services
        .iter()
        .find(|s| s["default_model"] == "chat")
        .unwrap();
    assert_eq!(chat["source"], "environment");
    let id = chat["id"].as_str().unwrap();
    let choice = ModelChoice {
        service: id.into(),
        model: "chat".into(),
    };
    request(
        "PUT",
        "presets/worker-ant/1.0.0/configuration",
        json!({"model":choice}),
    )
    .await;
    assert_eq!(store.preset_model(&choice).unwrap().model, "chat");
    assert!(store.model_services().unwrap().is_empty());
    assert!(
        store
            .preset_model(&ModelChoice {
                service: id.into(),
                model: "unlisted".into()
            })
            .is_err()
    );
    for _ in 0..2 {
        let result = request(
            "POST",
            "settings/model-services",
            json!({"import_startup":id}),
        )
        .await;
        assert_eq!(result["model_services"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["effective_model_services"].as_array().unwrap().len(),
            2
        );
        assert_eq!(result["model_services"][0]["id"], id);
        assert_eq!(
            store
                .configured_models(&models)
                .1
                .default_provider()
                .unwrap()
                .model,
            "terra"
        );
    }
    store.update_model_service(id, false).unwrap();
    let pinned = request("GET", "settings/catalog", Value::Null).await;
    let selected = pinned["effective_model_services"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["is_default"] == true)
        .collect::<Vec<_>>();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["source"], "managed");
    assert_eq!(selected[0]["id"], id);
    store.set_startup_models(&Models::default());
    assert_eq!(
        store.preset_model(&choice).unwrap().key_for_storage(),
        "test-secret"
    );
    assert!(store.import_startup_model("unknown").is_err());
}
