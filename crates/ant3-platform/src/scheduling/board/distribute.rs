//! Let an active root publish independent briefs. A remote member can only
//! pull its own brief. The active root is always the local contributor.
use super::*;
use std::collections::BTreeMap;

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Distribution {
    pub command_key: String,
    pub scope: String,
    pub tasks: Vec<PublishInput>,
}

struct Roster {
    workshop: String,
    device: String,
    peers: Vec<String>,
}
fn roster(tx: &Transaction<'_>, run: &str) -> PResult<Option<Roster>> {
    let exists:bool=tx.query_row("SELECT count(*)=2 FROM sqlite_master WHERE type='table' AND name IN ('workshop_membership','workshop_participation')",[],|r|r.get(0))?;
    if !exists {
        return Ok(None);
    }
    let Some(raw) = tx
        .query_row("SELECT body FROM workshop_membership WHERE id=1", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(None);
    };
    let config: Value = serde_json::from_str(&raw)?;
    let Some(scope) = super::scope(tx, run, false)? else {
        return Ok(None);
    };
    let root = scope["root_id"].as_str().unwrap_or_default();
    if scope["task_id"] != root
        || tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_participation WHERE task=?)",
            [root],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(None);
    }
    let peers: Vec<_> = config["peers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect();
    if peers.is_empty() {
        return Ok(None);
    }
    Ok(Some(Roster {
        workshop: config["workshop"].as_str().unwrap_or_default().to_owned(),
        device: config["device"].as_str().unwrap_or_default().to_owned(),
        peers,
    }))
}

impl Store {
    pub(super) fn distribution_capacity(&self, run: &str) -> usize {
        self.transaction(|tx| Ok(roster(tx, run)?.map_or(0, |r| r.peers.len())))
            .unwrap_or(0)
    }
    pub fn distribute_board_task(&self, run: &str, plan: &Distribution) -> PResult<Value> {
        key_valid(&plan.command_key)?;
        for task in &plan.tasks {
            task.validate()?;
        }
        let identical = plan.scope == "each";
        if (identical && plan.tasks.len() != 1)
            || (!identical && plan.scope != "divide")
            || plan.tasks.is_empty()
        {
            return Err(fault(400, "invalid_board_split"));
        }
        self.board_transaction(|tx|{
            let s=active_scope(tx,run)?;
            let root=s["root_id"].as_str().unwrap_or_default();
            if s["claimed_task_id"]!=root || task(tx,root)?["collaboration"]==false {return Err(fault(403,"board_claim_required"));}
            let scope=format!("distribute:{root}");
            let fingerprint=serde_json::to_string(plan)?;
            if let Some(previous)=replay(tx,&scope,&plan.command_key,&fingerprint)?{return Ok(previous)}
            let Some(Roster{workshop,device,mut peers})=roster(tx,run)? else{return Err(fault(409,"workshop_unavailable"))};
            if peers.len()<plan.tasks.len() {return Err(fault(409,"workshop_capacity"));}
            peers.sort();
            if !identical {peers.truncate(plan.tasks.len());}
            let mut assignments=BTreeMap::new();
            for (idx,peer) in peers.iter().enumerate(){
                assignments.insert(peer.clone(),&plan.tasks[if identical{0}else{idx}]);
            }
            let mut members=peers;
            members.push(device.clone());
            let expires=now()+86_400_000;
            tx.execute("INSERT INTO workshop_participation(workshop,root,task,device,members,input,expires) VALUES(?,?,?,?,?,?,?)",
                params![workshop,root,root,device,serde_json::to_string(&members)?,json!({"assignments":assignments}).to_string(),expires])?;
            let result=json!({"root":root,"participants":members,"local_owner":device,"offers":assignments.len(),"expires":expires});
            event(tx,"workshop.distributed",root,result.clone())?;
            receipt(tx,&scope,&plan.command_key,&fingerprint,result)
        })
    }
}
