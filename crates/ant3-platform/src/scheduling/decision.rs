//! Bailian System One returns typed choices, not generated assistant text.
use ant3::{CancellationToken, LiveOutput, Model, ModelInput, ModelReply, Result};
use ant3_storage::error::{PResult, fault};
use serde_json::{Value, json};

pub struct DecisionProvider {
    transport: ant3_models::DecisionTransport,
    minimum_confidence: f64,
}
impl DecisionProvider {
    pub fn new(base: String, model: String, key: String, minimum_confidence: f64) -> PResult<Self> {
        if !minimum_confidence.is_finite() || !(0.0..=1.0).contains(&minimum_confidence) {
            return Err(fault(400, "invalid_decision_configuration"));
        }
        Ok(Self {
            transport: ant3_models::DecisionTransport::new(base, model, key)?,
            minimum_confidence,
        })
    }
}
#[async_trait::async_trait]
impl Model for DecisionProvider {
    fn metadata(&self) -> Value {
        json!({"protocol":"bailian-decision","model":self.transport.model(),"endpoint":self.transport.endpoint(),"minimum_confidence":self.minimum_confidence})
    }
    async fn complete(
        &self,
        input: ModelInput,
        _: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        let (request, presets) =
            crate::core_host::scheduling::decision::request(self.transport.model(), &input)?;
        let body = self.transport.decide(request, cancel).await?;
        crate::core_host::scheduling::decision::decode(self.minimum_confidence, body, &presets)
    }
}
