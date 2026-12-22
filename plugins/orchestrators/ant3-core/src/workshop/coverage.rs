use crate::protocol::board::{Area, CoverageStatus};
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};

pub struct NormalizedArea<'a> {
    pub key: String,
    pub objective: &'a str,
    pub evidence: &'a str,
    pub status: &'a CoverageStatus,
}

pub fn normalize(areas: &[Area]) -> PResult<Vec<NormalizedArea<'_>>> {
    use CoverageStatus::*;
    if areas.is_empty() || areas.len() > crate::limits::BOARD_SPLIT_CHILDREN {
        return Err(fault(400, "invalid_coverage_size"));
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut normalized = Vec::with_capacity(areas.len());
    for area in areas {
        let key = area.key.trim().to_lowercase();
        let objective = area.objective.trim();
        let evidence = area.evidence.trim();
        if key.is_empty()
            || key.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES
            || !keys.insert(key.clone())
            || objective.is_empty()
            || objective.len() > crate::limits::TASK_TITLE_BYTES
            || evidence.len() > 1024
            || (area.status != Open && evidence.is_empty())
        {
            return Err(fault(400, "invalid_coverage_area"));
        }
        normalized.push(NormalizedArea {
            key,
            objective,
            evidence,
            status: &area.status,
        });
    }
    Ok(normalized)
}

pub fn summary(rows: impl IntoIterator<Item = (String, String, String, String)>) -> Value {
    let mut areas = Vec::new();
    let mut unresolved = Vec::new();
    let mut limited = 0;
    for (key, objective, status, evidence) in rows {
        match status.as_str() {
            "supported" => (),
            "limited" => limited += 1,
            _ => unresolved.push(key.clone()),
        }
        areas.push(json!({"key":key,"objective":objective,"status":status,"evidence":evidence}));
    }
    json!({"supported":areas.len()-unresolved.len()-limited,"limited":limited,"unresolved":unresolved,"areas":areas})
}

pub fn compact(view: &Value) -> Value {
    let mut result = view.clone();
    let areas = result["areas"].as_array_mut().unwrap();
    areas.sort_by_key(|a| matches!(a["status"].as_str(), Some("supported" | "limited")));
    let mut room = 4096usize;
    let total = areas.len();
    areas.retain(|a| {
        let size = a.to_string().len();
        if size > room {
            return false;
        }
        room -= size;
        true
    });
    let omitted = total - areas.len();
    result["omitted_areas"] = json!(omitted);
    result
}
