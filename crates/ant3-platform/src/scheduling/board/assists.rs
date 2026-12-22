//! Small evidence checks can move between live peers without creating a run.
//! Ownership of side effects and acceptance remains with the original agent.
use super::*;

fn key(value: &str) -> PResult<String> {
    let k = value.trim().to_lowercase();
    if k.is_empty() || k.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES {
        return Err(fault(400, "invalid_gap_key"));
    }
    Ok(k)
}

pub(super) fn list(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Vec<Value>> {
    Ok(ant3_storage::repositories::coverage::assist_rows(tx, root, start)?
        .into_iter().map(|(key, objective, taken_by)| json!({"key":key,"objective":objective,"taken_by":taken_by})).collect())
}

pub(super) fn offer(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    gap: &str,
    title: &str,
) -> PResult<Value> {
    let gap = key(gap)?;
    let title = title.trim();
    if title.is_empty() || title.len() > ant3_core::limits::TASK_TITLE_BYTES {
        return Err(fault(400, "invalid_assist_title"));
    }
    let view = coverage::view(tx, root, start)?;
    let areas = view["areas"].as_array().unwrap();
    if areas.len() >= ant3_core::limits::BOARD_SPLIT_CHILDREN || areas.iter().any(|a| a["key"] == gap) {
        return Err(fault(409, "assist_requires_new_gap"));
    }
    ant3_storage::repositories::coverage::offer_assist(tx, root, start, &gap, title, run)?;
    let data = json!({"key":gap,"objective":title,"read_only":true});
    workshop::signal(tx, root, run, "offered", data.clone())?;
    Ok(data)
}

pub(super) fn take(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    gap: &str,
    release: bool,
) -> PResult<Value> {
    let gap = key(gap)?;
    if ant3_storage::repositories::coverage::take_assist(tx, root, start, &gap, run, release)? == 0 {
        return Err(fault(409, "assist_not_available"));
    }
    let data = json!({"key":gap,"read_only":true,"claimed":!release});
    workshop::signal(
        tx,
        root,
        run,
        if release { "released" } else { "taken" },
        data.clone(),
    )?;
    Ok(data)
}

// Only a material update tied to an existing obligation can invalidate it.
pub(super) fn revisit(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    gap: Option<&str>,
    reason: &str,
) -> PResult<Value> {
    let start = workshop::cycle(tx, root)?;
    let gap = match gap {
        Some(k) => key(k)?,
        None => {
            let own = ant3_storage::repositories::coverage::own_opportunity(tx, root, start, run)?;
            let Some(k) = own else { return Ok(Value::Null) };
            k
        }
    };
    let reason = reason.trim();
    if reason.is_empty() || reason.len() > 1024 {
        return Err(fault(400, "invalid_recheck_reason"));
    }
    let changed = ant3_storage::repositories::coverage::reopen(tx, root, start, &gap, reason)?;
    if changed == 0 {
        return Ok(json!({"reopened":false,"key":gap}));
    }
    let data = json!({"key":gap,"reopened":true,"reason":reason});
    workshop::signal(tx, root, run, "reopened", data.clone())?;
    Ok(data)
}
