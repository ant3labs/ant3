PRAGMA defer_foreign_keys=ON;
CREATE TEMP TABLE id_upgrade(
    old TEXT PRIMARY KEY,
    new TEXT NOT NULL UNIQUE
);

INSERT INTO id_upgrade
SELECT id,substr(id,length('task_')+1)
FROM board_tasks
WHERE substr(id,1,length('task_'))='task_'
  AND length(id)=length('task_')+32
  AND substr(id,length('task_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT id,substr(id,length('fleet_')+1)
FROM fleets
WHERE substr(id,1,length('fleet_'))='fleet_'
  AND length(id)=length('fleet_')+32
  AND substr(id,length('fleet_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT id,substr(id,length('agent_')+1)
FROM instances
WHERE substr(id,1,length('agent_'))='agent_'
  AND length(id)=length('agent_')+32
  AND substr(id,length('agent_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT id,substr(id,length('run_')+1)
FROM runs
WHERE substr(id,1,length('run_'))='run_'
  AND length(id)=length('run_')+32
  AND substr(id,length('run_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT operation_id,substr(operation_id,length('operation_')+1)
FROM commands
WHERE substr(operation_id,1,length('operation_'))='operation_'
  AND length(operation_id)=length('operation_')+32
  AND substr(operation_id,length('operation_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT id,substr(id,length('message_')+1)
FROM messages
WHERE substr(id,1,length('message_'))='message_'
  AND length(id)=length('message_')+32
  AND substr(id,length('message_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT id,substr(id,length('fileartifact_')+1)
FROM workspace_artifacts
WHERE substr(id,1,length('fileartifact_'))='fileartifact_'
  AND length(id)=length('fileartifact_')+32
  AND substr(id,length('fileartifact_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT id,substr(id,length('audit_')+1)
FROM board_verifications
WHERE substr(id,1,length('audit_'))='audit_'
  AND length(id)=length('audit_')+32
  AND substr(id,length('audit_')+1) NOT GLOB '*[^0-9A-Fa-f]*';
INSERT INTO id_upgrade
SELECT worker_id,substr(worker_id,length('worker_')+1)
FROM (
    SELECT worker_id FROM run_leases
    UNION
    SELECT json_extract(body,'$.worker_id') FROM events
    WHERE kind='run.claimed' AND json_valid(body)
)
WHERE substr(worker_id,1,length('worker_'))='worker_'
  AND length(worker_id)=length('worker_')+32
  AND substr(worker_id,length('worker_')+1) NOT GLOB '*[^0-9A-Fa-f]*';

UPDATE board_tasks SET id=(SELECT new FROM id_upgrade WHERE old=board_tasks.id)
WHERE id IN (SELECT old FROM id_upgrade);
UPDATE fleets SET id=(SELECT new FROM id_upgrade WHERE old=fleets.id)
WHERE id IN (SELECT old FROM id_upgrade);
UPDATE instances SET id=(SELECT new FROM id_upgrade WHERE old=instances.id)
WHERE id IN (SELECT old FROM id_upgrade);
UPDATE runs SET id=(SELECT new FROM id_upgrade WHERE old=runs.id)
WHERE id IN (SELECT old FROM id_upgrade);
UPDATE commands SET operation_id=(SELECT new FROM id_upgrade WHERE old=commands.operation_id)
WHERE operation_id IN (SELECT old FROM id_upgrade);
UPDATE messages SET id=(SELECT new FROM id_upgrade WHERE old=messages.id)
WHERE id IN (SELECT old FROM id_upgrade);
UPDATE workspace_artifacts SET id=(SELECT new FROM id_upgrade WHERE old=workspace_artifacts.id)
WHERE id IN (SELECT old FROM id_upgrade);
UPDATE board_verifications SET id=(SELECT new FROM id_upgrade WHERE old=board_verifications.id)
WHERE id IN (SELECT old FROM id_upgrade);

UPDATE instances SET fleet_id=(SELECT new FROM id_upgrade WHERE old=instances.fleet_id)
WHERE fleet_id IN (SELECT old FROM id_upgrade);
UPDATE runs SET instance_id=coalesce((SELECT new FROM id_upgrade WHERE old=runs.instance_id),instance_id),
               review_task_id=coalesce((SELECT new FROM id_upgrade WHERE old=runs.review_task_id),review_task_id)
WHERE instance_id IN (SELECT old FROM id_upgrade)
   OR review_task_id IN (SELECT old FROM id_upgrade);
UPDATE run_waits SET run_id=(SELECT new FROM id_upgrade WHERE old=run_waits.run_id)
WHERE run_id IN (SELECT old FROM id_upgrade);
UPDATE run_pauses SET run_id=(SELECT new FROM id_upgrade WHERE old=run_pauses.run_id)
WHERE run_id IN (SELECT old FROM id_upgrade);
UPDATE task_inputs SET root_id=coalesce((SELECT new FROM id_upgrade WHERE old=task_inputs.root_id),root_id),
                       run_id=coalesce((SELECT new FROM id_upgrade WHERE old=task_inputs.run_id),run_id)
WHERE root_id IN (SELECT old FROM id_upgrade)
   OR run_id IN (SELECT old FROM id_upgrade);
UPDATE run_input_cursors SET run_id=(SELECT new FROM id_upgrade WHERE old=run_input_cursors.run_id)
WHERE run_id IN (SELECT old FROM id_upgrade);
UPDATE run_leases SET run_id=coalesce((SELECT new FROM id_upgrade WHERE old=run_leases.run_id),run_id),
                      worker_id=coalesce((SELECT new FROM id_upgrade WHERE old=run_leases.worker_id),worker_id)
WHERE run_id IN (SELECT old FROM id_upgrade)
   OR worker_id IN (SELECT old FROM id_upgrade);
UPDATE remote_worker_polls SET worker_id=(SELECT new FROM id_upgrade WHERE old=remote_worker_polls.worker_id)
WHERE worker_id IN (SELECT old FROM id_upgrade);
UPDATE remote_run_dispatches SET run_id=(SELECT new FROM id_upgrade WHERE old=remote_run_dispatches.run_id)
WHERE run_id IN (SELECT old FROM id_upgrade);
UPDATE sessions SET id=(SELECT new FROM id_upgrade WHERE old=sessions.id)
WHERE id IN (SELECT old FROM id_upgrade);
UPDATE commands SET run_id=coalesce((SELECT new FROM id_upgrade WHERE old=commands.run_id),run_id),
                    operation_fleet_id=coalesce((SELECT new FROM id_upgrade WHERE old=commands.operation_fleet_id),operation_fleet_id)
WHERE run_id IN (SELECT old FROM id_upgrade)
   OR operation_fleet_id IN (SELECT old FROM id_upgrade);
UPDATE events SET subject=coalesce((SELECT new FROM id_upgrade WHERE old=events.subject),subject),
                  ledger_root_id=coalesce((SELECT new FROM id_upgrade WHERE old=events.ledger_root_id),ledger_root_id),
                  ledger_run_id=coalesce((SELECT new FROM id_upgrade WHERE old=events.ledger_run_id),ledger_run_id)
WHERE subject IN (SELECT old FROM id_upgrade)
   OR ledger_root_id IN (SELECT old FROM id_upgrade)
   OR ledger_run_id IN (SELECT old FROM id_upgrade);
UPDATE fleet_slots SET fleet_id=coalesce((SELECT new FROM id_upgrade WHERE old=fleet_slots.fleet_id),fleet_id),
                       instance_id=coalesce((SELECT new FROM id_upgrade WHERE old=fleet_slots.instance_id),instance_id)
WHERE fleet_id IN (SELECT old FROM id_upgrade)
   OR instance_id IN (SELECT old FROM id_upgrade);
UPDATE messages SET sender_instance_id=coalesce((SELECT new FROM id_upgrade WHERE old=messages.sender_instance_id),sender_instance_id),
                    source_run_id=coalesce((SELECT new FROM id_upgrade WHERE old=messages.source_run_id),source_run_id),
                    recipient_id=coalesce((SELECT new FROM id_upgrade WHERE old=messages.recipient_id),recipient_id),
                    correlation_id=coalesce((SELECT new FROM id_upgrade WHERE old=messages.correlation_id),correlation_id),
                    causation_id=coalesce((SELECT new FROM id_upgrade WHERE old=messages.causation_id),causation_id),
                    inbox_run_id=coalesce((SELECT new FROM id_upgrade WHERE old=messages.inbox_run_id),inbox_run_id)
WHERE sender_instance_id IN (SELECT old FROM id_upgrade)
   OR source_run_id IN (SELECT old FROM id_upgrade)
   OR recipient_id IN (SELECT old FROM id_upgrade)
   OR correlation_id IN (SELECT old FROM id_upgrade)
   OR causation_id IN (SELECT old FROM id_upgrade)
   OR inbox_run_id IN (SELECT old FROM id_upgrade);
UPDATE workspace_artifacts SET instance_id=coalesce((SELECT new FROM id_upgrade WHERE old=workspace_artifacts.instance_id),instance_id),
                               run_id=coalesce((SELECT new FROM id_upgrade WHERE old=workspace_artifacts.run_id),run_id)
WHERE instance_id IN (SELECT old FROM id_upgrade)
   OR run_id IN (SELECT old FROM id_upgrade);
UPDATE board_tasks SET root_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_tasks.root_id),root_id),
                       parent_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_tasks.parent_id),parent_id),
                       instance_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_tasks.instance_id),instance_id),
                       run_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_tasks.run_id),run_id),
                       source_run_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_tasks.source_run_id),source_run_id),
                       progress_run_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_tasks.progress_run_id),progress_run_id)
WHERE root_id IN (SELECT old FROM id_upgrade)
   OR parent_id IN (SELECT old FROM id_upgrade)
   OR instance_id IN (SELECT old FROM id_upgrade)
   OR run_id IN (SELECT old FROM id_upgrade)
   OR source_run_id IN (SELECT old FROM id_upgrade)
   OR progress_run_id IN (SELECT old FROM id_upgrade);
UPDATE board_schedules SET task_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_schedules.task_id),task_id),
                           last_task_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_schedules.last_task_id),last_task_id)
