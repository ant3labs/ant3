-- A Workshop Agent keeps its Harness checkpoints for the lifetime of its conversation.
CREATE TABLE IF NOT EXISTS workshop_sessions(
 id TEXT PRIMARY KEY REFERENCES instances(id),
 revision INTEGER NOT NULL DEFAULT 0,
 header TEXT,
 updated_at INTEGER
);
CREATE TABLE IF NOT EXISTS workshop_session_events(
 session_id TEXT NOT NULL REFERENCES workshop_sessions(id) ON DELETE CASCADE,
 idx INTEGER NOT NULL,
 body TEXT NOT NULL,
 PRIMARY KEY(session_id,idx)
);

-- Keep the original public timeline cursor, with the conversation payload owned here.
CREATE TABLE IF NOT EXISTS workshop_turns(
 seq INTEGER PRIMARY KEY REFERENCES events(seq),
 run_id TEXT NOT NULL UNIQUE REFERENCES runs(id),
 body TEXT NOT NULL CHECK(json_valid(body) AND json_type(body)='object')
);
CREATE TABLE IF NOT EXISTS workshop_task_origins(
 task_id TEXT PRIMARY KEY REFERENCES board_tasks(id) ON DELETE CASCADE,
 turn_seq INTEGER NOT NULL UNIQUE REFERENCES workshop_turns(seq)
);

-- Preserve the wire format for channel history and paired devices.
CREATE VIEW IF NOT EXISTS chat_message_events AS
 SELECT e.seq,e.at,e.subject,coalesce(t.body,e.body) AS body,t.run_id
 FROM events e LEFT JOIN workshop_turns t ON t.seq=e.seq
 WHERE e.kind='chat.message';
