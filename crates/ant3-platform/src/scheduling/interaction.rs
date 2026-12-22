use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use ant3_plugin_api::permissions;
use crate::identity::new_id;
use crate::{
    board::{AttachmentInput, attachments, receipt, replay},
    language::Language,
    store::{Store, event},
};
use ant3::session::Session;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskInput {
    pub text: String,
    pub question_id: Option<String>,
    pub run_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunControl {
    pub run_id: String,
    pub pause: bool,
}

type InputFiles = Vec<(usize, std::ops::Range<usize>)>;

impl Store {
    pub fn queue_followup(&self, task: &str, input: &TaskInput, key: &str) -> PResult<Value> {
        self.submit_task_input(task, input, key, true, &[])
    }

    pub fn request_approval(&self, run: &str, prompt: &str) -> PResult<String> {
        self.request_approval_in_mode(run, prompt, permissions::ApprovalMode::Ask)
    }

    pub fn request_approval_in_mode(&self, run: &str, prompt: &str, mode: permissions::ApprovalMode) -> PResult<String> {
        if prompt.trim().is_empty() || prompt.len()>4096 {return Err(fault(400,"invalid_approval"));}
        self.transaction(|tx| {
            let id = format!("approval:{}",new_id());
            let scoped = tx.query_row(
                "SELECT m.root_id, EXISTS(SELECT 1 FROM task_approval_context WHERE root_id=m.root_id AND task_scope=1)
                 FROM runs r JOIN board_members m ON m.run_id=r.id JOIN board_tasks t ON t.id=m.root_id
                 WHERE r.id=? AND m.claimed_task_id IS NOT NULL AND r.state='running' AND r.cancel_requested=0
                   AND t.state IN ('pending','running','waiting') AND NOT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=r.id)",
                [run], |row| Ok((row.get::<_,String>(0)?,row.get::<_,bool>(1)?))
            ).optional()?;
            let (root, granted) = match scoped {
                Some((root, granted)) => (Some(root), granted),
                None => {
                    let direct = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM runs WHERE id=? AND state='running' AND cancel_requested=0
                            AND NOT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=?))
                         AND NOT EXISTS(SELECT 1 FROM board_members WHERE run_id=?)",
                        params![run, run, run],
                        |row| row.get::<_, bool>(0),
                    )?;
                    if !direct {
                        return Err(fault(409, "approval_unavailable"));
                    }
                    (None, false)
                }
            };
            tx.execute("INSERT INTO run_approvals(id,run_id,prompt,expires_at,decision) VALUES(?,?,?,?,?)",
                params![id,run,prompt,now()+super::runs::QUESTION_TIMEOUT_MS,granted.then_some(true)])?;
            if granted {
                event(tx,"run.approval_decided",run,json!({"id":id,"allowed":true,"scope":"task","automatic":true}))?;
            } else {
                let can_allow_task = root.is_some();
                if let Some(root) = root {
                    tx.execute("INSERT INTO task_approval_context(approval_id,root_id,mode) VALUES(?,?,json_extract(?,'$'))",
                        params![id,root,serde_json::to_string(&mode)?])?;
                }
                event(tx,"run.question",run,json!({"kind":"approval","id":id,"prompt":prompt,"choices":["允许一次","拒绝"],"approval_mode":mode,"can_allow_task":can_allow_task}))?;
            }
            Ok(id)
        })
    }

    pub fn approval_decision(&self, run: &str, id: &str) -> PResult<Option<bool>> {
        self.transaction(|tx| Ok(tx.query_row("SELECT CASE WHEN a.expires_at<=?3 OR r.state!='running' OR r.cancel_requested OR EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id) THEN 0 ELSE a.decision END FROM run_approvals a JOIN runs r ON r.id=a.run_id WHERE a.run_id=?1 AND a.id=?2",params![run,id,now()],|row|row.get(0))?))
    }

    pub fn close_approval(&self, run: &str, id: &str) -> PResult<()> {
        self.transaction(|tx| {
            let closed = tx.execute(
                "UPDATE run_approvals SET decision=0 WHERE run_id=? AND id=? AND decision IS NULL",
                params![run, id],
            )?;
            if closed == 1 {
                event(tx, "run.approval_closed", run, json!({"id":id}))?;
            }
            Ok(())
        })
    }

    pub fn decide_approval(&self,task:&str,id:&str,allow:bool,key:&str) -> PResult<Value> {
        self.decide_scoped_approval(task,id,allow,false,key)
    }

    pub fn decide_scoped_approval(&self,task:&str,id:&str,allow:bool,task_scope:bool,key:&str) -> PResult<Value> {
        if task_scope && !allow { return Err(fault(400,"invalid_approval")); }
        crate::board::key_valid(key)?;
        self.transaction(|tx| {
            let view=crate::board::task(tx,task)?;
            let root=view["root_id"].as_str().unwrap();
            let row=tx.query_row("SELECT a.run_id,a.command_key,a.decision,COALESCE(c.task_scope,0)
                FROM run_approvals a JOIN board_members m ON m.run_id=a.run_id
                LEFT JOIN task_approval_context c ON c.approval_id=a.id WHERE a.id=? AND m.root_id=?",
                params![id,root],|row|Ok((row.get::<_,String>(0)?,row.get::<_,Option<String>>(1)?,row.get::<_,Option<bool>>(2)?,row.get::<_,bool>(3)?))).optional()?.ok_or_else(||fault(409,"question_closed"))?;
            if row.1.as_deref()==Some(key) && row.2==Some(allow) && row.3==task_scope {return Ok(view);}
            if !matches!(view["state"].as_str(), Some("pending" | "running" | "waiting")) {
                return Err(fault(409,"question_closed"));
            }
            let changed=tx.execute("UPDATE run_approvals SET decision=?,command_key=? WHERE id=? AND decision IS NULL AND expires_at>? AND EXISTS(SELECT 1 FROM runs r WHERE r.id=run_approvals.run_id AND r.state='running' AND r.cancel_requested=0 AND NOT EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id))",params![allow,key,id,now()])?;
            if changed!=1 {return Err(fault(409,"question_closed"));}
            let scope = if task_scope { "task" } else { "once" };
            event(tx,"run.approval_decided",&row.0,json!({"id":id,"allowed":allow,"scope":scope}))?;
            if task_scope {
                let changed = tx.execute("UPDATE task_approval_context SET task_scope=1 WHERE approval_id=? AND root_id=?
                    AND EXISTS(SELECT 1 FROM board_tasks WHERE id=? AND state IN ('pending','running','waiting'))",
                    params![id,root,root])?;
                if changed != 1 {return Err(fault(409,"question_closed"));}
                let mut statement = tx.prepare(
                    "UPDATE run_approvals SET decision=1 WHERE decision IS NULL AND expires_at>?
                     AND run_id IN (SELECT r.id FROM runs r JOIN board_members m ON m.run_id=r.id
                         WHERE m.root_id=? AND r.state='running' AND r.cancel_requested=0
                           AND NOT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=r.id))
                     RETURNING id,run_id")?;
                let pending = statement.query_map(params![now(),root],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?
                    .collect::<Result<Vec<_>,_>>()?;
                for (other,run) in pending {
                    event(tx,"run.approval_decided",&run,json!({"id":other,"allowed":true,"scope":scope,"automatic":true}))?;
                }
            }
            crate::board::task(tx,task)
        })
    }

    /// Decide an approval belonging to a direct, boardless execution.
    pub fn decide_run_approval(&self, run: &str, id: &str, allow: bool, key: &str) -> PResult<Value> {
        crate::board::key_valid(key)?;
        self.transaction(|tx| {
            let previous: Option<(Option<String>, Option<bool>)> = tx
                .query_row(
                    "SELECT command_key,decision FROM run_approvals
                     WHERE run_id=? AND id=?
                       AND NOT EXISTS(SELECT 1 FROM board_members WHERE run_id=?)",
                    params![run, id, run],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((command_key, decision)) = previous else {
                return Err(fault(404, "approval_not_found"));
            };
            if command_key.as_deref() == Some(key) && decision == Some(allow) {
                return Ok(json!({"run_id":run,"approval_id":id,"allowed":allow}));
            }
            let changed = tx.execute(
                "UPDATE run_approvals SET decision=?,command_key=?
                 WHERE run_id=? AND id=? AND decision IS NULL AND expires_at>?
                   AND EXISTS(SELECT 1 FROM runs WHERE id=? AND state='running' AND cancel_requested=0)
                   AND NOT EXISTS(SELECT 1 FROM board_members WHERE run_id=?)",
                params![allow, key, run, id, now(), run, run],
            )?;
            if changed != 1 {
                return Err(fault(409, "approval_closed"));
            }
            event(tx, "run.approval_decided", run, json!({"id":id,"allowed":allow,"scope":"once"}))?;
            Ok(json!({"run_id":run,"approval_id":id,"allowed":allow}))
        })
    }

    pub fn control_task_run(&self, task: &str, input: &RunControl, key: &str) -> PResult<Value> {
        let run = &input.run_id;
        crate::board::key_valid(key)?;
        let scope = format!("run-control:{task}");
        let fingerprint = format!("{run}:{}", input.pause);
        self.transaction(|tx| {
            if crate::board::replay(tx, &scope, key, &fingerprint)?.is_some() {
                return crate::board::task(tx, task);
            }
            let changed = if input.pause {
                tx.execute(
                    "INSERT OR IGNORE INTO run_pauses(run_id)
                     SELECT r.id FROM board_tasks t JOIN runs r ON r.id=t.run_id
                     JOIN run_input_cursors c ON c.run_id=r.id
                     WHERE t.id=? AND r.id=? AND r.state='running' AND r.cancel_requested=0 AND c.closed=0",
                    params![task, run],
                )?
            } else {
                tx.execute(
                    "UPDATE run_waits SET wake_at=? WHERE run_id=? AND wake_at IS NULL
                     AND EXISTS(SELECT 1 FROM board_tasks t JOIN runs r ON r.id=t.run_id
                       JOIN run_pauses p ON p.run_id=r.id WHERE t.id=? AND r.id=run_waits.run_id
                       AND r.state='waiting' AND r.cancel_requested=0)",
                    params![now(), run, task],
                )?
            };
            if changed != 1 {
                return Err(fault(409, "run_control_unavailable"));
            }
            if input.pause {
                tx.execute("UPDATE run_approvals SET decision=0 WHERE run_id=? AND decision IS NULL", [run])?;
            }
            let kind = if input.pause { "run.pause_requested" } else { "run.resume_requested" };
            event(tx, kind, run, json!({"task_id":task}))?;
            crate::board::receipt(tx, &scope, key, &fingerprint, json!({}))?;
            crate::board::task(tx, task)
        })
    }

    pub fn run_should_stop(&self, run: &str) -> PResult<bool> {
        Ok(self.lock()?.query_row(
            "SELECT state!='running' OR cancel_requested OR EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=runs.id)
             FROM runs WHERE id=?", [run], |row| row.get(0),
        )?)
    }

    pub fn post_task_input(&self, task: &str, input: &TaskInput, key: &str) -> PResult<Value> {
        self.submit_task_input(task, input, key, false, &[])
    }

    pub fn submit_task_input(
        &self, task: &str, input: &TaskInput, key: &str, queued: bool, files: &[AttachmentInput],
    ) -> PResult<Value> {
        crate::board::key_valid(key)?;
        let text = input.text.trim();
        if ((queued || input.run_id.is_some()) && input.question_id.is_some())
            || text.is_empty() || text.len() > ant3_core::limits::TASK_REPLY_BYTES {
            return Err(fault(400, "invalid_task_input"));
        }
        let fingerprint = if files.is_empty() { String::new() } else {
            attachments::fingerprint(&(queued, input), files)?
        };
        self.transaction(|tx| {
            let root: String = tx.query_row("SELECT root_id FROM board_tasks WHERE id=?", [task], |row| row.get(0))
                .optional()?.ok_or_else(|| fault(404, "board_task_not_found"))?;
            let scope = format!("input-files:{root}");
            let replayed = replay(tx, &scope, key, &fingerprint)?.is_some();
            if queued {
                if let Some((previous, target)) = tx.query_row(
                    "SELECT text,run_id FROM run_followups WHERE root_id=? AND command_key=?",
                    params![root,key], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))
                ).optional()? {
                    if previous != text || input.run_id.as_ref().is_some_and(|run|run!=&target)
                        || (!files.is_empty() && !replayed) {
                        return Err(fault(409,"idempotency_conflict"));
                    }
                    return crate::board::task(tx, task);
                }
            } else if let Some((seq, previous, question, run)) = tx.query_row(
                "SELECT seq,text,question_id,run_id FROM task_inputs WHERE root_id=? AND command_key=?",
                params![root,key], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?)),
            ).optional()? {
                if previous != text || question != input.question_id || (question.is_none() && run != input.run_id)
                    || (!files.is_empty() && !replayed) {
                    return Err(fault(409,"idempotency_conflict"));
                }
                return Ok(json!({"seq":seq,"task_id":root,"status":"received"}));
            }
            let mut body = json!({"text":text});
            if !files.is_empty() {
                // The receipt binds the exact file range to this message, including
                // the handoff from a queued follow-up to a checkpointed input.
                if tx.query_row("SELECT EXISTS(SELECT 1 FROM task_inputs WHERE root_id=?1 AND command_key=?2
                    UNION ALL SELECT 1 FROM run_followups WHERE root_id=?1 AND command_key=?2)",
                    params![root,key], |r| r.get::<_,bool>(0))? {
                    return Err(fault(409,"idempotency_conflict"));
                }
                let start: usize = tx.query_row("SELECT count(*) FROM board_task_attachments WHERE task_id=?",
                    [&root], |r| r.get(0))?;
                attachments::insert(tx, &root, files)?;
                body["attachment_start"] = json!(start);
                body["attachment_count"] = json!(files.len());
                receipt(tx, &scope, key, &fingerprint, json!([start, start + files.len()]))?;
            }
            if queued {
                let task_view = crate::board::task(tx, task)?;
                let run = input.run_id.as_deref().or_else(||task_view["run_id"].as_str()).ok_or_else(||fault(409,"task_not_running"))?;
                let inserted = tx.execute("INSERT INTO run_followups(root_id,run_id,command_key,text) SELECT m.root_id,r.id,?3,?4 FROM runs r JOIN board_members m ON m.run_id=r.id JOIN run_input_cursors c ON c.run_id=r.id WHERE m.root_id=?1 AND r.id=?2 AND r.state IN ('running','waiting') AND r.cancel_requested=0 AND c.closed=0",params![root,run,key,text])?;
                if inserted!=1 {return Err(fault(409,"recipient_not_running"));}
                body["mode"] = json!("follow_up");
                body["run_id"] = json!(run);
                event(tx,"task.input_received",&root,body)?;
                return Ok(task_view);
            }
            let run = if let Some(question_id) = &input.question_id {
                let run: String = tx.query_row(
                    "SELECT r.id FROM runs r JOIN board_members m ON m.run_id=r.id
                     WHERE m.root_id=? AND r.state='waiting' AND r.cancel_requested=0
                       AND json_extract(r.report,'$.question.id')=?
                       AND json_extract(r.report,'$.question.expires_at')>?
                       AND NOT EXISTS(SELECT 1 FROM task_inputs i WHERE i.question_id=?)",
                    params![root,question_id,now(),question_id], |r| r.get(0),
                ).optional()?.ok_or_else(||fault(409,"question_closed"))?;
                tx.execute("UPDATE run_waits SET wake_at=? WHERE run_id=?",params![now(),run])?;
                Some(run)
            } else {
                let active: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runs r JOIN board_members m ON m.run_id=r.id
                     JOIN run_input_cursors c ON c.run_id=r.id
                     WHERE m.root_id=? AND (?2 IS NULL OR r.id=?2) AND r.state IN ('queued','running','waiting')
                       AND r.cancel_requested=0 AND c.closed=0)",
                    params![root,input.run_id], |r| r.get(0),
                )?;
                if !active {
                    let code = if input.run_id.is_some() { "recipient_not_running" } else { "task_not_running" };
                    return Err(fault(409,code));
                }
                input.run_id.clone()
            };
            tx.execute(
                "INSERT INTO task_inputs(root_id,run_id,question_id,command_key,text,created_at) VALUES(?,?,?,?,?,?)",
                params![root,run,input.question_id,key,text,now()],
            )?;
            let seq = tx.last_insert_rowid();
            body["seq"] = json!(seq);
            body["question_id"] = json!(input.question_id);
            body["run_id"] = json!(run);
            event(tx,"task.input_received",&root,body)?;
            Ok(json!({"seq":seq,"task_id":root,"status":"received"}))
        })
    }

    pub fn resuming_user_answer(&self, agent: &str) -> PResult<bool> {
        Ok(self.lock()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN run_waits w ON w.run_id=r.id
             WHERE r.instance_id=? AND r.state='running' AND w.resume_count>0 AND r.cancel_requested=0
               AND json_extract(r.report,'$.question.id') IS NOT NULL)",
            [agent], |r| r.get(0),
        )?)
    }

    pub fn enable_operator_input(&self, run: &str) -> PResult<()> {
        self.transaction(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO run_input_cursors(run_id,seq)
                 VALUES(?1, coalesce((
                     SELECT json_extract(body,'$.previous_input_seq') FROM events
                     WHERE subject=(SELECT root_id FROM board_members WHERE run_id=?1)
                       AND kind='task.input_received' AND json_extract(body,'$.mode')='continuation'
                     ORDER BY seq DESC LIMIT 1
                 ),0))",
                [run],
            )?;
            Ok(())
        })
    }

    pub fn operator_input(&self, run: &str) -> PResult<ant3::session::OperatorInput> {
        Ok(self.operator_input_with_files(run)?.0)
    }

    pub fn operator_input_with_files(&self, run: &str) -> PResult<(ant3::session::OperatorInput, InputFiles)> {
        self.transaction(|tx| {
            let cursor: i64 = tx
                .query_row(
                    "SELECT seq FROM run_input_cursors WHERE run_id=?",
                    [run],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            let mut stmt = tx.prepare(
                "SELECT i.seq,i.text,i.question_id,c.response FROM task_inputs i
                 LEFT JOIN commands c ON c.scope='board:input-files:' || i.root_id AND c.key=i.command_key
                 WHERE i.root_id=(SELECT root_id FROM board_members WHERE run_id=?)
                   AND (i.run_id IS NULL OR i.run_id=?) AND i.seq>? ORDER BY i.seq",
            )?;
            let rows = stmt
                .query_map(params![run, run, cursor], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let latest = rows.last().map_or(cursor, |row| row.0);
            let mut files = Vec::new();
            for (index, (_, _, _, range)) in rows.iter().enumerate() {
                if let Some(range) = range {
                    let [start, end]: [usize; 2] = serde_json::from_str(range)?;
                    files.push((index, start..end));
                }
            }
            let messages = rows
                .into_iter()
                .map(|(_, text, question, _)| {
                    if question.is_some() {
                        format!("User answer to your question:\n{text}")
                    } else {
                        format!("User update for this task:\n{text}")
                    }
                })
                .collect();
            Ok((ant3::session::OperatorInput { cursor: latest, messages }, files))
        })
    }

    pub fn checkpoint_operator_input(
        &self,
        run: &str,
        agent: &str,
        revision: u64,
        session: &Session,
        cursor: i64,
        closed: bool,
    ) -> ant3::Result<bool> {
        // Reserve the writer before reading the input cursor. A deferred WAL
        // snapshot cannot be upgraded if another connection commits meanwhile.
        self.board_transaction(|tx| {
            let paused: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=?)",
                [run], |row| row.get(0),
            )?;
            if paused {
                return Err(fault(409, "cancelled"));
            }
            if latest_input(tx, run)? != cursor {
                return Ok(false);
            }
            ant3_storage::Database::save_session(tx, agent, revision, session)
                .map_err(|error| fault(409, &error.code))?;
            let mut closed = closed;
            if closed && let Some((seq,root,text,key)) = tx.query_row(
                "SELECT f.seq,f.root_id,f.text,c.key FROM run_followups f
                 LEFT JOIN commands c ON c.scope='board:input-files:' || f.root_id AND c.key=f.command_key
                 WHERE f.run_id=? AND f.delivered=0 ORDER BY f.seq LIMIT 1",
                [run], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?))
            ).optional()? {
                tx.execute("INSERT INTO task_inputs(root_id,run_id,command_key,text,created_at) VALUES(?,?,?,?,?)",params![root,run,key.unwrap_or_else(new_id),text,now()])?;
                tx.execute("UPDATE run_followups SET delivered=1 WHERE seq=?",[seq])?;
                closed=false;
            }
            let previous: Option<i64> = tx.query_row(
                "SELECT seq FROM run_input_cursors WHERE run_id=?",
                [run],
                |r| r.get(0),
            ).optional()?;
            tx.execute(
                "INSERT INTO run_input_cursors(run_id,seq,closed) VALUES(?,?,?)
                 ON CONFLICT(run_id) DO UPDATE SET seq=excluded.seq,closed=excluded.closed",
                params![run, cursor, closed],
            )?;
            if cursor > previous.unwrap_or(0) {
                event(tx, "run.input_applied", run, json!({"through_input":cursor}))?;
            }
            Ok(true)
        })
        .map_err(crate::store::session_error)
    }

    pub fn task_execution_status(&self, task: &str) -> PResult<Value> {
        self.task_execution_status_in(task, Language::default())
    }

    pub fn task_execution_status_in(&self, task: &str, language: Language) -> PResult<Value> {
        self.transaction(|tx| {
            let task = crate::board::task(tx, task)?;
            let root = task["root_id"].as_str().unwrap_or_default();
            let mut stmt = tx.prepare(
                "SELECT json_object(
                    'run_id',r.id,'task_id',m.task_id,'state',r.state,
                    'instance_id',r.instance_id,
                    'queued_followups',(SELECT count(*) FROM run_followups f WHERE f.run_id=r.id AND f.delivered=0),
                    'applied_through',(SELECT seq FROM run_input_cursors c WHERE c.run_id=r.id),
                    'accepts_input',EXISTS(SELECT 1 FROM run_input_cursors c WHERE c.run_id=r.id
                        AND c.closed=0 AND r.state IN ('queued','running','waiting') AND r.cancel_requested=0),
                    'question',json_extract(r.report,'$.question'),'wait',json_extract(r.report,'$.wait'),
                    'operator_paused',coalesce(json_extract(r.report,'$.operator_paused'),0),
                    'error',json_extract(r.report,'$.error.code'),
                    'task_title',(SELECT title FROM board_tasks WHERE id=m.task_id),
                    'last_failure',(SELECT json_object('tool', json_extract(f.body,'$.data.call.name'),
                      'error',json_extract(f.body,'$.data.output.content.error'),'exit_code',json_extract(f.body,'$.data.output.content.exit_code'))
                      FROM events f WHERE f.subject=r.id AND f.kind='execution.tool_completed'
                      AND (json_extract(f.body,'$.data.output.content.error') IS NOT NULL OR json_extract(f.body,'$.data.output.content.exit_code')!=0)
                      ORDER BY f.seq DESC LIMIT 1),
                    'receipt_count',(SELECT count(*) FROM events e WHERE e.subject=r.id AND e.kind='execution.tool_completed'),
                    'last_event',(SELECT json_object('kind',e.kind,'at',e.at,'tool',coalesce(json_extract(e.body,'$.data.name'),json_extract(e.body,'$.data.call.name')),
                      'error',json_extract(e.body,'$.data.output.content.error'),'exit_code',json_extract(e.body,'$.data.output.content.exit_code'))
                      FROM events e WHERE e.subject=r.id AND e.kind IN ('run.started','run.waiting','run.question','run.input_applied','run.resumed','run.settled','execution.model_started','execution.model_progress','execution.tool_started','execution.tool_progress','execution.tool_completed') ORDER BY e.seq DESC LIMIT 1))
                 FROM board_members m JOIN runs r ON r.id=m.run_id
                 WHERE m.root_id=? ORDER BY r.created_at DESC,r.rowid DESC LIMIT 64"
            )?;
            let rows = stmt.query_map([root], |r| r.get::<_,String>(0))?
                .map(|r| Ok(serde_json::from_str::<Value>(&r?)?)).collect::<PResult<Vec<_>>>()?;
            let summary = execution_summary(&task, &rows, language);
            Ok(json!({"task_id":task["id"],"state":task["state"],"runs":rows,"questions":task["questions"],"can_continue":task["can_continue"],"summary":summary}))
        })
    }
}

