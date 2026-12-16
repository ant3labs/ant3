//! Live, read-only federated recall. Both sides must allow the exact project.
//! Never send an operator query to an unrelated or unapproved member.
use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::api) struct Search {
    project: String,
    query: String,
}

fn validate(input: &Search) -> PResult<()> {
    if input.project.trim().is_empty()
        || input.project.contains('/')
        || input.project == "*"
        || input.project.len() > 128
        || input.query.trim().is_empty()
        || input.query.len() > 1024
    {
        return Err(fault(400, "invalid_workshop_query"));
    }
    Ok(())
}

fn permitted(member: &Member, project: &str) -> bool {
    member
        .projects
        .iter()
        .any(|v| v.eq_ignore_ascii_case(project))
}

fn lookup(store: &Store, input: &Search) -> PResult<Vec<Value>> {
    let project = &input.project;
    let mut found = vec![];
    for item in store.recall_knowledge(&input.query)? {
        if item["topic"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(project))
            && item["state"] == "known"
        {
            found.push(item)
        }
    }
    for item in store.recall_private(&format!("{} {}", project, input.query))? {
        if item["scope"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(project))
            && matches!(item["kind"].as_str(), Some("procedure" | "failure"))
            && item["text"].as_str().is_some_and(|s| {
                !s.contains('/') && s.to_lowercase().contains(&input.query.to_lowercase())
            })
        {
            found.push(item)
        }
    }
    Ok(found)
}

pub(super) async fn search_peer(
    State(app): State<App>,
    Extension(member): Extension<Arc<Member>>,
    Json(input): Json<Search>,
) -> PResult<Json<Vec<Value>>> {
    validate(&input)?;
    if !permitted(&member, &input.project) {
        return Err(fault(403, "workshop_project_denied"));
    }
    Ok(Json(lookup(&app.store, &input)?))
}

pub(in crate::api) async fn search(
    State(app): State<App>,
    Extension(g): Extension<Group>,
    Json(input): Json<Search>,
) -> PResult<Json<Value>> {
    validate(&input)?;
    let mut sources = vec![json!({"device":g.device,"items":lookup(&app.store,&input)?})];
    let mut calls = FuturesUnordered::new();
    for peer in &g.peers {
        if !permitted(&peer.member, &input.project) {
            continue;
        }
        let req = peer
            .request(reqwest::Method::POST, "/knowledge")
            .timeout(Duration::from_secs(6))
            .json(&input);
        calls.push(async move {
            match req.send().await {
                Ok(r) if r.status() == StatusCode::FORBIDDEN => {
                    json!({"device":peer.member.id,"state":"denied"})
                }
                Ok(r) if r.status().is_success() => match r.json::<Vec<Value>>().await {
                    Ok(items) => json!({"device":peer.member.id,"items":items}),
                    Err(_) => json!({"device":peer.member.id,"state":"invalid_response"}),
                },
                _ => json!({"device":peer.member.id,"state":"unreachable"}),
            }
        });
    }
    while let Some(items) = calls.next().await {
        sources.push(items)
    }
    Ok(Json(
        json!({"project":input.project,"sources":sources,"untrusted_content":true}),
    ))
}

// Only recalled, published facts for mutually enabled projects enter the
// short-lived cache. Never send a user's task or query during discovery.
pub(super) fn authorized(store: &Store, member: &Member) -> PResult<Vec<Value>> {
    let mut facts = vec![];
    for project in &member.projects {
        for item in store.recall_knowledge(project)? {
            if item["state"] == "known"
                && item["topic"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(project))
            {
                facts.push(json!({"topic":item["topic"],"aspect":item["aspect"],"text":item["text"],"as_of_ms":item["as_of_ms"],"state":"known"}));
                if facts.len() >= 32 {
                    return Ok(facts);
                }
            }
        }
    }
    Ok(facts)
}

