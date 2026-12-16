//! Independent board audits: fresh reviewer, frozen evidence, auto-accept on
//! passed, bounded rework on failed, unknown never passes, humans keep say.
use ant3_platform::{
    board::{BoardVerification, PublishInput, ReviewDecision, ReviewInput},
    domain::*,
    store::Store,
};
use serde_json::{Value, json};

fn preset(name: &str) -> Preset {
    Preset {
        name: name.into(),
        version: "1".into(),
        purpose: "Inspect evidence".into(),
        objective: "Report or judge findings".into(),
        instructions: "Use available tools; cite evidence".into(),
        protocol: Protocol::Demo,
        plugin: None,
    }
}
fn input(title: &str, verification: Option<BoardVerification>) -> PublishInput {
    PublishInput {
        title: title.into(),
        instructions: format!("Inspect {title}"),
        acceptance: "Evidence is reported with sources".into(),
        verification,
        energy_budget: None,
    }
}
fn policy() -> BoardVerification {
    BoardVerification {
        preset_name: "auditor".into(),
        preset_version: "1".into(),
        max_auto_reworks: 1,
    }
}
fn fixture(verification: Option<BoardVerification>) -> (Store, Value) {
    let s = Store::memory().unwrap();
    s.publish(preset("worker")).unwrap();
    s.publish(preset("auditor")).unwrap();
    let t = s
        .publish_board_task(&input("root", verification), "root")
        .unwrap();
    (s, t)
}
fn id(v: &Value) -> &str {
    v["id"].as_str().unwrap()
}
fn work(s: &Store, t: &Value) -> Value {
    s.provision_board_task(id(t), "worker", "1", "fixture")
        .unwrap();
    s.claim().unwrap().unwrap()
}
fn finish(s: &Store, r: &Value, output: &str) {
    s.finish(
        id(r),
        r["instance_id"].as_str().unwrap(),
        "completed",
        json!({"output":output}),
    )
    .unwrap();
    s.reconcile_board().unwrap();
}
/// Drive the pending audit to a dispatched reviewer Run.
fn dispatch_audit(s: &Store) -> Value {
    // First sweep allocates the reviewer fleet; instances become ready on
    // the next reconcile, then the audit Run is queued.
    for _ in 0..4 {
        s.reconcile_fleets().unwrap();
        s.reconcile_board().unwrap();
        if let Some(run) = s.claim().unwrap() {
            return run;
        }
    }
    panic!("auditor run never queued");
}
fn read_all(s: &Store, run: &str) {
    let mut offset = 0;
    loop {
        let page = s.board_audit_evidence(run, offset, 12000).unwrap();
        offset = page["next_offset"].as_u64().unwrap() as usize;
        if page["complete"].as_bool().unwrap() {
            break;
        }
    }
}

#[test]
fn review_includes_the_actual_published_version() {
    let (store, task) = fixture(Some(policy()));
    let work = work(&store, &task);
    store.claim_board_task(id(&work), id(&task)).unwrap();
    let artifact = store.publish_workspace_artifact(id(&work), &ant3_platform::workspaces::PublishInput {
        name:"report.md".into(), path:Some("report.md".into()), value:None,
    }, "publish", |_,_| Ok(b"verified source material".to_vec())).unwrap();
    finish(&store,&work,"Report available");
    let reviewer = dispatch_audit(&store);
    let page = store.board_audit_evidence(id(&reviewer),0,12000).unwrap();
    let evidence:Value = serde_json::from_str(page["content"].as_str().unwrap()).unwrap();
    assert_eq!(evidence["artifacts"][0]["content"],"verified source material");
    assert_eq!(store.board_task(id(&task)).unwrap()["delivery"]["artifacts"][0]["id"],artifact["id"]);
}

#[test]
fn oversized_report_never_silently_passes() {
    let (store, task) = fixture(Some(policy()));
    let work = work(&store, &task);
    store.claim_board_task(id(&work),id(&task)).unwrap();
    finish(&store,&work,&"文".repeat(100000));
    let reviewer = dispatch_audit(&store);
    read_all(&store,id(&reviewer));
    assert_eq!(store.submit_board_audit(id(&reviewer),&json!({"status":"passed","reason":"done"})).unwrap_err().1,"audit_evidence_incomplete");
    store.submit_board_audit(id(&reviewer),&json!({"status":"unknown","reason":"Evidence incomplete"})).unwrap();
}

