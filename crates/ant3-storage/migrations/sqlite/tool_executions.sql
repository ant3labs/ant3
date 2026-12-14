-- One row per invocation. Use the next event for this call, even across
-- parallel calls, and never associate a retried ID with an earlier start.
CREATE VIEW IF NOT EXISTS tool_executions AS
WITH calls AS (
    SELECT seq, subject AS run_id, kind,
           coalesce(json_extract(body,'$.data.id'),json_extract(body,'$.data.call.id')) AS call_id
    FROM events WHERE kind IN ('execution.tool_started','execution.tool_completed')
), pairs AS (
    SELECT *, lead(seq) OVER (PARTITION BY run_id,call_id ORDER BY seq) AS next_seq FROM calls
)
SELECT s.seq AS start_seq, c.seq AS receipt_seq, p.run_id, p.call_id,
       b.root_id, coalesce(b.claimed_task_id,b.task_id) AS task_id,
       json_extract(s.body,'$.data.name') AS tool,
       CASE WHEN json_extract(s.body,'$.data.name')='skill_load'
            THEN json_extract(s.body,'$.data.arguments.name') END AS skill,
       s.at AS started_at, c.at AS finished_at,
       coalesce(json_extract(c.body,'$.data.metrics.elapsed_ms'),max(0,c.at-s.at)) AS elapsed_ms,
       json_extract(c.body,'$.data.metrics.elapsed_ms') IS NULL AND c.seq IS NOT NULL AS estimated,
       coalesce(json_extract(c.body,'$.data.metrics.outcome'), CASE
           WHEN c.seq IS NULL THEN 'incomplete'
           WHEN json_extract(c.body,'$.data.output.content.cancelled')=1
                OR json_extract(c.body,'$.data.output.content.error')='cancelled' THEN 'cancelled'
           WHEN json_extract(c.body,'$.data.output.content.error') IS NOT NULL
                OR json_extract(c.body,'$.data.output.content.success')=0
                OR json_extract(c.body,'$.data.output.content.exit_code')<>0 THEN 'error'
           WHEN json_extract(c.body,'$.data.output.content.running')=1 THEN 'running'
           ELSE 'returned' END) AS outcome,
       json_extract(c.body,'$.data.output.content.exit_code') AS exit_code
FROM pairs p JOIN events s ON s.seq=p.seq
LEFT JOIN events c ON c.seq=p.next_seq AND c.kind='execution.tool_completed'
LEFT JOIN board_members b ON b.run_id=p.run_id
WHERE p.kind='execution.tool_started';
