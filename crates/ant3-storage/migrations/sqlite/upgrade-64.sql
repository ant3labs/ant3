-- Local Workshop requests have a matching direct command. Peer messages and
-- board receipts can mention runs but do not own a local Workshop session.
INSERT INTO workshop_turns(seq,run_id,body)
SELECT e.seq,r.id,e.body FROM events e
JOIN commands c ON c.scope='direct' AND c.key=e.subject
JOIN runs r ON r.id=c.run_id
WHERE e.kind='chat.message' AND e.subject GLOB 'workshop-message:*'
  AND json_extract(e.body,'$.run_id')=r.id;

INSERT INTO workshop_sessions(id,revision,header,updated_at)
SELECT DISTINCT r.instance_id,coalesce(h.revision,0),h.header,h.updated_at
FROM workshop_turns t JOIN runs r ON r.id=t.run_id
LEFT JOIN session_headers h ON h.id=r.instance_id;

INSERT INTO workshop_session_events(session_id,idx,body)
SELECT e.session_id,e.idx,e.body FROM session_events e JOIN workshop_sessions s ON s.id=e.session_id;

DELETE FROM session_headers WHERE id IN (SELECT id FROM workshop_sessions);

INSERT INTO workshop_task_origins(task_id,turn_seq)
SELECT b.id,t.seq FROM workshop_turns t
JOIN commands c ON c.scope='board:publish' AND c.key='workshop-collaboration-' || t.run_id
JOIN board_tasks b ON b.id=json_extract(c.response,'$.id') AND b.parent_id IS NULL
JOIN runs r ON r.id=t.run_id AND r.state='completed';

INSERT INTO commands(scope,key,fingerprint,response)
SELECT 'board:workshop_confirm',c.key,c.fingerprint,
       json_set(c.response,'$.workshop_origin',json_object('seq',t.seq,'run_id',t.run_id))
FROM workshop_task_origins o JOIN workshop_turns t ON t.seq=o.turn_seq
JOIN commands c ON c.scope='board:publish' AND c.key='workshop-collaboration-' || t.run_id;

UPDATE events SET body='{}' WHERE seq IN (SELECT seq FROM workshop_turns);