#[test]
fn passed_audit_auto_accepts_with_verifier_attribution() {
    let (s, t) = fixture(Some(policy()));
    let r = work(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "Evidence with sources.");
    // Root completed and an audit opened; not yet human-accepted.
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["state"], "completed");
    assert_eq!(task["review_state"], "pending");
    assert_eq!(task["audits"].as_array().unwrap().len(), 1);
    assert_eq!(task["audits"][0]["state"], "pending");
    // A fresh reviewer instance is dispatched — never the producing worker.
    let audit_run = dispatch_audit(&s);
    assert_ne!(audit_run["instance_id"], r["instance_id"]);
    let job = s.board_audit_job(id(&audit_run)).unwrap().unwrap();
    assert_eq!(job["state"], "running");
    // Reading the end first cannot cover a gap. An overlapping read may close it.
    let verdict = json!({"status":"passed","reason":"criteria met"});
    let run = id(&audit_run);
    s.board_audit_evidence(run, 5, 12000).unwrap();
    assert_eq!(
        s.submit_board_audit(run, &verdict).unwrap_err().1,
        "audit_evidence_incomplete"
    );
    s.board_audit_evidence(run, 0, 3).unwrap();
    assert_eq!(
        s.submit_board_audit(run, &verdict).unwrap_err().1,
        "audit_evidence_incomplete"
    );
    s.board_audit_evidence(run, 2, 4).unwrap();
    s.submit_board_audit(run, &verdict).unwrap();
    s.finish(
        id(&audit_run),
        audit_run["instance_id"].as_str().unwrap(),
        "completed",
        json!({"output":"verdict submitted"}),
    )
    .unwrap();
    s.reconcile_board().unwrap();
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["review_state"], "accepted");
    assert_eq!(task["audits"][0]["state"], "passed");
    let review = &task["reviews"][0];
    assert_eq!(review["decision"], "accepted");
    assert_eq!(review["author_kind"], "verifier");
    // Acceptance deposit landed on the trail.
    let strength = task["trace"]["strength"].as_f64().unwrap();
    assert!(strength >= traces::TRACE_COMPLETION_AMOUNT + traces::TRACE_ACCEPTED_AMOUNT - 1e-3);
}

#[test]
fn failed_audit_requeues_once_then_falls_back_to_human_review() {
    let (s, t) = fixture(Some(policy()));
    let r = work(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "Weak evidence.");
    let audit_run = dispatch_audit(&s);
    read_all(&s, id(&audit_run));
    s.submit_board_audit(id(&audit_run), &json!({"status":"failed","reason":"missing sources"}))
        .unwrap();
    s.finish(id(&audit_run), audit_run["instance_id"].as_str().unwrap(), "completed", json!({"output":"done"})).unwrap();
    s.reconcile_board().unwrap();
    // Rework: task reopened with verifier feedback attached.
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["state"], "pending");
    assert_eq!(task["review_state"], "changes_requested");
    assert_eq!(task["reviews"][0]["author_kind"], "verifier");
    assert!(task["reviews"][0]["feedback"].as_str().unwrap().contains("missing sources"));
    assert_eq!(task["audits"][0]["state"], "changes-requested");
    // Second attempt fails again: budget (1) exhausted, human review resumes.
    let r2 = work(&s, &task);
    s.claim_board_task(id(&r2), id(&t)).unwrap();
    finish(&s, &r2, "Still weak.");
    let audit_run2 = dispatch_audit(&s);
    read_all(&s, id(&audit_run2));
    s.submit_board_audit(id(&audit_run2), &json!({"status":"failed","reason":"still missing"}))
        .unwrap();
    s.finish(id(&audit_run2), audit_run2["instance_id"].as_str().unwrap(), "completed", json!({"output":"done"})).unwrap();
    s.reconcile_board().unwrap();
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["state"], "completed");
    assert_eq!(task["review_state"], "pending");
    // Human can still accept.
    s.review_board_task(
        id(&t),
        &ReviewInput { run_id: id(&r2).into(), decision: ReviewDecision::Accepted, feedback: String::new() },
        "human-final",
    )
    .unwrap();
    assert_eq!(s.board_task(id(&t)).unwrap()["review_state"], "accepted");
}

#[test]
fn unknown_verdict_never_passes_and_keeps_human_review() {
    let (s, t) = fixture(Some(policy()));
    let r = work(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "Ambiguous evidence.");
    let audit_run = dispatch_audit(&s);
    // Unknown does not require complete reads.
    s.submit_board_audit(id(&audit_run), &json!({"status":"unknown","reason":"cannot establish sources"}))
        .unwrap();
    s.finish(id(&audit_run), audit_run["instance_id"].as_str().unwrap(), "completed", json!({"output":"done"})).unwrap();
    s.reconcile_board().unwrap();
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["state"], "completed");
    assert_eq!(task["review_state"], "pending");
    assert_eq!(task["audits"][0]["state"], "inconclusive");
}

#[test]
fn incomplete_auditor_run_is_a_failed_audit_not_an_acceptance() {
    let (s, t) = fixture(Some(policy()));
    let r = work(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "Evidence.");
    let audit_run = dispatch_audit(&s);
    // Reviewer fails without submitting a verdict.
    s.finish(id(&audit_run), audit_run["instance_id"].as_str().unwrap(), "failed", json!({"error":{"code":"model_error"}})).unwrap();
    s.reconcile_board().unwrap();
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["review_state"], "pending");
    assert_eq!(task["audits"][0]["state"], "failed");
    assert_eq!(task["audits"][0]["error"], "audit_run_incomplete");
}

