//! Content bundles for native capabilities. Files are read afresh per run;
//! scripts may be listed as resources but this module never executes them.
use crate::{CancellationToken, Context, Error, Result, Tool, ToolOutput, ToolSpec};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
const MAX_FILE: usize = 64 * 1024;
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    pub id: String,
    pub path: String,
    pub description: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub initial_tools: Vec<String>,
    #[serde(default)]
    pub related_tools: Vec<String>,
    pub resources: Vec<String>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillPolicy {
    pub roles: Vec<String>,
    pub audit_only: bool,
    pub requires_collaboration: bool,
    pub required_tools: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    /// Public tool name for the bundle’s reference reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_tool: Option<String>,
    pub name: String,
    pub version: String,
    pub description: String,
    pub tools: Vec<String>,
    #[serde(default)]
    pub initial_tools: Vec<String>,
    pub skills: Vec<String>,
    #[serde(default)]
    pub resources: Vec<Resource>,
    /// Optional per-skill overrides. Bundles without overrides keep their shared catalog.
    #[serde(default)]
    pub workflows: BTreeMap<String, Workflow>,
    /// Optional per-skill availability policy. Bundles without policies remain broadly available.
    #[serde(default)]
    pub policies: BTreeMap<String, SkillPolicy>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
}
pub struct LoadedSkill {
    pub info: SkillInfo,
    pub instructions: String,
    pub revision: String,
}
#[async_trait]
pub trait Skill: Send + Sync {
    fn info(&self) -> SkillInfo;
    /// A mutable skill can invalidate a receipt inherited from a previous run.
    fn cache_revision(&self) -> Option<&str> {
        None
    }
    fn tools(&self) -> Vec<String> {
        vec![]
    }
    fn initial_tools(&self) -> Vec<String> {
        vec![]
    }
    async fn load(&self, cancel: CancellationToken) -> Result<LoadedSkill>;
}
#[derive(Clone)]
pub struct FileBundle {
    root: PathBuf,
    embedded: Option<&'static [(&'static str, &'static str)]>,
    pub manifest: Manifest,
}
fn bounded_text(path: &Path) -> Result<String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(|_| Error::new("resource_file_unavailable"))?
        .take(MAX_FILE as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::new("resource_file_invalid"))?;
    if text.len() > MAX_FILE {
        return Err(Error::new("resource_file_limit"));
    }
    Ok(text)
}
fn relative(path: &str) -> Result<()> {
    if path.is_empty()
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(Error::new("resource_path_invalid"));
    }
    Ok(())
}
fn parse_skill(text: &str) -> Result<(SkillInfo, String)> {
    let normalized = text.replace("\r\n", "\n");
    let remainder = normalized
        .strip_prefix("---\n")
        .ok_or_else(|| Error::new("skill_frontmatter_missing"))?;
    let (header, body) = remainder
        .split_once("\n---\n")
        .ok_or_else(|| Error::new("skill_frontmatter_invalid"))?;
    let info: SkillInfo =
        serde_yaml_ng::from_str(header).map_err(|_| Error::new("skill_frontmatter_invalid"))?;
    crate::name(&info.name)?;
    if info.description.trim().is_empty() || info.description.len() > 2048 || body.trim().is_empty()
    {
        return Err(Error::new("skill_content_invalid"));
    }
    Ok((info, body.trim().into()))
}
fn validate_resource_tool(manifest: &Manifest) -> Result<()> {
    match (&manifest.resource_tool, manifest.resources.is_empty()) {
        (Some(name), false) => crate::name(name),
        (None, true) => Ok(()),
        _ => Err(Error::new("capability_manifest_invalid")),
    }
}

