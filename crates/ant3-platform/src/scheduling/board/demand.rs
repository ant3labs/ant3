//! A blocked search leaves a decaying signal on the relevant open checks.
//! Observation never dispatches work. Peers may take a check in place or
//! explicitly recruit through the same atomic opportunity path as open.
use super::*;
use ant3_core::algorithms::traces::{TRACE_AGENT_AMOUNT, TRACE_REUSE_AMOUNT};
use std::collections::BTreeSet;

pub(crate) use ant3_core::workshop::demand::trail;
fn terms(s: &str) -> BTreeSet<String> {
    crate::colony_knowledge::tokens(s).into_iter().collect()
}

pub(crate) fn allowed(settings: &Settings) -> bool {
    ant3_core::workshop::demand::allowed(settings.collaboration,&settings.collaboration_preferences)
}

impl Store {
    pub fn research_demand(&self, run: &str) -> PResult<Vec<Value>> {
        let settings = self.settings_config()?;
        if !allowed(&settings) {
            return Ok(Vec::new());
        }
        self.board_transaction(|tx| observe(tx, run))
    }
}

fn observe(tx: &Transaction<'_>, run: &str) -> PResult<Vec<Value>> {
    let mut visible = vec![];
    let root = ant3_storage::repositories::demand::active_root_for_run(tx, run)?;
    let Some(root) = root else { return Ok(visible) };
    let settings = Settings::load(tx)?;
    if !allowed(&settings) {
        return Ok(visible);
    }
    let start = workshop::cycle(tx, &root)?;
    let goal = workshop::goal(tx, &root)?;
    if goal["can_recruit"] != true {
        return Ok(visible);
    }
    let ledger = coverage::view(tx, &root, start)?;
    if ledger["areas"].as_array().unwrap().is_empty() {
        return probe(tx, &root, start, run, &settings);
    }
    let open = ledger["areas"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| {
            a["status"] == "open"
                && !goal["opportunities"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|o| o["key"] == a["key"])
                && !goal["assists"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|o| o["key"] == a["key"] && o["taken_by"].is_string())
        })
        .collect::<Vec<_>>();
    if open.is_empty() {
        return Ok(visible);
    }
    // Consume committed observations only once, including searches before the first assessment.
    let mut cursor = 0;
    let mut blocked = 0;
    let mut progress = 0;
    let mut deltas = vec![0.; open.len()];
    let labels = open
        .iter()
        .map(|a| {
            terms(&format!(
                "{} {} {}",
                a["key"], a["objective"], a["evidence"]
            ))
        })
        .collect::<Vec<_>>();
    for (seq, query, text, obstacle) in ant3_storage::repositories::demand::observations(tx, run, start)? {
        cursor = seq;
        let amount = if obstacle {
            blocked += 1;
            TRACE_AGENT_AMOUNT
        } else if text.as_ref().is_some_and(|s| !s.trim().is_empty()) {
            progress += 1;
            -TRACE_REUSE_AMOUNT
        } else {
            continue;
        };
        let words = terms(&query.or(text).unwrap_or_default());
        let scores = labels
            .iter()
            .map(|l| l.intersection(&words).count() as f64)
            .collect::<Vec<_>>();
        let total = scores.iter().sum::<f64>();
        for (d, score) in deltas.iter_mut().zip(scores) {
            if total > 0. {
                *d += amount * score / total
            }
        }
    }
    if cursor == 0 {
        return Ok(visible);
    }
    let crowd = ant3_storage::repositories::demand::crowd_count(tx, &root)?;
    let mut signals = vec![];
    for (a, delta) in open.into_iter().zip(deltas) {
        if delta == 0. {
            continue;
        }
        let key = a["key"].as_str().unwrap();
        let id = trail(start, key);
        let before = strength(tx, &root, &id)?;
        let change = delta.max(-before);
        if change == 0. {
            continue;
        }
        crate::traces::deposit(tx, &root, &id, "blocker", change, "research", Some(run))?;
        let current = strength(tx, &root, &id)?;
        let stimulus = crate::division::stimulus(current, crowd);
        signals.push(json!({"trail":id,"strength":current,"stimulus":stimulus}));
        if current <= 0. || current < settings.traces.perception_threshold || change < 0. {
            continue;
        }
        if ant3_storage::repositories::demand::insert_assist_offer(tx, &root, start, key, run)?
        {
            workshop::signal(
                tx,
                &root,
                run,
                "offered",
                json!({"key":key,"objective":a["objective"],"read_only":true,"stimulus":stimulus}),
            )?;
            visible.push(json!({"gap_key":key,"stimulus":stimulus}));
        }
    }
    visible.sort_by(|a, b| {
        b["stimulus"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["stimulus"].as_f64().unwrap())
    });
    event(
        tx,
        "research.demand",
        run,
        json!({"cursor":cursor,"blocked":blocked,"progress":progress,"signals":signals,"offers":visible.len()}),
    )?;
    Ok(visible)
}