WHERE task_id IN (SELECT old FROM id_upgrade)
   OR last_task_id IN (SELECT old FROM id_upgrade);
UPDATE board_conversation_context SET task_id=(SELECT new FROM id_upgrade WHERE old=board_conversation_context.task_id)
WHERE task_id IN (SELECT old FROM id_upgrade);
UPDATE board_task_attachments SET task_id=(SELECT new FROM id_upgrade WHERE old=board_task_attachments.task_id)
WHERE task_id IN (SELECT old FROM id_upgrade);
UPDATE board_members SET instance_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_members.instance_id),instance_id),
                         root_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_members.root_id),root_id),
                         task_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_members.task_id),task_id),
                         run_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_members.run_id),run_id),
                         claimed_task_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_members.claimed_task_id),claimed_task_id),
                         via_message=coalesce((SELECT new FROM id_upgrade WHERE old=board_members.via_message),via_message)
WHERE instance_id IN (SELECT old FROM id_upgrade)
   OR root_id IN (SELECT old FROM id_upgrade)
   OR task_id IN (SELECT old FROM id_upgrade)
   OR run_id IN (SELECT old FROM id_upgrade)
   OR claimed_task_id IN (SELECT old FROM id_upgrade)
   OR via_message IN (SELECT old FROM id_upgrade);
