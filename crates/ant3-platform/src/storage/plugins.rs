use crate::presets::Bundle;
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde_json::{Value, json};
impl Store {
    pub fn install(&self, bundle: Bundle) -> PResult<Value> {
        bundle.validate()?;
        if crate::organization::package(&bundle.id).is_some() {
            return Err(fault(409, "plugin_kind_conflict"));
        }
        let body = serde_json::to_string(&bundle)?;
        let installed =
            self.database()
                .install_prompt_bundle(&bundle.id, &bundle.version, &body, now())?;
        Ok(json!({
            "id": installed.id,
            "version": installed.version,
            "digest": installed.digest
        }))
    }
}
