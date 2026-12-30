use ant3_plugin_api::{
    error::{PResult, fault},
    identity::{id_suffix, valid_name},
};
use serde::{Deserialize, Serialize};

pub fn task_id_suffix(id: &str) -> Option<&str> {
    id_suffix(id, "task_")
}

pub fn task_reference(instructions: &str) -> Option<(&str, &str)> {
    let (id, body) = instructions
        .strip_prefix("[原任务时间线](ant3-task:")?
        .split_once(")\n\n")?;
    task_id_suffix(id)?;
    Some((id, body))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRequest {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_budget: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<BoardVerification>,
}

impl TaskRequest {
    pub fn publication(self) -> PublishInput {
        let mut publication = PublishInput {
            title: String::new(),
            instructions: self.text.trim().to_owned(),
            acceptance:
                "Complete the user's request and report the result and any unfinished items.".into(),
            verification: self.verification,
            energy_budget: self.energy_budget,
        };
        publication.title = publication.automatic_title(None);
        publication
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishInput {
    #[serde(default)]
    pub title: String,
    pub instructions: String,
    pub acceptance: String,
    /// Optional independent verification for a root task. When present, a
    /// fresh reviewer instance audits the frozen result against the acceptance
    /// criteria before the result can be auto-accepted. Humans keep final say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<BoardVerification>,
    /// Root energy pool (budget-as-energy). Defaults to ENERGY_DEFAULT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_budget: Option<i64>,
}
impl PublishInput {
    pub fn request_text(&self) -> &str {
        let instructions = self.instructions.trim();
        task_reference(instructions).map_or(instructions, |(_, request)| request.trim())
    }

    pub fn uses_automatic_title(&self) -> bool {
        // Released Mac and iOS clients submit the first 50 scalars as a placeholder,
        // and TaskRequest::publication pre-populates automatic_title(None).
        let trimmed = self.title.trim();
        let first_line = self.request_text().lines().next().unwrap_or_default();
        trimmed.is_empty()
            || self.title.chars().eq(first_line.chars().take(50))
            || trimmed == self.automatic_title(None)
    }

    pub fn automatic_title(&self, generated: Option<&str>) -> String {
        let cleaned = |text: &str| {
            text.lines()
                .map(|line| {
                    line.trim_matches(|c: char| c.is_whitespace() || "#*-「」“”\"".contains(c))
                })
                .find(|line| line.chars().any(char::is_alphanumeric))
                .unwrap_or_default()
                .trim_end_matches(['。', '！', '？', '.', '!', '?'])
                .trim_end()
                .to_owned()
        };
        if let Some(generated) = generated.map(cleaned)
            && !generated.is_empty()
            && generated.chars().count() <= 36
        {
            return generated;
        }
        let text = cleaned(self.request_text());
        let clause = text
            .split(['。', '！', '？', '；'])
            .next()
            .unwrap_or_default()
            .trim();
        if clause.is_empty() {
            return "New task".into();
        }
        if let Some((end, _)) = clause.char_indices().nth(36) {
            let short = &clause[..end];
            let short = short
                .rsplit_once(' ')
                .map(|(words, _)| words)
                .filter(|words| {
                    words.chars().count() >= 20 && clause[end..].starts_with(char::is_alphanumeric)
                })
                .unwrap_or(short);
            return format!("{}…", short.trim_end_matches([',', '，', '、', ' ']));
        }
        clause.to_owned()
    }

    pub fn validate(&self) -> PResult<()> {
        if self.title.trim().is_empty()
            || self.title.len() > crate::limits::TASK_TITLE_BYTES
            || self.instructions.trim().is_empty()
            || self.instructions.len() > crate::limits::TASK_INSTRUCTIONS_BYTES
            || self.acceptance.trim().is_empty()
            || self.acceptance.len() > crate::limits::TASK_ACCEPTANCE_BYTES
        {
            return Err(fault(400, "invalid_board_task"));
        }
        if let Some(v) = &self.verification {
            v.validate()?;
        }
        if let Some(budget) = self.energy_budget {
            crate::energy::validate_budget(budget)?;
        }
        Ok(())
    }
}

/// Operator-chosen reviewer for a root task. The acceptance text becomes the
/// single required check; the reviewer is always a fresh, independent
/// instance — never the worker that produced the result.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardVerification {
    pub preset_name: String,
    pub preset_version: String,
    #[serde(default)]
    pub max_auto_reworks: usize,
}
impl BoardVerification {
    pub fn validate(&self) -> PResult<()> {
        if !valid_name(&self.preset_name)
            || !valid_name(&self.preset_version)
            || self.max_auto_reworks > crate::limits::AUDIT_AUTO_REWORKS
        {
            return Err(fault(400, "invalid_board_verification"));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplitInput {
    pub tasks: Vec<PublishInput>,
    /// Positions of advisory contributions. Unspecified dependencies remain required.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional_tasks: Vec<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewInput {
    pub run_id: String,
    pub decision: ReviewDecision,
    pub feedback: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Accepted,
    ChangesRequested,
}
impl ReviewInput {
    pub fn validate(&self) -> PResult<()> {
        if self.run_id.is_empty()
            || self.run_id.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES
            || self.feedback.len() > crate::limits::TASK_REVIEW_FEEDBACK_BYTES
            || (self.decision == ReviewDecision::ChangesRequested
                && self.feedback.trim().is_empty())
        {
            return Err(fault(400, "invalid_board_review"));
        }
        Ok(())
    }
}
