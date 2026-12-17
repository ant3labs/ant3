use ant3_platform::{
    board::{PublishInput, SplitInput},
    domain::*,
    store::Store,
};

use serde_json::{Value, json};

#[test]
fn activity_retains_real_updates_without_legacy_automatic_counters() {
    let (s,t)=fixture();
    let work=provision(&s,&t);
    s.claim_board_task(id(&work),id(&t)).unwrap();
    s.update_board_progress(id(&work),"verified first part","start").unwrap();
    for fields in [json!({"generation_seconds":10}),json!({"tool_calls":7,"documents_read":3})] {
        let mut data=fields;
        data["run_id"]=work["id"].clone();
        data["message"]=json!("automatic counter");
        s.record("board.progress_updated",id(&t),data).unwrap();
    }
    s.record("board.progress_updated","child",json!({"generation_seconds":20})).unwrap();
    s.record("board.progress_updated",id(&t),json!({"child_task_id":"child","message":"relayed counter"})).unwrap();
    s.record("board.progress_updated","child",json!({"message":"real update"})).unwrap();
    s.record("board.progress_updated",id(&t),json!({"child_task_id":"child","message":"real update"})).unwrap();
    for milestones in [true,false] {
        let activity=s.chat_activity(Some(id(&t)),None,None,milestones).unwrap();
        let progress=activity["events"].as_array().unwrap().iter()
            .filter(|e|e["kind"]=="board.progress_updated")
            .map(|e|e["data"]["message"].as_str().unwrap()).collect::<Vec<_>>();
        assert_eq!(progress,["verified first part","real update"]);
    }
}

#[test]
fn progress_requires_an_active_claim_and_retries_cannot_overwrite_newer_progress() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    assert_eq!(
        s.update_board_progress(id(&r), "reading", "p1")
            .unwrap_err()
            .1,
        "board_claim_required"
    );
    s.claim_board_task(id(&r), id(&t)).unwrap();
    let first = s.update_board_progress(id(&r), "reading", "p1").unwrap();
    s.update_board_progress(id(&r), "evidence collected", "p2")
        .unwrap();
    assert_eq!(
        s.update_board_progress(id(&r), "reading", "p1").unwrap(),
        first
    );
    assert_eq!(
        s.board_task(id(&t)).unwrap()["progress"]["message"],
        "evidence collected"
    );
    assert_eq!(
        s.update_board_progress(id(&r), "different", "p1")
            .unwrap_err()
            .1,
        "idempotency_conflict"
    );
    assert!(s.update_board_progress(id(&r), "  ", "empty").is_err());
    s.cancel_board_task(id(&t)).unwrap();
    assert!(s.update_board_progress(id(&r), "late", "late").is_err());
}

#[test]
fn continuation_does_not_replay_an_unapplied_broadcast() {
    use ant3_platform::scheduling::interaction::TaskInput;
    let (store, task) = fixture();
    let root = id(&task);
    let first = provision(&store, &task);
    store.claim_board_task(id(&first), root).unwrap();
    store.enable_operator_input(id(&first)).unwrap();
    let mut update = TaskInput { text: "old".into(), run_id: None, question_id: None };
    store.post_task_input(root, &update, "old").unwrap();
    store.cancel_board_task(root).unwrap();
    finish(&store, &first, "cancelled");

    let pending = store.continue_board_task(root, &input("continue"), "again", &[], None).unwrap();
    let next = provision(&store, &pending);
    store.claim_board_task(id(&next), root).unwrap();
    store.enable_operator_input(id(&next)).unwrap();
    assert!(store.operator_input(id(&next)).unwrap().messages.is_empty());
    update.text = "new".into();
    store.post_task_input(root, &update, "new").unwrap();
    assert_eq!(store.operator_input(id(&next)).unwrap().messages, ["User update for this task:\nnew"]);
}

#[test]
fn device_workspace_shares_drafts_preserves_legacy_files_and_tracks_versions() {
    use ant3_worker::workspaces::LocalWorkspace;
    use ant3_platform::workspaces::WriteInput;
    for legacy in [false, true] {
        let (s, root) = fixture();
        let dir = std::env::temp_dir().join(format!("continuity-{}", id(&root)));
        s.set_workspace_root(&dir).unwrap();
        let local = LocalWorkspace::new(&s);
        let a = provision(&s, &root);
        s.claim_board_task(id(&a), id(&root)).unwrap();
        let old = if legacy { a["instance_id"].as_str().unwrap().to_owned() }
            else { format!("task-{}",id(&root)) };
        std::fs::create_dir_all(dir.join(&old)).unwrap();
        std::fs::write(dir.join(&old).join("draft.txt"),"old").unwrap();
        let draft = WriteInput {path:"draft.txt".into(), content:"unfinished".into()};
        local.workspace_write(id(&a), &draft, "draft").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("draft.txt")).unwrap(), "unfinished");
        finish(&s, &a, "completed");
        let next = s.continue_board_task(id(&root), &input("finish"), "follow", &[], None).unwrap();
        let b = provision(&s, &next);
        assert_ne!(a["instance_id"], b["instance_id"]);
        s.claim_board_task(id(&b), id(&root)).unwrap();
        assert_eq!(local.run_workspace_read(id(&b), "draft.txt").unwrap()["content"], "unfinished");
        finish(&s, &b, "completed");
        let other = s.publish_board_task(&input("other"), "other").unwrap();
        let c = provision(&s, &other);
        s.claim_board_task(id(&c), id(&other)).unwrap();
        let version = local.run_workspace_read(id(&c),"draft.txt").unwrap();
        assert_eq!(version["content"],"unfinished");
        assert_eq!(local.run_workspace_read(id(&c),&format!("{old}/draft.txt")).unwrap()["content"],"old");
        let revised=WriteInput{path:draft.path.clone(),content:"ready".into()};
        assert_eq!(local.workspace_write(id(&c),&revised,"blind").unwrap_err().1,"edit_conflict");
        let expected=version["digest"].as_str();
        let saved=local.write_version(id(&c),&revised,"update",expected).unwrap();
        assert_eq!(local.write_version(id(&c),&revised,"update",expected).unwrap(),saved);
        assert_eq!(local.write_version(id(&c),&draft,"stale",expected).unwrap_err().1,"edit_conflict");
        let changes=s.workspace_changes(None,Some("draft.txt"),None).unwrap();
        let log=changes["changes"].as_array().unwrap();
        assert_eq!(log.len(),2);
        assert_eq!(log[0]["task_id"],id(&other));
        assert_eq!(log[1]["task_id"],id(&root));
        assert_eq!(s.workspace_previous_bytes(log[0]["seq"].as_i64().unwrap()).unwrap(),b"unfinished");
        let private=format!(".tmp/task-{}/draft.txt",id(&root));
        assert_eq!(local.run_workspace_read(id(&c),&private).unwrap_err().1,"private_workspace_path");
        for n in 0..205 {std::fs::write(dir.join(format!("item-{n:03}")),"").unwrap();}
        let first=local.run_workspace_files(id(&c),"").unwrap();
        assert_eq!(first["next_offset"],200);
        let last=local.workspace_page(c["instance_id"].as_str().unwrap(),"",200).unwrap();
        assert_eq!(last["entries"].as_array().unwrap().len(),7);
        assert!(last["next_offset"].is_null());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn continuation_indexes_same_named_publications_without_republishing_them() {
    let (s, root) = fixture();
    let publish = |run: &Value, body: &str| {
        s.publish_workspace_artifact(
            id(run),
            &ant3_platform::workspaces::PublishInput {
                name: "bike.svg".into(),
                path: Some("out/bike.svg".into()),
                value: None,
            },
            "bike",
            |_, _| Ok(body.as_bytes().to_vec()),
        ).unwrap()
    };
    let first = provision(&s, &root);
    s.claim_board_task(id(&first), id(&root)).unwrap();
    let old = publish(&first, "v1");
    finish(&s, &first, "completed");
    let next = s.continue_board_task(id(&root), &input("second"), "second", &[], None).unwrap();
    let second = provision(&s, &next);
    s.claim_board_task(id(&second), id(&root)).unwrap();
    let new = publish(&second, "v2");
    finish(&s, &second, "completed");
    let third = s.continue_board_task(id(&root), &input("third"), "third", &[], None).unwrap();
    let run = provision(&s, &third);
    let current = s.claim_board_task(id(&run), id(&root)).unwrap();
    let prompt = s.execution_prompt(&current).unwrap();
    assert!(prompt.find(id(&new)).unwrap() < prompt.find(id(&old)).unwrap());
    assert!(prompt.contains("out/bike.svg") && prompt.contains("platform.workspace.read_artifact"));
    assert!(prompt.contains(second["instance_id"].as_str().unwrap()));
    assert_eq!(s.read_workspace_artifact(id(&run), id(&new)).unwrap()["content"], "v2");
    assert!(s.run_workspace_artifacts(id(&run)).unwrap()["artifacts"].as_array().unwrap().is_empty());
    let unrelated = s.publish_board_task(&input("other"), "other").unwrap();
    assert!(!s.execution_prompt(&unrelated).unwrap().contains(id(&new)));
}

#[test]
fn continuation_keeps_one_root_and_reviews_each_round_independently() {
    use ant3_platform::board::{ReviewDecision, ReviewInput};
    let (store, task) = fixture();
    let root = id(&task);
    let first = provision(&store, &task);
    store.claim_board_task(id(&first), root).unwrap();
    finish(&store, &first, "completed");
    let review = ReviewInput {
        run_id: id(&first).into(),
        decision: ReviewDecision::Accepted,
        feedback: String::new(),
    };
    store.review_board_task(root, &review, "accepted").unwrap();
    let follow = input("followup");
    let pending = store.continue_board_task(root, &follow, "again", &[], None).unwrap();
    assert_eq!(id(&pending), root);
    assert_eq!(pending["title"], "followup");
    assert_eq!(pending["state"], "pending");
    assert!(pending["review_state"].is_null());
    assert_eq!(pending, store.continue_board_task(root, &follow, "again", &[], None).unwrap());
    assert!(store.continue_board_task(root, &follow, "concurrent", &[], None).is_err());
    let next = provision(&store, &pending);
    store.claim_board_task(id(&next), root).unwrap();
    finish(&store, &next, "completed");
    assert_eq!(store.board_task(root).unwrap()["review_state"], "pending");
    assert!(store.review_board_task(root, &review, "stale").is_err());
    let mut third = input("有哪些可以清理？");
    third.instructions = third.title.clone();
    store.continue_board_task(root, &third, "third", &[], None).unwrap();
    assert_eq!(store.board_task(root).unwrap()["title"], "有哪些可以清理");
    let context = store.board_conversation_context(root).unwrap().prompt(48000);
    assert!(context.contains("Inspect followup") && context.contains("Evidence"));
    assert!(context.contains(task["instructions"].as_str().unwrap()));
    assert_eq!(store.board_snapshot().unwrap()["roots_total"], 1);
}

#[test]
fn human_review_reopens_work_and_binds_approval_to_the_exact_result() {
    use ant3_platform::board::{ReviewDecision, ReviewInput};
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    let mut review = ReviewInput {
        run_id: id(&r).into(),
        decision: ReviewDecision::ChangesRequested,
        feedback: "Cite primary evidence".into(),
    };
    assert!(s.review_board_task(id(&t), &review, "early").is_err());
    finish(&s, &r, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["review_state"], "pending");
    assert!(s.board_pending().unwrap().is_empty());
    let reopened = s.review_board_task(id(&t), &review, "review1").unwrap();
    assert_eq!(reopened["state"], "pending");
    assert_eq!(reopened["review_state"], "changes_requested");
    assert_eq!(
        s.review_board_task(id(&t), &review, "review1").unwrap(),
        reopened
    );
    let next = provision(&s, &t);
    s.claim_board_task(id(&next), id(&t)).unwrap();
    let rework = s.board_task(id(&t)).unwrap();
    assert!(rework["result"].is_null());
    assert_eq!(rework["previous_run_id"], r["id"]);
    assert_eq!(rework["previous_result"]["output"], "Evidence");
    let previous = s.read_board_result(id(&next), id(&t), 0, 16000).unwrap();
    assert_eq!(previous["run_id"], r["id"]);
    assert_eq!(previous["previous_result"], true);
    assert_eq!(
        serde_json::from_str::<Value>(previous["content"].as_str().unwrap()).unwrap(),
        json!({"output":"Evidence"})
    );
    assert_eq!(
        s.read_board(id(&next)).unwrap()["target_task"]["reviews"][0]["feedback"],
        review.feedback
    );
    finish(&s, &next, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["review_state"], "pending");
    review.decision = ReviewDecision::Accepted;
    assert_eq!(
        s.review_board_task(id(&t), &review, "stale").unwrap_err().1,
        "board_review_result_changed"
    );
    review.run_id = id(&next).into();
    let accepted = s.review_board_task(id(&t), &review, "accept").unwrap();
    assert_eq!(accepted["review_state"], "accepted");
    assert_eq!(accepted["reviews"].as_array().unwrap().len(), 2);
    assert_eq!(
        s.review_board_task(id(&t), &review, "accept").unwrap(),
        accepted
    );
    assert_eq!(
        s.review_board_task(id(&t), &review, "duplicate")
            .unwrap_err()
            .1,
        "board_result_already_reviewed"
    );
}

#[test]
fn operator_can_change_a_review_until_rework_is_routed() {
    use ant3_platform::board::{ReviewDecision, ReviewInput};
    let (s, task) = fixture();
    let run = provision(&s, &task);
    s.claim_board_task(id(&run), id(&task)).unwrap();
    finish(&s, &run, "completed");
    let accept = ReviewInput {
        run_id: id(&run).into(),
        decision: ReviewDecision::Accepted,
        feedback: String::new(),
    };
    let reject = ReviewInput {
        decision: ReviewDecision::ChangesRequested,
        feedback: "Check the evidence again".into(),
        ..accept.clone()
    };
    let accepted = s.review_board_task(id(&task), &accept, "accept").unwrap();
    let rejected = s.review_board_task(id(&task), &reject, "reject").unwrap();
    assert_eq!(rejected["review_state"], "changes_requested");
    assert_eq!(rejected["previous_run_id"], run["id"]);
    let restored = s.review_board_task(id(&task), &accept, "restore").unwrap();
    for field in ["state", "run_id", "instance_id", "result", "review_state"] {
        assert_eq!(restored[field], accepted[field], "{field}");
    }
    assert_eq!(restored["finished_at"], s.run(id(&run)).unwrap()["finished_at"]);
    assert_eq!(restored["trace"]["deposits"], accepted["trace"]["deposits"]);
    assert_eq!(s.review_board_task(id(&task), &reject, "reject").unwrap(), rejected);
    assert_eq!(s.board_task(id(&task)).unwrap()["review_state"], "accepted");

    s.review_board_task(id(&task), &reject, "reject-again").unwrap();
    let _rework = provision(&s, &task);
    assert_eq!(
        s.review_board_task(id(&task), &accept, "too-late").unwrap_err().1,
        "board_review_result_changed"
    );
}

