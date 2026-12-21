use ant3::{CancellationToken, Context, Error, Result, Tool, ToolOutput, ToolSpec};
use ant3_plugin_api::Capability;
use serde_json::Value;
use std::sync::Arc;

pub(super) fn tool(capability: Capability) -> Arc<dyn Tool> {
    Arc::new(HarnessTool(capability))
}

struct HarnessTool(Capability);

#[async_trait::async_trait]
impl Tool for HarnessTool {
    fn spec(&self) -> ToolSpec {
        let spec = self.0.spec();
        ToolSpec {
            name: spec.name.clone(),
            description: spec.description.clone(),
            parameters: spec.parameters.clone(),
            mutates: spec.mutates,
        }
    }

    fn parallel_safe(&self) -> bool {
        self.0.spec().parallel_safe
    }

    async fn execute(
        &self,
        _: &Context,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let output = self.0.invoke(arguments, cancel).await.map_err(Error::new)?;
        Ok(ToolOutput {
            content: output.content,
            changed: output.changed,
        })
    }
}
