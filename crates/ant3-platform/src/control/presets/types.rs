//! Execution profile definitions, parameter limits and capability bindings.
use ant3_models::Protocol;
use ant3_plugin_api::error::{PResult, fault};
use ant3_plugin_api::execution::PluginRef;
use ant3_plugin_api::identity::valid_name;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub version: String,
    pub purpose: String,
    pub objective: String,
    pub instructions: String,
    pub protocol: Protocol,
    #[serde(default)]
    pub plugin: Option<PluginRef>,
}
impl Preset {
    pub fn validate(&self) -> PResult<()> {
        if !valid_name(&self.name)
            || !valid_name(&self.version)
            || self.purpose.trim().is_empty()
            || self.objective.trim().is_empty()
            || self.instructions.trim().is_empty()
            || self.purpose.len() > crate::limits::PRESET_PURPOSE_BYTES
            || self.objective.len() > crate::limits::PRESET_OBJECTIVE_BYTES
            || self.instructions.len() > crate::limits::PRESET_INSTRUCTIONS_BYTES
        {
            return Err(fault(400, "invalid_preset"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub id: String,
    pub version: String,
    pub description: String,
    pub instructions: String,
}
impl Bundle {
    pub fn validate(&self) -> PResult<()> {
        if !valid_name(&self.id)
            || !valid_name(&self.version)
            || self.description.trim().is_empty()
            || self.description.len() > crate::limits::PROMPT_BUNDLE_DESCRIPTION_BYTES
            || self.instructions.trim().is_empty()
            || self.instructions.len() > crate::limits::PROMPT_BUNDLE_INSTRUCTIONS_BYTES
        {
            return Err(fault(400, "invalid_prompt_bundle"));
        }
        Ok(())
    }
}
