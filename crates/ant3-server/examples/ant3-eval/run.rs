use super::*;
use ant3::CancellationToken;
use ant3_platform::{board::PublishInput, domain::AntKind, routing::Router, store::Store};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};

// Loopback only. The scripted adapter exercises the same model transport and file
// tools as live runs. It is a positive control for the harness, never a model score.
async fn fixture(case: &Case, models: &mut Models) -> Result<tokio::task::JoinHandle<()>> {
    use axum::{Json, Router, routing::post};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    models.set_provider(Provider::new(
        Protocol::OpenaiCompatible,
        "scripted-v1".into(),
        format!("http://{}/v1", listener.local_addr()?),
        String::new(),
    )?)?;
    let mut steps: Vec<_> = case
        .inputs
        .keys()
        .map(|file| ("read", json!({"path":file})))
        .collect();
    let content = case
        .exact
        .clone()
        .unwrap_or_else(|| json!(case.json).to_string());
    let mut write = json!({"path":case.output,"content":content});
    if let Some(original) = case.inputs.get(&case.output) {
        write["expected_digest"] = json!(digest(original));
    }
    steps.push(("write", write));
    steps.push(("read", json!({"path":case.output})));
    let reply = move |Json(body): Json<Value>| async move {
        let n = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .count();
        let (message, finish) = if let Some((name, args)) = steps.get(n) {
            (
                json!({"role":"assistant","content":null,"tool_calls":[{"id":format!("call_{n}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]}),
                "tool_calls",
            )
        } else {
            (json!({"role":"assistant","content":"Finished."}), "stop")
        };
        Json(json!({"choices":[{"index":0,"message":message,"finish_reason":finish}]}))
    };
    let api = Router::new().route("/v1/chat/completions", post(reply));
    Ok(tokio::spawn(async move {
        let _ = axum::serve(listener, api).await;
    }))
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) async fn exercise(case: &Case, mut models: Models) -> Result<Trial> {
    let root = std::env::temp_dir().join(format!("ant3-eval-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root)?;
    let scratch = Scratch(root);
    let store = Store::memory()?;
    store.set_workspace_root(&scratch.0)?;
    let kind = AntKind::Worker;
    let (name, version) = kind.preset();
    let protocol = models
        .default_provider()
        .map_or(Protocol::OpenaiCompatible, |p| p.protocol.clone());
    store.seed_builtin_presets(&protocol)?;
    store.update_settings(json!({"collaboration":false,"ant_permissions":{"worker":{"mode":"accept_edits","shell":false,"external":false}}}))?;
    let mut config = store.preset_configuration(name, version)?;
    config.tools = Some(vec!["read".into(), "write".into(), "edit".into()]);
    store.update_preset_configuration(name, version, config)?;
    let task = store.publish_board_task(
        &PublishInput {
            title: case.id.clone(),
            instructions: case.task.clone(),
            acceptance: format!(
                "仅使用工作区内给定材料，结果保存到本地 {}。不要发布、联网或改动其他文件。",
                case.output
            ),
            verification: None,
            energy_budget: Some(BUDGET),
        },
        &case.id,
    )?;
    let id = task["id"].as_str().unwrap();
    store.provision_board_task(id, name, version, "evaluation")?;
    let dir = store.workspace_root()?;
    for (file, body) in &case.inputs {
        fs::write(dir.join(file), body)?;
    }
    let stub = if models.default_provider().is_none() {
        Some(fixture(case, &mut models).await?)
    } else {
        None
    };
    let stop = CancellationToken::new();
    let router = Router::with_model(models.default_provider().unwrap());
    let started = Instant::now();
    let mut worker = tokio::spawn(ant3_worker::worker_loop_with_router(
        store.clone(),
        models,
        Default::default(),
        stop.clone(),
        router,
    ));
    let result = timeout(Duration::from_secs(TIMEOUT), async {
        loop {
            let task = store.board_task(id)?;
            if task["questions"].as_array().is_some_and(|q| !q.is_empty()) {
                return Ok("waiting".to_string());
            }
            if worker.is_finished() {
                return Ok("worker_stopped".to_string());
            }
            let state = task["state"].as_str().unwrap_or("unknown");
            if matches!(
                state,
                "failed" | "completed" | "cancelled" | "waiting" | "interrupted"
            ) {
                return Ok::<_, anyhow::Error>(state.to_owned());
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let elapsed = started.elapsed().as_millis() as u64;
    stop.cancel();
    let shutdown = timeout(Duration::from_secs(3), &mut worker).await;
    if let Some(stub) = stub {
        stub.abort();
    }
    match shutdown {
        Ok(join) => join?,
        Err(_) => {
            worker.abort();
            let _ = worker.await;
        }
    }
    let state = result.unwrap_or_else(|_| Ok("timeout".into()))?;
    let mut trial = Trial {
        id: case.id.clone(),
        area: case.area.clone(),
        state,
        elapsed_ms: elapsed,
        errors: case.grade(&dir)?,
        energy: store.board_energy(id)?["spent"].as_i64().unwrap(),
        ..Default::default()
    };
    let mut seq = 0;
    loop {
        let events = store.events(seq)?;
        if events.is_empty() {
            break;
        }
        for event in events {
            seq = event["seq"].as_i64().unwrap();
            trial.observe(&event);
        }
    }
    Ok(trial)
}