pub(super) fn replace(
    tx: &Transaction<'_>,
    g: &Group,
    m: &Member,
    items: &[Value],
) -> ant3_platform::domain::PResult<()> {
    tx.execute(
        "DELETE FROM workshop_knowledge WHERE workshop=? AND peer=?",
        params![g.workshop, m.id],
    )?;
    for item in items.iter().take(32) {
        let Some(topic) = item["topic"].as_str() else {
            continue;
        };
        if item["state"] != "known"
            || !permitted(m, topic)
            || item["text"].as_str().is_none_or(str::is_empty)
            || !item["aspect"].is_string()
            || item.to_string().len() > 4096
        {
            continue;
        }
        let body = json!({"topic":topic,"aspect":item["aspect"],"text":item["text"],"as_of_ms":item["as_of_ms"],"device":m.id,"state":"known"});
        tx.execute(
            "INSERT OR REPLACE INTO workshop_knowledge VALUES(?,?,?,?,?,?)",
            params![
                g.workshop,
                m.id,
                topic,
                item["aspect"].as_str(),
                body.to_string(),
                now()
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_recall_is_scoped_and_conflicting_facts_require_review() {
        let store = Store::memory().unwrap();
        let g = Group {
            workshop: "garden".into(),
            device: "host".into(),
            peers: vec![],
        };
        let mut m = Member {
            id: "one".into(),
            name: "".into(),
            addr: "127.0.0.1:10".parse().unwrap(),
            secret: "".into(),
            projects: vec!["orchid".into()],
        };
        store.transaction(|tx|{
            tx.execute_batch("CREATE TEMP TABLE workshop_knowledge(workshop TEXT,peer TEXT,topic TEXT,aspect TEXT,body TEXT,seen INTEGER,PRIMARY KEY(workshop,peer,topic,aspect))")?;
            tx.execute_batch("CREATE TABLE workshop_membership(id INTEGER PRIMARY KEY,body TEXT)")?;
            tx.execute("INSERT INTO workshop_membership VALUES(1,?)",
                [json!({"workshop":"garden","peers":[{"id":"one","projects":["orchid"]},{"id":"two","projects":["orchid"]}]}).to_string()])?;
            let fact=|project:&str,text:&str|json!({"state":"known","topic":project,"aspect":"version","text":text});
            replace(tx,&g,&m,&[fact("orchid","one"),fact("private","secret")])?;
            m.id="two".into();
            replace(tx,&g,&m,&[fact("orchid","two")])
        }).unwrap();
        assert!(store.recall_workshop("private orchidX").unwrap().is_empty());
        let entries = store.colony_memory_entries("", 0).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| e.read_only && e.item.state == ant3_platform::colony_knowledge::State::Review));
        assert!(serde_json::to_value(&entries).unwrap()[0].get("device").is_none());
        assert_eq!(store.colony_memory_entries("ONE", 0).unwrap().len(), 1);
        assert_eq!(store.colony_memory_entries("", 1).unwrap().len(), 1);
        assert!(store.colony_memory_entries("secret", 0).unwrap().is_empty());
        let facts = store.recall_workshop("orchid").unwrap();
        assert_eq!(facts.len(), 2);
        assert!(facts.iter().all(|v| v["state"] == "review"));
        store.transaction(|tx| replace(tx, &g, &m, &[
            json!({"topic":"Orchid","aspect":"VERSION","text":"one","state":"known"})
        ])).unwrap();
        let copies = store.colony_memory_entries("", 0).unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].item.state, ant3_platform::colony_knowledge::State::Known);
        store.transaction(|tx| replace(tx, &g, &m, &[])).unwrap();
        assert_eq!(store.recall_workshop("orchid").unwrap().len(), 1);
        store.transaction(|tx|replace(tx,&g,&m,&[
            json!({"topic":"Orchid","aspect":"VERSION","text":"x".repeat(3940),"state":"known"})
        ])).unwrap();
        let conflicts=store.recall_workshop("orchid").unwrap();
        assert!(!conflicts.is_empty());
        assert!(conflicts.iter().all(|v|v["state"]=="review"));
        store.transaction(|tx|{
            tx.execute("UPDATE workshop_membership SET body=json_remove(body,'$.peers[1].projects')",[])?;
            Ok(())
        }).unwrap();
        assert_eq!(store.colony_memory_entries("", 0).unwrap().len(), 1);
        let remaining=store.recall_workshop("orchid").unwrap();
        assert_eq!(remaining.len(),1);
        assert_eq!(remaining[0]["device"],"one");
        assert_eq!(remaining[0]["state"],"known");
        store.transaction(|tx|{tx.execute("DELETE FROM workshop_membership",[])?;Ok(())}).unwrap();
        assert!(store.recall_workshop("orchid").unwrap().is_empty());
        assert!(store.colony_memory_entries("", 0).unwrap().is_empty());
    }
}
