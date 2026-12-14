//! Shared, evidence-linked workshop memory. Owner documents remain separate.
mod harvest;
mod search;
mod subject;
use crate::{domain::*, store::Store};
pub(crate) use harvest::{repair_subjects, schema, settled, valid};
use rusqlite::{OptionalExtension, Transaction, params};
pub(crate) use search::tokens;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Known,
    Open,
    Review,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Item {
    pub id: String,
    pub topic: String,
    pub aliases: Vec<String>,
    pub aspect: String,
    pub text: String,
    pub state: State,
    pub source_task: String,
    pub source_run: String,
    pub source: String,
    pub quote: String,
    pub updated_at: i64,
    pub expires_at: Option<i64>,
    pub revision: i64,
    pub corrected: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Correct { revision: i64, text: String },
    Review { revision: i64 },
    Forget { revision: i64 },
}

fn decode(raw: &str) -> PResult<Item> {
    let mut item: Item = serde_json::from_str(raw)?;
    if item.state == State::Known && item.expires_at.is_some_and(|t| t <= now()) {
        item.state = State::Review;
    }
    Ok(item)
}

fn save(tx: &Transaction<'_>, item: &Item) -> PResult<()> {
    let body = serde_json::to_string(item)?;
    tx.execute("INSERT INTO colony_knowledge_history(id,revision,body) SELECT id,revision,body FROM colony_knowledge WHERE id=? AND body IS NOT NULL",[&item.id])?;
    let row=tx.query_row("INSERT INTO colony_knowledge(id,revision,updated_at,body) VALUES(?,?,?,?)
        ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,updated_at=excluded.updated_at,body=excluded.body RETURNING rowid",
        params![item.id,item.revision,item.updated_at,body],|r|r.get(0))?;
    search::index(tx, row, Some(item))
}

impl Store {
    pub fn knowledge(&self, q: &str, offset: usize) -> PResult<Vec<Item>> {
        let db = self.lock()?;
        if !q.trim().is_empty() {
            return Ok(search::ranked(&db, q, false)?
                .into_iter()
                .skip(offset)
                .take(30)
                .collect());
        }
        let mut stmt=db.prepare("SELECT body FROM colony_knowledge WHERE body IS NOT NULL ORDER BY updated_at DESC,id LIMIT 30 OFFSET ?")?;
        stmt.query_map([offset], |r| r.get::<_, String>(0))?
            .map(|r| decode(&r?))
            .collect()
    }

    pub fn recall_knowledge(&self, q: &str) -> PResult<Vec<Value>> {
        let db = self.lock()?;
        let mut result = Vec::new();
        let mut remaining = 4096;
        for item in search::ranked(&db, q, true)? {
            let v = json!({"topic":item.topic,"aspect":item.aspect,"text":item.text,"state":item.state,
                "as_of_ms":item.updated_at,"source":item.source,"task":item.source_task,"owner_correction":item.corrected});
            let bytes = v.to_string().len() + 1;
            if bytes > remaining {
                continue;
            }
            remaining -= bytes;
            result.push(v);
            if result.len() == 6 {
                break;
            }
        }
        Ok(result)
    }

    pub fn change_knowledge(&self, id: &str, change: Change) -> PResult<()> {
        self.transaction(|tx|{
            let (row,raw):(i64,String)=tx.query_row("SELECT rowid,body FROM colony_knowledge WHERE id=? AND body IS NOT NULL",[id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(||fault(404,"knowledge_not_found"))?;
            let mut i=decode(&raw)?;
            let (Change::Correct{revision,..}|Change::Review{revision}|Change::Forget{revision})=&change;
            if *revision!=i.revision{return Err(fault(409,"knowledge_changed"));}
            match change {
                Change::Forget{..}=>{
                    // A hash-only tombstone prevents late or repeated audits from resurrecting this key.
                    tx.execute("DELETE FROM colony_knowledge_history WHERE id=?",[id])?;
                    tx.execute("UPDATE colony_knowledge SET body=NULL,revision=revision+1,updated_at=? WHERE id=?",params![now(),id])?;
                    return search::index(tx,row,None);
                }
                Change::Correct{text,..}=>{
                    if text.trim().is_empty() || text.len()>1024{return Err(fault(400,"invalid_knowledge_text"));}
                    i.text=text.trim().to_string();
                    i.state=State::Known;
                    i.corrected=true;
                    i.source.clear();
                    i.quote.clear();
                    i.expires_at=None;
                }
                Change::Review{..}=>{i.state=State::Review;}
            }
            i.updated_at=now();
            i.revision+=1;
            save(tx,&i)
        })
    }
}
