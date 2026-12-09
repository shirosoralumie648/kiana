//! `collectFiles` / `collectSkillEntries` / auto entries / ancestor agents。
//!
//! 被 `super::resolve` 调用（settings 顶层路径、包内约定目录与自动发现路径都要先拿到
//! 文件列表，再交给解析器）；ignore 匹配复用 `crate::skills::ignore_match::NpmIgnore`。
//!
//! 目录项按文件名排序并就地递归。每层的 ignore 规则带根相对前缀，并追加到共享
//! matcher，保持否定规则的覆盖顺序。技能目录命中 SKILL.md 会停止下探。
//! 尝试跟随的目录链接经过规范路径检查，重复目标和超过深度上限的分支会记录警告。

use std::path::Path;

use crate::directory_scan::DirectoryScan;
use crate::skills::ignore_match::NpmIgnore;

use super::exec::js_trim;
use super::paths::{
    dirname, join, path_exists, read_dir_sorted, relative, resolve_join, to_posix_path,
};
use super::resolve::ResourceType;

/// `IGNORE_FILE_NAMES`。
///
/// 数组顺序就是读取顺序：同名目录下三个文件都存在时，先读 `.gitignore`、再读 `.ignore`、
/// 最后 `.fdignore`。由于后加入的规则可以覆盖前面的，顺序有语义，不能改成无序集合。
pub(crate) const IGNORE_FILE_NAMES: [&str; 3] = [".gitignore", ".ignore", ".fdignore"];

/// 技能发现模式。TS: `type SkillDiscoveryMode = "kiana" | "agents"`。
///
/// 两种模式的唯一分歧是散装 `.md` 收哪一层（见 [`collect_skill_entries_inner`]）：
/// `Kiana` 模式对应 `.kiana/skills/`，约定散装文件只放根层；`Agents` 模式对应
/// `.agents/skills/`，散装文件只允许出现在子目录（根层留给 `SKILL.md` 技能目录）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkillDiscoveryMode {
    /// `.kiana` 的 `skills/`：只在根目录收散装 `.md`。
    Kiana,
    /// `.agents/skills`：只在非根目录收散装 `.md`。
    Agents,
}

/// 累积 .gitignore 规则的匹配器（等价于 npm `ignore()` 实例）。
///
/// TS 的 `addIgnoreRules` 直接 `ig.add(patterns)`，即 npm `ignore` 7.0.8：默认
/// **大小写不敏感**（`ignorecase: true`）、brace 字面量、支持 POSIX 字符类。
/// Rust `ignore` crate 的 globset 语义在这些点上与 npm `ignore` 不同，因此复用
/// `skills::ignore_match::NpmIgnore`（该模块按 `node_modules/ignore/index.js` 逐段移植）。
pub(crate) struct IgnoreMatcher {
    inner: NpmIgnore,
}

impl IgnoreMatcher {
    /// 以 `root` 为相对基准创建空匹配器（npm `ignore` 的规则已由
    /// [`add_ignore_rules`] 加上相对 root 的前缀，实例本身不保存 root）。
    pub(crate) fn new(_root: &str) -> Self {
        Self {
            inner: NpmIgnore::new(),
        }
    }

    /// 添加一条规则（非法规则静默忽略：TS 的 `ig.add` 在 `try/catch` 内）。
    pub(crate) fn add_line(&mut self, line: &str) {
        self.inner.add(&[line.to_string()]);
    }

    /// TS 的 `ig.ignores(isDir ? `${relPath}/` : relPath)`；`path` 是相对 root 的
    /// POSIX 路径。目录必须带尾部 `/`，这是 npm `ignore` 判定目录规则的依据。
    pub(crate) fn ignores(&mut self, path: &str, is_dir: bool) -> bool {
        if is_dir {
            self.inner.ignores(&format!("{path}/"))
        } else {
            self.inner.ignores(path)
        }
    }
}