// A separate search direction gives the owner something to do while a peer
// investigates a blocker. Only the owner's bounded query can become an objective.
// Search result text, page bodies and raw URLs never become instructions.
fn probe(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    settings: &Settings,
) -> PResult<Vec<Value>> {
    use std::collections::BTreeMap;
    #[derive(Default)]
    struct Topic {
        words: BTreeSet<String>,
        weak: bool,
        links: BTreeSet<String>,
        receipt: i64,
    }
    // Reconstruct a bounded window so a fetch can be attributed to an earlier
    // search even across checkpoints. Use a separate cursor from explicit plans.
    let mut topics = BTreeMap::<String, Topic>::new();
    let mut reads = BTreeMap::<String, (i64, bool)>::new();
    for (seq, query, url, blocked, raw_links, has_text, tool) in
        ant3_storage::repositories::demand::probe_observations(tx, run, start)?
    {
        if tool == "platform.board.delivery" { break; }
        if tool == "web_search" && let Some(query) = query {
            let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
            if query.is_empty() || query.len() > ant3_core::limits::TASK_TITLE_BYTES { continue; }
            let topic = topics.entry(query.clone()).or_insert_with(|| Topic {
                words: terms(&query), weak: blocked, receipt: seq, ..Default::default()
            });
            let links: Vec<Option<String>> = serde_json::from_str(&raw_links.unwrap_or_else(|| "[]".into()))?;
            topic.links.extend(links.into_iter().flatten());
        } else if let Some(url) = url && (blocked || has_text == Some(true)) {
            reads.entry(url).or_insert((seq, blocked));
        }
    }
    // Compare against the user's objective before considering friction. Use
    // the last request for an elliptical follow-up with no lexical anchors.
    let goal = ant3_storage::repositories::demand::task_instructions(tx, root)?;
    let mut anchors = terms(&goal);
    let overlaps = |words: &BTreeSet<String>| topics.values().any(|t| !t.words.is_disjoint(words));
    if !overlaps(&anchors) {
        for prior in user_turn(tx, root)?.2.iter().rev() {
            anchors = terms(prior);
            if overlaps(&anchors) { break; }
        }
    }
    let relevance = |topic: &Topic| {
        let shared = topic.words.intersection(&anchors).count();
        // Normalize for verbose searches. Independent terms that occur only
        // in one direction matter more than a shared subject or site name.
        let distinctive = topic.words.intersection(&anchors)
            .filter(|w| topics.values().any(|other| !other.words.contains(*w))).count();
        (shared + distinctive) * 100 / topic.words.len().max(1)
    };
    let best = topics.values().map(relevance).max().unwrap_or_default();
    let candidate = topics
        .iter()
        .filter_map(|(query, topic)| {
            let affinity = relevance(topic);
            if affinity == 0 || affinity * 2 < best || topic.words.is_empty()
                || !topics.values().any(|other| {
                    let shared = topic.words.intersection(&other.words).count();
                    // Distinct directions need novel terms on both sides. A longer
                    // reformulation of one query alone does not create parallel work.
                    shared < topic.words.len().min(other.words.len())
                        && shared * 4 <= topic.words.len() + other.words.len()
                })
            {
                return None;
            }
            let mut receipt = topic.receipt;
            let mut obstacles = usize::from(topic.weak);
            for (seq, blocked) in topic.links.iter().filter_map(|link| reads.get(link)) {
                if !blocked {
                    return None; // an original passage became available
                }
                receipt = receipt.max(*seq);
                obstacles += 1;
            }
            (obstacles > 0).then_some((affinity, obstacles, receipt, query))
        })
        .max();
    let Some((affinity, obstacles, receipt, query)) = candidate else {
        ant3_storage::repositories::demand::delete_probe(tx, root)?;
        return Ok(vec![]);
    };
    let key = format!("probe-{}", trail(start, &query.to_lowercase()));
    let id = trail(start, &key);
    if !ant3_storage::repositories::demand::upsert_probe(tx, root, start, &key, query, run, receipt)? {
        return Ok(vec![]);
    }
    crate::traces::deposit(
        tx,
        root,
        &id,
        "blocker",
        TRACE_AGENT_AMOUNT,
        "research",
        Some(run),
    )?;
    let current = strength(tx, root, &id)?;
    let stimulus = crate::division::stimulus(current, 1);
    event(
        tx,
        "research.probe",
        run,
        json!({"trail":id,"receipt":receipt,
        "goal_affinity":affinity,"blocked":obstacles,"strength":current,"stimulus":stimulus}),
    )?;
    if current < settings.traces.perception_threshold {
        return Ok(vec![]);
    }
    Ok(vec![
        json!({"gap_key":key,"objective":query,"stimulus":stimulus,"provisional":true}),
    ])
}