impl FileBundle {
    pub fn embedded(files: &'static [(&'static str, &'static str)]) -> Result<Self> {
        let text = files
            .iter()
            .find(|(path, _)| *path == "manifest.json")
            .ok_or_else(|| Error::new("capability_manifest_unavailable"))?
            .1;
        let manifest: Manifest =
            serde_json::from_str(text).map_err(|_| Error::new("capability_manifest_invalid"))?;
        crate::name(&manifest.id)?;
        validate_resource_tool(&manifest)?;
        Ok(Self {
            root: PathBuf::new(),
            embedded: Some(files),
            manifest,
        })
    }
    pub fn open(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .map_err(|_| Error::new("resource_directory_unavailable"))?;
        let manifest_path = root
            .join("manifest.json")
            .canonicalize()
            .map_err(|_| Error::new("capability_manifest_unavailable"))?;
        if !manifest_path.starts_with(&root) {
            return Err(Error::new("resource_path_invalid"));
        }
        let manifest: Manifest = serde_json::from_str(&bounded_text(&manifest_path)?)
            .map_err(|_| Error::new("capability_manifest_invalid"))?;
        crate::name(&manifest.id)?;
        validate_resource_tool(&manifest)?;
        if manifest.name.trim().is_empty()
            || manifest.name.len() > 256
            || manifest.version.is_empty()
            || manifest.version.len() > 64
            || manifest.description.len() > 4096
            || manifest.skills.len() > 16
            || manifest.resources.len() > 32
            || manifest.tools.len() > 32
        {
            return Err(Error::new("capability_manifest_invalid"));
        }
        let mut ids = BTreeSet::new();
        for resource in &manifest.resources {
            crate::name(&resource.id)?;
            relative(&resource.path)?;
            if !ids.insert(&resource.id) {
                return Err(Error::new("duplicate_resource"));
            }
        }
        for path in &manifest.skills {
            relative(path)?;
        }
        ids.clear();
        for tool in &manifest.tools {
            crate::name(tool)?;
            if !ids.insert(tool) {
                return Err(Error::new("duplicate_tool"));
            }
        }
        Ok(Self {
            root,
            embedded: None,
            manifest,
        })
    }
    pub fn directory(&self) -> &Path {
        &self.root
    }
    fn text(&self, path: &str) -> Result<String> {
        relative(path)?;
        if let Some(files) = self.embedded {
            return files
                .iter()
                .find(|(name, _)| *name == path)
                .map(|(_, text)| text.to_string())
                .ok_or_else(|| Error::new("resource_file_unavailable"));
        }
        let path = self
            .root
            .join(path)
            .canonicalize()
            .map_err(|_| Error::new("resource_file_unavailable"))?;
        if !path.starts_with(&self.root) {
            return Err(Error::new("resource_path_invalid"));
        }
        bounded_text(&path)
    }
    pub fn skills(&self) -> Result<Vec<Arc<dyn Skill>>> {
        if self.manifest.initial_tools.len() > 8
            || self
                .manifest
                .initial_tools
                .iter()
                .any(|name| !self.manifest.tools.contains(name))
        {
            return Err(Error::new("capability_manifest_invalid"));
        }
        let mut names = BTreeSet::new();
        let skills = self
            .manifest
            .skills
            .iter()
            .map(|path| {
                let (info, _) = parse_skill(&self.text(path)?)?;
                if !names.insert(info.name.clone()) {
                    return Err(Error::new("duplicate_skill"));
                }
                let mut bundle = self.clone();
                if let Some(flow) = self.manifest.workflows.get(&info.name) {
                    let manifest = &mut bundle.manifest;
                    manifest.initial_tools.clone_from(&flow.initial_tools);
                    manifest.tools.clone_from(&flow.initial_tools);
                    manifest.tools.extend_from_slice(&flow.related_tools);
                    manifest
                        .resources
                        .retain(|r| flow.resources.contains(&r.id));
                    let distinct = manifest.tools.iter().collect::<BTreeSet<_>>();
                    if manifest.initial_tools.len() > 8
                        || manifest.tools.len() > 32
                        || distinct.len() != manifest.tools.len()
                        || manifest.resources.len() != flow.resources.len()
                        || manifest.tools.iter().any(|t| crate::name(t).is_err())
                    {
                        return Err(Error::new("capability_manifest_invalid"));
                    }
                }
                bundle.manifest.workflows.clear();
                Ok(Arc::new(FileSkill {
                    bundle,
                    path: path.clone(),
                    info,
                }) as Arc<dyn Skill>)
            })
            .collect::<Result<Vec<_>>>()?;
        if self
            .manifest
            .workflows
            .keys()
            .any(|key| !names.contains(key))
        {
            return Err(Error::new("unknown_skill"));
        }
        Ok(skills)
    }
    pub fn resource(&self, id: &str) -> Result<String> {
        let item = self
            .manifest
            .resources
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Error::new("unknown_capability_resource"))?;
        self.text(&item.path)
    }
    pub fn resource_tool_name(&self) -> Option<&str> {
        self.manifest
            .resource_tool
            .as_deref()
            .filter(|_| !self.manifest.resources.is_empty())
    }
    pub fn resource_tool(&self) -> Option<Arc<dyn Tool>> {
        let name = self.resource_tool_name()?;
        Some(Arc::new(ResourceReader {
            name: name.to_owned(),
            bundle: self.clone(),
        }))
    }
}
struct FileSkill {
    bundle: FileBundle,
    path: String,
    info: SkillInfo,
}
#[async_trait]
impl Skill for FileSkill {
    fn info(&self) -> SkillInfo {
        self.info.clone()
    }
    fn tools(&self) -> Vec<String> {
        let mut tools = self.bundle.manifest.tools.clone();
        if let Some(name) = self.bundle.resource_tool_name() {
            tools.push(name.to_owned());
        }
        tools
    }
    fn initial_tools(&self) -> Vec<String> {
        let mut tools = self.bundle.manifest.initial_tools.clone();
        if let Some(name) = self.bundle.resource_tool_name() {
            tools.push(name.to_owned());
        }
        tools
    }
    async fn load(&self, cancel: CancellationToken) -> Result<LoadedSkill> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let bundle = self.bundle.clone();
        let path = self.path.clone();
        let expected = self.info.name.clone();
        tokio::task::spawn_blocking(move || {
            let text = bundle.text(&path)?;
            let (info, body) = parse_skill(&text)?;
            if info.name != expected {
                return Err(Error::new("skill_changed_during_run"));
            }
            let mut instructions = body;
            if let Some(name) = bundle.resource_tool_name() {
                instructions.push_str(&format!(
                    "\n\nReference resources (read by ID through {name} and never execute scripts):"
                ));
                for resource in &bundle.manifest.resources {
                    instructions.push_str(&format!("\n{}: {}", resource.id, resource.description));
                }
            }
            let revision = Sha256::digest(instructions.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            Ok(LoadedSkill {
                info,
                instructions,
                revision,
            })
        })
        .await
        .map_err(|_| Error::new("skill_load_failed"))?
    }
}
struct ResourceReader {
    name: String,
    bundle: FileBundle,
}
#[async_trait]
impl Tool for ResourceReader {
    fn parallel_safe(&self) -> bool {
        true
    }
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name.clone(),
            description: format!(
                "Read a reference resource declared by the {} plugin by ID",
                self.bundle.manifest.name
            ),
            parameters: json!({"type":"object","properties":{"id":{"type":"string","enum":self.bundle.manifest.resources.iter().map(|r|&r.id).collect::<Vec<_>>()}},"required":["id"],"additionalProperties":false}),
            mutates: false,
        }
    }
    async fn execute(
        &self,
        _: &Context,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            id: String,
        }
        let args: Args =
            serde_json::from_value(arguments).map_err(|_| Error::new("invalid_arguments"))?;
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let bundle = self.bundle.clone();
        let text = tokio::task::spawn_blocking(move || bundle.resource(&args.id))
            .await
            .map_err(|_| Error::new("resource_read_failed"))??;
        Ok(ToolOutput {
            content: json!({"text":text}),
            changed: false,
        })
    }
}
