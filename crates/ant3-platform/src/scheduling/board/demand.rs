//! A blocked search leaves a decaying signal on the relevant open checks.
//! Observation never dispatches work. Peers may take a check in place or
//! explicitly recruit through the same atomic opportunity path as open.
use super::*;
use crate::core_host::algorithms::traces::{
    TRACE_AGENT_AMOUNT, TRACE_REUSE_AMOUNT, effective_strength_with, penalize, reinforce_with,
};
use std::collections::BTreeSet;

pub(crate) use crate::core_host::workshop::demand::trail;
fn terms(s: &str) -> BTreeSet<String> {
    crate::colony_knowledge::tokens(s).into_iter().collect()
}

pub(crate) fn allowed(settings: &Settings) -> bool {
    crate::core_host::workshop::demand::allowed(
        settings.collaboration,
        &settings.collaboration_preferences,
    )
}

impl Store {
    pub fn research_demand(&self, run: &str) -> PResult<Vec<Value>> {
        let settings = self.settings_config()?;
        if !allowed(&settings) {
            return Ok(Vec::new());
        }
        observe(self, run, &settings)
    }
}

fn observe(store: &Store, run: &str, settings: &Settings) -> PResult<Vec<Value>> {
    let mut visible = vec![];
    let root = store.database().demand_active_root(run)?;
    let Some(root) = root else { return Ok(visible) };
    let start = store.database().workshop_cycle(&root)?;
    let goal = store.database().workshop_goal(&root)?;
    if goal["can_recruit"] != true {
        return Ok(visible);
    }
    let ledger = crate::core_host::workshop::coverage::summary(
        store.database().coverage_rows(&root, start)?,
    );
    if ledger["areas"].as_array().unwrap().is_empty() {
        return probe(store, &root, start, run, settings);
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
    for (seq, query, text, obstacle) in store.database().demand_observations(run, start)? {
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
    let crowd = store.database().demand_crowd_count(&root)?;
    let mut signals = vec![];
    let mut traces = vec![];
    let mut offers = vec![];
    for (a, delta) in open.into_iter().zip(deltas) {
        if delta == 0. {
            continue;
        }
        let key = a["key"].as_str().unwrap();
        let id = trail(start, key);
        let before = strength(store, &root, &id)?;
        let change = delta.max(-before);
        if change == 0. {
            continue;
        }
        let current = strength_after(store, settings, &root, &id, change)?;
        traces.push(ant3_storage::repositories::demand::DemandTraceWrite {
            root: root.clone(),
            key: id.clone(),
            kind: "blocker".into(),
            amount: change,
            strength: current,
            reason: "research".into(),
            source_run: Some(run.to_owned()),
        });
        let stimulus = crate::division::stimulus(current, crowd);
        signals.push(json!({"trail":id,"strength":current,"stimulus":stimulus}));
        if current <= 0. || current < settings.traces.perception_threshold || change < 0. {
            continue;
        }
        if current > 0. && current >= settings.traces.perception_threshold && change >= 0. {
            let signal = json!({
                "key":key,
                "objective":a["objective"],
                "read_only":true,
                "stimulus":stimulus
            });
            offers.push(ant3_storage::repositories::demand::DemandAssistOffer {
                cycle: start,
                key: key.to_owned(),
                run: run.to_owned(),
                signal,
            });
            visible.push(json!({"gap_key":key,"objective":a["objective"],"stimulus":stimulus}));
        }
    }
    visible.sort_by(|a, b| {
        b["stimulus"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["stimulus"].as_f64().unwrap())
    });
    let result = store.database().apply_demand_sweep(
        ant3_storage::repositories::demand::DemandSweepCommand {
            root: root.clone(),
            run: run.to_owned(),
            traces,
            offers,
            probe: None,
            event_kind: "research.demand".into(),
            event_body: json!({"cursor":cursor,"blocked":blocked,"progress":progress,"signals":signals,"offers":visible.len()}),
            at: now(),
        },
    )?;
    visible.retain(|item| {
        item["gap_key"]
            .as_str()
            .is_some_and(|key| result.offered_keys.iter().any(|offered| offered == key))
    });
    Ok(visible)
}

// A separate search direction gives the owner something to do while a peer
// investigates a blocker. Only the owner's bounded query can become an objective.
// Search result text, page bodies and raw URLs never become instructions.
fn probe(
    store: &Store,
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
        store.database().demand_probe_observations(run, start)?
    {
        if tool == "ant3.delivery.submit" {
            break;
        }
        if tool == "web.search"
            && let Some(query) = query
        {
            let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
            if query.is_empty() || query.len() > crate::core_host::limits::TASK_TITLE_BYTES {
                continue;
            }
            let topic = topics.entry(query.clone()).or_insert_with(|| Topic {
                words: terms(&query),
                weak: blocked,
                receipt: seq,
                ..Default::default()
            });
            let links: Vec<Option<String>> =
                serde_json::from_str(&raw_links.unwrap_or_else(|| "[]".into()))?;
            topic.links.extend(links.into_iter().flatten());
        } else if let Some(url) = url
            && (blocked || has_text == Some(true))
        {
            reads.entry(url).or_insert((seq, blocked));
        }
    }
    // Compare against the user's objective before considering friction. Use
    // the last request for an elliptical follow-up with no lexical anchors.
    let goal = store.database().demand_task_instructions(root)?;
    let mut anchors = terms(&goal);
    let overlaps = |words: &BTreeSet<String>| topics.values().any(|t| !t.words.is_disjoint(words));
    if !overlaps(&anchors) {
        for prior in store
            .database()
            .conversation_user_turn(root)?
            .2
            .iter()
            .rev()
        {
            anchors = terms(prior);
            if overlaps(&anchors) {
                break;
            }
        }
    }
    let relevance = |topic: &Topic| {
        let shared = topic.words.intersection(&anchors).count();
        // Normalize for verbose searches. Independent terms that occur only
        // in one direction matter more than a shared subject or site name.
        let distinctive = topic
            .words
            .intersection(&anchors)
            .filter(|w| topics.values().any(|other| !other.words.contains(*w)))
            .count();
        (shared + distinctive) * 100 / topic.words.len().max(1)
    };
    let best = topics.values().map(relevance).max().unwrap_or_default();
    let candidate = topics
        .iter()
        .filter_map(|(query, topic)| {
            let affinity = relevance(topic);
            if affinity == 0
                || affinity * 2 < best
                || topic.words.is_empty()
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
        store.database().demand_delete_probe(root)?;
        return Ok(vec![]);
    };
    let key = format!("probe-{}", trail(start, &query.to_lowercase()));
    let id = trail(start, &key);
    let current = strength_after(store, settings, root, &id, TRACE_AGENT_AMOUNT)?;
    let stimulus = crate::division::stimulus(current, 1);
    let result = store.database().apply_demand_sweep(
        ant3_storage::repositories::demand::DemandSweepCommand {
            root: root.to_owned(),
            run: run.to_owned(),
            traces: vec![ant3_storage::repositories::demand::DemandTraceWrite {
                root: root.to_owned(),
                key: id.clone(),
                kind: "blocker".into(),
                amount: TRACE_AGENT_AMOUNT,
                strength: current,
                reason: "research".into(),
                source_run: Some(run.to_owned()),
            }],
            offers: vec![],
            probe: Some(ant3_storage::repositories::demand::DemandProbePublication {
                cycle: start,
                key: key.clone(),
                objective: query.clone(),
                run: run.to_owned(),
                receipt,
            }),
            event_kind: "research.probe".into(),
            event_body: json!({"trail":id,"receipt":receipt,
            "goal_affinity":affinity,"blocked":obstacles,"strength":current,"stimulus":stimulus}),
            at: now(),
        },
    )?;
    if !result.probe_published {
        return Ok(vec![]);
    }
    if current < settings.traces.perception_threshold {
        return Ok(vec![]);
    }
    Ok(vec![
        json!({"proposal_key":key,"objective":query,"stimulus":stimulus}),
    ])
}

fn strength(store: &Store, root: &str, id: &str) -> PResult<f64> {
    let half_life = store.settings_config()?.traces.half_life_ms();
    Ok(store
        .database()
        .trace_view(root, id)?
        .map(|(_, value, _, _, updated_at)| {
            effective_strength_with(value, updated_at, now(), half_life)
        })
        .unwrap_or_default())
}

fn strength_after(
    store: &Store,
    settings: &Settings,
    root: &str,
    key: &str,
    amount: f64,
) -> PResult<f64> {
    let existing = store.database().trace_view(root, key)?;
    let at = now();
    let base = existing
        .map(|(_, value, _, _, updated_at)| {
            effective_strength_with(value, updated_at, at, settings.traces.half_life_ms())
        })
        .unwrap_or_default();
    let strength = if amount < 0.0 {
        penalize(base, -amount)
    } else {
        reinforce_with(base, amount, settings.traces.max_strength)
    };
    Ok(strength)
}
