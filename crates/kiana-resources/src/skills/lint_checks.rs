//! 技能目录体检的扫描与单项检查（[`lint`](super::lint) 的内部实现）。

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use kiana_core::frontmatter::parse_frontmatter;

use super::frontmatter::SkillFrontmatter;
use super::lint::{SkillLintIssue, SkillLintIssueKind, SkillLintOptions};
use super::support::{SkillSupportContext, analyze_skill_frontmatter};

const JUNK_DIRS: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    "node_modules",
    "target",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".cache",
    ".venv",
    "venv",
    "dist",
    "build",
    "coverage",
];

const JUNK_FILES: &[&str] = &[".ds_store", "thumbs.db"];

const JUNK_EXTENSIONS: &[&str] = &["pyc", "pyo", "class", "o", "obj", "swp", "swo"];

const REFERENCE_DIRS: &[&str] = &[
    "reference",
    "references",
    "ref",
    "refs",
    "docs",
    "doc",
    "guide",
    "guides",
];

const REFERENCE_EXTENSIONS: &[&str] = &["md", "txt", "rst"];

pub(super) fn is_junk_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    JUNK_DIRS.contains(&lower.as_str())
}

fn is_junk_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if JUNK_FILES.contains(&lower.as_str()) {
        return true;
    }
    if lower.ends_with('~') {
        return true;
    }
    match lower.rsplit_once('.') {
        Some((_, ext)) => JUNK_EXTENSIONS.contains(&ext),
        None => false,
    }
}

fn relative_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct SkillScan {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    junk: Vec<(PathBuf, bool)>,
}

fn scan_skill_dir(root: &Path) -> SkillScan {
    let mut scan = SkillScan {
        files: Vec::new(),
        dirs: Vec::new(),
        junk: Vec::new(),
    };
    walk_skill_dir(root, Path::new(""), &mut scan);
    scan
}

fn walk_skill_dir(root: &Path, relative: &Path, scan: &mut SkillScan) {
    let dir = root.join(relative);
    let Ok(read_dir) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut children: Vec<_> = read_dir.filter_map(Result::ok).collect();
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let child_relative = relative.join(name.as_ref());
        if file_type.is_dir() {
            if is_junk_dir(&name) {
                scan.junk.push((child_relative, true));
                continue;
            }
            scan.dirs.push(child_relative.clone());
            walk_skill_dir(root, &child_relative, scan);
        } else if file_type.is_file() {
            if is_junk_file(&name) {
                scan.junk.push((child_relative, false));
                continue;
            }
            scan.files.push(child_relative);
        }
    }
}

fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn markdown_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn skill_name_from(root: &Path, skill_md: &str) -> String {
    if let Ok(parsed) = parse_frontmatter(skill_md)
        && let Some(name) = parsed
            .frontmatter
            .get("name")
            .and_then(|value| value.as_str())
    {
        let name = name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "skill".to_string())
}

fn is_external_or_anchor(target: &str) -> bool {
    let target = target.trim();
    target.is_empty()
        || target.starts_with('#')
        || target.starts_with('/')
        || target.contains("://")
        || target.starts_with("mailto:")
        || target.starts_with("tel:")
        || target.starts_with("data:")
}

fn clean_link_target(target: &str) -> Option<&str> {
    if is_external_or_anchor(target) {
        return None;
    }
    let without_fragment = target.split(['#', '?']).next().unwrap_or_default().trim();
    if without_fragment.is_empty() {
        return None;
    }
    Some(without_fragment)
}

fn extract_link_targets(text: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut cursor = 0usize;
    while let Some(position) = text[cursor..].find("](") {
        let start = cursor + position + 2;
        let rest = &text[start..];
        let trimmed = rest.trim_start();
        let offset = start + (rest.len() - trimmed.len());
        if let Some(after_angle) = trimmed.strip_prefix('<')
            && let Some(end) = after_angle.find('>')
        {
            let target = &after_angle[..end];
            if !target.is_empty() {
                targets.push(target.to_string());
            }
            cursor = offset + 1 + end + 1;
            continue;
        }
        if trimmed.is_empty() {
            break;
        }
        let end = trimmed
            .find(|c: char| c == ')' || c.is_whitespace())
            .unwrap_or(trimmed.len());
        let target = &trimmed[..end];
        if !target.is_empty() {
            targets.push(target.to_string());
        }
        cursor = offset + end.max(1);
    }
    for line in text.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix('[') else {
            continue;
        };
        let Some(close) = rest.find("]:") else {
            continue;
        };
        let after = rest[close + 2..].trim();
        let target = if let Some(after_angle) = after.strip_prefix('<') {
            after_angle.split('>').next().unwrap_or_default()
        } else {
            after.split_whitespace().next().unwrap_or_default()
        };
        if !target.is_empty() {
            targets.push(target.to_string());
        }
    }
    targets
}

