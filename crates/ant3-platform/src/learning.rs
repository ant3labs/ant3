//! Private device memory. Shared facts keep their separate evidence and audit rules.
use crate::{domain::*, store::Store};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    User,
    Environment,
    Procedure,
    Failure,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    kind: Kind,
    key: String,
    scope: String,
    text: String,
    #[serde(default)]
    receipt: Option<usize>,
}

fn safe(s: &str, limit: usize) -> bool {
    let lower = s.to_lowercase();
    !s.trim().is_empty()
        && s.len() <= limit
        && !s.chars().any(char::is_control)
        && ![
            "password",
            "passwd",
            "api_key",
            "apikey",
            "api-key",
            "authorization",
            "bearer ",
            "secret",
            "token=",
            "private key",
            "sk-",
            "密钥",
            "密码",
            "口令",
            "验证码",
            "凭据",
            "令牌",
            "@",
            "https://",
            "http://",
        ]
        .iter()
        .any(|v| lower.contains(v))
        && !s.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| {
            word.len() >= 32 || (word.len() >= 8 && word.bytes().all(|b| b.is_ascii_digit()))
        })
}

// Require the actual project/topic phrase. Do not infer device scope from a model's label.
fn matches_scope(query: &str, scope: &str) -> bool {
    if scope == "*" {
        return true;
    }
    let query = query.to_lowercase();
    let scope = scope.to_lowercase();
    query.match_indices(&scope).any(|(i, _)| {
        let word = |c: char| c.is_ascii_alphanumeric();
        (!scope.starts_with(word) || !query[..i].ends_with(word))
            && (!scope.ends_with(word) || !query[i + scope.len()..].starts_with(word))
    })
}

pub struct Evidence {
    pub requests: Vec<String>,
    pub receipts: Vec<Value>,
    pub successful: bool,
}

impl Evidence {
    // Never pass raw tool output, files, web text or the assistant reply into preference extraction.
    pub fn collect(requests: Vec<String>, report: &ant3::Report) -> Self {
        let mut receipts = Vec::new();
        for (index, obs) in report.observations.iter().enumerate().rev() {
            let tool = obs.call.name.as_str();
            let out = &obs.output.content;
            if !matches!(
                tool,
                "read"
                    | "find"
                    | "grep"
                    | "bash"
                    | "exec_command"
                    | "write_stdin"
                    | "web_fetch"
                    | "web_search"
                    | "browser"
            ) || out["running"] == true
            {
                continue;
            }
            let error = out["error"].as_str();
            if matches!(
                error,
                Some("cancelled" | "superseded_by_user_input" | "approval_denied")
            ) {
                continue;
            }
            let exit = out["exit_code"].as_i64();
            let failed = error.is_some() || exit.is_some_and(|n| n != 0) || out["success"] == false;
            if !failed && matches!(tool, "web_fetch" | "web_search" | "browser") {
                continue;
            }
            if !failed && matches!(tool, "bash" | "exec_command" | "write_stdin") && exit != Some(0)
            {
                continue;
            }
            let mut entry = json!({"index":index,"tool":tool,"failed":failed,"exit":exit,
                "error":error.filter(|s|safe(s,80))});
            for field in ["workdir", "command"] {
                if let Some(s) = obs.call.arguments[field].as_str().filter(|s| safe(s, 180)) {
                    entry[field] = json!(s);
                }
            }
            receipts.push(entry);
            if receipts.len() == 12 {
                break;
            }
        }
        receipts.reverse();
        Self {
            requests,
            receipts,
            successful: report.error.is_none(),
        }
    }
}

