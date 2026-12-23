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
    let _core = app.store.require_core_operation()?;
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
    store: &Store,
    g: &Group,
    m: &Member,
    items: &[Value],
) -> ant3_storage::error::PResult<()> {
    let mut owned = Vec::new();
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
        owned.push((
            topic.to_owned(),
            item["aspect"].as_str().unwrap_or_default().to_owned(),
            body.to_string(),
        ));
    }
    let rows = owned
        .iter()
        .map(
            |(topic, aspect, body)| ant3_storage::repositories::workshop::WorkshopKnowledgeRow {
                topic,
                aspect,
                body,
                seen: now(),
            },
        )
        .collect::<Vec<_>>();
    store.replace_workshop_knowledge(&g.workshop, &m.id, &rows)?;
    Ok(())
}