#[test]
fn review_rework_can_split_again_without_reexecuting_old_children() {
    use ant3_platform::board::{ReviewDecision, ReviewInput};
    let (s, t) = fixture();
    let split = SplitInput {
        tasks: vec![input("evidence")],
    };
    for cycle in 0..2 {
        let run = provision(&s, &t);
        s.claim_board_task(id(&run), id(&t)).unwrap();
        let children = s.split_board_task(id(&run), &split, "split").unwrap();
        finish(&s, &run, "completed");
        let child = s
            .board_task(children["task_ids"][0].as_str().unwrap())
            .unwrap();
        let work = provision(&s, &child);
        s.claim_board_task(id(&work), id(&child)).unwrap();
        finish(&s, &work, "completed");
        assert_eq!(
            s.review_board_task(
                id(&child),
                &ReviewInput {
                    run_id: id(&work).into(),
                    decision: ReviewDecision::Accepted,
                    feedback: String::new()
                },
                "child-review"
            )
            .unwrap_err()
            .1,
            "board_review_root_required"
        );
        let integrate = provision(&s, &t);
        s.claim_board_task(id(&integrate), id(&t)).unwrap();
        assert_eq!(
            s.split_board_task(id(&integrate), &split, "again")
                .unwrap_err()
                .1,
            "board_task_already_split"
        );
        finish(&s, &integrate, "completed");
        let decision = if cycle == 0 {
            ReviewDecision::ChangesRequested
        } else {
            ReviewDecision::Accepted
        };
        s.review_board_task(
            id(&t),
            &ReviewInput {
                run_id: id(&integrate).into(),
                decision,
                feedback: "Check another source".into(),
            },
            &format!("review{cycle}"),
        )
        .unwrap();
    }
    assert_eq!(s.board_task(id(&t)).unwrap()["review_state"], "accepted");
    assert_eq!(
        s.board_snapshot().unwrap()["tasks"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}
fn input(title: &str) -> PublishInput {
    PublishInput {
        title: title.into(),
        instructions: format!("Inspect {title}"),
        acceptance: "Evidence is reported".into(),
        verification: None,
        energy_budget: None,
    }
}
fn fixture() -> (Store, Value) {
    fixture_with_store(Store::memory().unwrap())
}

fn fixture_with_store(s: Store) -> (Store, Value) {
    research_fixture(s, "root")
}

fn research_fixture(s: Store, goal: &str) -> (Store, Value) {
    s.publish(Preset {
        name: "reader".into(),
        version: "1".into(),
        purpose: "Read evidence".into(),
        objective: "Report findings".into(),
        instructions: "Inspect supplied evidence".into(),
        protocol: Protocol::Demo,
        plugin: None,
    })
    .unwrap();
    let t = s.publish_board_task(&input(goal), "root").unwrap();
    (s, t)
}
fn id(v: &Value) -> &str {
    v["id"].as_str().unwrap()
}
fn provision(s: &Store, t: &Value) -> Value {
    s.provision_board_task(id(t), "reader", "1", "matches evidence inspection")
        .unwrap();
    s.claim().unwrap().unwrap()
}
fn finish(s: &Store, r: &Value, state: &str) {
    s.finish(
        id(r),
        r["instance_id"].as_str().unwrap(),
        state,
        json!({"output":"Evidence"}),
    )
    .unwrap();
    s.reconcile_board().unwrap();
}
#[test]
fn publish_is_unassigned_and_idempotent() {
    let (s, t) = fixture();
    assert_eq!(s.publish_board_task(&input("root"), "root").unwrap(), t);
    assert_eq!(
        s.publish_board_task(&input("different"), "root")
            .unwrap_err()
            .1,
        "idempotency_conflict"
    );
    assert!(t["instance_id"].is_null());
    assert!(t["preset_name"].is_null());
    assert_eq!(s.board_pending().unwrap().len(), 1);
    let r = provision(&s, &t);
    let pending = s.board_task(id(&t)).unwrap();
    assert_eq!(pending["state"], "pending");
    assert!(pending["instance_id"].is_null());
    assert!(s.board_pending().unwrap().is_empty());
    assert_eq!(
        s.provision_board_task(id(&t), "reader", "1", "duplicate")
            .unwrap_err()
            .1,
        "board_task_not_routable"
    );
    s.claim_board_task(id(&r), id(&t)).unwrap();
    assert_eq!(
        s.claim_board_task(id(&r), id(&t)).unwrap()["state"],
        "running"
    );
    finish(&s, &r, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "completed");
    assert_eq!(
        s.board_snapshot().unwrap()["agents"][0]["state"],
        "terminated"
    );
}
#[test]
fn split_routes_children_then_reoffers_parent_to_any_peer() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    let split = SplitInput {
        tasks: vec![input("source A"), input("source B")],
    };
    let receipt = s.split_board_task(id(&r), &split, "split").unwrap();
    assert_eq!(
        receipt,
        s.split_board_task(id(&r), &split, "split").unwrap()
    );
    assert!(s.board_pending().unwrap().is_empty());
    finish(&s, &r, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "waiting");
    let children = s.board_pending().unwrap();
    assert_eq!(children.len(), 2);
    let url = "https://example.org/report";
    for (index, child) in children.into_iter().enumerate() {
        let work = provision(&s, &child);
        s.claim_board_task(id(&work), id(&child)).unwrap();
        let receipt = s
            .update_board_progress(id(&work), "已核实原文", "milestone")
            .unwrap();
        assert_eq!(
            s.board_task(id(&t)).unwrap()["progress"]["message"],
            format!("子任务已完成 {index}/2 · 已核实原文")
        );
        if index == 0 {
            s.remember_public_page(
                id(&work),
                ant3_platform::board::PublicPage {
                    pdf:None,
                    resolved_url:None, markdown:Default::default(),
                    url: url.into(),
                    media: "text/plain".into(),
                    text: "verified".into(),
                    digest: "d".into(),
                    incomplete: false,
                },
            );
            let body = json!({"data":{"call":{"name":"web_fetch","arguments":{"url":url}},
                "output":{"content":{"source":url,"digest":"d","text":"verified"}}}});
            s.transaction(|tx| {
                tx.execute("INSERT INTO events(subject,kind,at,body) VALUES(?1,'execution.tool_completed',(SELECT started_at FROM runs WHERE id=?1),?2)",
                    [id(&work),&body.to_string()])?;
                Ok(())
            }).unwrap();
            assert!(s.peer_web_receipt(id(&work), url).unwrap().is_none());
        } else {
            assert_eq!(receipt["untrusted_peer_results"][0]["excerpt"], "Evidence");
            assert_eq!(s.public_page(id(&work), url).unwrap().1.text, "verified");
            assert!(s.public_page(id(&work), url).unwrap().2);
            let missing="https://example.org/missing";
            s.transaction(|tx| {
                tx.execute("UPDATE board_tasks SET created_at=created_at-180000 WHERE id=?",[id(&t)])?;
                let body=json!({"data":{"call":{"name":"web_fetch","arguments":{"url":missing}},
                    "output":{"content":{"error":"web_http_error","details":{"status":404}}}}});
                tx.execute("INSERT INTO events(subject,kind,at,body) SELECT subject,kind,at-98000,? FROM events WHERE kind='execution.tool_completed' ORDER BY seq LIMIT 1",[body.to_string()])?;
                Ok(())
            }).unwrap();
            assert_eq!(s.peer_web_receipt(id(&work),missing).unwrap().unwrap()["details"]["status"],404);
            assert_eq!(
                s.peer_web_receipt(id(&work), url).unwrap().unwrap()["text"],
                "verified"
            );
            s.transaction(|tx| {
                tx.execute("UPDATE events SET at=(SELECT created_at-1 FROM board_tasks WHERE id=?) WHERE kind='execution.tool_completed'",[id(&t)])?;
                Ok(())
            }).unwrap();
            assert!(s.peer_web_receipt(id(&work), url).unwrap().is_none());
        }
        finish(&s, &work, "completed");
        if index == 0 {
            assert!(
                s.board_task(id(&t)).unwrap()["progress"]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("子任务已完成 1/2")
            );
        }
    }
    let pending = s.board_pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["id"], t["id"]);
    let resume = provision(&s, &t);
    assert_ne!(resume["instance_id"], r["instance_id"]);
    s.claim_board_task(id(&resume), id(&t)).unwrap();
    let unrelated = s
        .publish_board_task(&input("unrelated"), "separate")
        .unwrap();
    let other = provision(&s, &unrelated);
    s.claim_board_task(id(&other), id(&unrelated)).unwrap();
    assert!(s.peer_web_receipt(id(&other), url).unwrap().is_none());
    assert!(s.public_page(id(&other),url).is_none());
    finish(&s, &other, "completed");
    assert_eq!(
        s.split_board_task(id(&resume), &split, "again")
            .unwrap_err()
            .1,
        "board_task_already_split"
    );
    assert_eq!(
        s.read_board(id(&resume)).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["state"] == "completed")
            .count(),
        2
    );
    finish(&s, &resume, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "completed");
}
#[test]
fn a_single_split_and_split_depth_use_configured_bounds() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    let child_limit = ant3_platform::limits::BOARD_SPLIT_CHILDREN;
    let depth_limit = ant3_platform::limits::BOARD_SPLIT_DEPTH;
    let too_many = SplitInput {
        tasks: (0..=child_limit).map(|i| input(&format!("part {i}"))).collect(),
    };
    assert_eq!(
        s.split_board_task(id(&r), &too_many, "too-many")
            .unwrap_err()
            .1,
        "invalid_board_split"
    );
    let max = SplitInput {
        tasks: (0..child_limit).map(|i| input(&format!("part {i}"))).collect(),
    };
    s.claim_board_task(id(&r), id(&t)).unwrap();
    let receipt = s.split_board_task(id(&r), &max, "max").unwrap();
    assert_eq!(receipt["task_ids"].as_array().unwrap().len(), child_limit);
    finish(&s, &r, "completed");
    let mut current = s.board_pending().unwrap().remove(0);
    for depth in 1..=depth_limit {
        let work = provision(&s, &current);
        s.claim_board_task(id(&work), id(&current)).unwrap();
        if depth == depth_limit {
            assert_eq!(
                s.split_board_task(
                    id(&work),
                    &SplitInput { tasks: vec![input("too deep")] },
                    "deep"
                )
                .unwrap_err()
                .1,
                "board_depth_limit"
            );
        } else {
            let child = s
                .split_board_task(
                    id(&work),
                    &SplitInput { tasks: vec![input("next")] },
                    &format!("depth-{depth}"),
                )
                .unwrap();
            let child = child["task_ids"][0].as_str().unwrap().to_string();
            finish(&s, &work, "completed");
            current = s.board_task(&child).unwrap();
        }
    }
}

#[test]
fn failed_split_never_launches_children() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("child")],
        },
        "split",
    )
    .unwrap();
    finish(&s, &r, "failed");
    // Bounded retry: the failed splitter returns to the pool, but its staged
    // children stay cancelled — they are never launched from a failed source.
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "pending");
    assert_eq!(
        s.board_snapshot().unwrap()["tasks"][1]["state"],
        "cancelled"
    );
    // Exhaust the retry budget; only then does the root settle failed.
    for _ in 0..4 {
        let retry = provision(&s, &t);
        s.claim_board_task(id(&retry), id(&t)).unwrap();
        finish(&s, &retry, "failed");
    }
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "pending");
    assert!(!s.board_pending().unwrap().is_empty());
}
#[test]
fn failed_child_blocks_parent_and_cancels_siblings() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("child A"), input("child B")],
        },
        "split",
    )
    .unwrap();
    finish(&s, &r, "completed");
    let children = s.board_pending().unwrap();
    let child_run = provision(&s, &children[0]);
    s.claim_board_task(id(&child_run), id(&children[0]))
        .unwrap();
    finish(&s, &child_run, "failed");
    // Individual-loss robustness: one lost worker requeues its task; the
    // parent keeps waiting and the sibling is untouched.
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "waiting");
    assert_eq!(s.board_task(id(&children[0])).unwrap()["state"], "pending");
    assert_eq!(
        s.board_task(id(&children[1])).unwrap()["state"],
        "pending"
    );
    // Exhaust the child's retry budget: only then does the parent block and
    // cancel the remaining sibling.
    for _ in 0..4 {
        let retry = provision(&s, &children[0]);
        s.claim_board_task(id(&retry), id(&children[0])).unwrap();
        finish(&s, &retry, "failed");
    }
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "waiting");
    assert_eq!(
        s.board_task(id(&children[1])).unwrap()["state"],
        "pending"
    );
    assert!(!s.board_pending().unwrap().is_empty());
}
#[test]
fn unclaimed_and_interrupted_runs_do_not_retry_forever() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    finish(&s, &r, "completed");
    // An invitation the agent never claimed requeues under the retry budget.
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "pending");
    for _ in 0..4 {
        let retry = provision(&s, &t);
        finish(&s, &retry, "completed");
    }
    assert_eq!(
        s.board_task(id(&t)).unwrap()["state"],
        "pending"
    );
    s.cancel_board_task(id(&t)).unwrap();
    let t = s
        .publish_board_task(&input("uncertain"), "uncertain")
        .unwrap();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.finish(
        id(&r),
        r["instance_id"].as_str().unwrap(),
        "completed",
        json!({"error":{"code":"interrupted_outcome_unknown"}}),
    )
    .unwrap();
    s.reconcile_board().unwrap();
    assert_eq!(
        s.board_task(id(&t)).unwrap()["error"],
        "interrupted_outcome_unknown"
    );
    assert!(s.board_pending().unwrap().is_empty());
}
#[test]
fn peers_can_claim_each_others_invitation_and_claims_are_exclusive() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("child A"), input("child B")],
        },
        "split",
    )
    .unwrap();
    finish(&s, &r, "completed");
    let children = s.board_pending().unwrap();
    let a = provision(&s, &children[0]);
    let b = provision(&s, &children[1]);
    s.claim_board_task(id(&a), id(&children[1])).unwrap();
    assert_eq!(
        s.claim_board_task(id(&b), id(&children[1])).unwrap_err().1,
        "board_task_already_claimed"
    );
    s.claim_board_task(id(&b), id(&children[0])).unwrap();
    finish(&s, &a, "completed");
    finish(&s, &b, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "pending");
}
#[test]
fn cancel_revokes_tools_and_staged_children() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("child")],
        },
        "split",
    )
    .unwrap();
    s.cancel_board_task(id(&t)).unwrap();
    assert!(s.read_board(id(&r)).is_err());
    assert!(s.cancel_requested(id(&r)).unwrap());
    finish(&s, &r, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "cancelled");
    assert!(s.board_pending().unwrap().is_empty());
}
#[test]
fn cross_root_claim_is_rejected() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    let other = s.publish_board_task(&input("other"), "other").unwrap();
    s.provision_board_task(id(&other), "reader", "1", "test")
        .unwrap();
    assert_eq!(
        s.claim_board_task(id(&r), id(&other)).unwrap_err().1,
        "board_task_outside_scope"
    );
}

