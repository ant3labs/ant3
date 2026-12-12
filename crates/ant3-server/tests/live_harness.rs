use ant3::CancellationToken;
use ant3_platform::{
    board::PublishInput,
    domain::{AntKind, Protocol},
    models::Models,
    routing::Router,
    store::Store,
};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

async fn exercise(
    case: &str,
    kind: AntKind,
    collaboration: bool,
    instructions: &str,
    acceptance: &str,
) -> Value {
    let model = std::env::var("ANT3_LIVE_MODEL").unwrap();
    let directory = PathBuf::from(std::env::var_os("ANT3_LIVE_DIR").unwrap()).join(case);
    std::fs::create_dir(&directory).unwrap();
    let mut models = Models::default();
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".codex"));
    models.load_codex_responses(&codex, &model).unwrap();
    let store = Store::open(&directory.join("ant3.db")).unwrap();
    store
        .set_workspace_root(&directory.join("workspace"))
        .unwrap();
    store
        .seed_builtin_presets(&Protocol::OpenaiResponses)
        .unwrap();
    store.update_settings(json!({"collaboration":collaboration,"ant_permissions":{"worker":{"shell":false,"external":false}}})).unwrap();
    let (name, version) = kind.preset();
    let mut config = store.preset_configuration(name, version).unwrap();
    config.tools = Some(vec!["read".into(), "write".into(), "edit".into()]);
    store
        .update_preset_configuration(name, version, config)
        .unwrap();
    let task = store
        .publish_board_task(
            &PublishInput {
                title: case.into(),
                instructions: instructions.into(),
                acceptance: acceptance.into(),
                verification: None,
                energy_budget: None,
            },
            case,
        )
        .unwrap();
    let task_id = task["id"].as_str().unwrap();
    let provision = store
        .provision_board_task(task_id, name, version, "live harness verification")
        .unwrap();
    let run = provision["run_id"].as_str().unwrap();
    let stop = CancellationToken::new();
    let router = Router::from_env(&models).unwrap();
    let worker = tokio::spawn(ant3_worker::worker_loop_with_router(
        store.clone(),
        models,
        Default::default(),
        stop.clone(),
        router,
    ));
    let mut after = 0;
    let mut followup = false;
    let result = tokio::time::timeout(Duration::from_secs(240), async {
        loop {
            let task = store.board_task(task_id).unwrap();
            for event in store.events(after).unwrap() {
                after = event["seq"].as_i64().unwrap();
                let event_kind = event["kind"].as_str().unwrap();
                if matches!(event_kind,"execution.profile"|"execution.tool_completed"|"run.settled"|"run.input_applied"|"execution.model_started"|"board.audit_settled") {
                    eprintln!("{case}: {event_kind} {} {} {}",event["data"]["phase"],event["data"]["data"]["call"]["name"],event["data"]["data"]["output"]["content"]["error"]);
                }
                if case == "worker" && !followup && event_kind == "execution.model_started" {
                    store.queue_followup(task_id, &ant3_platform::scheduling::interaction::TaskInput {
                        text:"保留刚刚发布的文件，不要再次发布。在回复末尾补一句：复核编号 Q7。".into(), question_id:None,run_id:Some(run.into())
                    }, "queued").unwrap();
                    followup = true;
                }
            }
            let audit = &task["audits"][0]["state"];
            if matches!(task["state"].as_str(), Some("failed"|"blocked"|"cancelled")) || (task["state"] == "completed" && (!collaboration || matches!(audit.as_str(),Some("passed"|"changes-requested"|"inconclusive"|"failed"|"expired")))) {
                break task;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }).await;
    stop.cancel();
    worker.await.unwrap();
    let result = result.expect("live task timed out");
    eprintln!(
        "{case}: {} {} {}",
        result["state"], result["error"], result["result"]["output"]
    );
    assert_eq!(result["state"], "completed");
    assert!(result["execution_profile"]["interactive"] == true);
    if collaboration {
        let events = store.latest_events(500).unwrap();
        let evidence = events
            .iter()
            .find(|event| {
                event["kind"] == "execution.tool_completed"
                    && event["data"]["data"]["call"]["name"] == "platform.board.audit.evidence"
            })
            .unwrap();
        let snapshot: Value = serde_json::from_str(
            evidence["data"]["data"]["output"]["content"]["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let contributions = snapshot["contributions"].as_array().unwrap();
        assert_eq!(contributions.len(), 2);
        for child in contributions {
            assert!(child["started_at_ms"].is_number() && child["finished_at_ms"].is_number());
            assert!(child["split_run_id"].is_string() && child["result_digest"].is_string());
        }
    }
    result
}

#[tokio::test]
#[ignore = "uses the configured Codex provider and consumes model tokens"]
async fn live_worker() {
    let task = exercise("worker",AntKind::Worker,false,"为图书馆写一份简短的中文通知。材料：周六 10:00 至 12:00，二楼阅览室因检修关闭，一楼正常开放。先使用写作技能，列一份简短计划，再把通知写入 notice.md，复读核对后发布文件。仅用给定材料。","成品包含时段、楼层和替代去处，发布一份 Markdown 文件。").await;
    assert!(task["result"]["output"].as_str().unwrap().contains("Q7"));
    assert_eq!(task["delivery"]["artifacts"].as_array().unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "uses the configured Codex provider and consumes model tokens"]
async fn live_queen() {
    let task = exercise("queen",AntKind::Queen,false,"请先把原文『周一开馆。三层可用。』保存为 note.md。再在同一文件里把周一改为周二、三层改为二层，保留标点。读回核对并发布修订版。","最终文件内容是周二开馆。二层可用。并返回文件标识。").await;
    assert_eq!(task["delivery"]["artifacts"][0]["name"], "note.md");
}

#[tokio::test]
#[ignore = "uses the configured Codex provider and consumes model tokens"]
async fn live_collaboration() {
    let task = exercise("team",AntKind::Worker,true,"请把项目简报拆成两个独立子任务并行完成：甲负责进展（共 12 项，完成 9 项），乙负责风险（剩余 3 项等待验收，未确定日期）。子任务各自只写一句话，不要继续拆分。子任务完成后读完两份实际贡献，整合为 100 字以内的中文简报正文，包含完成率和风险，不要写分工过程。","正文应包含 75%、剩余 3 项待验收，不编造确定日期，不能只给大纲。").await;
    assert_eq!(task["execution_profile"]["phase"], "integrate");
    assert!(task["result"]["output"].as_str().unwrap().contains("75%"));
    assert!(task["delivery"]["verdict"]["reason"].is_string());
}