impl Store {
    pub fn learning_requests(&self, run: &str, request: &str) -> PResult<Vec<String>> {
        let db = self.lock()?;
        let mut stmt = db.prepare(
            "SELECT i.text FROM task_inputs i JOIN board_members b ON b.root_id=i.root_id
            JOIN run_input_cursors c ON c.run_id=b.run_id
            WHERE b.run_id=? AND (i.run_id IS NULL OR i.run_id=b.run_id) AND i.seq<=c.seq
            ORDER BY i.seq DESC LIMIT 4",
        )?;
        let mut updates = stmt
            .query_map([run], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        updates.reverse();
        updates.insert(0, request.into());
        Ok(updates
            .into_iter()
            .map(|s| {
                s.chars()
                    .rev()
                    .take(1400)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect()
            })
            .collect())
    }

    pub fn learn_private(
        &self,
        run: &str,
        at: i64,
        evidence: &Evidence,
        candidates: &[Value],
    ) -> PResult<usize> {
        self.transaction(|tx|{
            let mut saved=0;
            for raw in candidates.iter().take(5) {
                let Ok(c)=serde_json::from_value::<Candidate>(raw.clone()) else {continue};
                let key=c.key.trim();
                let scope=c.scope.trim();
                let text=c.text.trim();
                if !safe(key,64)||!safe(scope,56)||!safe(text,480)||text.chars().count()<4
                    || (scope=="*" && c.kind!=Kind::User)
                    || (scope!="*" && (scope.chars().count()<2 || !evidence.requests.iter().any(|s|matches_scope(s,scope)))) {continue}
                let (kind,label,days)=match c.kind {
                    Kind::User=>("user","偏好",180_i64),
                    Kind::Environment=>("environment","环境",30),
                    Kind::Procedure=>("procedure","方法",90),
                    Kind::Failure=>("failure","失败",7)
                };
                let reference=if c.kind==Kind::User{
                    let Some(index)=evidence.requests.iter().rposition(|s|s.contains(text)) else {continue};
                    format!("request:{index}")
                }else{
                    let Some(index)=c.receipt else {continue};
                    let Some(receipt)=evidence.receipts.iter().find(|r|r["index"]==index) else {continue};
                    if (receipt["failed"]==true)!=(c.kind==Kind::Failure) {continue}
                    if c.kind==Kind::Procedure && (!evidence.successful || receipt["exit"]!=0) {continue}
                    format!("receipt:{index}")
                };
                let hash=crate::workspaces::digest(format!("{kind}\0{}\0{}",scope.to_lowercase(),key.to_lowercase()));
                let id=format!("learned-{}",&hash[7..]);
                let name=format!("{} · {scope} · {key}",label);
                saved+=tx.execute("INSERT INTO learned_memory(id,kind,scope,name,text,source_run,evidence,observed_at,expires_at)
                    VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET
                    text=excluded.text,source_run=excluded.source_run,evidence=excluded.evidence,
                    observed_at=excluded.observed_at,expires_at=excluded.expires_at,revision=revision+1,
                    confirmations=CASE WHEN text=excluded.text THEN confirmations+1 ELSE 1 END
                    WHERE corrected=0 AND text IS NOT NULL AND source_run IS NOT excluded.source_run AND observed_at<excluded.observed_at",
                    params![id,kind,scope,name,text,run,reference,at,at+days*86_400_000])?;
            }
            tx.execute("DELETE FROM learned_memory WHERE corrected=0 AND text IS NOT NULL AND
                (expires_at<=? OR id IN (SELECT id FROM learned_memory WHERE corrected=0 AND text IS NOT NULL
                ORDER BY observed_at DESC,id LIMIT -1 OFFSET 256))",[now()])?;
            Ok(saved)
        })
    }

    pub fn recall_workshop(&self,query:&str)->PResult<Vec<Value>>{
        let db=self.lock()?;
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='workshop_knowledge')",[],|r|r.get::<_,bool>(0))?{return Ok(vec![]);}
        let mut q=db.prepare("SELECT topic,body FROM workshop_knowledge WHERE seen>? ORDER BY topic,aspect,peer")?;
        let mut result=Vec::new();
        let mut remaining=4096;
        for item in q.query_map([now()-15000],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?{
            let (topic,raw)=item?;
            if topic=="*" || !matches_scope(query,&topic) || raw.len()>remaining {continue;}
            let mut fact:Value=serde_json::from_str(&raw)?;
            remaining-=raw.len();
            for old in &mut result{
                let old:&mut Value=old;
                if old["topic"]==fact["topic"] && old["aspect"]==fact["aspect"] && old["text"]!=fact["text"]{
                    old["state"]=json!("review");fact["state"]=json!("review");
                }
            }
            result.push(fact);
        }
        Ok(result)
    }

    pub fn recall_private(&self, request: &str) -> PResult<Vec<Value>> {
        let db = self.lock()?;
        let mut stmt = db.prepare(
            "SELECT kind,scope,name,text,coalesce(source_run,'workshop'),coalesce(evidence,'workshop'),observed_at,corrected,confirmations
            FROM learned_memory WHERE text IS NOT NULL AND (expires_at IS NULL OR expires_at>?)
            ORDER BY corrected DESC,(scope!='*') DESC,observed_at DESC,id",
        )?;
        let mut rows = stmt.query([now()])?;
        let mut items = Vec::new();
        let mut bytes = 4096usize;
        while let Some(row) = rows.next()? {
            let scope = row.get::<_, String>(1)?;
            if !matches_scope(request, &scope) {
                continue;
            }
            let item = json!({"kind":row.get::<_,String>(0)?,"scope":scope,"name":row.get::<_,String>(2)?,
                "text":row.get::<_,String>(3)?,"run":row.get::<_,String>(4)?,"source":row.get::<_,String>(5)?,
                "at":row.get::<_,i64>(6)?,"corrected":row.get::<_,bool>(7)?,"observations":row.get::<_,i64>(8)?});
            let size = item.to_string().len() + 1;
            if size > bytes {
                continue;
            }
            items.push(item);
            bytes -= size;
            if items.len() >= 10 {
                break;
            }
        }
        Ok(items)
    }
}
