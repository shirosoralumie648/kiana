//! 技能目录体检：`kiana skill lint` 与安装/更新前的自动检查。
//!
//! 检查项：
//! - 混进来的 `.git`、缓存、编译产物（[`SkillLintIssueKind::JunkEntry`]）；
//! - Markdown 里指向不存在文件的链接（[`SkillLintIssueKind::BrokenLink`]）；
//! - 没有被任何 Markdown 引用的参考文件（[`SkillLintIssueKind::UnreferencedFile`]）；
//! - 内容完全相同的大素材（[`SkillLintIssueKind::DuplicateAsset`]）；
//! - 正文过长、应拆成按需读取的参考文件（[`SkillLintIssueKind::BodyTooLong`]）；
//! - 同一父目录下重复的目录（如 `reference/` 与 `references/`，
//!   [`SkillLintIssueKind::DuplicateDirectory`]）；
//! - frontmatter 里不会生效或无法执行的写法（[`SkillLintIssueKind::UnsupportedField`]），
//!   与 `/skills` 面板和执行前提示共用 [`super::support`] 的检查。
//!
//! 只读文件系统，不修改技能；内置技能没有链接与参考文件，不会误报。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::lint_checks::{is_junk_dir, lint_skill_dir_with_options as lint_dir_with_options};

/// 单个问题的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkillLintIssueKind {
    /// 混进来的 `.git`、缓存或编译产物。
    JunkEntry,
    /// Markdown 链接指向不存在的文件。
    BrokenLink,
    /// 参考文件没有被任何 Markdown 引用。
    UnreferencedFile,
    /// 内容完全相同的大素材。
    DuplicateAsset,
    /// 正文过长，应拆成按需读取的参考文件。
    BodyTooLong,
    /// 同一父目录下存在重复目录（如 `reference/` 与 `references/`）。
    DuplicateDirectory,
    /// frontmatter 里不会生效或无法执行的写法。
    UnsupportedField,
}

impl SkillLintIssueKind {
    /// 中文类别名（用于命令行输出）。
    pub fn as_str(self) -> &'static str {
        match self {
            SkillLintIssueKind::JunkEntry => "多余文件",
            SkillLintIssueKind::BrokenLink => "失效链接",
            SkillLintIssueKind::UnreferencedFile => "未引用文件",
            SkillLintIssueKind::DuplicateAsset => "重复素材",
            SkillLintIssueKind::BodyTooLong => "正文过长",
            SkillLintIssueKind::DuplicateDirectory => "重复目录",
            SkillLintIssueKind::UnsupportedField => "未支持写法",
        }
    }
}

impl std::fmt::Display for SkillLintIssueKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一条技能检查问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillLintIssue {
    /// 问题类别。
    pub kind: SkillLintIssueKind,
    /// 所属技能名。
    pub skill: String,
    /// 问题所在的相对路径（相对技能目录，`/` 分隔）。
    pub path: String,
    /// 面向作者的说明。
    pub message: String,
}

impl std::fmt::Display for SkillLintIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {}: {} — {}",
            self.kind.as_str(),
            self.skill,
            self.path,
            self.message
        )
    }
}

/// 检查阈值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillLintOptions {
    /// 正文最大字符数，超过即报 [`SkillLintIssueKind::BodyTooLong`]。
    pub max_body_chars: usize,
    /// 判定“大素材”的最小字节数（小于它的重复文件不报）。
    pub duplicate_min_bytes: usize,
}

impl Default for SkillLintOptions {
    fn default() -> Self {
        SkillLintOptions {
            max_body_chars: 8_000,
            duplicate_min_bytes: 32 * 1024,
        }
    }
}

/// 一次检查的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillLintReport {
    /// 按技能与路径排序的问题列表。
    pub issues: Vec<SkillLintIssue>,
    /// 检查过的技能数。
    pub skill_count: usize,
}

impl SkillLintReport {
    /// 没有任何问题。
    pub fn is_clean(&self) -> bool {
        self.issues.is_empty()
    }
}

/// 检查单个技能目录（目录里应有 `SKILL.md`）。
pub fn lint_skill_dir(dir: &Path) -> Vec<SkillLintIssue> {
    lint_skill_dir_with_options(dir, &SkillLintOptions::default())
}

/// 带阈值的单技能检查。
pub fn lint_skill_dir_with_options(dir: &Path, options: &SkillLintOptions) -> Vec<SkillLintIssue> {
    lint_dir_with_options(dir, options)
}

fn discover_skill_dirs(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if root.join("SKILL.md").is_file() {
        out.push(root.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(root) else {
        return;
    };
    let mut children: Vec<_> = read_dir.filter_map(Result::ok).collect();
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || is_junk_dir(&name) {
            continue;
        }
        discover_skill_dirs(&entry.path(), depth - 1, out);
    }
}

/// 检查一个技能根目录（直接是技能目录，或下面若干层里发现 `SKILL.md`）。
pub fn lint_skills_root(root: &Path) -> Vec<SkillLintIssue> {
    let mut dirs = Vec::new();
    discover_skill_dirs(root, 6, &mut dirs);
    let mut issues = Vec::new();
    for dir in dirs {
        issues.extend(lint_skill_dir(&dir));
    }
    issues.sort_by(|a, b| {
        a.skill
            .cmp(&b.skill)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.message.cmp(&b.message))
    });
    issues
}

/// 检查任意路径：可以是单个 `SKILL.md`、技能目录，或包含多个技能的根目录。
///
/// 找不到任何 `SKILL.md` 时返回空列表（例如已安装包不带技能）。
pub fn lint_skill_path(path: &Path) -> Vec<SkillLintIssue> {
    if path.is_file() {
        if path.file_name().is_some_and(|name| name == "SKILL.md")
            && let Some(parent) = path.parent()
        {
            return lint_skill_dir(parent);
        }
        return Vec::new();
    }
    if path.is_dir() {
        return lint_skills_root(path);
    }
    Vec::new()
}

/// 汇总多个路径的检查结果。
pub fn lint_skill_paths(paths: &[PathBuf]) -> SkillLintReport {
    let mut issues = Vec::new();
    let mut skill_count = 0usize;
    let mut seen = BTreeSet::new();
    for path in paths {
        let mut dirs = Vec::new();
        if path.is_file() {
            if path.file_name().is_some_and(|name| name == "SKILL.md")
                && let Some(parent) = path.parent()
            {
                dirs.push(parent.to_path_buf());
            }
        } else if path.is_dir() {
            discover_skill_dirs(path, 6, &mut dirs);
        }
        for dir in dirs {
            let canonical = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if !seen.insert(canonical) {
                continue;
            }
            skill_count += 1;
            issues.extend(lint_skill_dir(&dir));
        }
    }
    issues.sort_by(|a, b| {
        a.skill
            .cmp(&b.skill)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.message.cmp(&b.message))
    });
    SkillLintReport {
        issues,
        skill_count,
    }
}