UPDATE board_traces SET root_id=(SELECT new FROM id_upgrade WHERE old=board_traces.root_id)
WHERE root_id IN (SELECT old FROM id_upgrade);
UPDATE board_verifications SET task_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_verifications.task_id),task_id),
                               fleet_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_verifications.fleet_id),fleet_id),
                               instance_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_verifications.instance_id),instance_id),
                               run_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_verifications.run_id),run_id)
WHERE task_id IN (SELECT old FROM id_upgrade)
   OR fleet_id IN (SELECT old FROM id_upgrade)
   OR instance_id IN (SELECT old FROM id_upgrade)
   OR run_id IN (SELECT old FROM id_upgrade);
UPDATE board_notes SET root_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_notes.root_id),root_id),
                       source_run_id=coalesce((SELECT new FROM id_upgrade WHERE old=board_notes.source_run_id),source_run_id)
WHERE root_id IN (SELECT old FROM id_upgrade)
   OR source_run_id IN (SELECT old FROM id_upgrade);
UPDATE board_title_jobs SET task_id=(SELECT new FROM id_upgrade WHERE old=board_title_jobs.task_id)
WHERE task_id IN (SELECT old FROM id_upgrade);
UPDATE board_portable_tasks SET task_id=(SELECT new FROM id_upgrade WHERE old=board_portable_tasks.task_id)
WHERE task_id IN (SELECT old FROM id_upgrade);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,report,0 FROM runs WHERE report IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE runs SET report=(SELECT value FROM final WHERE final.rowid=runs.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,review_result,0 FROM runs WHERE review_result IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE runs SET review_result=(SELECT value FROM final WHERE final.rowid=runs.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,body,0 FROM events WHERE body IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE events SET body=(SELECT value FROM final WHERE final.rowid=events.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,body,0 FROM sessions WHERE body IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE sessions SET body=(SELECT value FROM final WHERE final.rowid=sessions.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,body,0 FROM sessions WHERE body IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,m.old || ':resume:',m.new || ':resume:'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE sessions SET body=(SELECT value FROM final WHERE final.rowid=sessions.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,result,0 FROM board_tasks WHERE result IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE board_tasks SET result=(SELECT value FROM final WHERE final.rowid=board_tasks.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,snapshot,0 FROM board_conversation_context WHERE snapshot IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE board_conversation_context
SET snapshot=(SELECT value FROM final WHERE final.rowid=board_conversation_context.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE ordered(rowid,value,n) AS (
    SELECT rowid,response,0 FROM commands WHERE response IS NOT NULL
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM ordered o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), final AS (
    SELECT rowid,value FROM ordered
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE commands SET response=(SELECT value FROM final WHERE final.rowid=commands.rowid)
WHERE rowid IN (SELECT rowid FROM final);

WITH RECURSIVE scope_rows(rowid,value,n) AS (
    SELECT rowid,scope,0 FROM commands
    UNION ALL
    SELECT o.rowid,replace(o.value,m.old,m.new),o.n+1
    FROM scope_rows o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), scope_final AS (
    SELECT rowid,value FROM scope_rows
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE commands SET scope=(SELECT value FROM scope_final WHERE scope_final.rowid=commands.rowid)
WHERE rowid IN (SELECT rowid FROM scope_final);

WITH RECURSIVE key_rows(rowid,value,n) AS (
    SELECT rowid,key,0 FROM commands
    UNION ALL
    SELECT o.rowid,replace(o.value,m.old,m.new),o.n+1
    FROM key_rows o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), key_final AS (
    SELECT rowid,value FROM key_rows
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE commands SET key=(SELECT value FROM key_final WHERE key_final.rowid=commands.rowid)
WHERE rowid IN (SELECT rowid FROM key_final);

WITH RECURSIVE fingerprint_rows(rowid,value,n) AS (
    SELECT rowid,fingerprint,0 FROM commands
    WHERE scope LIKE 'board:run-control:%'
       OR scope LIKE 'board:review:%'
       OR key LIKE 'message:%'
    UNION ALL
    SELECT o.rowid,
           replace(o.value,'"' || m.old || '"','"' || m.new || '"'),
           o.n+1
    FROM fingerprint_rows o
    JOIN (SELECT old,new,row_number() OVER (ORDER BY old)-1 AS n FROM id_upgrade) m
      ON m.n=o.n
), fingerprint_final AS (
    SELECT rowid,value FROM fingerprint_rows
    WHERE n=(SELECT count(*) FROM id_upgrade)
)
UPDATE commands SET fingerprint=(
    SELECT value FROM fingerprint_final
    WHERE fingerprint_final.rowid=commands.rowid
)
WHERE rowid IN (SELECT rowid FROM fingerprint_final);

DROP TABLE id_upgrade;