/// `prefixIgnorePattern(line, prefix)`。
///
/// 返回 `None` 表示该行不产生规则：按 JS `trim` 后为空的行，以及 `#` 开头（但
/// 不是 `\#`）的注释行。其余行以**原始未 trim 的 `line`** 为模式主体：去掉可选的
/// `!`（记为否定）或 `\!` 的第一个反斜杠、去掉可选的锚定前导 `/`，再拼上根相对前缀。
/// 因此行首空白不会在这里被删除；`trimmed` 只用于空行/注释的判定。
pub(crate) fn prefix_ignore_pattern(line: &str, prefix: &str) -> Option<String> {
    let trimmed = js_trim(line);
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('#') && !trimmed.starts_with("\\#") {
        return None;
    }

    let mut pattern = line;
    let mut negated = false;
    if let Some(rest) = pattern.strip_prefix('!') {
        negated = true;
        pattern = rest;
    } else if pattern.starts_with("\\!") {
        // TS 只删掉反斜杠（`pattern.slice(1)`），保留字面量 `!`。
        pattern = &pattern[1..];
    }
    if let Some(rest) = pattern.strip_prefix('/') {
        pattern = rest;
    }

    let prefixed = if prefix.is_empty() {
        pattern.to_string()
    } else {
        format!("{prefix}{pattern}")
    };
    Some(if negated {
        format!("!{prefixed}")
    } else {
        prefixed
    })
}

struct PackageScan<'a> {
    root: &'a str,
    matcher: IgnoreMatcher,
    directories: DirectoryScan<'a>,
}

impl<'a> PackageScan<'a> {
    fn new(root: &'a str, canonical_boundary: Option<&'a Path>) -> Self {
        Self {
            root,
            matcher: IgnoreMatcher::new(root),
            directories: DirectoryScan::new(canonical_boundary),
        }
    }

    /// 把本层规则按根相对前缀追加到 matcher，保留目录间的规则顺序。
    fn add_ignore_rules(&mut self, dir: &str) {
        let relative_dir = relative(self.root, dir);
        let prefix = if relative_dir.is_empty() {
            String::new()
        } else {
            format!("{}/", to_posix_path(&relative_dir))
        };

        for filename in IGNORE_FILE_NAMES {
            let ignore_path = join(&[dir, filename]);
            let Some(real_path) = self.directories.canonical_path(Path::new(&ignore_path)) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(real_path) else {
                continue;
            };
            let content = String::from_utf8_lossy(&bytes);
            let lines: Vec<&str> = content.split('\n').collect();
            for (index, line) in lines.iter().enumerate() {
                // 和 JS split(/\r?\n/) 一样，保留文件末尾没有换行的孤立 CR。
                let line = if index + 1 < lines.len() {
                    line.strip_suffix('\r').unwrap_or(line)
                } else {
                    line
                };
                if let Some(pattern) = prefix_ignore_pattern(line, &prefix) {
                    self.matcher.add_line(&pattern);
                }
            }
        }
    }

    fn entry_kind(&mut self, path: &str, entry: &std::fs::DirEntry) -> Option<std::fs::FileType> {
        self.directories
            .entry_kind(Path::new(path), entry.file_type().ok()?)
    }

    fn report(self) {
        self.directories.report_package_diagnostics();
    }
}

/// 资源类型对应的文件后缀。
fn matches_file_pattern(name: &str, resource_type: ResourceType) -> bool {
    match resource_type {
        ResourceType::Extensions => name.ends_with(".ts") || name.ends_with(".js"),
        ResourceType::Skills | ResourceType::Prompts => name.ends_with(".md"),
        ResourceType::Themes => name.ends_with(".json"),
    }
}

fn collect_files_inner(
    dir: &str,
    resource_type: ResourceType,
    depth: usize,
    scan: &mut PackageScan<'_>,
    files: &mut Vec<String>,
) {
    if !scan.directories.enter(Path::new(dir), depth) {
        return;
    }
    scan.add_ignore_rules(dir);
    let Some(entries) = read_dir_sorted(dir) else {
        return;
    };
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let full_path = join(&[dir, &name]);
        let Some(kind) = scan.entry_kind(&full_path, &entry) else {
            continue;
        };
        let rel_path = to_posix_path(&relative(scan.root, &full_path));
        if scan.matcher.ignores(&rel_path, kind.is_dir()) {
            continue;
        }
        if kind.is_dir() {
            collect_files_inner(&full_path, resource_type, depth + 1, scan, files);
        } else if kind.is_file() && matches_file_pattern(&name, resource_type) {
            files.push(full_path);
        }
    }
}

