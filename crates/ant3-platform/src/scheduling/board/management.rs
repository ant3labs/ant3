//! Persistent actions available to the owner of a user-initiated root task.
use super::*;
use ant3::{
    CancellationToken, Error,
    skills::{LoadedSkill, Skill, SkillInfo},
};
use ant3_plugin_api::execution::Configuration;
use ant3_storage::repositories::user_skills as persistence;
use std::sync::Arc;

const MAX_SKILLS: usize = 32;
const BUILTINS: Option<AntKind> = Some(AntKind::Soldier);

struct UserSkill {
    info: SkillInfo,
    revision: String,
    instructions: String,
}

#[async_trait::async_trait]
impl Skill for UserSkill {
    fn info(&self) -> SkillInfo {
        self.info.clone()
    }
    fn cache_revision(&self) -> Option<&str> {
        Some(&self.revision)
    }
    async fn load(&self, cancel: CancellationToken) -> ant3::Result<LoadedSkill> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        Ok(LoadedSkill {
            info: self.info(),
            revision: self.revision.clone(),
            instructions: self.instructions.clone(),
        })
    }
}

pub(crate) fn names_tx(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    Ok(persistence::names_tx(tx)?
        .into_iter()
        .filter(|name| !reserved(name))
        .collect())
}

fn reserved(name: &str) -> bool {
    ant3_core::roles::skill_options(BUILTINS).contains(&name)
        || matches!(name, "skill_load" | "tool_load")
}

impl Store {
    pub fn user_skill_names(&self) -> PResult<Vec<String>> {
        Ok(persistence::names(self.database())?
            .into_iter()
            .filter(|name| !reserved(name))
            .collect())
    }
    pub fn user_skills(&self, config: &Configuration) -> PResult<Vec<Arc<dyn Skill>>> {
        let records = self.transaction(persistence::records)?;
        let skills = records
            .into_iter()
            .filter(|row| {
                !reserved(&row.name)
                    && config
                        .skills
                        .as_ref()
                        .is_none_or(|enabled| enabled.contains(&row.name))
            })
            .map(|row| {
                Arc::new(UserSkill {
                    info: SkillInfo {
                        name: row.name,
                        description: format!("用户技能 · {}", row.description),
                    },
                    instructions: row.instructions,
                    revision: row.revision.to_string(),
                }) as Arc<dyn Skill>
            })
            .collect();
        Ok(skills)
    }
}

fn skill_list(tx: &Transaction<'_>, name: Option<&str>) -> PResult<Value> {
    if let Some(name) = name {
        return persistence::detail(tx, name);
    }
    Ok(
        json!({"items":persistence::summaries(tx)?,"reserved":ant3_core::roles::skill_options(BUILTINS)}),
    )
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    name: String,
    description: String,
    instructions: String,
    expected_revision: i64,
}
fn save(tx: &Transaction<'_>, args: Value) -> PResult<Value> {
    let invalid = || fault(400, "invalid_user_skill");
    let Save {
        name,
        description,
        instructions,
        expected_revision,
    } = serde_json::from_value(args).map_err(|_| invalid())?;
    if name.len() > 64
        || !name.starts_with(|c: char| c.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        || reserved(&name)
        || description.trim().is_empty()
        || description.chars().count() > 160
        || description.chars().any(char::is_control)
        || instructions.trim().is_empty()
        || instructions.len() > 16384
        || expected_revision < 0
    {
        return Err(invalid());
    }
    let current = persistence::revision(tx, &name)?;
    if current != expected_revision {
        return Err(fault(409, "skill_revision_conflict"));
    }
    if current == 0 && names_tx(tx)?.len() >= MAX_SKILLS {
        return Err(fault(409, "user_skill_limit"));
    }
    let revision = current + 1;
    persistence::save(tx, &name, description.trim(), instructions.trim(), revision)?;
    let result = json!({"name":name,"revision":revision,"available_from":"next_run"});
    event(tx, "skill.saved", &name, result.clone())?;
    Ok(result)
}

fn manage(
    tx: &Transaction<'_>,
    root: &str,
    name: &str,
    mut args: Value,
    direct: bool,
) -> PResult<Value> {
    if name.starts_with("platform.schedule.") {
        ant3_storage::repositories::plugin_state::require_enabled(tx)?;
    }
    match name {
        "platform.schedule.list" => return schedules::list(tx, args["id"].as_str()),
        "platform.skill.list" => return skill_list(tx, args["name"].as_str()),
        _ => {}
    }
    let key = args
        .as_object_mut()
        .and_then(|obj| obj.remove("command_key"))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    let key = key.as_str().unwrap_or_default();
    key_valid(key)?;
    let turn = if direct {
        0
    } else {
        ant3_storage::repositories::board_transitions::current_turn(tx, root)?
    };
    let scope = format!("{name}:{root}:{turn}");
    let fingerprint = args.to_string();
    if let Some(value) = replay(tx, &scope, key, &fingerprint)? {
        return Ok(value);
    }
    let value = match name {
        "platform.schedule.change" => schedules::change(tx, args)?,
        "platform.skill.save" => save(tx, args)?,
        _ => return Err(fault(400, "unknown_tool")),
    };
    receipt(tx, &scope, key, &fingerprint, value)
}

impl Store {
    pub fn execute_automation(&self, run: &str, name: &str, args: Value) -> PResult<Value> {
        self.board_transaction(|tx| {
        if ant3_storage::repositories::direct::active_run_tx(tx, run)? {
            if matches!(name, "platform.skill.list" | "platform.skill.save") {
                return manage(tx, run, name, args, true);
            }
            return Err(fault(403, "board_claim_required"));
        }
        let scope = active_scope(tx, run)?;
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(403, "board_claim_required"))?;
        if scope["claimed_task_id"] != root
            || ant3_storage::repositories::board_transitions::was_scheduled(tx, root)?
        {
            return Err(fault(403, "user_root_required"));
        }
        manage(tx, root, name, args, false)
    })
}

}
