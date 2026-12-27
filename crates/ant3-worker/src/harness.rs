use super::*;
use ant3::skills::FileBundle;
use ant3_plugin_api::{execution::Configuration, harness::HarnessSessionStore};
use async_trait::async_trait;
use std::{collections::BTreeSet, sync::Arc};

pub(super) const SKILL_VERSION: &str = "1.3.1";

struct PluginSessionStore(Arc<dyn ant3::session::SessionStore>);

#[async_trait]
impl HarnessSessionStore for PluginSessionStore {
    async fn load(&self, id: &str) -> ant3_plugin_api::Result<serde_json::Value> {
        serde_json::to_value(self.0.load(id).await.map_err(|error| error.code)?)
            .map_err(|_| "session_storage".into())
    }

    async fn save(
        &self,
        id: &str,
        expected_revision: u64,
        session: &serde_json::Value,
    ) -> ant3_plugin_api::Result<()> {
        let session =
            serde_json::from_value(session.clone()).map_err(|_| "session_storage".to_owned())?;
        self.0
            .save(id, expected_revision, &session)
            .await
            .map_err(|error| error.code)
    }

    async fn peer_context(
        &self,
        history: &[serde_json::Value],
    ) -> ant3_plugin_api::Result<Option<serde_json::Value>> {
        let history: Vec<ant3::Turn> =
            serde_json::from_value(serde_json::Value::Array(history.to_vec()))
                .map_err(|_| "session_storage".to_owned())?;
        self.0
            .peer_context(&history)
            .await
            .map_err(|error| error.code)
    }

    async fn operator_input(&self) -> ant3_plugin_api::Result<serde_json::Value> {
        serde_json::to_value(self.0.operator_input().await.map_err(|error| error.code)?)
            .map_err(|_| "session_storage".into())
    }

    async fn save_with_input(
        &self,
        id: &str,
        expected_revision: u64,
        session: &serde_json::Value,
        cursor: i64,
        closed: bool,
    ) -> ant3_plugin_api::Result<bool> {
        let session =
            serde_json::from_value(session.clone()).map_err(|_| "session_storage".to_owned())?;
        self.0
            .save_with_input(id, expected_revision, &session, cursor, closed)
            .await
            .map_err(|error| error.code)
    }
}

pub(super) fn plugin_session_store(
    store: Arc<dyn ant3::session::SessionStore>,
) -> Arc<dyn HarnessSessionStore> {
    Arc::new(PluginSessionStore(store))
}

pub(super) fn native_report(
    report: ant3_plugin_api::harness::HarnessReport,
) -> ant3::Result<ant3::Report> {
    serde_json::from_value(
        serde_json::to_value(report)
            .map_err(|_| ant3::Error::new("harness_report_serialization"))?,
    )
    .map_err(|_| ant3::Error::new("harness_report_serialization"))
}

fn role_name(kind: Option<AntKind>) -> Option<&'static str> {
    match kind {
        Some(AntKind::Queen) => Some("queen"),
        Some(AntKind::Worker) => Some("worker"),
        Some(AntKind::Soldier) => Some("soldier"),
        None => None,
    }
}

type BundleLoader = fn() -> Result<FileBundle>;

fn skill_bundles() -> Result<Vec<(&'static str, FileBundle)>> {
    let bundles: [(&'static str, BundleLoader); 6] = [
        ("ant3-skill-research", ant3_skill_research::bundle),
        ("ant3-skill-development", ant3_skill_development::bundle),
        ("ant3-skill-documents", ant3_skill_documents::bundle),
        ("ant3-skill-visual", ant3_skill_visual::bundle),
        ("ant3-skill-collaboration", ant3_skill_collaboration::bundle),
        ("ant3-skill-automation", ant3_skill_automation::bundle),
    ];
    bundles
        .into_iter()
        .map(|(id, load)| load().map(|bundle| (id, bundle)))
        .collect()
}

pub(super) fn register(
    registry: &mut Registry,
    configuration: &Configuration,
    kind: Option<AntKind>,
    collaboration: bool,
    audit: bool,
    plugins: &std::collections::BTreeMap<String, bool>,
) -> Result<Vec<String>> {
    let available_tools = registry.tool_names();
    let mut resource_tools = Vec::new();
    for (plugin_id, mut bundle) in skill_bundles()? {
        if plugins.get(plugin_id).is_some_and(|enabled| !enabled) {
            continue;
        }
        for skill in bundle.skills()? {
            let name = skill.info().name;
            let policy = bundle
                .manifest
                .policies
                .get(&name)
                .cloned()
                .unwrap_or_default();
            let role_allowed = role_name(kind).is_none_or(|role| {
                policy.roles.is_empty() || policy.roles.iter().any(|item| item == role)
            });
            if (audit != policy.audit_only)
                || !role_allowed
                || (policy.requires_collaboration && !collaboration)
                || policy.required_tools.iter().any(|required| {
                    !available_tools
                        .iter()
                        .any(|available| available == required)
                })
                || configuration
                    .skills
                    .as_ref()
                    .is_some_and(|enabled| !enabled.contains(&name))
            {
                continue;
            }
            registry.skill(skill)?;
        }
        let enabled = registry.skill_names();
        let resource_ids: BTreeSet<_> = bundle
            .manifest
            .workflows
            .iter()
            .filter(|(name, _)| enabled.iter().any(|enabled_name| enabled_name == *name))
            .flat_map(|(_, workflow)| workflow.resources.iter().cloned())
            .collect();
        bundle
            .manifest
            .resources
            .retain(|resource| resource_ids.contains(&resource.id));
        if let Some(tool) = bundle.resource_tool() {
            let name = tool.spec().name;
            registry.tool(tool)?;
            resource_tools.push(name);
        }
    }
    Ok(resource_tools)
}

pub(super) fn guidance(phase: &str, solo: bool, publish: bool) -> String {
    let stage = crate::orchestration::protocol::execution::stage_guidance(phase);
    let mut prompt = format!(
        "\n\nAnt³ execution phase: {phase}. {stage} {}",
        super::prompts::WORKER_BASE.text,
    );
    if solo {
        prompt.push(' ');
        prompt.push_str(super::prompts::WORK_INDEPENDENT.text);
    }
    if crate::orchestration::protocol::execution::is_work_phase(phase) {
        prompt.push(' ');
        prompt.push_str(super::prompts::WORK_PHASE.text);
        prompt.push(' ');
        prompt.push_str(super::prompts::LOCAL_CHANGE_DELIVERY.text);
        if publish {
            prompt.push(' ');
            prompt.push_str(super::prompts::PUBLISH_DELIVERY.text);
        } else {
            prompt.push(' ');
            prompt.push_str(super::prompts::INLINE_DELIVERY.text);
        }
    }
    prompt
}