fn collect_skill_entries_inner(
    dir: &str,
    mode: SkillDiscoveryMode,
    depth: usize,
    scan: &mut PackageScan<'_>,
    entries: &mut Vec<String>,
) {
    if !scan.directories.enter(Path::new(dir), depth) {
        return;
    }
    scan.add_ignore_rules(dir);
    let Some(dir_entries) = read_dir_sorted(dir) else {
        return;
    };

    // 命中 SKILL.md 时，目录本身代表一个技能，子目录无需扫描。
    if let Some(entry) = dir_entries
        .iter()
        .find(|entry| entry.file_name() == "SKILL.md")
    {
        let path = join(&[dir, "SKILL.md"]);
        let relative_path = to_posix_path(&relative(scan.root, &path));
        if !scan.matcher.ignores(&relative_path, false)
            && scan
                .entry_kind(&path, entry)
                .is_some_and(|kind| kind.is_file())
        {
            entries.push(path);
            return;
        }
    }

    let include_loose_markdown = (mode == SkillDiscoveryMode::Kiana) == (depth == 0);
    for entry in &dir_entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let full_path = join(&[dir, &name]);
        let Some(kind) = scan.entry_kind(&full_path, entry) else {
            continue;
        };
        let rel_path = to_posix_path(&relative(scan.root, &full_path));
        if scan.matcher.ignores(&rel_path, kind.is_dir()) {
            continue;
        }
        if kind.is_dir() {
            collect_skill_entries_inner(&full_path, mode, depth + 1, scan, entries);
        } else if kind.is_file() && include_loose_markdown && name.ends_with(".md") {
            entries.push(full_path);
        }
    }
}

/// 扫描单个自动发现的技能目录，散装 Markdown 的位置由 mode 决定。
pub(crate) fn collect_auto_skill_entries(dir: &str, mode: SkillDiscoveryMode) -> Vec<String> {
    let mut scan = PackageScan::new(dir, None);
    let mut entries = Vec::new();
    collect_skill_entries_inner(dir, mode, 0, &mut scan, &mut entries);
    scan.report();
    entries
}

/// `findGitRepoRoot(startDir)`：`.git` 是文件也算。
///
/// 从 `start_dir`（先经 [`resolve_join`] 转绝对路径）逐级向上找名为 `.git` 的条目；
/// `.git` 文件（worktree/submodule 里的 gitdir 指针）同样算仓库根。到达文件系统根
/// （`dirname` 不再变化）仍没找到时返回 `None`，调用方
/// （[`collect_ancestor_agents_skill_dirs`]）据此只走到文件系统根为止。
pub(crate) fn find_git_repo_root(start_dir: &str) -> Option<String> {
    let mut dir = resolve_join(&[start_dir]);
    loop {
        if path_exists(&join(&[&dir, ".git"])) {
            return Some(dir);
        }
        let parent = dirname(&dir);
        if parent == dir {
            return None;
        }
        dir = parent;
    }
}

/// `collectAncestorAgentsSkillDirs(startDir)`：cwd 最近 → 最远，包含 git repo root。
///
/// 返回从 `start_dir` 向上每层的 `<dir>/.agents/skills`，最近的最先。终止条件是
/// “本层就是 git 仓库根”，没有仓库根时退到文件系统根（`dirname` 不再变化）。
/// `resolve` 按返回顺序逐个调用 [`collect_auto_skill_entries`]（Agents 模式），因此
/// 近处目录的技能会先进入累积器。
pub(crate) fn collect_ancestor_agents_skill_dirs(start_dir: &str) -> Vec<String> {
    let mut skill_dirs = Vec::new();
    let resolved_start_dir = resolve_join(&[start_dir]);
    let git_repo_root = find_git_repo_root(&resolved_start_dir);

    let mut dir = resolved_start_dir;
    loop {
        skill_dirs.push(join(&[&dir, ".agents", "skills"]));
        if git_repo_root.as_deref() == Some(dir.as_str()) {
            break;
        }
        let parent = dirname(&dir);
        if parent == dir {
            break;
        }
        dir = parent;
    }
    skill_dirs
}