#[test]
fn separate_sqlite_connections_race_for_one_task_atomically() {
    let path = std::env::temp_dir().join(format!("ant3-board-{}.sqlite", uuid::Uuid::new_v4()));
    let s = Store::open(&path).unwrap();
    s.publish(Preset {
        name: "reader".into(),
        version: "1".into(),
        purpose: "Read".into(),
        objective: "Find evidence".into(),
        instructions: "Read evidence".into(),
        protocol: Protocol::Demo,
        plugin: None,
    })
    .unwrap();
    let t = s.publish_board_task(&input("root"), "root").unwrap();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("A"), input("B")],
        },
        "split",
    )
    .unwrap();
    finish(&s, &r, "completed");
    let children = s.board_pending().unwrap();
    let a = provision(&s, &children[0]);
    let b = provision(&s, &children[1]);
    let other = Store::open(&path).unwrap();
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let mut handles = vec![];
    for (store, run) in [(s.clone(), a), (other, b)] {
        let gate = gate.clone();
        let target = id(&children[0]).to_string();
        handles.push(std::thread::spawn(move || {
            gate.wait();
            store.claim_board_task(id(&run), &target)
        }));
    }
    let results = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .next()
            .unwrap()
            .1,
        "board_task_already_claimed"
    );
    s.cancel_board_task(id(&t)).unwrap();
    drop(s);
    std::fs::remove_file(&path).unwrap();
    let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
    let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
}
#[test]
fn cancelling_a_task_does_not_cancel_a_peer_working_on_a_different_claim() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("A"), input("B")],
        },
        "split",
    )
    .unwrap();
    finish(&s, &r, "completed");
    let children = s.board_pending().unwrap();
    let a = provision(&s, &children[0]);
    let b = provision(&s, &children[1]);
    s.claim_board_task(id(&a), id(&children[1])).unwrap();
    s.claim_board_task(id(&b), id(&children[0])).unwrap();
    s.cancel_board_task(id(&children[0])).unwrap();
    assert!(!s.cancel_requested(id(&a)).unwrap());
    assert!(s.cancel_requested(id(&b)).unwrap());
    assert_eq!(s.board_task(id(&children[1])).unwrap()["state"], "running");
    // Reconciliation then deliberately cancels the entire blocked root's remaining work.
    s.reconcile_board().unwrap();
    assert!(s.cancel_requested(id(&a)).unwrap());
}
#[test]
fn result_previews_have_a_lossless_paged_read_path() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("A")],
        },
        "split",
    )
    .unwrap();
    finish(&s, &r, "completed");
    let child = s.board_pending().unwrap().remove(0);
    let work = provision(&s, &child);
    s.claim_board_task(id(&work), id(&child)).unwrap();
    let report =
        json!({"output":"证据🦀".repeat(3000),"observations":[{"fact":"full observation"}]});
    s.finish(
        id(&work),
        work["instance_id"].as_str().unwrap(),
        "completed",
        report.clone(),
    )
    .unwrap();
    s.reconcile_board().unwrap();
    let resume = provision(&s, &t);
    let board = s.read_board(id(&resume)).unwrap();
    let preview = &board["tasks"][1]["result"];
    assert_eq!(preview["output_truncated"], true);
    assert_eq!(preview["observations_omitted"], 1);
    let mut offset = 0;
    let mut full = String::new();
    loop {
        let page = s
            .read_board_result(id(&resume), id(&child), offset, 97)
            .unwrap();
        full.push_str(page["content"].as_str().unwrap());
        match page["next_offset"].as_u64() {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    assert_eq!(serde_json::from_str::<Value>(&full).unwrap(), report);
}
#[test]
fn snapshot_keeps_active_roots_and_reports_omitted_history() {
    let (s, active) = fixture();
    let limit = ant3_platform::limits::BOARD_SNAPSHOT_ROOTS;
    for i in 0..limit {
        let t = s
            .publish_board_task(&input(&format!("archive {i}")), &format!("archive-{i}"))
            .unwrap();
        s.cancel_board_task(id(&t)).unwrap();
    }
    let snapshot = s.board_snapshot().unwrap();
    assert_eq!(snapshot["roots_total"], limit + 1);
    assert_eq!(snapshot["roots_included"], limit);
    assert_eq!(snapshot["history_truncated"], true);
    assert!(
        snapshot["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == active["id"])
    );
}

#[tokio::test]
async fn worker_loop_completes_a_peer_board_split_and_continuation() {
    use ant3::CancellationToken;
    use ant3_platform::{models::Models, routing::Router};
    use ant3_worker::worker_loop_with_router;

    let (s, t) = fixture();
    let stop = CancellationToken::new();
    let worker = tokio::spawn(worker_loop_with_router(
        s.clone(),
        Models::default(),
        Default::default(),
        stop.clone(),
        Router::for_tests(),
    ));
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(25), async {
        let mut reviewed = false;
        loop {
            let root = s.board_task(id(&t)).unwrap();
            if root["state"] == "completed" && !reviewed {
                assert_eq!(root["completion_kind"], "delivery");
                assert!(root["review_state"].is_null());
                s.review_board_task(
                    id(&t),
                    &ant3_platform::board::ReviewInput {
                        run_id: root["run_id"].as_str().unwrap().into(),
                        decision: ant3_platform::board::ReviewDecision::ChangesRequested,
                        feedback: "复核子任务贡献后重新提交".into(),
                    },
                    "human-rework",
                )
                .unwrap();
                s.transaction(|tx| {
                    tx.execute("UPDATE board_tasks SET rework_not_before=0 WHERE id=?", [id(&t)])?;
                    Ok(())
                })
                .unwrap();
                reviewed = true;
                continue;
            }
            if ["completed", "failed", "blocked", "cancelled"]
                .contains(&root["state"].as_str().unwrap())
            {
                break root;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
    stop.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    let root = outcome.expect("Demo board timed out");
    assert_eq!(root["state"], "completed", "{root}");
    assert_eq!(root["review_state"], "pending");
    assert_eq!(root["reviews"][0]["feedback"], "复核子任务贡献后重新提交");
    let accepted = s
        .review_board_task(
            id(&t),
            &ant3_platform::board::ReviewInput {
                run_id: root["run_id"].as_str().unwrap().into(),
                decision: ant3_platform::board::ReviewDecision::Accepted,
                feedback: String::new(),
            },
            "human-accept",
        )
        .unwrap();
    assert_eq!(accepted["review_state"], "accepted");
    let snapshot = s.board_snapshot().unwrap();
    assert_eq!(snapshot["tasks"].as_array().unwrap().len(), 3);
    assert!(
        snapshot["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["state"] == "completed")
    );
    assert_eq!(snapshot["agents"].as_array().unwrap().len(), 5);
    assert!(
        snapshot["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["state"] == "terminated" && a["claimed_task_id"].is_string())
    );
    let mut events = vec![];
    let mut cursor = 0;
    loop {
        let page = s.events(cursor).unwrap();
        if page.is_empty() {
            break;
        }
        cursor = page.last().unwrap()["seq"].as_i64().unwrap();
        events.extend(page);
    }
    let sequence = |kind: &str, subject: &str| {
        events
            .iter()
            .find(|e| e["kind"] == kind && e["subject"] == subject)
            .unwrap()["seq"]
            .as_i64()
            .unwrap()
    };
    let root_id = id(&t);
    let route = events
        .iter()
        .find(|e| e["kind"] == "board.task_routed" && e["subject"] == root_id)
        .unwrap();
    let root_run = route["data"]["run_id"].as_str().unwrap();
    assert!(sequence("board.task_routed", root_id) < sequence("run.started", root_run));
    assert!(sequence("run.started", root_run) < sequence("board.task_claimed", root_id));
    assert!(sequence("board.task_claimed", root_id) < sequence("board.task_split", root_id));
    assert!(sequence("board.task_split", root_id) < sequence("board.children_activated", root_id));
    assert!(
        sequence("board.children_activated", root_id)
            < sequence("board.continuation_ready", root_id)
    );
    assert!(
        sequence("board.continuation_ready", root_id) < sequence("board.task_settled", root_id)
    );
}

#[test]
fn cancelled_staged_child_prevents_parent_success() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    let split = s
        .split_board_task(
            id(&r),
            &SplitInput {
                tasks: vec![input("child")],
            },
            "split",
        )
        .unwrap();
    s.cancel_board_task(split["task_ids"][0].as_str().unwrap())
        .unwrap();
    finish(&s, &r, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "blocked");
}

#[test]
fn a_slow_obsolete_invitation_cannot_fail_a_new_continuation() {
    let (s, root) = fixture();
    let r = provision(&s, &root);
    s.claim_board_task(id(&r), id(&root)).unwrap();
    s.split_board_task(
        id(&r),
        &SplitInput {
            tasks: vec![input("A"), input("B")],
        },
        "split",
    )
    .unwrap();
    finish(&s, &r, "completed");
    let children = s.board_pending().unwrap();
    let old_a = provision(&s, &children[0]);
    let peer_b = provision(&s, &children[1]);
    s.claim_board_task(id(&peer_b), id(&children[0])).unwrap();
    let split = s
        .split_board_task(
            id(&peer_b),
            &SplitInput {
                tasks: vec![input("A detail")],
            },
            "detail",
        )
        .unwrap();
    finish(&s, &peer_b, "completed");
    let detail = s
        .board_task(split["task_ids"][0].as_str().unwrap())
        .unwrap();
    let detail_run = provision(&s, &detail);
    s.claim_board_task(id(&detail_run), id(&detail)).unwrap();
    finish(&s, &detail_run, "completed");
    let continuation = provision(&s, &children[0]);
    finish(&s, &old_a, "completed");
    let task = s.board_task(id(&children[0])).unwrap();
    assert_eq!(task["state"], "pending");
    assert_eq!(task["route_state"], "provisioned");
    s.claim_board_task(id(&continuation), id(&children[0]))
        .unwrap();
    finish(&s, &continuation, "completed");
    assert_eq!(
        s.board_task(id(&children[0])).unwrap()["state"],
        "completed"
    );
    s.cancel_board_task(id(&root)).unwrap();
}

#[test]
fn schema_upgrade_moves_populated_state_into_its_owning_rows() {
    let path =
        std::env::temp_dir().join(format!("ant3-inline-state-{}.sqlite", uuid::Uuid::new_v4()));
    let store = Store::open(&path).unwrap();
    store
        .publish(Preset {
            name: "reader".into(),
            version: "1".into(),
            purpose: "Read".into(),
            objective: "Find evidence".into(),
            instructions: "Read evidence".into(),
            protocol: Protocol::Demo,
            plugin: None,
        })
        .unwrap();
    let task = store.publish_board_task(&input("root"), "root").unwrap();
    let run = provision(&store, &task);
    store.claim_board_task(id(&run), id(&task)).unwrap();
    let progress = store
        .update_board_progress(id(&run), "collecting evidence", "progress")
        .unwrap();
    let instance = run["instance_id"].as_str().unwrap();
    drop(store);

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE board_progress(task_id TEXT PRIMARY KEY REFERENCES board_tasks(id),run_id TEXT NOT NULL REFERENCES runs(id),message TEXT NOT NULL,updated_at INTEGER NOT NULL);
         CREATE TABLE board_task_retries(task_id TEXT PRIMARY KEY REFERENCES board_tasks(id),attempts INTEGER NOT NULL);
         CREATE TABLE board_rework_chains(task_id TEXT PRIMARY KEY REFERENCES board_tasks(id),chain INTEGER NOT NULL,not_before INTEGER NOT NULL);
         CREATE TABLE instance_deadlines(instance_id TEXT PRIMARY KEY REFERENCES instances(id),expires_at INTEGER NOT NULL);
         CREATE TABLE wander_stock(fleet_id TEXT PRIMARY KEY REFERENCES fleets(id),preset_name TEXT NOT NULL,created_at INTEGER NOT NULL);
         INSERT INTO board_progress SELECT id,progress_run_id,progress_message,progress_updated_at FROM board_tasks WHERE progress_run_id IS NOT NULL;
         INSERT INTO board_task_retries SELECT id,2 FROM board_tasks;
         INSERT INTO board_rework_chains SELECT id,3,4000 FROM board_tasks;
         INSERT INTO instance_deadlines SELECT id,5000 FROM instances;
         INSERT INTO wander_stock SELECT id,preset_name,created_at FROM fleets;
         ALTER TABLE board_tasks DROP COLUMN progress_run_id;
         ALTER TABLE board_tasks DROP COLUMN progress_message;
         ALTER TABLE board_tasks DROP COLUMN progress_updated_at;
         ALTER TABLE board_tasks DROP COLUMN retry_attempts;
         ALTER TABLE board_tasks DROP COLUMN rework_chain;
         ALTER TABLE board_tasks DROP COLUMN rework_not_before;
         DROP INDEX instances_expiry;
         ALTER TABLE instances DROP COLUMN expires_at;
         ALTER TABLE fleets DROP COLUMN wandering;
         PRAGMA user_version=30;",
    ).unwrap();
    drop(db);

    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        assert_eq!(store.board_task(id(&task)).unwrap()["progress"], progress);
        assert_eq!(store.list("instances").unwrap()[0]["expires_at"], 5000);
        store.transaction(|tx| {
            let migrated = tx.query_row(
                "SELECT t.retry_attempts,t.rework_chain,t.rework_not_before,f.wandering
                 FROM board_tasks t JOIN instances i ON i.id=t.instance_id
                 JOIN fleets f ON f.id=i.fleet_id WHERE t.id=? AND i.id=?",
                [id(&task),instance],
                |row| Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?)),
            )?;
            assert_eq!(migrated, (2, 3, 4000, 1));
            let retired: usize = tx.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name IN
                 ('board_progress','board_task_retries','board_rework_chains','instance_deadlines','wander_stock')",
                [], |row| row.get(0),
            )?;
            assert_eq!(retired, 0);
            let violations: usize = tx.query_row(
                "SELECT count(*) FROM pragma_foreign_key_check", [], |row| row.get(0),
            )?;
            assert_eq!(violations, 0);
            Ok(())
        }).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn schema_upgrade_preserves_completed_results_and_review_snapshots_survive_restart() {
    use ant3_platform::board::{ReviewDecision, ReviewInput};
    let path = std::env::temp_dir().join(format!(
        "ant3-board-review-{}.sqlite",
        uuid::Uuid::new_v4()
    ));
    let s = Store::open(&path).unwrap();
    s.publish(Preset {
        name: "reader".into(),
        version: "1".into(),
        purpose: "Read".into(),
        objective: "Find evidence".into(),
        instructions: "Read evidence".into(),
        protocol: Protocol::Demo,
        plugin: None,
    })
    .unwrap();
    let t = s.publish_board_task(&input("root"), "root").unwrap();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "completed");
    drop(s);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA user_version=15;",
    )
    .unwrap();
    drop(db);
    let s = Store::open(&path).unwrap();
    assert_eq!(s.board_task(id(&t)).unwrap()["review_state"], "pending");
    s.review_board_task(
        id(&t),
        &ReviewInput {
            run_id: id(&r).into(),
            decision: ReviewDecision::ChangesRequested,
            feedback: "Add evidence".into(),
        },
        "review",
    )
    .unwrap();
    drop(s);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE board_reviews(task_id TEXT NOT NULL REFERENCES board_tasks(id),run_id TEXT NOT NULL REFERENCES runs(id),
            decision TEXT NOT NULL,feedback TEXT NOT NULL,result TEXT NOT NULL,split_count INTEGER NOT NULL,
            created_at INTEGER NOT NULL,PRIMARY KEY(task_id,run_id));
         INSERT INTO board_reviews(task_id,run_id,decision,feedback,result,split_count,created_at)
            SELECT review_task_id,id,review_decision,review_feedback,review_result,review_split_count,review_created_at
            FROM runs WHERE review_task_id IS NOT NULL;
         UPDATE runs SET review_task_id=NULL,review_decision=NULL,review_feedback=NULL,review_result=NULL,
             review_split_count=NULL,review_author_kind=NULL,review_created_at=NULL,review_order=NULL;
         PRAGMA user_version=15;",
    ).unwrap();
    drop(db);
    let s = Store::open(&path).unwrap();
    let reopened = s.board_task(id(&t)).unwrap();
    assert_eq!(reopened["state"], "pending");
    assert_eq!(reopened["reviews"][0]["feedback"], "Add evidence");
    let db = rusqlite::Connection::open(&path).unwrap();
    let frozen: String = db
        .query_row(
            "SELECT review_result FROM runs WHERE review_task_id=?",
            [id(&t)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&frozen).unwrap(),
        json!({"output":"Evidence"})
    );
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        ant3_storage::SCHEMA_VERSION
    );
    drop(db);
    drop(s);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn schema_38_backfills_default_model_and_survives_reopen() {
    let path = std::env::temp_dir().join(format!("ant3-model-v38-{}.sqlite", uuid::Uuid::new_v4()));
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        r#"ALTER TABLE model_services DROP COLUMN default_model;
         INSERT INTO model_services(id,protocol,name,base_url,models,api_key,is_default)
         VALUES('legacy','openai-compatible','Legacy','https://example.invalid',
                '["first","second"]','key',1);
         PRAGMA user_version=37;"#,
    ).unwrap();
    drop(db);

    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        store.transaction(|tx| {
            let row: (String, String, i64) = tx.query_row(
                "SELECT default_model, models, is_default FROM model_services WHERE id='legacy'",
                [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(row, ("first".into(), "[\"first\",\"second\"]".into(), 1));
            let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            assert_eq!(version, ant3_storage::SCHEMA_VERSION);
            let violations: i64 = tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
            assert_eq!(violations, 0);
            Ok(())
        }).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn schema_40_retires_codex_presets_and_keeps_existing_instances() {
    let path = std::env::temp_dir().join(format!("ant3-codex-v39-{}.sqlite", uuid::Uuid::new_v4()));
    let store = Store::open(&path).unwrap();
    store.seed_builtin_presets(&Protocol::OpenaiResponses).unwrap();
    store.transaction(|tx| {
        tx.execute_batch(
            r#"ALTER TABLE presets DROP COLUMN retired;
            INSERT INTO presets(name,version,body,created_at)
            VALUES ('default-ant','1.0.0','{"name":"default-ant","version":"1.0.0","protocol":"openai-responses"}',0),
                   ('legacy-tool','1','{"name":"legacy-tool","version":"1","protocol":"openai-responses","plugin_snapshots":[{"id":"external.codex"}]}',0),
                   ('legacy-cli','1','{"name":"legacy-cli","version":"1","protocol":"codex-cli"}',0);
            INSERT INTO fleets(id,preset_name,preset_version,snapshot,mode,desired_count,state,revision,created_at)
            VALUES ('old-fleet','default-ant','1.0.0','{}','maintain',1,'active',1,0);
            INSERT INTO instances(id,fleet_id,preset_name,preset_version,state,snapshot,created_at,slot,generation)
            VALUES ('old-instance','old-fleet','default-ant','1.0.0','ready','{}',0,0,1);
            INSERT INTO fleet_slots(fleet_id,slot,generation,enabled,fulfilled,instance_id)
            VALUES ('old-fleet',0,1,1,1,'old-instance');
            INSERT INTO settings(key,value,updated_at)
            VALUES ('preset-configuration:worker-ant@1.0.0','{"instructions":"Keep this","plugins":[{"id":"external.codex","version":"1.0.0"}]}',0);
            PRAGMA user_version=39;"#,
        )?;
        Ok(())
    }).unwrap();
    drop(store);

    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        store.reconcile_fleets().unwrap();
        assert_eq!(store.list("presets").unwrap().len(), 3);
        let worker = store.preset_configuration("worker-ant", "1.0.0").unwrap();
        assert_eq!(worker.instructions.as_deref(), Some("Keep this"));
        assert_eq!(worker.plugins.unwrap().len(), 0);
        assert_eq!(store.list("instances").unwrap()[0]["state"], "terminated");
        assert_eq!(store.fleet("old-fleet").unwrap()["revision"], 2);
        store.transaction(|tx| {
            let archived: u32 = tx.query_row(
                "SELECT count(*) FROM presets WHERE retired=1", [], |row| row.get(0),
            )?;
            assert_eq!(archived, 3);
            let violations: u32 = tx.query_row(
                "SELECT count(*) FROM pragma_foreign_key_check", [], |row| row.get(0),
            )?;
            assert_eq!(violations, 0);
            Ok(())
        }).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn rework_chains_cool_down_and_stop_at_the_bound() {
    use ant3_platform::board::{ReviewDecision, ReviewInput};
    let (s, t) = fixture();
    for round in 1..=ant3_platform::limits::REWORK_CHAIN_LIMIT {
        let r = provision(&s, &t);
        s.claim_board_task(id(&r), id(&t)).unwrap();
        finish(&s, &r, "completed");
        s.review_board_task(
            id(&t),
            &ReviewInput { run_id: id(&r).into(), decision: ReviewDecision::ChangesRequested, feedback: format!("round {round}") },
            &format!("rework-{round}"),
        )
        .unwrap();
        // Cooldown keeps the task out of offering until it elapses.
        assert!(s.board_pending().unwrap().is_empty(), "round {round} should cool down");
        // Fast-forward the cooldown for the test.
        s.transaction(|tx| {
            tx.execute("UPDATE board_tasks SET rework_not_before=0 WHERE id=?", [id(&t)])?;
            Ok(())
        })
        .unwrap();
    }
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    finish(&s, &r, "completed");
    assert_eq!(
        s.review_board_task(
            id(&t),
            &ReviewInput { run_id: id(&r).into(), decision: ReviewDecision::ChangesRequested, feedback: "once more".into() },
            "rework-overflow",
        )
        .unwrap_err()
        .1,
        "rework_chain_exhausted"
    );
    // Human acceptance still works and clears the chain.
    s.review_board_task(
        id(&t),
        &ReviewInput { run_id: id(&r).into(), decision: ReviewDecision::Accepted, feedback: String::new() },
        "accept-final",
    )
    .unwrap();
    assert_eq!(s.board_task(id(&t)).unwrap()["review_state"], "accepted");
}

#[test]
fn answered_question_survives_retry_and_storage_failure_does_not_reroute() {
    use ant3_platform::scheduling::interaction::TaskInput;
    for code in ["session_storage", "model_error"] {
        let (store, task) = fixture();
        let run = provision(&store, &task);
        let agent = run["instance_id"].as_str().unwrap();
        store.claim_board_task(id(&run), id(&task)).unwrap();
        store.finish(id(&run), agent, "completed",
            json!({"question":{"prompt":"Which city?","choices":[]}})).unwrap();
        let question = store.board_task(id(&task)).unwrap()["questions"][0].clone();
        store.post_task_input(id(&task), &TaskInput {
            text:"上海市".into(),run_id:None,question_id:Some(id(&question).into())
        }, "answer").unwrap();
        let resumed = store.claim().unwrap().unwrap();
        assert_eq!(resumed["instance_id"],agent);
        assert_eq!(id(&resumed),id(&run));
        store.finish(id(&run), agent, "failed", json!({"error":{"code":code}})).unwrap();
        store.reconcile_board().unwrap();
        let updated = store.board_task(id(&task)).unwrap();
        if code == "session_storage" {
            assert_eq!(updated["state"],"failed");
            assert_eq!(updated["error"],code);
            assert_eq!(updated["run_id"],id(&run));
            assert!(store.claim().unwrap().is_none());
        } else {
            let next = provision(&store,&updated);
            let prompt = next["input"].as_str().unwrap();
            assert_eq!(prompt.matches("上海市").count(),1);
            assert!(prompt.contains("Which city?"));
        }
    }
}

#[test]
fn typed_question_expires_without_fabricating_an_answer() {
    use ant3_platform::scheduling::interaction::TaskInput;
    let path = std::env::temp_dir().join(format!("ant3-timeout-{}.sqlite", uuid::Uuid::new_v4()));
    let (store, task) = fixture_with_store(Store::open(&path).unwrap());
    let run = provision(&store, &task);
    store.claim_board_task(id(&run), id(&task)).unwrap();
    let before = now();
    store.finish(id(&run), run["instance_id"].as_str().unwrap(), "completed",
        json!({"question":{"prompt":"Which cities?","input_type":"multiple","choices":["A","B"]}})).unwrap();
    let status = store.board_task(id(&task)).unwrap();
    let question = &status["questions"][0];
    assert_eq!(question["input_type"], "multiple");
    let deadline = question["expires_at"].as_i64().unwrap();
    assert!((before + 900_000..=now() + 900_000).contains(&deadline));
    assert!(store.claim().unwrap().is_none());
    rusqlite::Connection::open(&path).unwrap().execute(
        "UPDATE runs SET report=json_set(report,'$.question.expires_at',0) WHERE id=?", [id(&run)]
    ).unwrap();
    assert!(store.board_task(id(&task)).unwrap()["questions"].is_null());
    let late = TaskInput { text: "A".into(), run_id: None, question_id: Some(id(question).into()) };
    assert_eq!(store.post_task_input(id(&task), &late, "late").unwrap_err().1, "question_closed");
    let resumed = store.claim().unwrap().unwrap();
    assert_eq!(resumed["question_timed_out"], true);
    assert_eq!(resumed["user_answered"], false);
    assert!(store.operator_input(id(&run)).unwrap().messages.is_empty());
    assert!(store.claim().unwrap().is_none());
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn waiting_child_survives_restart_and_answer_queues_only_that_run() {
    use ant3_platform::scheduling::interaction::TaskInput;
    let root = std::env::temp_dir().join(format!("ant3-question-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("ant3.db");
    let store = Store::open(&path).unwrap();
    store
        .publish(Preset {
            name: "reader".into(),
            version: "1".into(),
            purpose: "Read evidence".into(),
            objective: "Report findings".into(),
            instructions: "Inspect supplied evidence".into(),
            protocol: Protocol::Demo,
            plugin: None,
        })
        .unwrap();
    let task = store.publish_board_task(&input("root"), "root").unwrap();
    let parent = provision(&store, &task);
    store.claim_board_task(id(&parent), id(&task)).unwrap();
    store
        .split_board_task(
            id(&parent),
            &SplitInput {
                tasks: vec![input("Ask"), input("Independent")],
            },
            "split",
        )
        .unwrap();
    finish(&store, &parent, "completed");
    let children = store.board_pending().unwrap();
    let child = provision(&store, &children[0]);
    store
        .claim_board_task(id(&child), id(&children[0]))
        .unwrap();
    store.enable_operator_input(id(&child)).unwrap();
    store
        .finish(
            id(&child),
            child["instance_id"].as_str().unwrap(),
            "completed",
            json!({
                "question":{"prompt":"Which source?","choices":["A","B"]},
                "observations":[{"output":{"content":{"job":"already done"}}}],
            }),
        )
        .unwrap();
    let independent = provision(&store, &children[1]);
    store
        .claim_board_task(id(&independent), id(&children[1]))
        .unwrap();
    finish(&store, &independent, "completed");
    assert_eq!(store.run(id(&child)).unwrap()["state"], "waiting");
    assert_eq!(
        store.board_task(id(&children[1])).unwrap()["state"],
        "completed"
    );
    assert!(store.claim().unwrap().is_none());
    drop(store);

    let store = Store::open(&path).unwrap();
    ant3_worker::recover(&store).await.unwrap();
    let status = store.task_execution_status(id(&task)).unwrap();
    let question = status["questions"][0]["id"].as_str().unwrap().to_owned();
    assert!(
        status["summary"]
            .as_str()
            .unwrap()
            .contains("Which source?")
    );
    let answer = TaskInput {
        text: "B".into(),
        run_id: None,
        question_id: Some(question),
    };
    let receipt = store.post_task_input(id(&task), &answer, "answer").unwrap();
    assert_eq!(
        receipt,
        store.post_task_input(id(&task), &answer, "answer").unwrap()
    );
    assert_eq!(
        store
            .post_task_input(id(&task), &answer, "duplicate")
            .unwrap_err()
            .1,
        "question_closed"
    );
    drop(store);

    let store = Store::open(&path).unwrap();
    ant3_worker::recover(&store).await.unwrap();
    let resumed = store.claim().unwrap().unwrap();
    assert_eq!(id(&resumed), id(&child));
    assert_eq!(resumed["user_answered"], true);
    assert!(store.claim().unwrap().is_none());
    assert_eq!(
        store.operator_input(id(&child)).unwrap().messages,
        ["User answer to your question:\nB"]
    );
    assert!(
        store
            .operator_input(id(&independent))
            .unwrap()
            .messages
            .is_empty()
    );

    // Crash after the answered delivery is admitted, before any tool dispatch.
    use ant3::session::SessionStore;
    let agent = child["instance_id"].as_str().unwrap();
    let mut active = store.load(agent).await.unwrap();
    let delivery = serde_json::to_string(&("platform", Store::run_delivery_id(id(&child), 1))).unwrap();
    active.active_run = Some("answered-model-request".into());
    active.active_delivery = Some(delivery.clone());
    active.active_start = active.turns.len();
    active.inputs.insert(delivery, "answered".into());
    active.turns.push(ant3::Turn::User("Source B".into()));
    store.save(agent, active.revision, &active).await.unwrap();
    drop(store);

    let store = Store::open(&path).unwrap();
    ant3_worker::recover(&store).await.unwrap();
    let resumed = store.claim().unwrap().unwrap();
    assert_eq!(id(&resumed), id(&child));
    assert_eq!(resumed["resume_count"], 2);
    assert_eq!(resumed["user_answered"], true);
    finish(&store, &child, "completed");
    assert_eq!(
        store.run(id(&child)).unwrap()["report"]["observations"][0]["output"]["content"]["job"],
        "already done"
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn operator_update_can_target_only_one_run() {
    use ant3_platform::scheduling::interaction::TaskInput;

    let (store, task) = fixture();
    let parent = provision(&store, &task);
    store.claim_board_task(id(&parent), id(&task)).unwrap();
    store
        .split_board_task(
            id(&parent),
            &SplitInput {
                tasks: vec![input("First"), input("Second")],
            },
            "split",
        )
        .unwrap();
    finish(&store, &parent, "completed");
    let children = store.board_pending().unwrap();
    let first = provision(&store, &children[0]);
    let second = provision(&store, &children[1]);
    for (run, task) in [(&first, &children[0]), (&second, &children[1])] {
        store.claim_board_task(id(run), id(task)).unwrap();
        store.enable_operator_input(id(run)).unwrap();
    }
    let mut message = TaskInput {
        text: "Check the result".into(),
        question_id: None,
        run_id: Some(id(&first).into()),
    };
    let receipt = store.post_task_input(id(&task), &message, "direct").unwrap();
    assert_eq!(store.post_task_input(id(&task), &message, "direct").unwrap(), receipt);
    assert_eq!(
        store.operator_input(id(&first)).unwrap().messages,
        ["User update for this task:\nCheck the result"]
    );
    assert!(store.operator_input(id(&second)).unwrap().messages.is_empty());
    message.run_id = Some(id(&second).into());
    assert_eq!(store.post_task_input(id(&task), &message, "direct").unwrap_err().1, "idempotency_conflict");
    message.run_id = Some(id(&parent).into());
    assert_eq!(store.post_task_input(id(&task), &message, "finished").unwrap_err().1, "recipient_not_running");
}

#[tokio::test]
async fn operator_update_fences_a_stale_dispatch_checkpoint() {
    use ant3::{
        Call,
        session::{SessionStore, ToolDispatch},
    };
    use ant3_platform::scheduling::interaction::TaskInput;
    let (store, task) = fixture();
    let run = provision(&store, &task);
    let agent = run["instance_id"].as_str().unwrap();
    store.claim_board_task(id(&run), id(&task)).unwrap();
    store.enable_operator_input(id(&run)).unwrap();
    let mut session = store.load(agent).await.unwrap();
    let old = store.operator_input(id(&run)).unwrap();
    store
        .post_task_input(
            id(&task),
            &TaskInput {
                text: "Hold the write".into(),
                run_id: None,
                question_id: None,
            },
            "steer",
        )
        .unwrap();
    let call = Call {
        id: "write".into(),
        name: "bash".into(),
        arguments: json!({"command":"write"}),
    };
    session.dispatches.push(ToolDispatch {
        run_id: id(&run).into(),
        original: call.clone(),
        effective: call,
        denied: None,
    });
    assert!(
        !store
            .checkpoint_operator_input(
                id(&run),
                agent,
                session.revision,
                &session,
                old.cursor,
                false
            )
            .unwrap()
    );
    assert!(store.load(agent).await.unwrap().dispatches.is_empty());
    let new = store.operator_input(id(&run)).unwrap();
    assert_eq!(new.messages, ["User update for this task:\nHold the write"]);
    session.dispatches.clear();
    assert!(
        store
            .checkpoint_operator_input(
                id(&run),
                agent,
                session.revision,
                &session,
                new.cursor,
                false
            )
            .unwrap()
    );
    assert!(store.operator_input(id(&run)).unwrap().messages.is_empty());
}

#[test]
fn approval_policy_preserves_limits_and_resolves_legacy_modes() {
    use ant3_platform::domain::permissions::ApprovalMode;
    let store = ant3_platform::store::Store::memory().unwrap();
    let settings = store.update_settings(json!({"ant_permissions":{
        "worker":{"mode":"full_access","external":false},
        "soldier":{"external":false,"mode":null}
    }})).unwrap();
    assert_eq!(settings["ant_permissions"]["soldier"]["mode"], "auto");
    let worker = store.settings_config().unwrap().ant_permissions.worker;
    assert_eq!(worker.mode, Some(ApprovalMode::FullAccess));
    for name in ["web_search","web_fetch"] {
        assert!(worker.allows(name));
        assert!(!worker.mode.unwrap().asks_for(name));
        assert!(!ApprovalMode::Auto.asks_for(name));
        assert!(ApprovalMode::Ask.asks_for(name));
        assert!(ApprovalMode::AcceptEdits.asks_for(name));
    }
    store.update_settings(json!({"ant_permissions":{"worker":{"mode":"auto"}}})).unwrap();
    let settings = store.settings_config().unwrap().ant_permissions;
    assert_eq!(settings.worker.mode, Some(ApprovalMode::Auto));
    assert!(!settings.worker.allows_external());
    assert!(!settings.worker.allows("browser"));
    assert!(!settings.worker.allows("computer_use"));
    assert_eq!(settings.soldier.mode, Some(ApprovalMode::Auto));
}

#[test]
fn preset_approval_modes_round_trip_without_relaxing_legacy_limits() {
    use ant3_platform::domain::permissions::{ApprovalMode, ExecutionPermissions};
    for (mode, edit, publish, shell, acp_read) in [
        (ApprovalMode::Ask, true, true, true, false),
        (ApprovalMode::AcceptEdits, false, true, true, false),
        (ApprovalMode::Auto, false, false, true, true),
        (ApprovalMode::FullAccess, false, false, false, true),
    ] {
        let permissions: ExecutionPermissions = serde_json::from_value(
            json!({"mode":mode, "external":false})
        ).unwrap();
        assert_eq!(permissions.mode, Some(mode));
        assert!(!permissions.allows_external());
        for tool in ["edit", "write", "apply_patch", "platform.workspace.write"] {
            assert_eq!(mode.asks_for(tool), edit);
        }
        assert_eq!(mode.asks_for("platform.workspace.publish"), publish);
        for tool in ["bash", "exec_command", "write_stdin"] {
            assert_eq!(mode.asks_for(tool), shell);
        }
        assert_eq!(mode.accepts_acp("read"), acp_read);
        assert_eq!(mode.accepts_acp("edit"), !edit);
        assert_eq!(mode.accepts_acp("execute"), !shell);
        assert!(!mode.asks_for("read"));
    }
    let legacy: ExecutionPermissions = serde_json::from_value(json!({"shell":false})).unwrap();
    assert_eq!(legacy.mode, None);
    assert!(!legacy.allows("bash"));
}

#[test]
fn task_approval_covers_pending_and_future_requests_until_completion() {
    use ant3_platform::board::{ReviewDecision, ReviewInput};
    use ant3_platform::domain::permissions::ApprovalMode;
    let (store, task) = fixture();
    let run = provision(&store, &task);
    store.claim_board_task(id(&run), id(&task)).unwrap();
    let once = store.request_approval(id(&run), "edit").unwrap();
    store.decide_approval(id(&task), &once, true, "once").unwrap();
    assert!(store.decide_scoped_approval(id(&task), &once, true, true, "once").is_err());
    let first = store.request_approval_in_mode(id(&run), "web_search", ApprovalMode::Auto).unwrap();
    let other = store.request_approval(id(&run), "bash").unwrap();
    let view = store.board_task(id(&task)).unwrap();
    assert_eq!(view["questions"][0]["approval_mode"], "auto");
    assert_eq!(view["questions"][0]["can_allow_task"], true);
    assert_eq!(store.approval_decision(id(&run), &first).unwrap(), None);
    assert!(store.decide_scoped_approval(id(&task), &first, false, true, "invalid").is_err());
    for _ in 0..2 {
        store.decide_scoped_approval(id(&task), &first, true, true, "task").unwrap();
    }
    assert!(store.decide_approval(id(&task), &first, true, "task").is_err());
    let later = store.request_approval(id(&run), "web_fetch").unwrap();
    for request in [&first, &other, &later] {
        assert_eq!(store.approval_decision(id(&run), request).unwrap(), Some(true));
    }
    assert!(store.board_task(id(&task)).unwrap()["questions"].is_null());
    let separate = store.publish_board_task(&input("other"), "other").unwrap();
    let second = provision(&store, &separate);
    store.claim_board_task(id(&second), id(&separate)).unwrap();
    let separate_id = store.request_approval(id(&second), "web_search").unwrap();
    assert_eq!(store.approval_decision(id(&second), &separate_id).unwrap(), None);
    assert!(store.decide_scoped_approval(id(&task), &separate_id, true, true, "wrong").is_err());
    finish(&store, &run, "completed");
    store.review_board_task(id(&task), &ReviewInput {
        run_id: id(&run).into(),
        decision: ReviewDecision::ChangesRequested,
        feedback: "Review again".into(),
    }, "reopen").unwrap();
    let reopened = provision(&store, &task);
    store.claim_board_task(id(&reopened), id(&task)).unwrap();
    let fresh = store.request_approval(id(&reopened), "bash").unwrap();
    assert_eq!(store.approval_decision(id(&reopened), &fresh).unwrap(), None);
}

#[test]
fn approvals_are_scoped_single_use_and_not_chat_answers() {
    use ant3_platform::scheduling::interaction::TaskInput;
    let (store, task) = fixture();
    let run = provision(&store, &task);
    store.claim_board_task(id(&run), id(&task)).unwrap();
    store.enable_operator_input(id(&run)).unwrap();
    let question = store.request_approval(id(&run), "Review this action").unwrap();
    assert_eq!(store.board_task(id(&task)).unwrap()["questions"][0]["kind"], "approval");
    let chat = TaskInput { text: "允许一次".into(), question_id: Some(question.clone()), run_id: None };
    assert!(store.post_task_input(id(&task), &chat, "chat").is_err());
    assert_eq!(store.approval_decision(id(&run), &question).unwrap(), None);
    store.decide_approval(id(&task), &question, false, "reject").unwrap();
    store.decide_approval(id(&task), &question, false, "reject").unwrap();
    assert!(store.decide_approval(id(&task), &question, true, "retry").is_err());
    assert_eq!(store.approval_decision(id(&run), &question).unwrap(), Some(false));
    assert!(store.board_task(id(&task)).unwrap()["questions"].is_null());
    let stale = store.request_approval(id(&run), "Expired request").unwrap();
    store.close_approval(id(&run), &stale).unwrap();
    assert!(store.decide_approval(id(&task), &stale, true, "late").is_err());
}

#[tokio::test]
async fn queued_followups_wait_for_final_checkpoints_in_order() {
    use ant3::session::SessionStore;
    use ant3_platform::scheduling::interaction::TaskInput;
    let (store, task) = fixture();
    let run = provision(&store, &task);
    let agent = run["instance_id"].as_str().unwrap();
    store.claim_board_task(id(&run), id(&task)).unwrap();
    store.enable_operator_input(id(&run)).unwrap();
    for text in ["first", "first", "second"] {
        let input = TaskInput { text: text.into(), run_id: Some(id(&run).into()), question_id: None };
        store.queue_followup(id(&task), &input, text).unwrap();
    }
    assert!(store.operator_input(id(&run)).unwrap().messages.is_empty());
    for expected in ["first", "second"] {
        let session = store.load(agent).await.unwrap();
        let prior = store.operator_input(id(&run)).unwrap();
        assert!(store.checkpoint_operator_input(id(&run), agent, session.revision, &session, prior.cursor, true).unwrap());
        assert_eq!(store.operator_input(id(&run)).unwrap().messages, [format!("User update for this task:\n{expected}")]);
    }
}

#[test]
fn paused_bash_keeps_partial_effects_and_resumes_without_replaying() {
    use ant3_platform::scheduling::interaction::RunControl;
    let (store, task) = fixture();
    let run = provision(&store, &task);
    let agent = run["instance_id"].as_str().unwrap();
    store.claim_board_task(id(&run), id(&task)).unwrap();
    store.enable_operator_input(id(&run)).unwrap();
    let mut control = RunControl { run_id: id(&run).into(), pause: true };
    store.control_task_run(id(&task), &control, "pause").unwrap();
    store.finish(id(&run), agent, "cancelled", json!({
        "observations":[{"call":{"name":"bash"},"output":{"content":{"error":"cancelled","outcome_unknown":true}}}],
        "error":{"code":"cancelled"}
    })).unwrap();
    assert_eq!(store.board_task(id(&task)).unwrap()["run_control"], "paused");
    assert!(store.claim().unwrap().is_none());
    control.pause = false;
    store.control_task_run(id(&task), &control, "resume").unwrap();
    assert_eq!(store.claim().unwrap().unwrap()["operator_resume"], true);
    store.finish(id(&run), agent, "completed", json!({"output":"verified"})).unwrap();
    let saved = store.run(id(&run)).unwrap();
    assert_eq!(saved["state"], "completed");
    assert_eq!(saved["report"]["observations"][0]["output"]["content"]["partial_effects_possible"], true);
}

#[test]
fn operator_pause_preserves_the_run_and_receipts_until_explicit_resume() {
    use ant3_platform::scheduling::interaction::{RunControl, TaskInput};

    let (store, task) = fixture();
    let task_id = id(&task);
    let run = provision(&store, &task);
    let run_id = id(&run);
    let agent = run["instance_id"].as_str().unwrap();
    store.claim_board_task(run_id, task_id).unwrap();
    store.enable_operator_input(run_id).unwrap();

    let pause = RunControl { run_id: run_id.into(), pause: true };
    assert_eq!(store.control_task_run(task_id, &pause, "pause").unwrap()["run_control"], "pausing");
    assert!(store.run_should_stop(run_id).unwrap());
    store.finish(run_id, agent, "cancelled", json!({
        "observations":[{"output":{"content":{"receipt":"saved"}}}],
        "error":{"code":"cancelled"}
    })).unwrap();
    assert_eq!(store.board_task(task_id).unwrap()["run_control"], "paused");
    assert!(store.claim().unwrap().is_none());
    store.post_task_input(task_id, &TaskInput {
        text: "Use the revised requirements".into(),
        run_id: None,
        question_id: None,
    }, "revision").unwrap();

    let resume = RunControl { run_id: run_id.into(), pause: false };
    assert_eq!(store.control_task_run(task_id, &resume, "resume").unwrap()["run_control"], "resuming");
    let resumed = store.claim().unwrap().unwrap();
    assert_eq!(id(&resumed), run_id);
    assert_eq!(resumed["operator_resume"], true);
    assert_eq!(store.operator_input(run_id).unwrap().messages, ["User update for this task:\nUse the revised requirements"]);
    store.control_task_run(task_id, &pause, "pause").unwrap();
    assert!(!store.run_should_stop(run_id).unwrap());
    store.finish(run_id, agent, "completed", json!({"output":"done"})).unwrap();
    assert_eq!(store.run(run_id).unwrap()["report"]["observations"][0]["output"]["content"]["receipt"], "saved");
}

#[test]
fn schedules_are_idempotent_and_skip_missed_repetitions() {
    use ant3_platform::board::Schedule;
    let (store, _) = fixture();
    let (_, request) = Schedule::from_message("定时 每10分钟 检查报告").unwrap().unwrap();
    let publication = input(request);
    let schedule = Schedule::Every(600_000);
    let task = store.schedule_board_task(&publication, &schedule, "repeat").unwrap();
    let task_id = id(&task);
    assert_eq!(task["state"], "scheduled");
    assert_eq!(
        store.schedule_board_task(&publication, &schedule, "repeat").unwrap()["id"],
        task_id
    );
    let due = task["scheduled_at"].as_i64().unwrap();
    assert_eq!(store.release_due_board_tasks(due - 1).unwrap(), 0);
    assert_eq!(store.release_due_board_tasks(due + 1_200_010).unwrap(), 1);
    assert_eq!(store.release_due_board_tasks(due + 1_800_000).unwrap(), 0);
    assert_eq!(store.board_task(task_id).unwrap()["scheduled_at"], due + 1_800_000);
    assert_eq!(store.cancel_board_task(task_id).unwrap()["state"], "cancelled");
    assert_eq!(store.release_due_board_tasks(due + 1_800_000).unwrap(), 0);

    let once = store.schedule_board_task(&publication, &Schedule::After(5000), "once").unwrap();
    let due = once["scheduled_at"].as_i64().unwrap();
    assert_eq!(store.release_due_board_tasks(due).unwrap(), 1);
    assert_eq!(store.board_task(id(&once)).unwrap()["state"], "pending");
    assert_eq!(store.release_due_board_tasks(due).unwrap(), 0);
}

#[test]
#[ignore = "requires an explicitly configured SSH-accessible Linux host"]
fn run_lease_cross_host_ssh() {
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let host = std::env::var("ANT3_LEASE_TEST_SSH_HOST").expect("SSH user and host");
    let port = std::env::var("ANT3_LEASE_TEST_SSH_PORT").unwrap_or_else(|_| "22".into());
    let remote = r#"
import hashlib
import json
import platform
import sys

def call(operation, **fields):
    print(json.dumps(dict(operation=operation, **fields)), flush=True)
    answer = json.loads(sys.stdin.readline())
    if "error" in answer:
        raise RuntimeError(answer["error"])
    return answer

assert platform.system() == "Linux"
task = call("claim")
call("dispatch")
call("renew")
digest = hashlib.sha256(task["input"].encode()).hexdigest()
report = {"output": digest, "system": platform.system(), "machine": platform.machine()}
call("progress", message="Linux checksum computed")
call("publish", report=report)
call("settle", report=report)
"#;
    let command = format!("timeout 30s python3 -u -c '{}'", remote.replace('\'', "'\\''"));
    let mut child = Command::new("ssh")
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "-p", &port, "--", &host, &command])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut request = |expected| {
        let request: Value = serde_json::from_str(&reader.next().unwrap().unwrap()).unwrap();
        assert_eq!(request["operation"], expected);
        request
    };
    let mut reply = |value: Value| {
        writeln!(stdin, "{value}").unwrap();
        stdin.flush().unwrap();
    };

    let (store, root) = fixture();
    let initial = provision(&store, &root);
    store.claim_board_task(id(&initial), id(&root)).unwrap();
    let split = store.split_board_task(
        id(&initial),
        &SplitInput { tasks: vec![input("abc"), input("local contribution")] },
        "cross-host",
    ).unwrap();
    finish(&store, &initial, "completed");
    let remote_task = split["task_ids"][0].as_str().unwrap();
    let local_task = split["task_ids"][1].as_str().unwrap();
    store.provision_board_task(remote_task, "reader", "1", "Linux checksum").unwrap();
    let duration = Duration::from_secs(30);

    request("claim");
    let claimed = store.claim_run_lease("oracle-linux", duration).unwrap().unwrap();
    assert!(store.claim_run_lease("mac-worker", duration).unwrap().is_none());
    let remote_input = store.board_task(remote_task).unwrap()["instructions"]
        .as_str()
        .unwrap()
        .to_owned();
    reply(json!({"input":remote_input}));

    request("dispatch");
    store.begin_run_dispatch(&claimed.lease).unwrap();
    store.claim_board_task(&claimed.lease.run_id, remote_task).unwrap();
    reply(json!({}));
    store.provision_board_task(local_task, "reader", "1", "Mac contribution").unwrap();
    let local = store.claim_run_lease("mac-worker", duration).unwrap().unwrap();
    store.begin_run_dispatch(&local.lease).unwrap();
    store.claim_board_task(&local.lease.run_id, local_task).unwrap();

    request("renew");
    store.renew_run_lease(&claimed.lease, duration).unwrap();
    reply(json!({}));
    let progress = request("progress");
    store.update_board_progress(
        &claimed.lease.run_id,
        progress["message"].as_str().unwrap(),
        "oracle-progress",
    ).unwrap();
    assert_eq!(
        store.board_task(remote_task).unwrap()["progress"]["message"],
        "Linux checksum computed",
    );
    reply(json!({}));
    let publication = request("publish");
    let artifact = store.publish_workspace_artifact(
        &claimed.lease.run_id,
        &ant3_platform::workspaces::PublishInput {
            name: "linux-checksum".into(),
            path: None,
            value: Some(publication["report"].clone()),
        },
        "oracle-artifact",
        |_, _| unreachable!("structured artifact has no workspace file"),
    ).unwrap();
    reply(json!({}));
    let result = request("settle");
    store.finish_run_lease(&claimed.lease, "completed", result["report"].clone()).unwrap();
    reply(json!({}));
    drop(stdin);
    assert!(child.wait().unwrap().success());
    store.finish_run_lease(&local.lease, "completed", json!({"output":"local contribution"})).unwrap();

    store.reconcile_board().unwrap();
    let report = store.board_task(remote_task).unwrap()["result"].clone();
    assert_eq!(report["system"], "Linux");
    let expected: String = Sha256::digest(remote_input.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(report["output"], expected);
    let files = store.published_files(None).unwrap();
    let published = &files["items"][0];
    assert_eq!(published["id"], artifact["id"]);
    assert_eq!(published["root_id"], root["id"]);
    assert_eq!(store.workspace_artifact(id(&artifact)).unwrap()["value"], report);
    assert_eq!(store.board_task(local_task).unwrap()["result"]["output"], "local contribution");

    // Integrate both settled child results in the original task for review.
    let integration = provision(&store, &root);
    store.claim_board_task(id(&integration), id(&root)).unwrap();
    let evidence = store.read_board(id(&integration)).unwrap();
    assert_eq!(evidence["tasks"].as_array().unwrap().iter().filter(|task| task["state"] == "completed").count(), 2);
    finish(&store, &integration, "completed");
    assert_eq!(store.board_task(id(&root)).unwrap()["review_state"], "pending");
    println!("Mac and Linux returned results to the same root task. Remote architecture {}", report["machine"]);
}

#[tokio::test]
async fn paired_worker_executes_a_child_on_the_original_board() {
    use ant3_link::{AccessStore, Connector, Gateway, PREFIX, Routes, WORKER_PATH};
    use ant3_server::api::{App, router};
    use reqwest::{Client, StatusCode};
    use std::time::Duration;

    let (store, _) = fixture();
    let directory = std::env::temp_dir().join(format!("ant3-worker-pair-{}", uuid::Uuid::new_v4()));
    let access = AccessStore::open(&directory).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let token = "a".repeat(64);
    let app = router(App {
        store: store.clone(),
        token: token.clone(),
        cancellations: Default::default(),
        models: Default::default(),
    });
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let gateway = Gateway::start(
        &["127.0.0.1:0".parse().unwrap()], port, token, access.clone(),
        &tokio::runtime::Handle::current(),
    ).unwrap();
    let origin = format!("http://{}", gateway.addresses()[0]);
    let routes = Routes::new([&origin]).unwrap();
    let pair = |invite: ant3_link::PairingLink, name: &'static str| async move {
        Connector::pair(&invite.url.parse().unwrap(), name.into()).await.unwrap().0.token
    };
    let phone = pair(access.create_invite(&routes, "Phone", 300).unwrap(), "Phone").await;
    let linux = pair(access.create_worker_invite(&routes, "Linux", 300).unwrap(), "Linux").await;
    let other = pair(access.create_worker_invite(&routes, "Other Worker", 300).unwrap(), "Other").await;
    let http = Client::new();
    let send = |credential: &str, operation: Value| {
        http.post(format!("{origin}{PREFIX}{WORKER_PATH}"))
            .bearer_auth(credential)
            .header("x-ant3-worker-id", "untrusted")
            .json(&operation).send()
    };
    let claim = || json!({"operation":"claim"});
    assert_eq!(send(&phone, claim()).await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(
        http.get(format!("{origin}{PREFIX}/api/v1/board")).bearer_auth(&linux).send().await.unwrap().status(),
        StatusCode::FORBIDDEN,
    );

    let root: Value = http.post(format!("{origin}{PREFIX}/api/v1/board/tasks"))
        .bearer_auth(&phone).header("idempotency-key", "from-phone")
        .json(&input("same colony")).send().await.unwrap().error_for_status().unwrap()
        .json().await.unwrap();
    let parent = provision(&store, &root);
    store.claim_board_task(id(&parent), id(&root)).unwrap();
    let split = store.split_board_task_with_portability(
        id(&parent),
        &SplitInput { tasks: vec![input("remote text"), input("local tools")] },
        "divide",
        &[0],
    ).unwrap();
    finish(&store, &parent, "completed");
    let remote_task = split["task_ids"][0].as_str().unwrap();
    let local_task = split["task_ids"][1].as_str().unwrap();
    let initial: Value = send(&linux, claim()).await.unwrap().json().await.unwrap();
    assert_eq!(initial, Value::Null);
    for task in [remote_task, local_task] {
        store.provision_board_task(task, "reader", "1", "test").unwrap();
    }

    let local = store.claim_run_lease("mac-worker", Duration::from_secs(30)).unwrap().unwrap();
    store.begin_run_dispatch(&local.lease).unwrap();
    store.claim_board_task(&local.lease.run_id, local_task).unwrap();
    let assigned: Value = send(&linux, claim()).await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let lease = &assigned["lease"];
    assert!(assigned["task"].as_str().unwrap().contains("Inspect remote text"));
    assert_eq!(send(&other, json!({"operation":"start","lease":lease})).await.unwrap().status(), StatusCode::FORBIDDEN);
    let start = json!({"operation":"start","lease":lease});
    send(&linux, start.clone()).await.unwrap().error_for_status().unwrap();
    send(&linux, start).await.unwrap().error_for_status().unwrap();
    let heartbeat: Value = send(&linux, json!({"operation":"renew","lease":lease}))
        .await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(heartbeat, json!({"stop":false,"draining":false}));
    send(&linux, json!({"operation":"progress","lease":lease,"message":"Remote checkpoint","key":"checkpoint"}))
        .await.unwrap().error_for_status().unwrap();
    assert_eq!(store.board_task(remote_task).unwrap()["progress"]["message"], "Remote checkpoint");
    let settled = json!({"operation":"finish","lease":lease,"outcome":{"kind":"answer","text":"Remote contribution"}});
    send(&linux, settled.clone()).await.unwrap().error_for_status().unwrap();
    send(&linux, settled).await.unwrap().error_for_status().unwrap();
    assert_eq!(
        send(&linux, json!({"operation":"progress","lease":lease,"message":"Late","key":"late"})).await.unwrap().status(),
        StatusCode::CONFLICT,
    );
    store.finish_run_lease(&local.lease, "completed", json!({"output":"Mac contribution"})).unwrap();
    store.reconcile_board().unwrap();
    for (task, output) in [(remote_task, "Remote contribution"), (local_task, "Mac contribution")] {
        let task: Value = http.get(format!("{origin}{PREFIX}/api/v1/board/tasks/{task}"))
            .bearer_auth(&phone).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(task["root_id"], root["id"]);
        assert_eq!(task["result"]["output"], output);
    }
    assert_eq!(store.board_task(id(&root)).unwrap()["state"], "pending");
    let linux_entry = access.access_entries().unwrap().into_iter()
        .find(|entry| entry.name.as_deref() == Some("Linux")).unwrap();
    access.revoke_access(&linux_entry.id, true).unwrap();
    assert_eq!(send(&linux, claim()).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    drop(gateway);
    server.abort();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn expired_remote_text_run_returns_to_local_worker() {
    use std::time::Duration;

    let (store, root) = fixture();
    let parent = provision(&store, &root);
    store.claim_board_task(id(&parent), id(&root)).unwrap();
    let split = store.split_board_task_with_portability(
        id(&parent), &SplitInput { tasks: vec![input("portable")] }, "portable", &[0],
    ).unwrap();
    finish(&store, &parent, "completed");
    let task = split["task_ids"][0].as_str().unwrap();
    store.provision_board_task(task, "reader", "1", "portable").unwrap();
    let duration = Duration::from_secs(30);
    let remote = store.claim_remote_run("remote", duration).unwrap().unwrap();
    store.begin_remote_dispatch(&remote.lease).unwrap();
    store.transaction(|tx| {
        tx.execute("UPDATE run_leases SET expires_at=0 WHERE run_id=?", [&remote.lease.run_id])?;
        Ok(())
    }).unwrap();
    assert!(store.claim_remote_run("next-remote", duration).unwrap().is_none());
    let local = store.claim_run_lease("local", duration).unwrap().unwrap();
    assert_eq!(local.lease.run_id, remote.lease.run_id);
    store.begin_run_dispatch(&local.lease).unwrap();
    assert_eq!(
        store.finish_remote_dispatch(&remote.lease, "completed", json!({"output":"stale"})).unwrap_err().1,
        "run_lease_lost",
    );
    store.finish_run_lease(&local.lease, "completed", json!({"output":"local recovery"})).unwrap();
    store.reconcile_board().unwrap();
    assert_eq!(store.board_task(task).unwrap()["result"]["output"], "local recovery");
}

fn opportunity(name: &str) -> ant3_platform::board::SwarmAction {
    ant3_platform::board::SwarmAction::Open {
            required_tools:vec![],
            portable:None,
        gap_key: name.into(),
        title: name.into(),
        instructions: format!("Check {name}"),
        acceptance: "verify evidence".into(),
    }
}

#[test]
fn swarm_work_is_live_flat_scoped_and_wakes_before_the_last_peer() {
    use ant3_platform::{board::SwarmAction, notes::NoteInput};
    let (s, t) = fixture();
    let start = |task: &Value| {
        let r = provision(&s, task);
        s.claim_board_task(id(&r), id(task)).unwrap();
        r
    };
    let owner = start(&t);
    assert_eq!(s.board_task(id(&t)).unwrap()["workshop"]["mode"], "solo");
    let first = s
        .swarm_action(id(&owner), &opportunity("source"), "create")
        .unwrap();
    assert_eq!(
        first,
        s.swarm_action(id(&owner), &opportunity("source"), "create")
            .unwrap()
    );
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "running");
    let a = start(&s.board_task(first["task_id"].as_str().unwrap()).unwrap());
    let second = s
        .swarm_action(id(&a), &opportunity("counterexample"), "other")
        .unwrap();
    assert_eq!(
        s.swarm_action(id(&owner), &opportunity("counterexample"), "dup")
            .unwrap()["created"],
        false
    );
    let b_task = s.board_task(second["task_id"].as_str().unwrap()).unwrap();
    assert_eq!(b_task["parent_id"], t["id"]);
    assert_eq!(b_task["workshop"]["goal"], t["instructions"]);
    let b = start(&b_task);
    let cursor = s.peer_changes(id(&b), 0).unwrap().unwrap()["workshop_cursor"]
        .as_i64()
        .unwrap();
    s.write_board_note(
        id(&a),
        &NoteInput {
            key: "primary".into(),
            body: "dated source".into(),
            expected_revision: 0,
            support: vec![],
        },
        "note",
    )
    .unwrap();
    let update = s.board_task(id(&t)).unwrap()["progress"]["message"].clone();
    assert!(update.as_str().unwrap().contains("证据更新"));
    assert!(!update.as_str().unwrap().contains("dated source"));
    let delta = s.peer_changes(id(&b), cursor).unwrap().unwrap();
    assert_eq!(
        delta["untrusted_peer_changes"][0]["data"]["excerpt"],
        "dated source"
    );
    assert!(
        s.peer_changes(id(&b), delta["workshop_cursor"].as_i64().unwrap())
            .unwrap()
            .is_none()
    );
    let unrelated = s.publish_board_task(&input("other"), "outside").unwrap();
    let outsider = start(&unrelated);
    assert!(s.peer_changes(id(&outsider), 0).unwrap().is_none());
    let close = SwarmAction::Converge {
        reason: "Current evidence covers the goal".into(),
    };
    assert!(s.swarm_action(id(&a), &close, "early").is_err());
    assert!(
        s.split_board_task(
            id(&owner),
            &SplitInput {
                tasks: vec![input("x")]
            },
            "mix"
        )
        .is_err()
    );
    finish(&s, &owner, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "waiting");
    finish(&s, &a, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "pending");
    assert_eq!(s.board_task(id(&b_task)).unwrap()["state"], "running");
    let resumed = start(&t);
    let extra = s
        .swarm_action(id(&b), &opportunity("extra"), "extra")
        .unwrap();
    let pending = s.swarm_action(id(&resumed), &close, "check").unwrap();
    assert_eq!(pending["coverage"]["unresolved"],json!(["counterexample","extra","source"]));
    s.swarm_action(id(&resumed), &support(&["counterexample","extra","source"]), "assess").unwrap();
    let result = s.swarm_action(id(&resumed), &close, "covered").unwrap();
    assert_eq!(result["retired"], 1);
    assert_eq!(
        s.board_task(extra["task_id"].as_str().unwrap()).unwrap()["state"],
        "cancelled"
    );
    assert!(
        s.swarm_action(id(&b), &opportunity("late"), "late")
            .is_err()
    );
    assert_eq!(s.board_task(id(&b_task)).unwrap()["state"], "running");
    finish(&s, &b, "completed");
    finish(&s, &resumed, "completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"], "completed");
    let follow = s
        .continue_board_task(id(&t), &input("next"), "again", &[], None)
        .unwrap();
    let next = start(&follow);
    assert!(s.peer_changes(id(&next), 0).unwrap().is_none());
    assert_eq!(
        s.swarm_action(id(&next), &opportunity("source"), "fresh")
            .unwrap()["created"],
        true
    );
}

#[test]
fn swarm_evidence_resumes_owner_and_preserves_draft_after_peer_loss() {
    use ant3_platform::{board::SwarmAction, workspaces::PublishInput as File};
    let (s, root) = fixture();
    let owner = provision(&s, &root);
    s.claim_board_task(id(&owner), id(&root)).unwrap();
    let opened = s
        .swarm_action(id(&owner), &opportunity("explore"), "work")
        .unwrap();
    let child = s.board_task(opened["task_id"].as_str().unwrap()).unwrap();
    let peer = provision(&s, &child);
    s.claim_board_task(id(&peer), id(&child)).unwrap();
    let publish = |run: &Value, name: &str| {
        s.publish_workspace_artifact(
            id(run),
            &File {
                name: name.into(),
                path: Some(name.into()),
                value: None,
            },
            "share",
            |_, _| Ok(b"evidence".to_vec()),
        )
        .unwrap()
    };
    let draft = publish(&owner, "draft.md");
    finish(&s, &owner, "completed");
    s.update_board_progress(id(&peer), "checking", "p").unwrap();
    assert_eq!(
        s.board_task(id(&root)).unwrap()["progress"]["message"],
        "集群已完成 0/1 · checking"
    );
    s.reconcile_board().unwrap();
    assert!(s.board_pending().unwrap().is_empty());
    publish(&peer, "source.md");
    s.reconcile_board().unwrap();
    let next = provision(&s, &root);
    s.claim_board_task(id(&next), id(&root)).unwrap();
    let prompt = s
        .execution_prompt(&s.board_task(id(&root)).unwrap())
        .unwrap();
    assert!(prompt.contains(id(&draft)));
    s.swarm_action(id(&next), &support(&["explore"]), "assess").unwrap();
    s.swarm_action(
        id(&next),
        &SwarmAction::Converge {
            reason: "Evidence sufficient".into(),
        },
        "end",
    )
    .unwrap();
    finish(&s, &peer, "failed");
    let final_file = publish(&next, "final.md");
    finish(&s, &next, "completed");
    let done = s.board_task(id(&root)).unwrap();
    assert_eq!(done["state"], "completed");
    let files = done["delivery"]["artifacts"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["id"], final_file["id"]);
    assert_eq!(files[1]["id"], draft["id"]);
    assert!(s.board_pending().unwrap().is_empty());
}

fn support(keys: &[&str]) -> ant3_platform::board::SwarmAction {
    use ant3_platform::board::{Area, CoverageStatus, SwarmAction};
    SwarmAction::Assess {
        areas: keys
            .iter()
            .map(|key| Area {
                key: key.to_string(),
                objective: key.to_string(),
                status: CoverageStatus::Supported,
                evidence: format!("checked note primary for {key}"),
            })
            .collect(),
    }
}

#[test]
fn coverage_recruits_atomically_and_requires_an_owner_decision() {
    use ant3_platform::board::{Area, CoverageStatus, SwarmAction};
    let (s, t) = fixture();
    let owner = provision(&s, &t);
    s.claim_board_task(id(&owner), id(&t)).unwrap();
    let patch = |evidence: &str| SwarmAction::Assess {
        areas: vec![
            Area {
                key: "source".into(),
                objective: "source".into(),
                status: CoverageStatus::Delegate,
                evidence: "collect primary records and return dates".into(),
            },
            Area {
                key: "local".into(),
                objective: "local".into(),
                status: CoverageStatus::Supported,
                evidence: evidence.into(),
            },
        ],
    };
    assert!(s.swarm_action(id(&owner), &patch(" "), "partial").is_err());
    assert!(s.board_pending().unwrap().is_empty());
    let plan = s
        .swarm_action(id(&owner), &patch("note A"), "plan")
        .unwrap();
    assert_eq!(
        plan,
        s.swarm_action(id(&owner), &patch("note A"), "plan")
            .unwrap()
    );
    assert_eq!(plan["coverage"]["unresolved"], json!(["source"]));
    let child = plan["recruited"][0]["task_id"].as_str().unwrap();
    let peer = provision(&s, &s.board_task(child).unwrap());
    s.claim_board_task(id(&peer), child).unwrap();
    let status = s.read_board_result(id(&owner), child, 0, 128).unwrap();
    assert_eq!(status["ready"], false);
    assert_eq!(status["state"], "running");
    assert!(status.get("content").is_none());
    assert!(
        s.swarm_action(id(&peer), &support(&["source"]), "self")
            .is_err()
    );
    finish(&s, &peer, "completed");
    assert_eq!(
        s.read_board_result(id(&owner), child, 0, 128).unwrap()["ready"],
        true
    );
    let close = SwarmAction::Converge {
        reason: "no material gains remain".into(),
    };
    assert_eq!(
        s.swarm_action(id(&owner), &close, "premature").unwrap()["converged"],
        false
    );
    let limited = SwarmAction::Assess {
        areas: vec![Area {
            key: "source".into(),
            objective: "source".into(),
            status: CoverageStatus::Limited,
            evidence: "archive missing after checking both registries".into(),
        }],
    };
    let result = s.swarm_action(id(&owner), &limited, "limits").unwrap();
    assert_eq!(result["coverage"]["supported"], 1);
    assert_eq!(result["coverage"]["limited"], 1);
    assert_eq!(
        s.swarm_action(id(&owner), &close, "done").unwrap()["converged"],
        true
    );
}

#[test]
fn workshop_reuses_delivered_files_across_reworded_tasks_but_not_drafts() {
    let (s, t) = fixture();
    let author = provision(&s, &t);
    s.claim_board_task(id(&author), id(&t)).unwrap();
    let publish = |name: &str| {
        s.publish_workspace_artifact(
            id(&author),
            &ant3_platform::workspaces::PublishInput {
                name: name.into(),
                path: Some(name.into()),
                value: None,
            },
            name,
            |_, _| Ok("原文\n## Sources\nprior evidence".as_bytes().to_vec()),
        )
        .unwrap()
    };
    let file = publish("report.md");
    let draft = publish("draft.md");
    s.finish(
        id(&author),
        author["instance_id"].as_str().unwrap(),
        "completed",
        json!({"output":format!("[report](ant3-artifact:{})",id(&file))}),
    )
    .unwrap();
    s.reconcile_board().unwrap();
    let attached=s.publish_board_task_with_attachments(&input("root"),"different-files",&[
        ant3_platform::board::AttachmentInput{name:"input.txt".into(),media_type:"text/plain".into(),content:b"new input".to_vec()}
    ]).unwrap();
    let isolated=provision(&s,&attached);
    s.claim_board_task(id(&isolated),id(&attached)).unwrap();
    assert!(s.read_workspace_artifact(id(&isolated),id(&file)).is_ok());
    assert!(s.read_workspace_artifact(id(&isolated),id(&draft)).is_err());
    finish(&s,&isolated,"completed");
    let mut quote = input("different");
    quote.instructions = format!("[原任务时间线](ant3-task:{})\n\ncheck", id(&t));
    for (request, key, allowed) in [
        (input("root"), "same", true),
        (quote, "quote", true),
        (input("root!"), "different", true),
    ] {
        let current = s.publish_board_task(&request, key).unwrap();
        let viewer = provision(&s, &current);
        let context = s
            .board_conversation_context(id(&current))
            .unwrap()
            .prompt(12000);
        assert_eq!(
            context.contains("readable_artifacts\""),
            allowed,
            "{context}"
        );
        assert!(!context.contains("prior evidence"));
        s.claim_board_task(id(&viewer), id(&current)).unwrap();
        let read = s.read_workspace_artifact(id(&viewer), id(&file));
        if allowed {
            assert!(context.contains("[3,\"Sources\"]"));
            assert_eq!(read.unwrap()["content"], "原文\n## Sources\nprior evidence");
        } else {
            assert_eq!(read.unwrap_err().1, "workspace_artifact_out_of_scope");
        }
        assert!(s.read_workspace_artifact(id(&viewer), id(&draft)).is_err());
        finish(&s, &viewer, "completed");
    }
    for i in 0..13 {
        let later = s.publish_board_task(&input("later"), &format!("later-{i}")).unwrap();
        let work = provision(&s, &later);
        s.claim_board_task(id(&work), id(&later)).unwrap();
        finish(&s, &work, "completed");
    }
    let current = s.publish_board_task(&input("revise the earlier document"), "retrieve").unwrap();
    let reader = provision(&s, &current);
    s.claim_board_task(id(&reader), id(&current)).unwrap();
    assert!(s.read_workspace_artifact(id(&reader), id(&file)).is_err());
    assert_eq!(s.workshop_history(id(&reader), "", 0).unwrap()["next_offset"], 8);
    let found = s.workshop_history(id(&reader), "report.md", 0).unwrap();
    assert_eq!(found["tasks"][0]["task_id"], id(&t));
    assert!(s.read_workspace_artifact(id(&reader), id(&file)).is_ok());
    assert!(s.read_workspace_artifact(id(&reader), id(&draft)).is_err());
    let dir = std::env::temp_dir().join(format!("import-{}", id(&current)));
    s.set_workspace_root(&dir).unwrap();
    let local = ant3_worker::workspaces::LocalWorkspace::new(&s);
    let copy = |source, key| local.import_artifact(id(&reader), source, "report.md", key);
    assert!(copy(id(&draft), "private").is_err());
    let saved = copy(id(&file), "copy").unwrap();
    assert_eq!(saved, copy(id(&file), "copy").unwrap());
    assert_eq!(copy(id(&file), "other").unwrap_err().1, "workspace_file_exists");
    assert_eq!(local.run_workspace_read(id(&reader), "report.md").unwrap()["content"], "原文\n## Sources\nprior evidence");
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn peers_exchange_small_checks_and_reopen_late_evidence() {
    use ant3_platform::board::SwarmAction;
    let (s, t) = fixture();
    let start = |task: &Value| {
        let r = provision(&s, task);
        s.claim_board_task(id(&r), id(task)).unwrap();
        r
    };
    let owner = start(&t);
    let recruit = |key: &str| {
        let job = s.swarm_action(id(&owner), &opportunity(key), key).unwrap();
        start(&s.board_task(job["task_id"].as_str().unwrap()).unwrap())
    };
    let a = recruit("primary");
    let b = recruit("second");
    let offer = SwarmAction::Offer {
        gap_key: "extra".into(),
        title: "extra".into(),
    };
    s.swarm_action(id(&a), &offer, "offer").unwrap();
    let offered = s.peer_changes(id(&b), 0).unwrap().unwrap();
    assert_eq!(offered["untrusted_open_checks"][0]["key"], "extra");
    let take = SwarmAction::Take {
        gap_key: "extra".into(),
    };
    s.swarm_action(id(&b), &take, "take").unwrap();
    let taken = s.peer_changes(id(&owner), 0).unwrap().unwrap();
    assert!(taken.get("untrusted_open_checks").is_none());
    assert!(s.swarm_action(id(&a), &take, "duplicate").is_err());
    assert!(
        s.swarm_action(id(&owner), &opportunity("extra"), "competing")
            .is_err()
    );
    assert!(s.board_pending().unwrap().is_empty());
    assert_eq!(
        s.board_task(id(&t)).unwrap()["workshop"]["assists"][0]["taken_by"],
        b["id"]
    );
    s.swarm_action(
        id(&b),
        &SwarmAction::Release {
            gap_key: "extra".into(),
        },
        "release",
    )
    .unwrap();
    s.swarm_action(id(&a), &take, "retake").unwrap();
    let before = s.board_task(id(&t)).unwrap()["progress"].clone();
    s.record("execution.tool_completed",id(&a),json!({"data":{"call":{"name":"web_fetch"}}})).unwrap();
    assert_eq!(s.board_task(id(&t)).unwrap()["progress"], before);
    s.swarm_action(
        id(&owner),
        &support(&["primary", "second", "extra"]),
        "review",
    )
    .unwrap();
    let close = SwarmAction::Converge {
        reason: "verified all areas".into(),
    };
    s.swarm_action(id(&owner), &close, "close").unwrap();
    assert_eq!(
        s.board_task(id(&t)).unwrap()["workshop"]["can_recruit"],
        false
    );
    s.update_board_progress(id(&a), "new evidence changes date", "correction")
        .unwrap();
    let view = s.board_task(id(&t)).unwrap();
    assert_eq!(view["workshop"]["can_recruit"], true);
    assert_eq!(
        view["workshop"]["coverage"]["unresolved"],
        json!(["primary"])
    );
    assert_eq!(
        s.swarm_action(id(&owner), &close, "check").unwrap()["converged"],
        false
    );
    let publish = |key| s.publish_workspace_artifact(id(&owner),
        &ant3_platform::workspaces::PublishInput {
            name: "report".into(), path: None, value: Some(json!({"ready":true})),
        }, key, |_,_| unreachable!());
    assert_eq!(publish("final-version").unwrap_err().1, "peer_evidence_requires_review");
    let challenge = SwarmAction::Challenge {
        gap_key: "extra".into(),
        reason: "contradicted by the revised source".into(),
    };
    assert_eq!(
        s.swarm_action(id(&b), &challenge, "dispute").unwrap()["reopened"],
        true
    );
    s.swarm_action(id(&owner), &support(&["primary", "extra"]), "resolve")
        .unwrap();
    let published = publish("final-version").unwrap();
    assert_eq!(publish("final-version").unwrap()["id"],published["id"]);
    assert_eq!(
        s.swarm_action(id(&owner), &close, "finish").unwrap()["converged"],
        true
    );
}
#[test]
fn retry_recovers_scoped_public_sources_not_private_tool_output() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    s.update_board_progress(id(&r), "checked original", "p")
        .unwrap();
    for (name, body) in [("bash", "private text"), ("web_fetch", "public document")] {
        s.record("execution.tool_completed",id(&r),json!({"data":{"call":{"name":name},"output":{"content":{
            "source":"https://example.org/doc.pdf","digest":"sha256:sample","start_byte":44,"text":body
        }}}})).unwrap();
    }
    finish(&s, &r, "failed");
    let next = provision(&s, &t);
    let prompt = next["input"].as_str().unwrap();
    assert!(prompt.contains("checked original") && prompt.contains("public document"));
    assert!(!prompt.contains("private text"));
    s.claim_board_task(id(&next), id(&t)).unwrap();
    finish(&s, &next, "completed");
    let follow = s
        .continue_board_task(id(&t), &input("different"), "different", &[], None)
        .unwrap();
    assert!(
        !s.execution_prompt(&follow)
            .unwrap()
            .contains("public document")
    );
}

#[test]
fn tool_count_alone_cannot_trigger_collaboration() {
    use ant3_platform::board::{Area, CoverageStatus, SwarmAction};
    let (s, t) = fixture();
    let owner = provision(&s, &t);
    s.claim_board_task(id(&owner), id(&t)).unwrap();
    let plan = SwarmAction::Assess {
        areas: ["a", "b"]
            .into_iter()
            .map(|key| Area {
                key: key.into(),
                objective: key.into(),
                status: CoverageStatus::Open,
                evidence: "check".into(),
            })
            .collect(),
    };
    let response = s.swarm_action(id(&owner), &plan, "plan").unwrap();
    assert!(response["parallel_review"].is_object());
    for _ in 0..12 {
        s.record("execution.tool_completed",id(&owner),json!({"data":{"call":{"name":"web_fetch"},"output":{"content":{"text":"useful source"}}}})).unwrap();
    }
    assert!(s.research_demand(id(&owner)).unwrap().is_empty());
    assert!(s.peer_changes(id(&owner), 0).unwrap().is_none());
    assert!(s.board_pending().unwrap().is_empty());
}

#[test]
fn research_demand_is_receipt_scoped_and_cannot_recruit_twice_for_a_gap() {
    use ant3_platform::board::{Area, CoverageStatus, SwarmAction};
    let (s,t)=fixture();
    let owner=provision(&s,&t);
    s.claim_board_task(id(&owner),id(&t)).unwrap();
    let plan=SwarmAction::Assess{areas:["history","costs","limitations"].into_iter().map(|key|Area{
        key:key.into(),objective:format!("Check public {key}"),status:CoverageStatus::Open,evidence:"Compare original sources".into(),
    }).collect()};
    s.swarm_action(id(&owner),&plan,"early").unwrap();
    assert!(s.board_pending().unwrap().is_empty());
    for q in ["project history","maintenance costs","irrelevant"] {
        s.record("execution.tool_completed",id(&owner),json!({"data":{"call":{"name":"web_search","arguments":{"query":q}},"output":{"content":{"results":[]}}}})).unwrap();
    }
    let offers=s.research_demand(id(&owner)).unwrap();
    assert_eq!(offers.len(),2);
    assert!(offers.iter().all(|a|a["gap_key"]!="limitations"));
    assert!(s.research_demand(id(&owner)).unwrap().is_empty());
    assert!(s.board_pending().unwrap().is_empty());
    let invite=SwarmAction::Recruit{gap_key:"costs".into()};
    let first=s.swarm_action(id(&owner),&invite,"invite").unwrap();
    assert_eq!(first["created"],true);
    assert_eq!(s.swarm_action(id(&owner),&invite,"again").unwrap()["created"],false);
    assert_eq!(s.board_pending().unwrap().len(),1);
    let peer=provision(&s,&json!({"id":first["task_id"]}));
    s.claim_board_task(id(&peer),first["task_id"].as_str().unwrap()).unwrap();
    s.swarm_action(id(&peer),&SwarmAction::Take{gap_key:"history".into()},"take").unwrap();
    assert!(s.swarm_action(id(&owner),&SwarmAction::Recruit{gap_key:"history".into()},"race").is_err());
    let settled=SwarmAction::Assess{areas:vec![Area{key:"history".into(),objective:"Check public history".into(),status:CoverageStatus::Supported,evidence:"verified original".into()}]};
    s.swarm_action(id(&owner),&settled,"done").unwrap();
    assert!(s.swarm_action(id(&owner),&SwarmAction::Recruit{gap_key:"history".into()},"late").is_err());
}

#[test]
fn wandering_peers_only_claim_fresh_visible_unowned_checks() {
    use ant3_platform::board::{Area,CoverageStatus,SwarmAction};
    let (s,t)=fixture();
    let owner=provision(&s,&t);
    s.claim_board_task(id(&owner),id(&t)).unwrap();
    let plan=SwarmAction::Assess{areas:["history","costs"].map(|key|Area{
        key:key.into(),objective:format!("Check {key}"),status:CoverageStatus::Open,evidence:String::new(),
    }).into()};
    s.swarm_action(id(&owner),&plan,"assess").unwrap();
    let blocked=|q:&str|s.record("execution.tool_completed",id(&owner),json!({"data":{"call":{"name":"web_search","arguments":{"query":q}},"output":{"content":{"weak_match":true}}}})).unwrap();
    blocked("history");
    assert_eq!(s.research_demand(id(&owner)).unwrap().len(),1);
    s.transaction(|tx|{
        tx.execute("UPDATE board_traces SET updated_at=0 WHERE kind='blocker'",[])?;
        Ok(())
    }).unwrap();
    s.self_select_sweep(true).unwrap();
    s.reconcile_fleets().unwrap();
    s.self_select_sweep(true).unwrap();
    assert!(s.claim().unwrap().is_none());
    for q in ["project costs","costs audit","annual costs"] {blocked(q)}
    assert_eq!(s.research_demand(id(&owner)).unwrap().len(),1);
    s.self_select_sweep(false).unwrap();
    assert!(s.claim().unwrap().is_none());
    s.reconcile_fleets().unwrap();
    s.self_select_sweep(true).unwrap();
    s.reconcile_fleets().unwrap();
    s.self_select_sweep(true).unwrap();
    let picked=s.claim().unwrap().expect("a responsive wandering peer");
    let child=s.transaction(|tx|Ok(tx.query_row("SELECT title FROM board_tasks WHERE run_id=? AND route_state='self-selected'",[id(&picked)],|r|r.get::<_,String>(0))?)).unwrap();
    assert_eq!(child,"Check costs");
    s.self_select_sweep(true).unwrap();
    assert!(s.claim().unwrap().is_none());
}

#[test]
fn unplanned_research_can_attract_a_peer_without_creating_an_obligation() {
    let (s, t) = research_fixture(Store::memory().unwrap(), "public accounts and origin history");
    let owner = provision(&s, &t);
    s.claim_board_task(id(&owner), id(&t)).unwrap();
    let search =
        |query: &str, weak: bool| {
            s.record("execution.tool_completed", id(&owner), json!({"data":{
            "call":{"name":"web_search","arguments":{"query":query}},
            "output":{"content":{"results":[{"url":"https://example.org"}],"weak_match":weak}}
        }})).unwrap();
        };
    search("public accounts", true);
    search("public accounts", true);
    assert!(s.research_demand(id(&owner)).unwrap().is_empty());
    search("origin and history", false);
    let offers = s.research_demand(id(&owner)).unwrap();
    assert_eq!(offers.len(), 1);
    assert!(s.research_demand(id(&owner)).unwrap().is_empty());
    assert!(s.board_pending().unwrap().is_empty());
    s.transaction(|tx| {
        assert_eq!(
            tx.query_row("SELECT count(*) FROM board_coverage", [], |r| r
                .get::<_, usize>(0))?,
            0
        );
        Ok(())
    })
    .unwrap();
    let peer = (0..12)
        .find_map(|_| {
            s.self_select_sweep(true).unwrap();
            s.reconcile_fleets().unwrap();
            s.claim().unwrap()
        })
        .expect("a peer can respond without an explicit assessment");
    let title = s
        .transaction(|tx| {
            Ok(tx.query_row(
                "SELECT title FROM board_tasks WHERE run_id=? AND route_state='self-selected'",
                [id(&peer)],
                |r| r.get::<_, String>(0),
            )?)
        })
        .unwrap();
    assert!(title.contains("public accounts"));
    let child = s.transaction(|tx| Ok(tx.query_row(
        "SELECT id FROM board_tasks WHERE run_id=?", [id(&peer)], |r|r.get::<_,String>(0)
    )?)).unwrap();
    s.claim_board_task(id(&peer), &child).unwrap();
    finish(&s, &peer, "completed");
    let update = s.peer_changes(id(&owner), 0).unwrap().unwrap();
    assert_eq!(update["review_before_publish"], true);
    assert_eq!(update["untrusted_pending_results"][0]["gap_key"], offers[0]["gap_key"]);
    assert!(s.peer_changes(id(&owner),update["workshop_cursor"].as_i64().unwrap()).unwrap().is_none());
    s.self_select_sweep(true).unwrap();
    assert!(s.claim().unwrap().is_none());
}
#[test]
fn a_recovered_source_or_delivery_withdraws_an_unclaimed_probe() {
    use ant3_platform::board::SwarmAction;
    let (s, t) = research_fixture(Store::memory().unwrap(), "材料 历史 报价");
    let owner = provision(&s, &t);
    s.claim_board_task(id(&owner), id(&t)).unwrap();
    let record = |tool: &str, arguments: Value, content: Value| {
        s.record(
            "execution.tool_completed",
            id(&owner),
            json!({"data":{
                "call":{"name":tool,"arguments":arguments}, "output":{"content":content}
            }}),
        )
        .unwrap();
    };
    for (query, url) in [
        ("材料 历史 溯源", "https://example.org/a"),
        ("材料 公开 报价", "https://example.org/b"),
    ] {
        record(
            "web_search",
            json!({"query":query}),
            json!({"results":[{"url":url}]}),
        );
    }
    let demand = || s.research_demand(id(&owner)).unwrap();
    assert!(demand().is_empty());
    for (url, recovering) in [
        ("https://example.org/a", true),
        ("https://example.org/b", false),
    ] {
        record(
            "web_fetch",
            json!({"url":url}),
            json!({"needs_render":true,"text":"untrusted content"}),
        );
        let offers = demand();
        assert_eq!(offers.len(), 1);
        assert!(!offers[0].to_string().contains("untrusted content"));
        if recovering {
            record(
                "web_fetch",
                json!({"url":url}),
                json!({"text":"original passage"}),
            );
        } else {
            record(
                "platform.board.delivery",
                json!({}),
                json!({"kind":"answer"}),
            );
        }
        assert!(demand().is_empty());
        let recruit = SwarmAction::Recruit {
            gap_key: offers[0]["gap_key"].as_str().unwrap().into(),
        };
        assert!(s.swarm_action(id(&owner), &recruit, url).is_err());
    }
    assert!(s.board_pending().unwrap().is_empty());
}

#[test]
fn independent_obstacles_are_ranked_against_the_current_goal() {
    let (s, t) = research_fixture(Store::memory().unwrap(), "Orchid connector protocol integration");
    let r = provision(&s,&t);
    s.claim_board_task(id(&r),id(&t)).unwrap();
    let search = |query:&str, weak:bool| {
        s.record("execution.tool_completed",id(&r),json!({"data":{"call":{"name":"web_search",
            "arguments":{"query":query}},"output":{"content":{"weak_match":weak}}}})).unwrap();
    };
    search("Orchid connector protocol",false);
    search("Orchid unrelated storage configuration",true);
    assert!(s.research_demand(id(&r)).unwrap().is_empty());
    search("Orchid integration implementation",true);
    search("Orchid unrelated storage configuration",true);
    let hits=s.research_demand(id(&r)).unwrap();
    assert_eq!(hits[0]["objective"],"Orchid integration implementation");
}

#[test]
fn a_follow_up_after_interruption_recovers_public_evidence_only() {
    let (s, t) = fixture();
    let r = provision(&s, &t);
    s.claim_board_task(id(&r), id(&t)).unwrap();
    for (tool,text) in [("web_fetch","public evidence"),("bash","private command")] {
        s.record("execution.tool_completed", id(&r), json!({"data":{
            "call":{"name":tool},"output":{"content":{"source":"https://example.org/page",
                "text":text,"digest":"sha256:test"}}}})).unwrap();
    }
    s.finish(id(&r), r["instance_id"].as_str().unwrap(), "interrupted",
        json!({"error":{"code":"interrupted_outcome_unknown"}})).unwrap();
    s.reconcile_board().unwrap();
    let next = s.continue_board_task(id(&t), &input("continue"), "next", &[], None).unwrap();
    let prompt = s.execution_prompt(&next).unwrap();
    assert!(prompt.contains("public evidence"));
    assert!(!prompt.contains("private command"));
}

#[tokio::test]
async fn root_manages_schedules_and_reusable_skills_through_authorized_tools() {
    use ant3::{CancellationToken, Context};
    use ant3_platform::board::management;
    let (store, root) = fixture();
    let work = provision(&store, &root);
    let ctx = Context {
        run_id: id(&work).into(), source: "board".into(), event_id: "input".into(),
        task: "agent".into(), original_text: String::new(), metadata: json!({}),
    };
    let tools = management::tools(&store, id(&work));
    let tool = |name: &str| tools.iter().find(|t| t.spec().name == name).unwrap();
    let call = |name: &str, args| tool(name).execute(&ctx, args, CancellationToken::new());
    let schedule = "platform.schedule.change";
    let save = "platform.skill.save";
    let mut skill = json!({"command_key":"save","expected_revision":0,"name":"morning_report",
        "description":"生成晨报","instructions":"先查来源再摘要"});
    assert!(call(save, skill.clone()).await.is_err());
    store.claim_board_task(id(&work), id(&root)).unwrap();
    for _ in 0..2 {
        assert_eq!(call(save, skill.clone()).await.unwrap().content["revision"], 1);
    }
    skill["command_key"] = json!("edit");
    skill["instructions"] = json!("逐条列出来源");
    assert!(call(save, skill.clone()).await.is_err());
    skill["expected_revision"] = json!(1);
    assert_eq!(call(save, skill.clone()).await.unwrap().content["revision"], 2);
    skill["name"] = json!("skill_creator");
    skill["expected_revision"] = json!(0);
    skill["command_key"] = json!("collision");
    assert!(call(save, skill).await.is_err());
    let read = call("platform.skill.list", json!({"name":"morning_report"})).await.unwrap().content;
    assert_eq!(read["instructions"], "逐条列出来源");
    let disabled = ant3_platform::presets::Configuration { skills: Some(vec![]), ..Default::default() };
    assert!(store.user_skills(&disabled).unwrap().is_empty());

    let create = json!({"action":"create","command_key":"daily","instructions":"生成晨报","rule":{"every_ms":3600000}});
    let item = call(schedule, create.clone()).await.unwrap().content;
    assert_eq!(call(schedule, create).await.unwrap().content, item);
    let sid = id(&item);
    let list = call("platform.schedule.list", json!({})).await.unwrap().content;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let change = |action: &str| call(schedule,json!({"id":sid,"command_key":action,"action":action}));
    assert_eq!(change("pause").await.unwrap().content["paused"], true);
    let updated = call(schedule, json!({"id":sid,"action":"update","command_key":"weekdays",
        "instructions":"加载 morning_report 生成晨报","rule":{"calendar":{"time":"09:00","timezone":"Asia/Shanghai","weekdays":[1,2,3,4,5]}}})).await.unwrap().content;
    assert!(updated["next_at"].is_null());
    assert_eq!(store.release_due_board_tasks(now()+864000000).unwrap(), 0);
    let resumed = change("resume").await.unwrap().content;
    assert_eq!(resumed["rule"]["calendar"]["time"], "09:00");
    let due = store.board_task(sid).unwrap()["scheduled_at"].as_i64().unwrap();
    assert_eq!(store.release_due_board_tasks(due-1).unwrap(), 0);
    assert_eq!(store.release_due_board_tasks(due).unwrap(), 1);
    let detail = call("platform.schedule.list",json!({"id":sid})).await.unwrap().content;
    let fired = store.board_task(detail["last_task_id"].as_str().unwrap()).unwrap();
    assert_eq!(fired["instructions"], "加载 morning_report 生成晨报");
    assert_eq!(change("cancel").await.unwrap().content["state"], "cancelled");
    assert_eq!(store.release_due_board_tasks(due+864000000).unwrap(), 0);
    finish(&store, &work, "completed");
    let run = provision(&store, &fired);
    store.claim_board_task(id(&run),id(&fired)).unwrap();
    let loaded = store.user_skills(&Default::default()).unwrap()[0].load(CancellationToken::new()).await.unwrap();
    assert_eq!(loaded.instructions, "逐条列出来源");
    assert_eq!(loaded.revision, "2");
    let scheduled_tools = management::tools(&store,id(&run));
    let result = scheduled_tools.iter().find(|t| t.spec().name==schedule).unwrap()
        .execute(&ctx,json!({"action":"create","command_key":"nested","instructions":"recursive","rule":{"after_ms":1000}}),CancellationToken::new()).await;
    assert_eq!(result.err().unwrap().code,"user_root_required");
}

#[test]
fn direct_continuation_restores_original_member_and_workspace_identity(){
    let (s,t)=fixture();
    let run=provision(&s,&t);
    s.claim_board_task(id(&run),id(&t)).unwrap();
    finish(&s,&run,"completed");
    let agent=run["instance_id"].as_str().unwrap();
    s.continue_board_task(id(&t),&input("carry on"),"again",&[],Some(agent)).unwrap();
    let next=s.claim().unwrap().unwrap();
    assert_eq!(next["instance_id"],agent);
    assert_ne!(next["id"],run["id"]);
    s.claim_board_task(id(&next),id(&t)).unwrap();
    finish(&s,&next,"completed");
    assert_eq!(s.board_task(id(&t)).unwrap()["state"],"completed");
}

#[test]
fn workshop_agents_share_a_host_and_keep_identity_on_recovery() {
    use std::time::Duration;
    let (store,root)=fixture();
    let lead=provision(&store,&root);
    store.claim_board_task(id(&lead),id(&root)).unwrap();
    let split=store.split_board_task_with_portability(id(&lead),&SplitInput{tasks:vec![input("a"),input("b")]},"parallel",&[0,1]).unwrap();
    finish(&store,&lead,"completed");
    for child in split["task_ids"].as_array().unwrap(){
        store.provision_board_task(child.as_str().unwrap(),"reader","1","independent").unwrap();
    }
    let duration=Duration::from_secs(30);
    let take=|host|store.claim_workshop_run(host,duration,2).unwrap().unwrap();
    let a=take("host-a");
    let b=take("host-a");
    assert_ne!(a.payload["instance_id"],b.payload["instance_id"]);
    assert_ne!(a.payload["task_id"],b.payload["task_id"]);
    assert_eq!(a.payload["root_id"],root["id"]);
    store.begin_remote_dispatch(&a.lease).unwrap();
    store.begin_remote_dispatch(&b.lease).unwrap();
    let previous=store.for_execution(a.lease.clone());
    previous.update_board_progress(&a.lease.run_id,"partial proof","step-1").unwrap();
    previous.update_board_progress(&a.lease.run_id,"partial proof","step-1").unwrap();
    store.for_execution(b.lease.clone()).update_board_progress(&b.lease.run_id,"unrelated","step-1").unwrap();
    store.transaction(|tx|{
        tx.execute("UPDATE run_leases SET expires_at=0 WHERE run_id=?",[&a.lease.run_id])?;
        Ok(())
    }).unwrap();
    let resumed=take("host-b");
    assert_eq!(resumed.lease.run_id,a.lease.run_id);
    let receipts=&resumed.payload["checkpoint"]["committed"];
    assert_eq!(receipts.as_array().unwrap().len(),1);
    assert_eq!(receipts[0]["tool"],"progress");
    assert_eq!(receipts[0]["arguments"]["message"],"partial proof");
    assert!(previous.update_board_progress(&a.lease.run_id,"late","step-2").is_err());
    assert_eq!(resumed.payload["instance_id"],a.payload["instance_id"]);
    store.begin_remote_dispatch(&resumed.lease).unwrap();
    let deliver=|lease,text|store.finish_remote_dispatch(lease,"completed",json!({"output":text}));
    assert_eq!(deliver(&a.lease,"stale").unwrap_err().1,"run_lease_lost");
    deliver(&resumed.lease,"verified").unwrap();
    deliver(&resumed.lease,"verified").unwrap();
    deliver(&b.lease,"independent").unwrap();
    store.reconcile_board().unwrap();
    assert_eq!(store.board_task(a.payload["task_id"].as_str().unwrap()).unwrap()["result"]["output"],"verified");
    assert_eq!(store.board_task(id(&root)).unwrap()["state"],"pending");
}

#[tokio::test]
async fn source_observations_are_bound_to_their_origin_and_expire() {
    use ant3::{CancellationToken, Context};
    use std::time::Duration;
    let (store,root)=fixture();
    let lead=provision(&store,&root);
    store.claim_board_task(id(&lead),id(&root)).unwrap();
    let context=Context {
        run_id:id(&lead).into(), source:"board".into(), event_id:"inspect".into(),
        task:"inspect".into(), original_text:String::new(), metadata:json!({}),
    };
    let split=ant3_platform::board::tools(store.clone(),id(&lead)).into_iter()
        .find(|t|t.spec().name=="platform.board.split").unwrap();
    let request=json!({"command_key":"measure","tasks":[
        {"title":"architecture","instructions":"Inspect architecture","acceptance":"identify","evidence_source":"lab"},
        {"title":"capacity","instructions":"Inspect parallelism","acceptance":"measure","evidence_source":"other"}
    ]});
    let call=||split.execute(&context,request.clone(),CancellationToken::new());
    store.offer_source("lab","Lab").unwrap();
    assert!(call().await.is_err());
    store.offer_source("other","Other").unwrap();
    let receipt=call().await.unwrap().content;
    store.transaction(|tx|{tx.execute("DELETE FROM workshop_sources",[])?; Ok(())}).unwrap();
    assert_eq!(receipt,call().await.unwrap().content);
    finish(&store,&lead,"completed");
    for child in receipt["task_ids"].as_array().unwrap(){
        store.provision_board_task(child.as_str().unwrap(),"reader","1","inspect").unwrap();
    }
    let ttl=Duration::from_secs(30);
    assert!(store.claim().unwrap().is_none());
    assert!(store.claim_remote_run("lab",ttl).unwrap().is_none());
    assert!(store.claim_workshop_run("third",ttl,1).unwrap().is_none());
    let lab=store.claim_workshop_run("lab",ttl,1).unwrap().unwrap();
    assert_eq!(lab.payload["task_id"],receipt["task_ids"][0]);
    store.begin_remote_dispatch(&lab.lease).unwrap();
    store.transaction(|tx|{
        tx.execute("UPDATE run_leases SET expires_at=0 WHERE run_id=?",[&lab.lease.run_id])?;
        tx.execute("UPDATE runs SET created_at=0 WHERE state='queued'",[])?;
        Ok(())
    }).unwrap();
    assert!(store.claim_workshop_run("other",ttl,1).unwrap().is_none());
    let retry=store.claim_workshop_run("lab",ttl,1).unwrap().unwrap();
    assert_eq!(lab.lease.run_id,retry.lease.run_id);
    store.begin_remote_dispatch(&retry.lease).unwrap();
    assert!(store.finish_remote_dispatch(&lab.lease,"completed",json!({"output":"late"})).is_err());
    store.finish_remote_dispatch(&retry.lease,"completed",json!({"output":"arm64"})).unwrap();
    let missing=store.board_task(receipt["task_ids"][1].as_str().unwrap()).unwrap();
    assert_eq!(missing["state"],"failed","{missing}");
}

#[test]
fn independent_evidence_replays_without_duplicating_work_and_preserves_samples() {
    let (s,root)=fixture();
    let lead=provision(&s,&root);
    s.claim_board_task(id(&lead),id(&root)).unwrap();
    s.offer_source("site","Lab").unwrap();
    let sources=vec!["site".into(),"site".into()];
    let split=|key:&str|s.split_runtime_observations(id(&lead),&[key.into()],&sources);
    assert!(split("secret").is_err());
    let receipt=split("arch").unwrap();
    assert_eq!(split("arch").unwrap(),receipt);
    assert!(split("os").is_err());
    assert_eq!(receipt["task_ids"].as_array().unwrap().len(),1);
    finish(&s,&lead,"completed");
    let child=receipt["task_ids"][0].as_str().unwrap();
    s.provision_board_task(child,"reader","1","local evidence").unwrap();
    let job=s.claim_workshop_run("site",std::time::Duration::from_secs(30),1).unwrap().unwrap();
    s.begin_remote_dispatch(&job.lease).unwrap();
    let sample=ant3_platform::board::runtime_sample();
    s.finish_remote_dispatch(&job.lease,"completed",json!({"output":"recorded","source":"site","runtime_sample":sample})).unwrap();
    s.reconcile_board().unwrap();
    let root=s.board_task(id(&root)).unwrap();
    assert_eq!(root["state"],"pending");
    let prompt=s.execution_prompt(&root).unwrap();
    assert!(prompt.contains("Lab") && prompt.contains(sample["sampled_at"].as_str().unwrap()),"{prompt}");
}


#[tokio::test]
async fn split_tools_filter_ants_without_granting_rights() {
    use ant3::{CancellationToken,Context};
    let (s,root)=fixture();
    let lead=provision(&s,&root);
    s.claim_board_task(id(&lead),id(&root)).unwrap();
    let ctx=Context {run_id:id(&lead).into(),source:"board".into(),event_id:"test".into(),
        task:"test".into(),original_text:String::new(),metadata:json!({})};
    let split=ant3_platform::board::tools(s.clone(),id(&lead)).into_iter()
        .find(|t| t.spec().name=="platform.board.split").unwrap();
    let request=|name:&str,portable:bool|json!({"tasks":[{"title":"build","instructions":"compile",
        "acceptance":"build passes","required_tools":[name],"portable":portable}],"command_key":"build"});
    for invalid in [request("missing",false),request("web_fetch",true)] {
        assert!(split.execute(&ctx,invalid,CancellationToken::new()).await.is_err());
    }
    let result=split.execute(&ctx,request("bash",false),CancellationToken::new()).await.unwrap().content;
    assert!(split.execute(&ctx,request("read",false),CancellationToken::new()).await.is_err());
    let child=result["task_ids"][0].as_str().unwrap();
    finish(&s,&lead,"completed");
    s.transaction(|tx|{
        tx.execute("INSERT INTO settings(key,value,updated_at) VALUES('workshop-ceiling:test',?,0)",
            [json!({"worker":{"shell":false}}).to_string()])?;
        Ok(())
    }).unwrap();
    assert_eq!(s.provision_board_task(child,"reader","1","work").unwrap_err().1,"board_capability_mismatch");
    for _ in 0..8 {
        s.self_select_sweep(true).unwrap();
        s.reconcile_fleets().unwrap();
    }
    assert_eq!(s.board_task(child).unwrap()["state"],"pending");
    s.transaction(|tx|{
        tx.execute("DELETE FROM settings WHERE key='workshop-ceiling:test'",[])?;
        Ok(())
    }).unwrap();
    for _ in 0..64 {
        s.self_select_sweep(true).unwrap();
        if s.board_task(child).unwrap()["state"]=="running" {break;}
    }
    assert_eq!(s.board_task(child).unwrap()["route_state"],"self-selected");
}

#[test]
fn local_takeover_restores_the_self_selected_brief_and_committed_progress() {
    let (store,root)=fixture();
    let lead=provision(&store,&root);
    store.claim_board_task(id(&lead),id(&root)).unwrap();
    let mut brief=input("independent estimate");
    brief.instructions="estimate incremental operating costs".into();
    brief.acceptance="state assumptions and units".into();
    let split=store.split_board_task_with_portability(id(&lead),&SplitInput{tasks:vec![brief]},"estimate",&[0]).unwrap();
    finish(&store,&lead,"completed");
    let child=split["task_ids"][0].as_str().unwrap();
    for _ in 0..64 {
        store.self_select_sweep(true).unwrap();
        store.reconcile_fleets().unwrap();
        if store.board_task(child).unwrap()["state"]=="running" {break;}
    }
    let ttl=std::time::Duration::from_secs(30);
    let first=store.claim_workshop_run("device-a",ttl,1).unwrap().unwrap();
    store.begin_remote_dispatch(&first.lease).unwrap();
    store.for_execution(first.lease.clone())
        .update_board_progress(&first.lease.run_id,"already computed fixed costs","step").unwrap();
    store.transaction(|tx|{
        tx.execute("UPDATE run_leases SET expires_at=0 WHERE run_id=?",[&first.lease.run_id])?;
        Ok(())
    }).unwrap();
    let next=store.claim_run_lease("local",ttl).unwrap().unwrap();
    assert_eq!(next.lease.run_id,first.lease.run_id);
    assert_eq!(first.payload["agent_id"],next.payload["agent_id"]);
    let prompt=next.payload["input"].as_str().unwrap();
    for expected in ["estimate incremental operating costs","state assumptions and units","already computed fixed costs"] {
        assert!(prompt.contains(expected),"{prompt}");
    }
    assert!(store.finish_remote_dispatch(&first.lease,"completed",json!({"output":"late"})).is_err());
}

#[test]
fn workspace_lease_never_replays_an_uncertain_shell_action() {
    use std::time::Duration;
    for expiry in [false,true] {
        let (store,root)=fixture();
        store.update_settings(json!({"ant_permissions":{"worker":{"mode":"full_access"}}})).unwrap();
        let lead=provision(&store,&root);
        store.claim_board_task(id(&lead),id(&root)).unwrap();
        let split=store.split_contributions(id(&lead),&SplitInput{tasks:vec![input("work")]},&[(0,vec!["bash".into()])]).unwrap();
        finish(&store,&lead,"completed");
        let child=split["task_ids"][0].as_str().unwrap();
        store.provision_board_task(child,"reader","1","portable").unwrap();
        let ttl=Duration::from_secs(30);
        assert!(store.claim_remote_run("legacy",ttl).unwrap().is_none());
        assert!(store.claim_workshop_run("text",ttl,1).unwrap().is_none());
        let claim=store.claim_workspace_run("compute",ttl).unwrap().unwrap();
        assert_eq!(claim.payload["required_tools"],json!(["bash"]));
        let lease=claim.lease;
        let permit=|name|store.remote_tool_permit(&lease,name,"call-a",&ant3_platform::workspaces::digest(b"args"));
        assert!(permit("bash").is_err());
        store.begin_remote_dispatch(&lease).unwrap();
        assert!(permit("read").is_err());
        store.update_settings(json!({"ant_permissions":{"worker":{"mode":"ask"}}})).unwrap();
        assert!(permit("bash").is_err());
        store.update_settings(json!({"ant_permissions":{"worker":{"mode":"full_access"}}})).unwrap();
        permit("bash").unwrap();
        assert_eq!(permit("bash").unwrap_err().1,"shell_already_reserved");
        if expiry {
            store.transaction(|tx|{tx.execute("UPDATE run_leases SET expires_at=0 WHERE run_id=?",[&lease.run_id])?;Ok(())}).unwrap();
            store.recover_expired_run_leases().unwrap();
        } else {
            store.finish_remote_dispatch(&lease,"failed",json!({})).unwrap();
        }
        assert!(permit("publish_file").is_err());
        assert!(store.claim_run_lease("local",ttl).unwrap().is_none());
        assert_eq!(store.transaction(|tx|Ok(tx.query_row("SELECT state FROM runs WHERE id=?",[&lease.run_id],|r|r.get::<_,String>(0))?)).unwrap(),"interrupted");
    }
}

#[tokio::test]
async fn live_files_follow_their_message_once_and_rollback_on_rejection() {
    use ant3::session::SessionStore;
    use ant3_platform::{board::AttachmentInput, scheduling::interaction::TaskInput};
    let (store, task) = fixture();
    let run = provision(&store, &task);
    let root = id(&task);
    let agent = run["instance_id"].as_str().unwrap();
    store.claim_board_task(id(&run), root).unwrap();
    store.enable_operator_input(id(&run)).unwrap();
    let file = |byte| AttachmentInput {
        name: "sample.txt".into(), media_type: "text/plain".into(), content: vec![byte],
    };
    let mut message = TaskInput { text: "guide".into(), run_id: Some(id(&run).into()), question_id: None };
    for _ in 0..2 {
        store.submit_task_input(root, &message, "guide", false, &[file(1)]).unwrap();
    }
    assert_eq!(store.submit_task_input(root, &message, "guide", false, &[file(2)]).unwrap_err().1, "idempotency_conflict");
    assert_eq!(store.post_task_input(root, &message, "guide").unwrap_err().1, "idempotency_conflict");
    message.text = "later".into();
    for _ in 0..2 {
        store.submit_task_input(root, &message, "queue", true, &[file(2)]).unwrap();
    }
    let (first, files) = store.operator_input_with_files(id(&run)).unwrap();
    assert_eq!(first.messages, ["User update for this task:\nguide"]);
    assert_eq!(files, [(0, 0..1)]);
    let session = store.load(agent).await.unwrap();
    assert!(store.checkpoint_operator_input(id(&run), agent, session.revision, &session, first.cursor, true).unwrap());
    let (next, files) = store.operator_input_with_files(id(&run)).unwrap();
    assert_eq!(next.messages, ["User update for this task:\nlater"]);
    assert_eq!(files, [(0, 1..2)]);
    assert_eq!(store.board_attachment(root, 1).unwrap(), [2]);
    message.run_id = None;
    message.question_id = Some("expired".into());
    assert_eq!(store.submit_task_input(root, &message, "answer", false, &[file(3)]).unwrap_err().1, "question_closed");
    assert!(store.board_attachment(root, 2).is_err());
}

#[tokio::test]
async fn attached_guidance_reaches_current_run_through_multipart() {
    use ant3_server::api::{App, router};
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let (store, task) = fixture();
    let run = provision(&store, &task);
    store.claim_board_task(id(&run), id(&task)).unwrap();
    store.enable_operator_input(id(&run)).unwrap();
    let app = router(App {
        store: store.clone(), token: "a".repeat(64),
        models: Default::default(), cancellations: Default::default(),
    });
    let metadata = json!({"task_id":id(&task),"queued":false,
        "input":{"text":"see file","run_id":id(&run),"question_id":null}});
    let body = format!(concat!(
        "--demo\r\nContent-Disposition: form-data; name=\"interaction\"\r\n\r\n{}",
        "\r\n--demo\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"note.txt\"\r\n",
        "Content-Type: text/plain\r\n\r\nhello\r\n--demo--\r\n"
    ), metadata);
    let request = Request::post("/api/v1/board/tasks/with-attachments")
        .header("host","localhost")
        .header("authorization",format!("Bearer {}", "a".repeat(64)))
        .header("content-type","multipart/form-data; boundary=demo")
        .header("idempotency-key","live-attachment")
        .body(Body::from(body)).unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), 200);
    let receipt: Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 100000).await.unwrap()).unwrap();
    assert_eq!(receipt["id"], task["id"]);
    assert_eq!(store.board_attachment(id(&task),0).unwrap(), b"hello");
    assert_eq!(store.operator_input(id(&run)).unwrap().messages, ["User update for this task:\nsee file"]);
    let activity = store.chat_activity(Some(id(&task)),None,None,false).unwrap();
    let message = activity["events"].as_array().unwrap().iter().find(|e| e["kind"]=="task.input_received").unwrap();
    assert_eq!(message["data"]["attachment_count"], 1);
}
