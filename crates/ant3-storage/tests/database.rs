use ant3_storage::{Database, SCHEMA_VERSION, error::fault};
#[test]
fn schema_and_transaction_failures_preserve_atomicity() {
    let db = Database::open(std::path::Path::new(":memory:")).unwrap();
    let tables: i64 = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 30);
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