/// 非递归收集目录中的 prompt 或主题，沿用根目录的 ignore 规则。
fn collect_auto_direct_entries(dir: &str, resource_type: ResourceType) -> Vec<String> {
    let mut entries = Vec::new();
    let mut scan = PackageScan::new(dir, None);
    scan.add_ignore_rules(dir);
    for entry in read_dir_sorted(dir).into_iter().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !matches_file_pattern(&name, resource_type) {
            continue;
        }
        let full_path = join(&[dir, &name]);
        let rel_path = to_posix_path(&relative(dir, &full_path));
        if !scan.matcher.ignores(&rel_path, false)
            && scan
                .entry_kind(&full_path, &entry)
                .is_some_and(|kind| kind.is_file())
        {
            entries.push(full_path);
        }
    }
    scan.report();
    entries
}

pub(crate) fn collect_auto_prompt_entries(dir: &str) -> Vec<String> {
    collect_auto_direct_entries(dir, ResourceType::Prompts)
}

pub(crate) fn collect_auto_theme_entries(dir: &str) -> Vec<String> {
    collect_auto_direct_entries(dir, ResourceType::Themes)
}

/// 先检查每条 manifest 路径的规范目标属于包根，之后再回退到包内 index 文件。
fn resolve_extension_entries(dir: &str, scan: &mut DirectoryScan<'_>) -> Option<Vec<String>> {
    let canonical_root = scan.canonical_path(Path::new(dir))?;
    let mut confined = |candidate: &str| {
        let path = Path::new(candidate);
        let real_path = scan.canonical_path(path)?;
        scan.check_boundary(&real_path, path, &canonical_root)
            .then_some(real_path)
    };
    let manifest_path = join(&[dir, "package.json"]);
    if let Some(manifest_path) = confined(&manifest_path)
        && let Some(entries) = kiana_core::kiana_manifest::read_kiana_manifest(&manifest_path)
            .and_then(|manifest| manifest.extensions)
    {
        let mut resolved = Vec::new();
        for entry in entries {
            let candidate = resolve_join(&[dir, &entry]);
            if confined(&candidate).is_some_and(|candidate| candidate != canonical_root) {
                resolved.push(candidate);
            }
        }
        if !resolved.is_empty() {
            return Some(resolved);
        }
    }

    ["index.ts", "index.js"]
        .into_iter()
        .map(|name| join(&[dir, name]))
        .find(|path| confined(path).is_some_and(|target| target.is_file()))
        .map(|path| vec![path])
}

/// 先查根目录的扩展入口，否则只扫描一层子项。
fn collect_extension_entries(dir: &str, scan: &mut PackageScan<'_>) -> Vec<String> {
    if !scan.directories.enter(Path::new(dir), 0) {
        return Vec::new();
    }
    if let Some(root_entries) = resolve_extension_entries(dir, &mut scan.directories) {
        return root_entries;
    }

    let mut entries = Vec::new();
    scan.add_ignore_rules(dir);
    for entry in read_dir_sorted(dir).into_iter().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let full_path = join(&[dir, &name]);
        let Some(kind) = scan.entry_kind(&full_path, &entry) else {
            continue;
        };
        let rel_path = to_posix_path(&relative(dir, &full_path));
        if scan.matcher.ignores(&rel_path, kind.is_dir()) {
            continue;
        }
        if kind.is_file() && matches_file_pattern(&name, ResourceType::Extensions) {
            entries.push(full_path);
        } else if kind.is_dir()
            && scan.directories.enter(Path::new(&full_path), 1)
            && let Some(resolved_entries) =
                resolve_extension_entries(&full_path, &mut scan.directories)
        {
            entries.extend(resolved_entries);
        }
    }
    entries
}

pub(crate) fn collect_auto_extension_entries(dir: &str) -> Vec<String> {
    collect_resource_files(dir, ResourceType::Extensions, None)
}

/// 包内扫描传入已规范化的包根，顶层 settings 路径无需限制在包内。
pub(crate) fn collect_resource_files(
    dir: &str,
    resource_type: ResourceType,
    canonical_boundary: Option<&Path>,
) -> Vec<String> {
    let mut files = Vec::new();
    let mut scan = PackageScan::new(dir, canonical_boundary);
    match resource_type {
        ResourceType::Skills => {
            collect_skill_entries_inner(dir, SkillDiscoveryMode::Kiana, 0, &mut scan, &mut files);
        }
        ResourceType::Extensions => files = collect_extension_entries(dir, &mut scan),
        _ => collect_files_inner(dir, resource_type, 0, &mut scan, &mut files),
    }
    scan.report();
    files
}

#[cfg(test)]
mod tests;
