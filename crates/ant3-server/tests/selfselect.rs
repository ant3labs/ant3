//! Self-selection: idle peers respond by their own thresholds and race to
//! claim; the central classifier stands down; the pool reproduces from
//! verified experience and idle wandering burns colony energy.
use ant3_platform::{
    board::PublishInput,
    domain::*,
    store::Store,
};
use serde_json::{Value, json};

fn preset(name: &str) -> Preset {
    Preset { name: name.into(), version: "1".into(), purpose: "p".into(), objective: "o".into(), instructions: "i".into(), protocol: Protocol::Demo, plugin: None }
}
fn input(title: &str) -> PublishInput {
    PublishInput { title: title.into(), instructions: format!("do {title}"), acceptance: "evidence".into(), verification: None, energy_budget: None }
}
fn id(v: &Value) -> &str { v["id"].as_str().unwrap() }

#[test]
fn idle_peers_self_select_open_work_without_a_classifier() {
    let s = Store::memory().unwrap();
    s.publish(preset("forager")).unwrap();
    s.update_settings(json!({"self_select":{"enabled":true,"pool_max":4}})).unwrap();
    let t = s.publish_board_task(&input("gather"), "root").unwrap();
    // Sweeps maintain the pool and let peers respond; no provision_board_task.
    let mut claimed_run = None;
    for _ in 0..12 {
        s.reconcile_fleets().unwrap();
        s.self_select_sweep(true).unwrap();
        s.reconcile_fleets().unwrap();
        s.self_select_sweep(true).unwrap();
        if let Some(run) = s.claim().unwrap() {
            claimed_run = Some(run);
            break;
        }
    }
    let run = claimed_run.expect("a wandering peer should self-select the task");
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["state"], "running");
    assert_eq!(task["route_state"], "self-selected");
    assert!(task["route_reason"].as_str().unwrap().starts_with("self-selected:"));
    assert_eq!(task["run_id"], run["id"]);
    // The peer claims its own self-selected work idempotently and finishes.
    s.claim_board_task(id(&run), id(&t)).unwrap();
    s.claim_board_task(id(&run), id(&t)).unwrap();
    s.finish(id(&run), run["instance_id"].as_str().unwrap(), "completed", json!({"output":"gathered","usage":{"input":100,"output":50}})).unwrap();
    s.reconcile_board().unwrap();
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "completed");
    for _ in 0..3 {
        s.self_select_sweep(true).unwrap();
        s.reconcile_fleets().unwrap();
    }
    let roster=s.swarm_pool().unwrap();
    let peers=roster["peers"].as_array().unwrap();
    let successors=peers.iter().filter(|p|p["agent_id"]==run["instance_id"]).collect::<Vec<_>>();
    assert_eq!(successors.len(),1,"{run} {roster}");
    assert_ne!(successors[0]["instance_id"],run["instance_id"]);
    assert_eq!(successors[0]["epoch"],2);
    let identities=peers.iter().map(|p|p["agent_id"].as_str().unwrap()).collect::<std::collections::HashSet<_>>();
    assert_eq!(identities.len(),peers.len());
    // Energy was reserved and billed on the root, not by any classifier.
    let pool = s.board_energy(id(&t)).unwrap();
    assert_eq!(pool["spent"], 150);
    // The swarm event trail records the self-selection.
    let events = s.events(0).unwrap();
    assert!(events.iter().any(|e| e["kind"] == "swarm.self_selected" && e["subject"] == id(&t)));
    assert!(events.iter().any(|e| e["kind"] == "swarm.peer_spawned"));
}

#[test]
fn pool_composition_reproduces_from_experience() {
    let s = Store::memory().unwrap();
    s.publish(preset("veteran")).unwrap();
    s.publish(preset("rookie")).unwrap();
    // Give the veteran verified successes through direct experience records.
    s.transaction(|tx| {
        tx.execute("INSERT INTO preset_experience(preset_name,preset_version,successes,failures,energy_spent) VALUES('veteran','1',10,0,1000)", [])?;
        Ok(())
    }).unwrap();
    for _ in 0..6 {
        s.reconcile_fleets().unwrap();
        s.self_select_sweep(true).unwrap();
    }
    s.reconcile_fleets().unwrap();
    let pool = s.swarm_pool().unwrap();
    // enabled reflects the env flag (off in tests); the pool still exists.
    let peers = pool["peers"].as_array().unwrap();
    let veterans = peers.iter().filter(|p| p["preset_name"] == "veteran").count();
    let rookies = peers.iter().filter(|p| p["preset_name"] == "rookie").count();
    assert!(veterans > rookies, "veterans={veterans} rookies={rookies}");
    assert!(veterans + rookies <= pool["pool_max"].as_u64().unwrap() as usize);
}