#[test]
fn tasks_without_policy_keep_the_human_only_flow() {
    let (s, t) = fixture(None);
    let r = work(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "Evidence.");
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["review_state"], "pending");
    assert!(task["audits"].as_array().unwrap().is_empty());
    assert!(task["verification"].is_null());
    // No auditor run is queued.
    s.reconcile_board().unwrap();
    assert!(s.claim().unwrap().is_none());
}

#[test]
fn interaction_can_pass_while_the_deliverable_fails() {
    let (s,t) = fixture(Some(policy()));
    let r = work(&s,&t);
    s.claim_board_task(id(&r),id(&t)).unwrap();
    finish(&s,&r,"Question answered, weather not retrieved.");
    let reviewer = dispatch_audit(&s);
    read_all(&s,id(&reviewer));
    let mut verdict = json!({"status":"passed","reason":"missing weather","objectives":[
        {"goal":"interaction","status":"passed","evidence":"answer received"},
        {"goal":"weather","status":"failed","evidence":"no observation"}
    ]});
    assert_eq!(s.submit_board_audit(id(&reviewer),&verdict).unwrap_err().1,"invalid_audit_verdict");
    verdict["status"] = json!("failed");
    s.submit_board_audit(id(&reviewer),&verdict).unwrap();
    finish(&s,&reviewer,"Missing weather.");
    assert_eq!(s.board_task(id(&t)).unwrap()["audits"][0]["verdict"]["objectives"],verdict["objectives"]);
}

