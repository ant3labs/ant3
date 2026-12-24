-- One row per invocation. Use the next event for this call, even across
-- parallel calls, and never associate a retried ID with an earlier start.
-- Refresh this read-only projection in the existing Storage upgrade transaction.
DROP VIEW IF EXISTS tool_executions;
CREATE VIEW tool_executions AS
WITH calls AS (
    SELECT seq, subject AS run_id, kind,
           coalesce(json_extract(body,'$.data.id'),json_extract(body,'$.data.call.id')) AS call_id
    FROM events WHERE kind IN ('execution.tool_started','execution.tool_completed')
), pairs AS (
    SELECT *, lead(seq) OVER (PARTITION BY run_id,call_id ORDER BY seq) AS next_seq FROM calls
)
SELECT s.seq AS start_seq, c.seq AS receipt_seq, p.run_id, p.call_id,
       b.root_id, coalesce(b.claimed_task_id,b.task_id) AS task_id,
       coalesce(json_extract(s.body,'$.data.name'),json_extract(s.body,'$.data.call.name')) AS tool,
       CASE WHEN json_extract(s.body,'$.data.name')='skill_load'
            THEN json_extract(s.body,'$.data.arguments.name') END AS skill,
       s.at AS started_at, c.at AS finished_at,
       coalesce(json_extract(c.body,'$.data.metrics.elapsed_ms'),max(0,c.at-s.at)) AS elapsed_ms,
       json_extract(c.body,'$.data.metrics.elapsed_ms') IS NULL AND c.seq IS NOT NULL AS estimated,
       coalesce(json_extract(c.body,'$.data.receipt.outcome'),json_extract(c.body,'$.data.metrics.outcome'), CASE
           WHEN c.seq IS NULL THEN 'incomplete'
           WHEN json_extract(c.body,'$.data.output.content.cancelled')=1
                OR json_extract(c.body,'$.data.output.content.error')='cancelled' THEN 'cancelled'
           WHEN json_extract(c.body,'$.data.output.content.error') IS NOT NULL
                OR json_extract(c.body,'$.data.output.content.success')=0
                OR json_extract(c.body,'$.data.output.content.exit_code')<>0 THEN 'error'
           WHEN json_extract(c.body,'$.data.output.content.running')=1 THEN 'running'
           ELSE 'returned' END) AS outcome,
       coalesce(json_extract(c.body,'$.data.receipt.exit_code'),json_extract(c.body,'$.data.output.content.exit_code')) AS exit_code,
       coalesce(json_extract(c.body,'$.data.receipt.error.code'),json_extract(c.body,'$.data.output.content.error')) AS error_code,
       json_extract(c.body,'$.data.receipt.execution') AS execution,
       json_extract(c.body,'$.data.receipt.command_started') AS command_started,
       json_extract(c.body,'$.data.receipt.effect') AS effect,
       json_extract(c.body,'$.data.receipt.retry') AS retry,
       json_extract(c.body,'$.data.receipt.references.scope') AS reference_scope,
       coalesce(json_extract(c.body,'$.data.receipt.references.source_ref'),json_extract(c.body,'$.data.output.content.source_ref')) AS source_ref,
       coalesce(json_extract(c.body,'$.data.receipt.references.search_ref'),json_extract(c.body,'$.data.output.content.search_ref')) AS search_ref
FROM pairs p JOIN events s ON s.seq=p.seq
LEFT JOIN events c ON c.seq=p.next_seq AND c.kind='execution.tool_completed'
LEFT JOIN board_members b ON b.run_id=p.run_id
WHERE p.kind='execution.tool_started';

-- The profile is the catalog offered for this phase, not evidence of a load.
CREATE VIEW IF NOT EXISTS skill_availability AS
SELECT e.seq AS profile_seq, e.subject AS run_id, e.at AS recorded_at,
       json_extract(e.body,'$.preset') AS preset, json_extract(e.body,'$.phase') AS phase,
       json_extract(e.body,'$.skill_version') AS bundle_version, skill.value AS skill
FROM events e, json_each(e.body,'$.skills') skill
WHERE e.kind='execution.profile' AND skill.type='text';

-- One row per instruction-bearing receipt in a completed model request.
-- This can include receipts inherited from an earlier turn of the session.
CREATE VIEW IF NOT EXISTS skill_contexts AS
SELECT e.seq AS model_seq, e.subject AS run_id, e.at AS completed_at,
       json_extract(e.body,'$.data.request_index') AS request_index,
       json_extract(item.value,'$.name') AS skill, json_extract(item.value,'$.call_id') AS call_id
FROM events e, json_each(e.body,'$.data.skill_context') item
WHERE e.kind='execution.model_completed' AND item.type='object';

-- Retain failures and missing receipts. Older runs have no context counters.
CREATE VIEW IF NOT EXISTS skill_executions AS
WITH loads AS (
    SELECT t.*, c.body AS receipt,
           (SELECT max(seq) FROM events WHERE subject=t.run_id AND kind='execution.profile'
               AND seq<t.start_seq) AS profile_seq,
           (SELECT max(seq) FROM events WHERE subject=t.run_id AND kind='execution.skill_loaded'
               AND seq>t.start_seq AND seq<t.receipt_seq AND json_extract(body,'$.data.name')=t.skill
               AND coalesce(json_extract(body,'$.data.call_id'),t.call_id)=t.call_id) AS loaded_seq
    FROM tool_executions t LEFT JOIN events c ON c.seq=t.receipt_seq WHERE t.tool='skill_load'
)
SELECT l.start_seq,l.receipt_seq,l.run_id,l.root_id,l.task_id,l.call_id,l.skill,
       json_extract(p.body,'$.preset') AS preset,json_extract(p.body,'$.phase') AS phase,
       json_extract(p.body,'$.skill_version') AS bundle_version,
       json_extract(d.body,'$.data.revision') AS revision,
       l.started_at,l.finished_at,l.elapsed_ms,l.estimated,
       CASE WHEN l.outcome!='returned' THEN l.outcome
            WHEN json_extract(l.receipt,'$.data.output.content.already_loaded')=1 THEN 'reused'
            WHEN l.loaded_seq IS NOT NULL OR json_type(l.receipt,'$.data.output.content.instructions')='text' THEN 'loaded'
            ELSE 'unknown' END AS status,
       l.error_code,
       CASE WHEN EXISTS (SELECT 1 FROM events m WHERE m.subject=l.run_id AND m.kind='execution.model_completed'
                 AND m.seq>l.start_seq AND json_type(m.body,'$.data.skill_context')='array')
            THEN (SELECT count(*) FROM skill_contexts x WHERE x.run_id=l.run_id AND x.call_id=l.call_id
                  AND x.skill=l.skill AND x.model_seq>l.start_seq)
       END AS context_rounds
FROM loads l LEFT JOIN events p ON p.seq=l.profile_seq LEFT JOIN events d ON d.seq=l.loaded_seq;
