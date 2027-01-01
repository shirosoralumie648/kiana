//! Host projection shared by interactive sessions and opt-in RPC get_state.
//! Identity is the resolved path. A duplicate skill name must never change
//! the filters of a different package or a different project.
use crate::agent_session::AgentSession;
use kiana_core::{redact::redact, source_info::SourceScope};
pub use kiana_extensions::builtins::mcp::index::panel::{
    Action, Panel, RedirectRequest, ServerRow, Snapshot,
};
use kiana_resources::package::{
    DefaultPackageManager, InstallOptions, PackageManager, PackageManagerOptions, ResolvedResource,
};
use kiana_resources::skills::{
    SkillFrontmatter, SkillMetadata, SkillSupportContext, analyze_skill_frontmatter,
    skill_hooks_approval,
};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillRow {
    pub name: String,
    pub description: String,
    pub path: String,
    pub scope: SourceScope,
    pub source: String,
    pub enabled: bool,
    pub loaded: bool,
    pub editable: bool,
    /// 不会生效或无法执行的写法（供面板标明，执行前也会提示）。
    pub unsupported: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSnapshot {
    pub mcp: Snapshot,
    pub untrusted_project_mcp: bool,
    pub skills: Vec<SkillRow>,
    pub skill_errors: Vec<String>,
}

pub fn mcp_panel(session: &AgentSession) -> Option<Panel> {
    Panel::for_command(&session.extension_runner().get_command("mcp")?.handler)
}

pub fn mcp_status(session: &AgentSession) -> Snapshot {
    mcp_panel(session).map(|p| p.snapshot()).unwrap_or_default()
}

fn display_name(path: &str) -> String {
    let file = Path::new(path);
    let entry = if file.file_name().is_some_and(|n| n == "SKILL.md") {
        file.parent().unwrap_or(file)
    } else {
        file
    };
    entry
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn editable(session: &AgentSession) -> bool {
    let policy = session.settings_manager().load_policy();
    !policy.read_only && !policy.skip_user_project_local
}

fn label(text: &str) -> String {
    // Do not project credentials embedded in git/HTTP package sources.
    let text = text.split(['?', '#']).next().unwrap_or_default();
    let text = text
        .rsplit_once('@')
        .filter(|(head, _)| {
            head.split_once("://")
                .is_some_and(|(_, authority)| !authority.contains('/'))
        })
        .map_or(text, |(_, tail)| tail);
    redact(text, &[])
}

/// `/skills` 面板支持检查所需的会话上下文。
struct SupportInputs {
    models: Vec<String>,
    agents: Vec<String>,
    approved_hashes: Vec<String>,
}

fn support_inputs(session: &AgentSession) -> SupportInputs {
    let mut models: Vec<String> = Vec::new();
    for model in session.model_runtime().get_models(None) {
        for candidate in [
            model.id.clone(),
            format!("{}/{}", model.provider, model.id),
            model.name.clone(),
        ] {
            if !candidate.is_empty() && !models.contains(&candidate) {
                models.push(candidate);
            }
        }
    }
    let agents = crate::agent_definition::AgentDefinitionLoader::with_configured_roots(
        Path::new(&session.session_cwd()),
        &session.settings_manager().agent_dir(),
        session.settings_manager().is_project_trusted(),
    )
    .with_cli_definitions(session.cli_agent_definitions())
    .load()
    .definitions
    .into_iter()
    .map(|definition| definition.name)
    .collect();
    let resolved = session.settings_manager().resolved();
    let approved_hashes = resolved.value()["hookTrust"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    SupportInputs {
        models,
        agents,
        approved_hashes,
    }
}

/// 读取技能文件并列出不会生效或无法执行的写法；读不到或解析失败时返回空。
fn unsupported_for(path: &str, inputs: &SupportInputs) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let raw = String::from_utf8_lossy(&bytes);
    let Ok(parsed) = kiana_core::frontmatter::parse_frontmatter(&raw) else {
        return Vec::new();
    };
    let frontmatter = SkillFrontmatter::from_map(&parsed.frontmatter);
    let metadata = SkillMetadata::from_frontmatter(&frontmatter);
    let approved: Vec<&str> = inputs.approved_hashes.iter().map(String::as_str).collect();
    let context = SkillSupportContext {
        available_models: Some(&inputs.models),
        available_agents: Some(&inputs.agents),
        hooks_approved: skill_hooks_approval(metadata.hooks.as_ref(), &approved),
    };
    let report = analyze_skill_frontmatter(&frontmatter, &context);
    let mut lines = report.issue_lines();
    for field in &report.ignored_fields {
        lines.push(format!("未知字段 `{field}` 会被忽略，不会生效"));
    }
    lines
}

pub fn inventory(session: &AgentSession) -> ResourceSnapshot {
    let loader = session.resource_loader();
    let mut resources = loader.skill_inventory();
    let loaded = loader.get_skills();
    let writable = editable(session);
    let support = support_inputs(session);
    let mut skills = Vec::new();
    for item in loaded.skills {
        let bound = resources
            .iter()
            .position(|r| r.enabled && (r.path == item.file_path || r.path == item.base_dir))
            .map(|i| resources.remove(i));
        let scope = bound
            .as_ref()
            .map_or(item.source_info.scope, |r| r.metadata.scope);
        let unsupported = unsupported_for(&item.file_path, &support);
        skills.push(SkillRow {
            name: item.name,
            description: item.description,
            source: label(
                bound
                    .as_ref()
                    .map_or(&item.source_info.source, |r| &r.metadata.source),
            ),
            scope,
            enabled: true,
            loaded: true,
            editable: writable && bound.is_some() && scope != SourceScope::Temporary,
            unsupported,
            path: bound.map_or(item.file_path, |r| r.path),
        });
    }
    for ResolvedResource {
        path,
        enabled,
        metadata,
    } in resources
    {
        let unsupported = unsupported_for(&path, &support);
        skills.push(SkillRow {
            name: display_name(&path),
            path,
            enabled,
            loaded: false,
            source: label(&metadata.source),
            scope: metadata.scope,
            editable: writable && metadata.scope != SourceScope::Temporary,
            description: String::new(),
            unsupported,
        });
    }
    ResourceSnapshot {
        mcp: mcp_status(session),
        // Do not read or parse an untrusted manifest to populate a status row.
        untrusted_project_mcp: !session.settings_manager().is_project_trusted()
            && Path::new(&session.session_cwd())
                .join(kiana_core::config::CONFIG_DIR_NAME)
                .join("mcp.json")
                .symlink_metadata()
                .is_ok(),
        skills,
        skill_errors: loaded
            .diagnostics
            .into_iter()
            .map(|d| {
                redact(
                    &format!("{} {}", d.path.as_deref().unwrap_or_default(), d.message),
                    &[],
                )
            })
            .collect(),
    }
}

pub fn can_edit(session: &AgentSession) -> Result<(), String> {
    if !editable(session) {
        return Err("当前配置只读，无法保存资源。".into());
    }
    if session.is_streaming() {
        return Err("请等待当前任务结束。".into());
    }
    session
        .settings_manager()
        .check_user_settings_loaded()
        .map_err(|e| e.to_string())
}

pub async fn toggle_skill(session: &AgentSession, row: &SkillRow) -> Result<(), String> {
    can_edit(session)?;
    if !row.editable {
        return Err("此技能由扩展或启动参数提供，只能查看。".into());
    }
    let item = session
        .resource_loader()
        .skill_inventory()
        .into_iter()
        .find(|r| {
            r.path == row.path
                && r.enabled == row.enabled
                && r.metadata.scope == row.scope
                && label(&r.metadata.source) == row.source
        })
        .ok_or("技能来源已变化，请重新打开面板。")?;
    let manager = session.settings_manager();
    kiana_resources::loader::set_skill_enabled(
        &manager,
        &session.session_cwd(),
        &item,
        !item.enabled,
    )?;
    manager.flush().await;
    if let Some(e) = manager.drain_errors().first() {
        return Err(e.to_string());
    }
    if row.loaded {
        session.deactivate_skill(&row.name);
    }
    session.refresh_skills().await?;
    if !session
        .resource_loader()
        .skill_inventory()
        .iter()
        .any(|r| r.path == row.path && r.enabled != row.enabled)
    {
        return Err("开关未生效，请检查设置中的筛选规则。".into());
    }
    Ok(())
}

pub async fn install(session: &AgentSession, source: &str) -> Result<(), String> {
    can_edit(session)?;
    let manager = session.settings_manager();
    let pm = DefaultPackageManager::new(PackageManagerOptions {
        cwd: session.session_cwd(),
        agent_dir: manager.agent_dir().display().to_string(),
        settings_manager: manager,
        builtin_extensions: vec![],
    });
    pm.install_and_persist(source, InstallOptions { local: false })
        .await
        .map_err(|e| redact(e.message(), &[]))?;
    session.refresh_skills().await
}