#[test]
fn previous_database_keeps_tasks_and_backfills_review_levels() {
    let path = std::env::temp_dir().join(format!("review-{}.sqlite", uuid::Uuid::new_v4()));
    let s = Store::open(&path).unwrap();
    let collaborative = s.publish_board_task(&input("group", None), "group").unwrap();
    s.update_settings(json!({"collaboration":false})).unwrap();
    let solo = s.publish_board_task(&input("solo", None), "solo").unwrap();
    drop(s);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE board_tasks DROP COLUMN review_level;
        DELETE FROM settings WHERE key='review_level';
        PRAGMA user_version=44;").unwrap();
    drop(db);
    let s = Store::open(&path).unwrap();
    assert_eq!(s.board_task(id(&collaborative)).unwrap()["review_level"], "L3");
    assert_eq!(s.board_task(id(&solo)).unwrap()["review_level"], "L1");
    assert_eq!(s.settings().unwrap()["review_level"], "L3");
    drop(s);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn review_level_is_snapshotted_and_routes_to_the_right_reviewer() {
    use ant3_platform::audit::Reviewers;
    for (level, worker, soldier, expected) in [
        ("L1", true, true, "none"),
        ("L2", true, true, "worker"),
        ("L2", false, true, "unavailable"),
        ("L3", true, true, "soldier"),
        ("L3", true, false, "worker"),
        ("L3", false, false, "unavailable"),
        ("L4", true, true, "soldier"),
        ("L4", true, false, "unavailable"),
    ] {
        let s = Store::memory().unwrap();
        s.seed_builtin_presets(&Protocol::Demo).unwrap();
        s.publish(preset("worker")).unwrap();
        assert_eq!(s.settings().unwrap()["review_level"], "L3");
        s.update_settings(json!({"review_level":level})).unwrap();
        let t = s.publish_board_task(&input("review", None), "review").unwrap();
        assert_eq!(t["review_level"], level);
        s.update_settings(json!({"review_level":"L1"})).unwrap();
        let r = work(&s, &t);
        s.claim_board_task(id(&r), id(&t)).unwrap();
        s.finish(id(&r), r["instance_id"].as_str().unwrap(), "completed",
            json!({"output":"Evidence.", "completion_kind":"delivery"})).unwrap();
        s.reconcile_board_with_reviewers(Reviewers { worker, soldier }).unwrap();
        let task = s.board_task(id(&t)).unwrap();
        if expected == "none" {
            assert_eq!(task["audits"], json!([]));
            continue;
        }
        assert_eq!(task["delivery"]["review_level"], level);
        if expected == "unavailable" {
            assert_eq!(task["delivery"]["audit_state"], "inconclusive");
            assert_eq!(task["delivery"]["verdict"]["status"], "unknown");
            assert!(s.claim().unwrap().is_none());
            continue;
        }
        let reviewer = dispatch_audit(&s);
        assert_ne!(r["instance_id"], reviewer["instance_id"]);
        assert_eq!(reviewer["snapshot"]["ant_kind"], expected);
        read_all(&s, id(&reviewer));
        let mut verdict = json!({"status":"passed","reason":"checked"});
        if level == "L4" {
            assert_eq!(s.submit_board_audit(id(&reviewer), &verdict).unwrap_err().1, "audit_objectives_required");
            verdict["objectives"] = json!([{"goal":"report","status":"passed","evidence":"verified report"}]);
        }
        s.submit_board_audit(id(&reviewer), &verdict).unwrap();
        finish(&s, &reviewer, "checked");
        assert_eq!(s.board_task(id(&t)).unwrap()["delivery"]["audit_state"], "passed");
    }
}

#[test]
fn review_levels_respect_explicit_verification_and_solo_mode() {
    let s = Store::memory().unwrap();
    s.publish(preset("worker")).unwrap();
    s.publish(preset("auditor")).unwrap();
    assert!(s.update_settings(json!({"review_level":"L5"})).is_err());
    s.update_settings(json!({"review_level":"L1"})).unwrap();
    let t = s.publish_board_task(&input("review", Some(policy())), "review").unwrap();
    let run = work(&s, &t);
    s.claim_board_task(id(&run), id(&t)).unwrap();
    finish(&s, &run, "Evidence.");
    assert_eq!(s.board_task(id(&t)).unwrap()["audits"][0]["preset_name"], "auditor");
    s.update_settings(json!({"collaboration":false,"review_level":"L4"})).unwrap();
    let t = s.publish_board_task(&input("solo", None), "solo").unwrap();
    assert_eq!(t["review_level"], "L1");
    assert_eq!(s.settings().unwrap()["review_level"], "L4");
}

#[test]
fn default_soldier_reworks_blockers_and_material_corrections_only_once() {
    for severity in ["warning", "blocking", "correction"] {
        let (s, t) = fixture(None);
        s.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
        for attempt in 0..2 {
            let r = work(&s, &t);
            if attempt == 1 {
                assert!(r["input"].as_str().unwrap().contains("cite a source"));
            }
            s.claim_board_task(id(&r), id(&t)).unwrap();
            s.finish(id(&r), r["instance_id"].as_str().unwrap(), "completed",
                json!({"output":"Weak evidence."})).unwrap();
            s.reconcile_board_with_soldier(true).unwrap();
            let reviewer = dispatch_audit(&s);
            read_all(&s, id(&reviewer));
            s.submit_board_audit(id(&reviewer), &json!({"status":"failed","reason":"missing sources",
                "findings":[{"severity":severity,"evidence":"unsupported claim","impact":"unverified","remedy":"cite a source"}]})).unwrap();
            finish(&s, &reviewer, "Failed.");
            let task = s.board_task(id(&t)).unwrap();
            if severity == "warning" || attempt == 1 {
                assert_eq!(task["state"], "completed");
                assert_eq!(task["review_state"], "pending");
                break;
            }
            assert_eq!(task["state"], "pending");
            assert_eq!(task["review_state"], "changes_requested");
        }
    }
}

#[test]
fn replies_skip_delivery_and_audit_while_signoff_remains_explicit() {
    for (kind, verification, expected) in [
        ("reply", None, "reply"),
        ("delivery", None, "delivery"),
        ("review", None, "review"),
        ("reply", Some(policy()), "review"),
    ] {
        let (s, t) = fixture(verification);
        s.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
        let r = work(&s, &t);
        s.claim_board_task(id(&r), id(&t)).unwrap();
        s.finish(id(&r), r["instance_id"].as_str().unwrap(), "completed",
            json!({"output":"Visible answer","completion_kind":kind})).unwrap();
        s.reconcile_board_with_soldier(true).unwrap();
        let task = s.board_task(id(&t)).unwrap();
        assert_eq!(task["completion_kind"], expected);
        assert_eq!(task["review_state"] == "pending", expected == "review");
        assert_eq!(task["delivery"].is_null(), expected == "reply");
        assert_eq!(task["audits"].as_array().unwrap().is_empty(), expected == "reply");
        let snapshot = s.board_snapshot().unwrap();
        assert_eq!(snapshot["tasks"][0]["result"]["output"], "Visible answer");
        assert_eq!(snapshot["tasks"][0]["completion_kind"], expected);
        assert_eq!(s.completed_work(None).unwrap()["items"].as_array().unwrap().is_empty(), expected == "reply");
    }
}

#[test]
fn default_soldier_verdict_preserves_operator_review() {
    let (s, t) = fixture(None);
    s.seed_builtin_presets(&Protocol::OpenaiCompatible).unwrap();
    let (name, version) = AntKind::Soldier.preset();
    s.provision_board_task(id(&t), name, version, "ordinary work").unwrap();
    let work = s.claim().unwrap().unwrap();
    assert_eq!(work["snapshot"]["ant_kind"], "soldier");
    s.claim_board_task(id(&work), id(&t)).unwrap();
    assert!(s.board_audit_job(id(&work)).unwrap().is_none());
    assert_eq!(
        s.submit_board_audit(id(&work), &json!({"status":"passed","reason":"self review"})).unwrap_err().1,
        "audit_run_not_authorized"
    );
    s.finish(
        id(&work),
        work["instance_id"].as_str().unwrap(),
        "completed",
        json!({"output":"Evidence."}),
    ).unwrap();
    s.reconcile_board_with_soldier(true).unwrap();
    let soldier = dispatch_audit(&s);
    assert_ne!(soldier["instance_id"], work["instance_id"]);
    assert_eq!(soldier["snapshot"]["ant_kind"], "soldier");
    assert!(soldier["input"].as_str().unwrap().contains("Inspect root"));
    read_all(&s, id(&soldier));
    s.submit_board_audit(id(&soldier), &json!({"status":"passed","reason":"criteria met"})).unwrap();
    finish(&s, &soldier, "Passed.");
    let task = s.board_task(id(&t)).unwrap();
    assert_eq!(task["audits"][0]["state"], "passed");
    assert_eq!(task["review_state"], "pending");
    assert_eq!(task["run_id"], work["id"]);
}

#[test]
fn verdicts_are_immutable_and_evidence_is_scoped() {
    let (s, t) = fixture(Some(policy()));
    let r = work(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "Evidence.");
    let audit_run = dispatch_audit(&s);
    read_all(&s, id(&audit_run));
    let verdict = json!({"status":"passed","reason":"criteria met"});
    s.submit_board_audit(id(&audit_run), &verdict).unwrap();
    // Same verdict replays; a different one conflicts.
    s.submit_board_audit(id(&audit_run), &verdict).unwrap();
    assert_eq!(
        s.submit_board_audit(id(&audit_run), &json!({"status":"failed","reason":"changed mind"}))
            .unwrap_err()
            .1,
        "audit_verdict_immutable"
    );
    // The producing worker's Run cannot read audit evidence or submit.
    assert_eq!(
        s.board_audit_evidence(id(&r), 0, 100).unwrap_err().1,
        "audit_run_not_authorized"
    );
    assert!(s.board_audit_job(id(&r)).unwrap().is_none());
}

#[test]
fn invalid_policies_and_verdicts_are_rejected() {
    let s = Store::memory().unwrap();
    s.publish(preset("worker")).unwrap();
    assert_eq!(
        s.publish_board_task(
            &input("bad", Some(BoardVerification { preset_name: "no such!".into(), preset_version: "1".into(), max_auto_reworks: 0 })),
            "bad"
        )
        .unwrap_err()
        .1,
        "invalid_board_verification"
    );
    assert_eq!(
        s.publish_board_task(
            &input("bad2", Some(BoardVerification { preset_name: "auditor".into(), preset_version: "1".into(), max_auto_reworks: ant3_platform::limits::AUDIT_AUTO_REWORKS + 1 })),
            "bad2"
        )
        .unwrap_err()
        .1,
        "invalid_board_verification"
    );
}

#[test]
fn revised_delivery_keeps_original_and_nested_evidence() {
    use ant3_platform::board::SplitInput;
    let (s, root) = fixture(Some(policy()));
    let start = |task: &Value| {
        let run = work(&s, task);
        s.claim_board_task(id(&run), id(task)).unwrap();
        run
    };
    let publish = |run: &Value, name: &str| {
        s.publish_workspace_artifact(
            id(run),
            &ant3_platform::workspaces::PublishInput {
                name: name.into(),
                path: Some(name.into()),
                value: None,
            },
            "publish",
            |_, _| Ok(name.as_bytes().to_vec()),
        )
        .unwrap()
    };
    let original = start(&root);
    publish(&original, "base.md");
    finish(&s, &original, "Base report");
    let reviewer = dispatch_audit(&s);
    s.submit_board_audit(
        id(&reviewer),
        &json!({"status":"failed","reason":"missing appendix"}),
    )
    .unwrap();
    finish(&s, &reviewer, "failed");
    let split = |task: &Value, title: &str| {
        let run = start(task);
        s.split_board_task(
            id(&run),
            &SplitInput {
                tasks: vec![input(title, None)],
            },
            "split",
        )
        .unwrap();
        finish(&s, &run, "split");
        s.board_pending().unwrap().remove(0)
    };
    let child = split(&root, "appendix");
    let leaf = split(&child, "source");
    let author = start(&leaf);
    s.update_board_progress(id(&author), "identified source", "found").unwrap();
    let progress = s.board_task(id(&root)).unwrap()["progress"].clone();
    s.update_board_progress(id(&author), "checking source", "step")
        .unwrap();
    let milestone = s.board_task(id(&root)).unwrap()["progress"].clone();
    publish(&author, "source.md");
    finish(&s, &author, "verified");
    let editor = start(&child);
    publish(&editor, "appendix.md");
    finish(&s, &editor, "appendix");
    let revision = start(&root);
    let prompt = s
        .execution_prompt(&s.board_task(id(&root)).unwrap())
        .unwrap();
    publish(&revision, "revision.md");
    finish(&s, &revision, "Revised");
    let reviewer = dispatch_audit(&s);
    let page = s.board_audit_evidence(id(&reviewer), 0, 12000).unwrap();
    let evidence: Value = serde_json::from_str(page["content"].as_str().unwrap()).unwrap();
    let files = evidence["artifacts"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    assert_eq!(files[0]["name"], "revision.md");
    assert!(files.iter().all(|f| f["content"] == f["name"]));
    assert_eq!(evidence["incomplete"], false);
    assert_eq!(
        s.board_task(id(&root)).unwrap()["delivery"]["artifacts"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert!(progress["message"].as_str().unwrap().contains("identified source"));
    assert!(
        milestone["message"]
            .as_str()
            .unwrap()
            .contains("checking source")
    );
    assert!(prompt.contains("base.md") && prompt.contains("source.md"));
    assert_eq!(files[0]["url"], format!("ant3-artifact:{}", id(&files[0])));
    assert_eq!(evidence["prior_artifacts_for_comparison_only"][0]["name"],"base.md");
    assert_eq!(s.submit_board_audit(id(&reviewer), &json!({"status":"passed","reason":"complete"}))
        .unwrap_err().1, "audit_revision_review_required");
    s.submit_board_audit(id(&reviewer), &json!({"status":"passed","reason":"complete",
        "objectives":[{"goal":"preserve base while adding appendix","status":"passed",
        "evidence":"base.md preserved alongside all three new files"}]})).unwrap();
    finish(&s, &reviewer, "accepted");
    let next = s
        .continue_board_task(id(&root), &input("follow-up", None), "next", &[], None)
        .unwrap();
    let follow_up = start(&next);
    publish(&follow_up, "new.md");
    finish(&s, &follow_up, "new");
    let current = s.board_task(id(&root)).unwrap();
    let fresh = current["delivery"]["artifacts"].as_array().unwrap();
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0]["name"], "new.md");
}

#[test]
fn oversized_publication_preserves_other_receipts_without_passing() {
    let (s, task) = fixture(Some(policy()));
    let run = work(&s, &task);
    s.claim_board_task(id(&run), id(&task)).unwrap();
    for (name, bytes) in [
        ("small.txt", 10),
        ("large.txt", ant3_platform::limits::AUDIT_EVIDENCE_BYTES + 1),
    ] {
        s.publish_workspace_artifact(
            id(&run),
            &ant3_platform::workspaces::PublishInput {
                name: name.into(),
                path: Some(name.into()),
                value: None,
            },
            name,
            |_, _| Ok(vec![b'x'; bytes]),
        )
        .unwrap();
    }
    finish(&s, &run, "published");
    let reviewer = dispatch_audit(&s);
    let page = s.board_audit_evidence(id(&reviewer), 0, 12000).unwrap();
    let evidence: Value = serde_json::from_str(page["content"].as_str().unwrap()).unwrap();
    let files = evidence["artifacts"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(
        files
            .iter()
            .any(|f| f["name"] == "large.txt" && f["content"].is_null())
    );
    assert!(
        files
            .iter()
            .any(|f| f["name"] == "small.txt" && f["content"] == "xxxxxxxxxx")
    );
    assert_eq!(evidence["incomplete"], true);
    assert_eq!(
        s.submit_board_audit(id(&reviewer), &json!({"status":"passed","reason":"read"}))
            .unwrap_err()
            .1,
        "audit_evidence_incomplete"
    );
}
#[test]
fn skipped_coverage_gets_one_recovery_and_cannot_auto_pass() {
    use ant3_platform::board::{Area, CoverageStatus, SwarmAction};
    let (s, t) = fixture(Some(policy()));
    let owner = work(&s, &t);
    s.claim_board_task(id(&owner), id(&t)).unwrap();
    s.swarm_action(
        id(&owner),
        &SwarmAction::Assess {
            areas: vec![Area {
                key: "source".into(),
                objective: "verify primary account".into(),
                status: CoverageStatus::Open,
                evidence: "check original date".into(),
            }],
        },
        "area",
    )
    .unwrap();
    finish(&s, &owner, "partial draft");
    let pending = s.board_task(id(&t)).unwrap();
    assert_eq!(pending["state"], "pending");
    let resumed = work(&s, &t);
    s.claim_board_task(id(&resumed), id(&t)).unwrap();
    let prompt = s.execution_prompt(&s.board_task(id(&t)).unwrap()).unwrap();
    assert!(prompt.contains("partial draft") && prompt.contains("verify primary account"));
    finish(&s, &resumed, "still partial");
    let reviewer = dispatch_audit(&s);
    let page = s.board_audit_evidence(id(&reviewer), 0, 12000).unwrap();
    let evidence: Value = serde_json::from_str(page["content"].as_str().unwrap()).unwrap();
    assert_eq!(evidence["coverage"]["unresolved"], json!(["source"]));
    assert_eq!(
        s.submit_board_audit(id(&reviewer), &json!({"status":"passed","reason":"done"}))
            .unwrap_err()
            .1,
        "audit_coverage_unresolved"
    );
    s.submit_board_audit(
        id(&reviewer),
        &json!({"status":"failed","reason":"missing primary account"}),
    )
    .unwrap();
}

#[test]
fn substantial_research_requires_a_source_review_even_without_a_plan() {
    let (s,t)=fixture(Some(policy()));
    let r=work(&s,&t);
    s.claim_board_task(id(&r),id(&t)).unwrap();
    let observations:Vec<_>=["alpha","beta","gamma"].map(|q|
        json!({"call":{"name":"web_search","arguments":{"query":q}},
            "output":{"content":{"results":[{"title":"unread lead","url":"https://example.org/lead"}]}}})
    ).into_iter().collect();
    s.finish(id(&r),r["instance_id"].as_str().unwrap(),"completed",
        json!({"output":"Limited report","observations":observations})).unwrap();
    s.reconcile_board().unwrap();
    let audit=dispatch_audit(&s);
    let run=id(&audit);
    let page=s.board_audit_evidence(run,0,12000).unwrap();
    assert!(page.to_string().contains("research_evidence"));
    let mut verdict=json!({"status":"passed","reason":"scope met"});
    assert_eq!(s.submit_board_audit(run,&verdict).unwrap_err().1,"audit_source_review_required");
    verdict["source_review"]=json!("  ");
    assert!(s.submit_board_audit(run,&verdict).is_err());
    verdict["source_review"]=json!("Only discovery was requested. No factual claim rests on an unread lead.");
    assert_eq!(s.submit_board_audit(run,&verdict).unwrap()["accepted"],true);
}

#[test]
fn shared_memory_requires_settled_pass_and_original_receipt() {
    let (s, t) = fixture(Some(policy()));
    let r = work(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.finish(
        id(&r), r["instance_id"].as_str().unwrap(), "completed",
        json!({"output":"Orchid runtime release", "observations":[{
            "call":{"name":"web_fetch","arguments":{"url":"https://example.org/v1"}},
            "output":{"content":{"digest":"sha256:example","source":"https://example.org/v1","text":"Orchid runtime v1 shipped."}}
        }]}),
    ).unwrap();
    s.reconcile_board().unwrap();
    let reviewer = dispatch_audit(&s);
    read_all(&s, id(&reviewer));
    let verdict = json!({"status":"passed","reason":"checked","memories":[
        {"topic":"Orchid","aspect":"release","text":"v1 shipped","state":"known","quote":"Orchid runtime v1 shipped."},
        {"topic":"Orchid","aspect":"roadmap","text":"date unknown","state":"open"}
    ]});
    s.submit_board_audit(id(&reviewer), &verdict).unwrap();
    assert!(s.knowledge("", 0).unwrap().is_empty());
    finish(&s, &reviewer, "done");
    let recalled = s.recall_knowledge("How is Orchid doing?").unwrap();
    assert_eq!(recalled.len(), 2);
    assert!(recalled.iter().any(|v| v["state"]=="known" && v["source"]=="https://example.org/v1"));
    assert!(recalled.iter().any(|v| v["state"]=="open"));
}

#[test]
fn continuation_preserves_the_goal_and_renews_only_the_turn_budget() {
    let (s, root) = fixture(Some(policy()));
    for turn in 0..2 {
        for attempt in 0..2 {
            let r = work(&s, &root);
            s.claim_board_task(id(&r), id(&root)).unwrap();
            finish(&s, &r, "partial");
            let reviewer = dispatch_audit(&s);
            let page = s.board_audit_evidence(id(&reviewer), 0, 12000).unwrap();
            if turn == 1 {
                let frozen:Value = serde_json::from_str(page["content"].as_str().unwrap()).unwrap();
                assert_eq!(frozen["task"]["prior_requests"][0], "Inspect root");
                assert_eq!(frozen["task"]["instructions"], "Inspect continue");
            }
            s.submit_board_audit(id(&reviewer), &json!({"status":"failed","reason":"missing result"})).unwrap();
            finish(&s, &reviewer, "reviewed");
            assert_eq!(s.board_task(id(&root)).unwrap()["state"], if attempt==0 {"pending"} else {"completed"});
        }
        if turn == 0 {
            s.continue_board_task(id(&root), &input("continue",None), "next", &[], None).unwrap();
        }
    }
}

#[test]
fn independent_review_keeps_split_samples_and_refuses_unbound_claims() {
    for origin in ["lab","wrong"] {
        let (s,task)=fixture(Some(policy()));
        let lead=work(&s,&task);
        s.claim_board_task(id(&lead),id(&task)).unwrap();
        s.offer_source("lab","Lab").unwrap();
        s.transaction(|tx|{
            tx.execute_batch("CREATE TABLE workshop_membership(id INTEGER PRIMARY KEY,body TEXT NOT NULL)")?;
            tx.execute("INSERT INTO workshop_membership VALUES(1,?)",
                [json!({"device":"home","secret":"never-export"}).to_string()])?;
            Ok(())
        }).unwrap();
        let plan=s.split_runtime_observations(id(&lead),&["os".into()],&["lab".into()]).unwrap();
        assert_eq!(plan["local_source"],"home");
        assert!(!plan.to_string().contains("never-export"));
        let local=ant3_platform::board::runtime_sample();
        s.finish(id(&lead),lead["instance_id"].as_str().unwrap(),"completed",
            json!({"observation_plan":plan,"runtime_sample":local,"output":"split"})).unwrap();
        s.reconcile_board().unwrap();
        let child=plan["task_ids"][0].as_str().unwrap();
        s.provision_board_task(child,"worker","1","inspect").unwrap();
        let remote=s.claim_workshop_run("lab",std::time::Duration::from_secs(30),1).unwrap().unwrap();
        s.begin_remote_dispatch(&remote.lease).unwrap();
        let facts=ant3_platform::board::runtime_sample();
        s.finish_remote_dispatch(&remote.lease,"completed",
            json!({"output":"independent report","source":origin,"runtime_sample":facts})).unwrap();
        s.reconcile_board().unwrap();
        s.transaction(|tx|{ tx.execute("DELETE FROM workshop_membership",[])?; Ok(()) }).unwrap();
        let join=work(&s,&task);
        s.claim_board_task(id(&join),id(&task)).unwrap();
        finish(&s,&join,"combined answer");
        let reviewer=dispatch_audit(&s);
        let page=s.board_audit_evidence(id(&reviewer),0,12000).unwrap();
        let frozen:Value=serde_json::from_str(page["content"].as_str().unwrap()).unwrap();
        let item=&frozen["contributions"][0];
        assert_eq!(item["answer"],"independent report");
        assert_eq!(item["expected_source"],"lab");
        assert_eq!(item["source_label"],"Lab");
        assert_eq!(frozen["split_observations"][id(&lead)]["runtime_sample"],local);
        assert_eq!(frozen["split_observations"][id(&lead)]["source"],"home");
        let verdict=json!({"status":"passed","reason":"matched"});
        let result=s.submit_board_audit(id(&reviewer),&verdict);
        if origin=="lab" {
            assert_eq!(item["runtime_sample"],facts);
            result.unwrap();
        } else {
            assert!(item["runtime_sample"].is_null());
            assert_eq!(result.unwrap_err().1,"audit_evidence_incomplete");
        }
    }
}

#[test]
fn only_settled_review_outcomes_train_the_producing_preset() {
    for (status, wins, losses) in [("passed",1,0), ("unknown",0,0), ("failed",0,1)] {
        let (s,task)=fixture(Some(policy()));
        let producer=work(&s,&task);
        s.claim_board_task(id(&producer),id(&task)).unwrap();
        finish(&s,&producer,"answer");
        let stats=||s.preset_experience().unwrap().into_iter().find(|p|p["preset_name"]=="worker").unwrap();
        let pending=stats();
        assert_eq!(pending["successes"],0);
        let reviewer=dispatch_audit(&s);
        read_all(&s,id(&reviewer));
        s.submit_board_audit(id(&reviewer),&json!({"status":status,"reason":"reviewed"})).unwrap();
        assert_eq!(stats()["successes"],0);
        finish(&s,&reviewer,"done");
        for _ in 0..2 {
            s.reconcile_board().unwrap();
            let settled=stats();
            assert_eq!(settled["successes"],wins);
            assert_eq!(settled["failures"],losses);
            assert_eq!(settled["energy_spent"],pending["energy_spent"]);
        }
    }
}

#[test]
fn verified_child_public_evidence_can_teach_a_later_task() {
    let (s,task)=fixture(Some(policy()));
    let lead=work(&s,&task);
    s.claim_board_task(id(&lead),id(&task)).unwrap();
    let plan=s.split_board_task(id(&lead),&ant3_platform::board::SplitInput{
        tasks:vec![input("release research",None)]
    },"research").unwrap();
    finish(&s,&lead,"planned");
    let child=s.board_task(plan["task_ids"][0].as_str().unwrap()).unwrap();
    let researcher=work(&s,&child);
    s.claim_board_task(id(&researcher),id(&child)).unwrap();
    s.finish(id(&researcher),researcher["instance_id"].as_str().unwrap(),"completed",
        json!({"output":"Orchid v1. Unverified guess: Orchid v2 shipped.","observations":[
            {"call":{"name":"web_fetch"},"output":{"content":{"source":"https://example.org/releases",
             "digest":"sha256:original","text":"Orchid v1 shipped."}}},
            {"call":{"name":"bash"},"output":{"content":{"exit_code":0,"stdout":"not for harvest"}}}
        ]})).unwrap();
    s.reconcile_board().unwrap();
    let join=work(&s,&task);
    s.claim_board_task(id(&join),id(&task)).unwrap();
    finish(&s,&join,"Orchid releases");
    let reviewer=dispatch_audit(&s);
    let page=s.board_audit_evidence(id(&reviewer),0,12000).unwrap();
    assert!(!page["content"].as_str().unwrap().contains("not for harvest"));
    s.submit_board_audit(id(&reviewer),&json!({"status":"passed","reason":"verified","memories":[
        {"topic":"Orchid","aspect":"stable","text":"v1","quote":"Orchid v1 shipped.","state":"known"},
        {"topic":"Orchid","aspect":"next","text":"v2","quote":"Orchid v2 shipped.","state":"known"}
    ]})).unwrap();
    finish(&s,&reviewer,"done");
    let items=s.recall_knowledge("Orchid release").unwrap();
    assert!(items.iter().any(|i|i["state"]=="known" && i["source"]=="https://example.org/releases"));
    assert!(items.iter().any(|i|i["state"]=="review" && i["text"]=="v2"));
}