#[test]
fn disabled_mode_keeps_the_classifier_path() {
    // No env guard: self-selection off.
    let s = Store::memory().unwrap();
    s.publish(preset("forager")).unwrap();
    let _t = s.publish_board_task(&input("gather"), "root").unwrap();
    for _ in 0..4 {
        s.reconcile_fleets().unwrap();
        s.reconcile_board().unwrap();
    }
    // No wandering pool, no self-selection; task waits for the classifier.
    assert!(s.swarm_pool().unwrap()["peers"].as_array().unwrap().is_empty());
    assert!(s.claim().unwrap().is_none());
    assert_eq!(s.board_pending().unwrap().len(), 1);
}

#[test]
fn saved_failure_limit_controls_reproduction_and_disabling_releases_idle_peers() {
    let s=Store::memory().unwrap();
    s.publish(preset("scout")).unwrap();
    s.transaction(|tx|{
        tx.execute("INSERT INTO preset_experience(preset_name,preset_version,successes,failures,energy_spent) VALUES('scout','1',0,2,0)",[])?;
        Ok(())
    }).unwrap();
    s.update_settings(json!({"self_select":{"enabled":true,"poor_failures":2,"pool_max":2}})).unwrap();
    s.reconcile_board().unwrap();
    s.reconcile_fleets().unwrap();
    assert!(s.swarm_pool().unwrap()["peers"].as_array().unwrap().is_empty());
    s.update_settings(json!({"self_select":{"poor_failures":3}})).unwrap();
    s.reconcile_board().unwrap();
    s.reconcile_fleets().unwrap();
    assert!(!s.swarm_pool().unwrap()["peers"].as_array().unwrap().is_empty());
    s.update_settings(json!({"self_select":{"enabled":false}})).unwrap();
    s.reconcile_board().unwrap();
    assert!(s.swarm_pool().unwrap()["peers"].as_array().unwrap().is_empty());
}

#[test]
fn wandering_workers_pick_up_model_changes_without_rewriting_active_runs() {
    use ant3_platform::presets::{Configuration, ModelChoice};
    let s = Store::memory().unwrap();
    s.publish(preset("forager")).unwrap();
    s.transaction(|tx| {
        tx.execute_batch(r#"INSERT INTO model_services(id,protocol,name,base_url,models,api_key)
            VALUES('test','openai-compatible','test','https://example.invalid','["old","new"]','key')"#)?;
        Ok(())
    }).unwrap();
    let configure = |model: &str| {
        s.update_preset_configuration(
            "forager",
            "1",
            Configuration {
                model: Some(ModelChoice {
                    service: "test".into(),
                    model: model.into(),
                }),
                ..Default::default()
            },
        )
        .unwrap();
    };
    configure("old");
    let _task = s.publish_board_task(&input("gather"), "root").unwrap();
    let run = (0..12)
        .find_map(|_| {
            s.self_select_sweep(true).unwrap();
            s.reconcile_fleets().unwrap();
            s.claim().unwrap()
        })
        .unwrap();
    s.self_select_sweep(true).unwrap();
    s.reconcile_fleets().unwrap();
    configure("new");
    let count = |state: &str, model: &str| {
        s.transaction(|tx| {
            Ok(tx.query_row(
                "SELECT count(*) FROM instances WHERE state=? AND
            json_extract(snapshot,'$.configuration.model.model')=?",
                [state, model],
                |r| r.get::<_, usize>(0),
            )?)
        })
        .unwrap()
    };
    assert_eq!(count("busy", "old"), 1);
    assert!(count("ready", "new") > 0);
    assert_eq!(count("ready", "old"), 0);
    s.finish(
        id(&run),
        run["instance_id"].as_str().unwrap(),
        "completed",
        json!({}),
    )
    .unwrap();
    s.self_select_sweep(true).unwrap();
    assert_eq!(count("ready", "old"), 0);
    // Simulate already-running wandering stock from a pre-upgrade daemon.
    s.transaction(|tx| {
        tx.execute("UPDATE fleets SET snapshot=json_set(snapshot,'$.configuration.model.model','old') WHERE wandering=1", [])?;
        tx.execute("UPDATE instances SET snapshot=json_set(snapshot,'$.configuration.model.model','old') WHERE state='ready'", [])?;
        Ok(())
    }).unwrap();
    assert!(count("ready", "old") > 0);
    s.recover_startup().unwrap();
    assert_eq!(count("ready", "old"), 0);
    assert!(count("ready", "new") > 0);
}
