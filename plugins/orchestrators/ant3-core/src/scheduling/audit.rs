use crate::{roles::AntKind, board::BoardVerification, collaboration::ReviewLevel};
use ant3_plugin_api::error::{PResult};
use serde_json::Value;

#[derive(Clone, Copy, Default)]
pub struct Reviewers {
    pub worker: bool,
    pub soldier: bool,
}
pub struct AuditPlan {
    pub policy: BoardVerification,
    pub unavailable: Option<(&'static str, &'static str)>,
}

pub fn plan(task: &Value, reviewers: Option<Reviewers>) -> PResult<Option<AuditPlan>> {
    if !task["verification"].is_null() {
        return Ok(Some(AuditPlan {
            policy: serde_json::from_value(task["verification"].clone())?,
            unavailable: None,
        }));
    }
    let Some(reviewers) = reviewers else {
        return Ok(None);
    };
    let level: ReviewLevel = serde_json::from_value(task["review_level"].clone())?;
    let kind = match level {
        ReviewLevel::L1 => return Ok(None),
        ReviewLevel::L2 => AntKind::Worker,
        ReviewLevel::L3 if !reviewers.soldier => AntKind::Worker,
        ReviewLevel::L3 | ReviewLevel::L4 => AntKind::Soldier,
    };
    let unavailable = match kind {
        AntKind::Soldier if !reviewers.soldier => {
            Some(("soldier_unavailable", "兵蚁不可用，未完成 L4 专业审计。"))
        }
        AntKind::Worker if !reviewers.worker => {
            Some(("reviewer_unavailable", "没有可用的核验者，请人工复核。"))
        }
        _ => None,
    };
    let (name, version) = kind.preset();
    Ok(Some(AuditPlan {
        policy: BoardVerification {
            preset_name: name.into(),
            preset_version: version.into(),
            max_auto_reworks: 1,
        },
        unavailable,
    }))
}