fn strength(tx: &Transaction<'_>, root: &str, id: &str) -> PResult<f64> {
    Ok(crate::traces::trace_view(tx, root, id)?
        .and_then(|v| v["strength"].as_f64())
        .unwrap_or_default())
}

pub(crate) fn recruit(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    key: &str,
) -> PResult<Value> {
    let key = key.trim().to_lowercase();
    let settings = Settings::load(tx)?;
    if !allowed(&settings) {
        return Err(fault(409, "collaboration_unavailable"));
    }
    let crowd=ant3_storage::repositories::board_transitions::open_crowd(tx,root)?;
    let budget=Store::split_budget(tx,root,0)?;
    ant3_core::workshop::demand::validate_budget(&settings.collaboration_preferences,crowd,&budget,settings.energy.unknown_cost)?;
    let ledger = coverage::view(tx, root, start)?;
    let areas = ledger["areas"].as_array().unwrap();
    let area = if areas.is_empty() {
        let objective = ant3_storage::repositories::demand::probe_objective(tx, root, start, &key, run)?;
        let current = strength(tx, root, &trail(start, &key))?;
        if current <= 0. || current < settings.traces.perception_threshold {
            return Err(fault(409, "open_check_required"));
        }
        json!({"objective":objective.ok_or_else(|| fault(409, "open_check_required"))?})
    } else {
        areas
            .iter()
            .find(|a| a["key"] == key && a["status"] == "open")
            .cloned()
            .ok_or_else(|| fault(409, "open_check_required"))?
    };
    let result=workshop::open(tx,root,start,run,&key,ant3_core::workshop::demand::contribution(&area))?;
    let current = strength(tx, root, &trail(start, &key))?;
    if result["created"] == true && current > 0. {
        crate::traces::deposit(
            tx,
            root,
            result["task_id"].as_str().unwrap(),
            "blocker",
            current,
            "research",
            Some(run),
        )?;
    }
    Ok(result)
}
