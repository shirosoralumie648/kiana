//! 非终端环境下的资源配置文字清单。
//!
//! `kiana packages`（及旧入口 `kiana config`）在 stdout 不是终端时不能打开配置 TUI，
//! 否则屏幕控制序列会混进管道或日志。这里把解析好的资源配置渲染成纯文字清单：按作用域
//! 分段，再按资源类型列出启用状态、显示名和路径。只读，不写设置。

use kiana_core::source_info::BUILTIN_PATH_PREFIX;
use kiana_resources::package::types::{ResolvedPaths, ResolvedResource, SourceScope};
use kiana_selectors::components::config_selector::{ConfigWriteScope, ScopedResolvedPaths};

#[derive(Clone, Copy)]
enum ResourceKind {
    Extensions,
    Skills,
    Prompts,
    Themes,
}

impl ResourceKind {
    fn label(self) -> &'static str {
        match self {
            ResourceKind::Extensions => "Extensions",
            ResourceKind::Skills => "Skills",
            ResourceKind::Prompts => "Prompts",
            ResourceKind::Themes => "Themes",
        }
    }
}

fn is_separator(character: char) -> bool {
    character == '/' || (cfg!(windows) && character == '\\')
}

fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(is_separator);
    match trimmed.rsplit(is_separator).next() {
        Some(name) => name,
        None => trimmed,
    }
}

fn parent_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(is_separator);
    match trimmed.rsplit_once(is_separator) {
        Some((parent, _)) => basename(parent),
        None => ".",
    }
}

/// 与配置选择器一致的资源显示名：内置资源去掉 `builtin:` 前缀；扩展在非 `extensions`
/// 父目录下显示 `父目录/文件名`；技能文件 `SKILL.md` 显示父目录名；其余显示文件名。
fn display_name(path: &str, kind: ResourceKind, source: &str) -> String {
    if source == "builtin" {
        return path
            .strip_prefix(BUILTIN_PATH_PREFIX)
            .unwrap_or(path)
            .to_string();
    }
    let file_name = basename(path);
    let parent = parent_basename(path);
    match kind {
        ResourceKind::Extensions if parent != "extensions" => format!("{parent}/{file_name}"),
        ResourceKind::Skills if file_name == "SKILL.md" => parent.to_string(),
        _ => file_name.to_string(),
    }
}

fn append_kind(
    lines: &mut Vec<String>,
    kind: ResourceKind,
    resources: &[ResolvedResource],
    scope: Option<SourceScope>,
) -> bool {
    let filtered: Vec<&ResolvedResource> = resources
        .iter()
        .filter(|resource| scope.is_none_or(|scope| resource.metadata.scope == scope))
        .collect();
    if filtered.is_empty() {
        return false;
    }
    lines.push(format!("  {}:", kind.label()));
    for resource in filtered {
        let name = display_name(&resource.path, kind, &resource.metadata.source);
        let mark = if resource.enabled { "x" } else { " " };
        if name == resource.path {
            lines.push(format!("    [{mark}] {name}"));
        } else {
            lines.push(format!("    [{mark}] {name} ({})", resource.path));
        }
    }
    true
}

fn append_scope(
    lines: &mut Vec<String>,
    label: &str,
    paths: &ResolvedPaths,
    scope: Option<SourceScope>,
) -> bool {
    let mut body = Vec::new();
    append_kind(
        &mut body,
        ResourceKind::Extensions,
        &paths.extensions,
        scope,
    );
    append_kind(&mut body, ResourceKind::Skills, &paths.skills, scope);
    append_kind(&mut body, ResourceKind::Prompts, &paths.prompts, scope);
    append_kind(&mut body, ResourceKind::Themes, &paths.themes, scope);
    if body.is_empty() {
        return false;
    }
    lines.push(format!("{label}:"));
    lines.extend(body);
    true
}

/// 渲染纯文字资源配置清单（不含末尾换行）。
///
/// Global 作用域总会展示；Project 作用域只在项目已受信时展示，且只列出项目作用域的
/// 资源（项目视图是合并视图，直接展示会重复 Global 的内容）。没有任何资源时返回
/// `No resources found.`。
pub(crate) fn render(resolved_paths: &ScopedResolvedPaths, project_mode_available: bool) -> String {
    let mut lines = Vec::new();
    if let Some(global) = resolved_paths.get(&ConfigWriteScope::Global) {
        append_scope(&mut lines, "Global resources", global, None);
    }
    if project_mode_available && let Some(project) = resolved_paths.get(&ConfigWriteScope::Project)
    {
        append_scope(
            &mut lines,
            "Project resources",
            project,
            Some(SourceScope::Project),
        );
    }
    if lines.is_empty() {
        return "No resources found.".to_string();
    }
    lines.join("\n")
}