fn latest_input(tx: &Transaction<'_>, run: &str) -> rusqlite::Result<i64> {
    tx.query_row(
        "SELECT coalesce(max(seq),0) FROM task_inputs WHERE root_id=(SELECT root_id FROM board_members WHERE run_id=?)
         AND (run_id IS NULL OR run_id=?)",
        params![run,run], |r| r.get(0),
    )
}

fn execution_summary(task: &Value, runs: &[Value], language: Language) -> String {
    let task_state = match (task["state"].as_str(), task["run_control"].as_str()) {
        (_, Some("pausing")) => "任务正在打断",
        (_, Some("paused")) => "任务已暂停",
        (_, Some("resuming")) => "任务正在恢复",
        (Some("scheduled"), _) => "任务等待定时触发",
        (Some("completed"), _) => "任务已完成",
        (Some("cancelled"), _) => "任务已取消",
        (Some("failed"), _) => "任务执行失败",
        (Some("interrupted"), _) => "任务已中断，最后一步需核对",
        (Some("blocked"), _) => "任务受阻",
        (Some("waiting"), _) => "任务正在等待分工结果",
        (Some("pending"), _) => "任务等待安排",
        _ => "任务正在推进",
    };
    let mut lines = vec![language.text(task_state).to_owned()];
    for run in runs.iter().take(12) {
        let title = run["task_title"].as_str().unwrap_or_else(|| language.text("执行步骤"));
        let step = &run["last_event"];
        let phase = match run["state"].as_str() {
            Some("waiting") if run["operator_paused"] == 1 => language.text("已暂停").to_owned(),
            Some("waiting") if run["question"].is_object() => language.text("等待用户回答").to_owned(),
            Some("waiting") => language.text("定时等待").to_owned(),
            Some("queued") => language.text("等待执行").to_owned(),
            Some("completed") => language.text("已完成").to_owned(),
            Some("cancelled") => language.text("已取消").to_owned(),
            Some("failed") => language.text("失败").to_owned(),
            Some("interrupted") => language.text("结果待核对").to_owned(),
            _ => match step["kind"].as_str() {
                Some("execution.tool_started" | "execution.tool_progress") => {
                    language.format("正在执行 {}", step["tool"].as_str().unwrap_or_else(|| language.text("工具")))
                }
                Some("execution.model_started" | "execution.model_progress") => {
                    language.text("等待模型响应").to_owned()
                }
                _ => language.text("执行中").to_owned(),
            },
        };
        let receipts = run["receipt_count"].as_u64().unwrap_or(0);
        let mut line = format!("{title} · {phase} · {}", language.format("{} 项工具回执", receipts));
        if let Some(at) = step["at"].as_i64() {
            // Use elapsed time rather than assuming the daemon timezone matches the client.
            let elapsed = now().saturating_sub(at).max(0) / 1000;
            line.push_str(&format!(" · {}", language.format("{} 秒前更新", elapsed)));
        }
        if let Some(reason) = run["question"]["prompt"]
            .as_str()
            .or_else(|| run["wait"]["reason"].as_str())
        {
            line.push_str(&format!(" · {reason}"));
        }
        let failure = &run["last_failure"];
        if let Some(code) = failure["error"].as_str().or_else(|| run["error"].as_str()) {
            line.push_str(&format!(" · {}", language.format("最近异常 {}", code)));
        } else if let Some(exit) = failure["exit_code"].as_i64() {
            line.push_str(&format!(" · {}", language.format("最近命令退出码 {}", exit)));
        }
        lines.push(line);
    }
    lines.join("\n")
}
