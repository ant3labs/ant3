use ant3_storage::{Database, SCHEMA_VERSION, error::fault};
#[test]
fn schema_and_transaction_failures_preserve_atomicity() {
    let db = Database::open(std::path::Path::new(":memory:")).unwrap();
    let result: Result<(), _> = db.transaction(|tx| {
        tx.execute(
            "INSERT INTO events(kind,subject,body,at) VALUES('test','test','{}',0)",
            [],
        )?;
        Err(fault(409, "test_rollback"))
    });
    assert!(result.is_err());
    assert_eq!(
        db.lock()
            .unwrap()
            .query_row("SELECT count(*) FROM events", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.lock()
            .unwrap()
            .query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn schema_upgrade_retries_after_product_data_migration_failure() {
    let db = Database::open(std::path::Path::new(":memory:")).unwrap();
    db.lock().unwrap().execute_batch(
        "PRAGMA user_version=37;
         INSERT INTO model_services(id, protocol, name, base_url, models, api_key)
         VALUES('service', 'openai-responses', 'Service', 'https://example.test', '[\"model\"]', '');",
    ).unwrap();

    let error = db
        .upgrade(|tx, version| {
            assert_eq!(version, 37);
            let model: String =
                tx.query_row("SELECT default_model FROM model_services", [], |row| {
                    row.get(0)
                })?;
            assert_eq!(model, "model");
            Err(fault(409, "test_rollback"))
        })
        .unwrap_err();
    assert_eq!(error.1, "test_rollback");

    let read_state = || {
        let connection = db.lock().unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let model: Option<String> = connection
            .query_row("SELECT default_model FROM model_services", [], |row| {
                row.get(0)
            })
            .unwrap();
        (version, model)
    };
    assert_eq!(read_state(), (37, None));
    db.upgrade(|_, _| Ok(())).unwrap();
    assert_eq!(read_state(), (SCHEMA_VERSION, Some("model".into())));
}

#[test]
fn id_upgrade_preserves_references_receipts_and_attachment_bytes() {
    use rusqlite::params;
    use serde_json::{Value, json};
    use std::path::Path;
    let db = Database::open(Path::new(":memory:")).unwrap();
    let old_task = format!("task_{}", "1".repeat(32));
    let old_fleet = format!("fleet_{}", "2".repeat(32));
    let old_instance = format!("agent_{}", "3".repeat(32));
    let old_run = format!("run_{}", "4".repeat(32));
    let old_operation = format!("operation_{}", "5".repeat(32));
    let old_message = format!("message_{}", "6".repeat(32));
    let old_artifact = format!("fileartifact_{}", "7".repeat(32));
    let old_audit = format!("audit_{}", "8".repeat(32));
    let data = json!({"id":old_task,"run_id":old_run,"artifacts":[old_artifact]});
    {
        let conn = db.lock().unwrap();
        conn.execute_batch(
            "PRAGMA user_version=42;
             INSERT INTO presets(name,version,body,created_at) VALUES ('test','1','{}',0);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fleets(id,preset_name,preset_version,snapshot,mode,desired_count,state,revision,created_at)
             VALUES (?,'test','1','{}','finite',1,'completed',1,0)", [&old_fleet],
        ).unwrap();
        conn.execute(
            "INSERT INTO instances(id,fleet_id,preset_name,preset_version,state,snapshot,created_at)
             VALUES (?,?,'test','1','terminated','{}',0)", [&old_instance,&old_fleet],
        ).unwrap();
        conn.execute(
            "INSERT INTO runs(id,instance_id,state,input,created_at)
             VALUES (?,?,'completed','',0)",
            [&old_run, &old_instance],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO board_tasks(id,root_id,title,instructions,acceptance,state,depth,created_at,run_id,instance_id)
             VALUES (?1,?1,'task','request','criteria','completed',0,0,?2,?3)",
            [&old_task,&old_run,&old_instance],
        ).unwrap();
        conn.execute(
            "INSERT INTO workspace_artifacts(id,instance_id,run_id,kind,name,media_type,content,digest,bytes,created_at)
             VALUES (?1,?2,?3,'text','report','text/plain',?1,'digest',45,0)",
            [&old_artifact,&old_instance,&old_run],
        ).unwrap();
        conn.execute(
            "INSERT INTO messages(id,sender_kind,recipient_id,text,correlation_id,depth,created_at)
             VALUES (?1,'operator',?2,'hello',?1,0,0)",
            [&old_message, &old_instance],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO board_verifications(id,task_id,attempt,state,preset_name,preset_version,max_auto_reworks,
             evidence,evidence_digest,acceptance,fleet_id,instance_id,run_id,created_at,expires_at)
             VALUES (?1,?2,0,'passed','test','1',0,'{}','digest','criteria',?3,?4,?5,0,0)",
            [&old_audit,&old_task,&old_fleet,&old_instance,&old_run],
        ).unwrap();
        conn.execute(
            "INSERT INTO commands(scope,key,fingerprint,response,run_id,operation_id,operation_fleet_id)
             VALUES (?1,'retry',?2,?3,?4,?5,?6)",
            params![format!("board:review:{old_task}"), json!({"run_id":old_run}).to_string(),
                data.to_string(), old_run, old_operation, old_fleet],
        ).unwrap();
    }
    db.upgrade(|_, _| Ok(())).unwrap();
    db.upgrade(|_, _| Ok(())).unwrap();
    let conn = db.lock().unwrap();
    assert!(
        !conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
    let actual: String = conn
        .query_row(
            "SELECT response FROM commands WHERE scope=?1 AND fingerprint=?2 AND operation_id=?3",
            params![
                format!("board:review:{}", "1".repeat(32)),
                json!({"run_id":"4".repeat(32)}).to_string(),
                "5".repeat(32)
            ],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&actual).unwrap(),
        json!({
            "id":"1".repeat(32),"run_id":"4".repeat(32),"artifacts":["7".repeat(32)]
        })
    );
    let content: String = conn
        .query_row(
            "SELECT content FROM workspace_artifacts WHERE id=?",
            ["7".repeat(32)],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(content, old_artifact);
    for (table, column, expected) in [
        ("board_tasks", "root_id", "1"),
        ("fleets", "id", "2"),
        ("instances", "id", "3"),
        ("runs", "id", "4"),
        ("messages", "correlation_id", "6"),
        ("board_verifications", "id", "8"),
    ] {
        let id: String = conn
            .query_row(&format!("SELECT {column} FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(id, expected.repeat(32), "{table}.{column}");
    }
}
