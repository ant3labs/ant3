//! Compile-time manifests for the built-in plugin packages.
use ant3_plugin_api::PluginManifest;
use ant3_plugin_host::ContributionRegistry;
use ant3_storage::error::{PResult, fault};
use std::sync::OnceLock;

const SOURCES: &[(&str, &str)] = &[
    (
        "ant3-harness",
        include_str!("../../../plugins/harnesses/ant3-harness/plugin.json"),
    ),
    (
        "ant3-acp",
        include_str!("../../../plugins/harnesses/ant3-acp/plugin.json"),
    ),
    (
        "ant3-mcp",
        include_str!("../../../plugins/integrations/ant3-mcp/plugin.json"),
    ),
    (
        "ant3-knowledge",
        include_str!("../../../plugins/knowledge/ant3-knowledge/plugin.json"),
    ),
    (
        "ant3-memory",
        include_str!("../../../plugins/memory/ant3-memory/plugin.json"),
    ),
    (
        "ant3-telemetry",
        include_str!("../../../plugins/observers/ant3-telemetry/plugin.json"),
    ),
    (
        "ant3-skill-research",
        include_str!("../../../plugins/skills/ant3-research/plugin.json"),
    ),
    (
        "ant3-skill-development",
        include_str!("../../../plugins/skills/ant3-development/plugin.json"),
    ),
    (
        "ant3-skill-documents",
        include_str!("../../../plugins/skills/ant3-documents/plugin.json"),
    ),
    (
        "ant3-skill-visual",
        include_str!("../../../plugins/skills/ant3-visual/plugin.json"),
    ),
    (
        "ant3-skill-openui",
        include_str!("../../../plugins/skills/ant3-openui/plugin.json"),
    ),
    (
        "ant3-skill-collaboration",
        include_str!("../../../plugins/skills/ant3-collaboration/plugin.json"),
    ),
    (
        "ant3-skill-automation",
        include_str!("../../../plugins/skills/ant3-automation/plugin.json"),
    ),
    (
        "ant3-analysis",
        include_str!("../../../plugins/tools/ant3-analysis/plugin.json"),
    ),
    (
        "ant3-automation",
        include_str!("../../../plugins/tools/ant3-automation/plugin.json"),
    ),
    (
        "ant3-skill-management",
        include_str!("../../../plugins/tools/ant3-skill-management/plugin.json"),
    ),
    (
        "ant3-snippets",
        include_str!("../../../plugins/tools/ant3-snippets/plugin.json"),
    ),
    (
        "ant3-browser",
        include_str!("../../../plugins/tools/ant3-browser/plugin.json"),
    ),
    (
        "ant3-computer-use",
        include_str!("../../../plugins/tools/ant3-computer-use/plugin.json"),
    ),
    (
        "ant3-documents",
        include_str!("../../../plugins/tools/ant3-documents/plugin.json"),
    ),
    (
        "ant3-filesystem",
        include_str!("../../../plugins/tools/ant3-filesystem/plugin.json"),
    ),
    (
        "ant3-image",
        include_str!("../../../plugins/tools/ant3-image/plugin.json"),
    ),
    (
        "ant3-media",
        include_str!("../../../plugins/tools/ant3-media/plugin.json"),
    ),
    (
        "ant3-search",
        include_str!("../../../plugins/tools/ant3-search/plugin.json"),
    ),
    (
        "ant3-shell",
        include_str!("../../../plugins/tools/ant3-shell/plugin.json"),
    ),
    (
        "ant3-workspace",
        include_str!("../../../plugins/tools/ant3-workspace/plugin.json"),
    ),
];

static REGISTRY: OnceLock<Result<ContributionRegistry, String>> = OnceLock::new();

pub fn builtin_registry() -> PResult<&'static ContributionRegistry> {
    match REGISTRY.get_or_init(|| {
        let mut registry = ContributionRegistry::default();
        for (name, source) in SOURCES {
            let manifest: PluginManifest = serde_json::from_str(source)
                .map_err(|error| format!("builtin plugin manifest {name}: {error}"))?;
            registry
                .register(manifest)
                .map_err(|error| format!("builtin plugin manifest {name}: {error}"))?;
        }
        Ok(registry)
    }) {
        Ok(registry) => Ok(registry),
        Err(error) => Err(fault(500, error)),
    }
}
