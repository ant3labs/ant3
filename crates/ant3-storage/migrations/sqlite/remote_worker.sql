CREATE TABLE IF NOT EXISTS remote_worker_connection(
    id INTEGER PRIMARY KEY CHECK(id=1),
    body TEXT NOT NULL CHECK(json_valid(body))
);