/// 把相对路径按词法归一；越出技能根目录（`..`）时返回 `None`。
fn normalize_relative(path: &Path) -> Option<PathBuf> {
    let mut parts: Vec<OsString> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.iter().collect())
}

fn resolve_link(markdown_relative: &Path, target: &str) -> Option<PathBuf> {
    let target = clean_link_target(target)?;
    if Path::new(target).is_absolute() {
        return None;
    }
    let base = markdown_relative.parent().unwrap_or_else(|| Path::new(""));
    let resolved = normalize_relative(&base.join(target))?;
    if resolved.as_os_str().is_empty() {
        return None;
    }
    Some(resolved)
}

fn under_reference_dir(relative: &Path) -> bool {
    relative
        .parent()
        .map(|parent| {
            parent.components().any(|component| match component {
                Component::Normal(name) => name.to_str().is_some_and(|name| {
                    REFERENCE_DIRS.contains(&name.to_ascii_lowercase().as_str())
                }),
                _ => false,
            })
        })
        .unwrap_or(false)
}

fn is_reference_file(relative: &Path) -> bool {
    let Some(name) = relative.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name == "SKILL.md" || name.starts_with('.') {
        return false;
    }
    if under_reference_dir(relative) {
        return true;
    }
    relative
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| REFERENCE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn directory_family(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "reference" | "references" | "ref" | "refs" => "reference".to_string(),
        "doc" | "docs" => "doc".to_string(),
        "guide" | "guides" => "guide".to_string(),
        "example" | "examples" => "example".to_string(),
        "script" | "scripts" => "script".to_string(),
        "asset" | "assets" => "asset".to_string(),
        _ => {
            if lower.len() > 2 && lower.ends_with('s') {
                lower[..lower.len() - 1].to_string()
            } else {
                lower
            }
        }
    }
}

fn check_duplicate_directories(skill: &str, dirs: &[PathBuf]) -> Vec<SkillLintIssue> {
    // parent -> family -> names
    let mut groups: BTreeMap<PathBuf, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for dir in dirs {
        let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let parent = dir.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        groups
            .entry(parent)
            .or_default()
            .entry(directory_family(name))
            .or_default()
            .push(name.to_string());
    }
    let mut issues = Vec::new();
    for (parent, families) in groups {
        for mut names in families.into_values() {
            if names.len() < 2 {
                continue;
            }
            names.sort();
            let listed = names
                .iter()
                .map(|name| format!("{name}/"))
                .collect::<Vec<_>>()
                .join(", ");
            let path = if parent.as_os_str().is_empty() {
                listed.clone()
            } else {
                format!("{}/{}", relative_string(&parent), listed)
            };
            issues.push(SkillLintIssue {
                kind: SkillLintIssueKind::DuplicateDirectory,
                skill: skill.to_string(),
                path,
                message: format!("同一目录下有重复目录：{}，保留一个", names.join(" / ")),
            });
        }
    }
    issues
}

fn check_junk(scan: &SkillScan, skill: &str) -> Vec<SkillLintIssue> {
    let mut issues = Vec::new();
    for (relative, is_dir) in &scan.junk {
        let path = relative_string(relative);
        let kind = if *is_dir { "目录" } else { "文件" };
        issues.push(SkillLintIssue {
            kind: SkillLintIssueKind::JunkEntry,
            skill: skill.to_string(),
            path: path.clone(),
            message: format!("不应打包进技能：多余的{kind} {path}"),
        });
    }
    issues
}

fn check_body_length(
    skill_md: &str,
    skill: &str,
    options: &SkillLintOptions,
) -> Option<SkillLintIssue> {
    let parsed = parse_frontmatter(skill_md).ok()?;
    let body_chars = parsed.body.chars().count();
    if body_chars <= options.max_body_chars {
        return None;
    }
    Some(SkillLintIssue {
        kind: SkillLintIssueKind::BodyTooLong,
        skill: skill.to_string(),
        path: "SKILL.md".to_string(),
        message: format!(
            "正文 {body_chars} 字符，超过 {} 字符上限；请拆成按需读取的参考文件",
            options.max_body_chars
        ),
    })
}

fn check_markdown_references(dir: &Path, scan: &SkillScan, skill: &str) -> Vec<SkillLintIssue> {
    let mut issues = Vec::new();
    let markdown_files: Vec<&PathBuf> = scan
        .files
        .iter()
        .filter(|path| markdown_extension(path))
        .collect();
    let mut markdown_texts: Vec<(String, String)> = Vec::new();
    let mut linked_paths: BTreeSet<String> = BTreeSet::new();
    let mut linked_dirs: BTreeSet<String> = BTreeSet::new();
    for relative in &markdown_files {
        let Some(text) = read_text(&dir.join(relative)) else {
            continue;
        };
        let markdown_relative = relative_string(relative);
        for target in extract_link_targets(&text) {
            let Some(resolved) = resolve_link(relative, &target) else {
                continue;
            };
            let resolved_string = relative_string(&resolved);
            if dir.join(&resolved).exists() {
                if dir.join(&resolved).is_dir() {
                    linked_dirs.insert(resolved_string);
                } else {
                    linked_paths.insert(resolved_string);
                }
            } else {
                issues.push(SkillLintIssue {
                    kind: SkillLintIssueKind::BrokenLink,
                    skill: skill.to_string(),
                    path: markdown_relative.clone(),
                    message: format!("链接指向不存在的文件：{target}"),
                });
            }
        }
        markdown_texts.push((markdown_relative, text));
    }

    for relative in &scan.files {
        if !is_reference_file(relative) {
            continue;
        }
        let path = relative_string(relative);
        if linked_paths.contains(&path) {
            continue;
        }
        if linked_dirs
            .iter()
            .any(|directory| path == *directory || path.starts_with(&format!("{directory}/")))
        {
            continue;
        }
        let file_name = relative
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mentioned = markdown_texts
            .iter()
            .any(|(_, text)| text.contains(&path) || text.contains(&file_name));
        if !mentioned {
            issues.push(SkillLintIssue {
                kind: SkillLintIssueKind::UnreferencedFile,
                skill: skill.to_string(),
                path: path.clone(),
                message: format!("参考文件没有被任何 Markdown 引用：{path}"),
            });
        }
    }
    issues
}

fn check_duplicate_assets(
    dir: &Path,
    scan: &SkillScan,
    skill: &str,
    options: &SkillLintOptions,
) -> Vec<SkillLintIssue> {
    let mut issues = Vec::new();
    let mut groups: BTreeMap<Vec<u8>, Vec<String>> = BTreeMap::new();
    for relative in &scan.files {
        if relative == Path::new("SKILL.md") {
            continue;
        }
        let full_path = dir.join(relative);
        let Ok(metadata) = std::fs::metadata(&full_path) else {
            continue;
        };
        if metadata.len() < options.duplicate_min_bytes as u64 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&full_path) else {
            continue;
        };
        groups
            .entry(bytes)
            .or_default()
            .push(relative_string(relative));
    }
    for (bytes, mut paths) in groups {
        if paths.len() < 2 {
            continue;
        }
        paths.sort();
        let original = paths[0].clone();
        let size = bytes.len();
        for duplicate in &paths[1..] {
            issues.push(SkillLintIssue {
                kind: SkillLintIssueKind::DuplicateAsset,
                skill: skill.to_string(),
                path: duplicate.clone(),
                message: format!("与 {original} 内容完全相同（{size} 字节）；删除重复的大素材"),
            });
        }
    }
    issues
}

fn sort_issues(issues: &mut [SkillLintIssue]) {
    issues.sort_by(|a, b| {
        a.skill
            .cmp(&b.skill)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.message.cmp(&b.message))
    });
}

pub(super) fn lint_skill_dir_with_options(
    dir: &Path,
    options: &SkillLintOptions,
) -> Vec<SkillLintIssue> {
    let scan = scan_skill_dir(dir);
    let skill_md = read_text(&dir.join("SKILL.md")).unwrap_or_default();
    let skill = skill_name_from(dir, &skill_md);
    let mut issues = check_junk(&scan, &skill);
    if let Some(issue) = check_body_length(&skill_md, &skill, options) {
        issues.push(issue);
    }
    issues.extend(check_markdown_references(dir, &scan, &skill));
    issues.extend(check_duplicate_assets(dir, &scan, &skill, options));
    issues.extend(check_duplicate_directories(&skill, &scan.dirs));
    issues.extend(check_supported_frontmatter(&skill_md, &skill));
    sort_issues(&mut issues);
    issues
}

/// frontmatter 里不会生效或无法执行的写法（未知字段不算问题，由加载器有意忽略）。
fn check_supported_frontmatter(skill_md: &str, skill: &str) -> Vec<SkillLintIssue> {
    let Ok(parsed) = parse_frontmatter(skill_md) else {
        return Vec::new();
    };
    let frontmatter = SkillFrontmatter::from_map(&parsed.frontmatter);
    let report = analyze_skill_frontmatter(&frontmatter, &SkillSupportContext::default());
    report
        .issues
        .into_iter()
        .map(|issue| SkillLintIssue {
            kind: SkillLintIssueKind::UnsupportedField,
            skill: skill.to_string(),
            path: "SKILL.md".to_string(),
            message: issue.line(),
        })
        .collect()
}
