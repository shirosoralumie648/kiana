//! 按路径加载的规则文件：发现 `.kiana/rules`、`.claude/rules` 与全局
//! `<agentDir>/rules`，解析 frontmatter 的 `paths`，并按目标路径匹配。
//!
//! 没有 `paths` 的规则作为开场指令加入根指令；写了 `paths` 的规则由会话在读到或
//! 写入匹配文件时按需取出。规则文件继续遵守指令的单文件上限、排除模式、导入允许根
//! 和总字节预算。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};
use kiana_core::diagnostics::ResourceDiagnostic;
use kiana_core::frontmatter::parse_frontmatter;
use serde_json::Value;

use super::super::instruction_imports::expand_imports;
use super::{
    InstructionExcludes, InstructionFile, InstructionOrigin, InstructionsConfig,
    InstructionsResult, absolute_lexical_path, read_file, warning,
};
use crate::footer_data_provider::find_git_paths;

mod rules_list;
pub use rules_list::{RuleInfo, RuleOrigin, list_rules, validate_rule_pattern};

/// 一条带 `paths` 的规则及其已编译的匹配器。
#[derive(Debug, Clone)]
struct PathRule {
    file: InstructionFile,
    matchers: Vec<GlobMatcher>,
    /// frontmatter `paths` 里原样的匹配模式。
    patterns: Vec<String>,
}

/// 一次根指令加载得到的按路径规则快照。
#[derive(Debug, Clone)]
pub(in crate::loader) struct PathRuleSet {
    rules: Vec<PathRule>,
    config: InstructionsConfig,
    cwd: String,
    agent_dir: String,
    additional_dirs: Vec<String>,
    load_project: bool,
}

impl Default for PathRuleSet {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            config: InstructionsConfig::default(),
            cwd: String::new(),
            agent_dir: String::new(),
            additional_dirs: Vec::new(),
            load_project: false,
        }
    }
}

impl PathRuleSet {
    /// 按调用方给出的目标路径顺序匹配规则，同一规则只取第一个命中的触发文件。
    pub(in crate::loader) fn match_paths(&self, paths: &[PathBuf]) -> InstructionsResult {
        let mut result = InstructionsResult::default();
        if self.rules.is_empty() || paths.is_empty() {
            return result;
        }
        let cwd = Path::new(&self.cwd);
        let canonical_cwd = cwd.canonicalize().ok();
        for rule in &self.rules {
            for path in paths {
                let variants = match_variants(path, cwd, canonical_cwd.as_deref());
                if rule
                    .matchers
                    .iter()
                    .any(|matcher| variants.iter().any(|candidate| matcher.is_match(candidate)))
                {
                    let mut file = rule.file.clone();
                    file.rule_trigger = Some(trigger_display(path, cwd));
                    result.files.push(file);
                    break;
                }
            }
        }
        if result.files.is_empty() {
            return result;
        }
        let excludes =
            InstructionExcludes::new(&self.cwd, &self.config.exclude, &mut result.diagnostics);
        expand_imports(
            &mut result,
            &self.cwd,
            &self.agent_dir,
            &self.additional_dirs,
            &self.config,
            &excludes,
            self.load_project,
        );
        result.apply_budgets(&self.config);
        result.deduplicate_diagnostics();
        result
    }
}

/// 根指令加载时传给 [`attach_root`] 的上下文。
pub(super) type RootRuleInputs<'a> = (
    &'a str,
    &'a str,
    &'a [String],
    &'a InstructionsConfig,
    &'a InstructionExcludes,
    bool,
);

/// 发现规则并把开场规则并入根指令列表，返回按路径匹配的规则集。
pub(super) fn attach_root(
    files: &mut Vec<InstructionFile>,
    seen_paths: &mut HashSet<String>,
    (cwd, agent_dir, additional_dirs, config, excludes, load_project): RootRuleInputs<'_>,
    diagnostics: &mut Vec<ResourceDiagnostic>,
) -> PathRuleSet {
    let (eager_rules, path_rules) = discover_rules(
        cwd,
        agent_dir,
        additional_dirs,
        config,
        excludes,
        load_project,
        diagnostics,
    );
    for file in eager_rules {
        if seen_paths.insert(file.path.clone()) {
            files.push(file);
        }
    }
    path_rules
}

/// 发现全局和项目规则。返回开场加载的无 `paths` 规则以及待匹配的规则集。
pub(super) fn discover_rules(
    cwd: &str,
    agent_dir: &str,
    additional_dirs: &[String],
    config: &InstructionsConfig,
    excludes: &InstructionExcludes,
    load_project: bool,
    diagnostics: &mut Vec<ResourceDiagnostic>,
) -> (Vec<InstructionFile>, PathRuleSet) {
    let mut eager = Vec::new();
    let mut conditional = Vec::new();
    let mut seen = HashSet::new();

    let mut user_files = Vec::new();
    collect_rule_files(
        &Path::new(agent_dir).join("rules"),
        excludes,
        &mut user_files,
    );
    for path in user_files {
        if let Some(file) =
            load_rule_file(&path, InstructionOrigin::UserRule, excludes, diagnostics)
        {
            let key = path_key(&file.path);
            if !seen.insert(key) {
                continue;
            }
            parse_rule(file, &mut eager, &mut conditional, diagnostics);
        }
    }

    let project_dirs = project_rule_roots(cwd, agent_dir);
    let mut project_files = Vec::new();
    for dir in &project_dirs {
        for relative in [".kiana/rules", ".claude/rules"] {
            collect_rule_files(&dir.join(relative), excludes, &mut project_files);
        }
    }
    if load_project {
        for path in project_files {
            if let Some(file) =
                load_rule_file(&path, InstructionOrigin::Rule, excludes, diagnostics)
            {
                let key = path_key(&file.path);
                if !seen.insert(key) {
                    continue;
                }
                parse_rule(file, &mut eager, &mut conditional, diagnostics);
            }
        }
    } else {
        // 未受信时只探测文件名，不读取规则正文。
        let mut skipped = HashSet::new();
        for path in project_files {
            let display = path.to_string_lossy().replace('\\', "/");
            if skipped.insert(display.clone()) {
                diagnostics.push(warning(
                    format!("Project rules skipped because the project is not trusted: {display}"),
                    Some(display),
                ));
                if skipped.len() == 5 {
                    break;
                }
            }
        }
    }

    let rules = PathRuleSet {
        rules: conditional,
        config: config.clone(),
        cwd: cwd.to_owned(),
        agent_dir: agent_dir.to_owned(),
        additional_dirs: additional_dirs.to_vec(),
        load_project,
    };
    (eager, rules)
}

/// 项目规则只检查 Git 根到 cwd 之间的祖先目录；找不到 Git 时只看 cwd。
/// 这样不会把主目录下同名的 `.kiana/rules` 当成项目规则。
fn project_rule_roots(cwd: &str, agent_dir: &str) -> Vec<PathBuf> {
    let cwd_path = Path::new(cwd);
    let canonical_cwd = cwd_path.canonicalize().ok();
    let git_root = find_git_paths(cwd_path)
        .map(|paths| paths.repo_dir)
        .filter(|root| {
            let Some(cwd_canonical) = canonical_cwd.as_deref() else {
                return true;
            };
            root.canonicalize()
                .is_ok_and(|canonical| cwd_canonical.starts_with(canonical))
        });
    let root = git_root.unwrap_or_else(|| cwd_path.to_path_buf());
    let mut dirs: Vec<PathBuf> = cwd_path
        .ancestors()
        .filter(|dir| *dir != Path::new(agent_dir))
        .take_while(|dir| *dir == root.as_path() || dir.starts_with(&root))
        .map(Path::to_path_buf)
        .collect();
    dirs.reverse();
    dirs
}

/// 递归收集目录下的 Markdown 规则文件，跳过符号链接，每层按文件名排序。
fn collect_rule_files(dir: &Path, excludes: &InstructionExcludes, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if excludes.matches(&path, None) {
            continue;
        }
        if file_type.is_dir() {
            collect_rule_files(&path, excludes, out);
        } else if file_type.is_file() && is_markdown(&path) {
            out.push(path);
        }
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("md"))
}

fn load_rule_file(
    path: &Path,
    origin: InstructionOrigin,
    excludes: &InstructionExcludes,
    diagnostics: &mut Vec<ResourceDiagnostic>,
) -> Option<InstructionFile> {
    if excludes.matches(path, None) {
        return None;
    }
    let file = read_file(path, Some(diagnostics))?;
    let mut file = InstructionFile::from_context_file(file, origin);
    if cfg!(windows) {
        file.path = file.path.replace('\\', "/");
    }
    Some(file)
}

fn path_key(path: &str) -> PathBuf {
    let path = Path::new(path);
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn parse_rule(
    mut file: InstructionFile,
    eager: &mut Vec<InstructionFile>,
    conditional: &mut Vec<PathRule>,
    diagnostics: &mut Vec<ResourceDiagnostic>,
) {
    let path = file.path.clone();
    let parsed = match parse_frontmatter(&file.content) {
        Ok(parsed) => parsed,
        Err(error) => {
            let location = if error.line() == 0 {
                format!(
                    " at line {}",
                    FrontmatterLines::new(&file.content).paths_line()
                )
            } else {
                String::new()
            };
            diagnostics.push(warning(
                format!("Invalid rule frontmatter in {path}{location}: {error}"),
                Some(path),
            ));
            return;
        }
    };
    let Some(paths_value) = parsed.frontmatter.get("paths") else {
        file.rule_trigger = None;
        eager.push(file);
        return;
    };
    let lines = FrontmatterLines::new(&file.content);
    let paths_line = lines.paths_line();
    let Some(patterns) = parse_paths_value(paths_value, &lines, paths_line, &path, diagnostics)
    else {
        return;
    };
    let mut matchers = Vec::new();
    for pattern in &patterns {
        match GlobBuilder::new(pattern).literal_separator(false).build() {
            Ok(glob) => matchers.push(glob.compile_matcher()),
            Err(error) => {
                let line = lines.pattern_line(pattern).unwrap_or(paths_line);
                diagnostics.push(warning(
                    format!(
                        "Invalid rule path pattern {pattern:?} in {path} at line {line}: {error}"
                    ),
                    Some(path.clone()),
                ));
            }
        }
    }
    if matchers.is_empty() {
        return;
    }
    file.rule_trigger = None;
    conditional.push(PathRule {
        file,
        matchers,
        patterns,
    });
}

fn parse_paths_value(
    value: &Value,
    lines: &FrontmatterLines<'_>,
    paths_line: usize,
    path: &str,
    diagnostics: &mut Vec<ResourceDiagnostic>,
) -> Option<Vec<String>> {
    match value {
        Value::String(raw) => Some(split_string_patterns(raw)),
        Value::Array(items) => {
            let mut patterns = Vec::new();
            for item in items {
                let Some(raw) = item.as_str() else {
                    diagnostics.push(warning(
                        format!(
                            "Invalid rule paths value in {path} at line {paths_line}: expected a string or a list of strings"
                        ),
                        Some(path.to_owned()),
                    ));
                    return None;
                };
                patterns.extend(
                    raw.lines()
                        .map(str::trim)
                        .filter(|pattern| !pattern.is_empty())
                        .map(str::to_owned),
                );
            }
            Some(patterns)
        }
        _ => {
            let line = lines.paths_line();
            diagnostics.push(warning(
                format!(
                    "Invalid rule paths value in {path} at line {line}: expected a string or a list of strings"
                ),
                Some(path.to_owned()),
            ));
            None
        }
    }
}

/// 字符串形式按换行和顶层逗号切分；花括号或方括号里的逗号留给 glob 展开。
fn split_string_patterns(raw: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    for line in raw.lines() {
        let mut depth = 0usize;
        let mut start = 0usize;
        for (index, ch) in line.char_indices() {
            match ch {
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    let part = line[start..index].trim();
                    if !part.is_empty() {
                        patterns.push(part.to_owned());
                    }
                    start = index + ch.len_utf8();
                }
                _ => {}
            }
        }
        let part = line[start..].trim();
        if !part.is_empty() {
            patterns.push(part.to_owned());
        }
    }
    patterns
}

/// 从规则原文定位 frontmatter 中的行号，供诊断指出具体位置。
struct FrontmatterLines<'a> {
    lines: Vec<&'a str>,
    start: usize,
    end: usize,
}

impl<'a> FrontmatterLines<'a> {
    fn new(content: &'a str) -> Self {
        let content = content.strip_prefix('\u{feff}').unwrap_or(content);
        let lines: Vec<&str> = content.lines().collect();
        if lines.first().is_none_or(|line| line.trim_end() != "---") {
            return Self {
                lines,
                start: 0,
                end: 0,
            };
        }
        let end = lines
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, line)| line.trim_end() == "---")
            .map(|(index, _)| index)
            .unwrap_or(lines.len());
        Self {
            lines,
            start: 1,
            end,
        }
    }

    fn paths_line(&self) -> usize {
        for index in self.start..self.end {
            let line = self.lines[index];
            if line.starts_with(' ') || line.starts_with('\t') {
                continue;
            }
            let trimmed = line.trim_end();
            let rest = trimmed
                .strip_prefix("paths")
                .or_else(|| trimmed.strip_prefix("\"paths\""))
                .or_else(|| trimmed.strip_prefix("'paths'"));
            if rest.is_some_and(|rest| rest.trim_start().starts_with(':')) {
                return index + 1;
            }
        }
        1
    }

    fn pattern_line(&self, pattern: &str) -> Option<usize> {
        let start = self.paths_line().saturating_sub(1).max(self.start);
        (start..self.end)
            .find(|&index| self.lines[index].contains(pattern))
            .map(|index| index + 1)
    }
}

/// 匹配目标路径时同时尝试原值、绝对路径、cwd 相对路径和实际路径。
fn match_variants(path: &Path, cwd: &Path, canonical_cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut variants = Vec::new();
    let mut push = |candidate: PathBuf| {
        if !variants.contains(&candidate) {
            variants.push(candidate);
        }
    };
    push(path.to_path_buf());
    let lexical_cwd = absolute_lexical_path(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let lexical = if path.is_absolute() {
        absolute_lexical_path(path)
    } else {
        absolute_lexical_path(&cwd.join(path))
    };
    if let Some(lexical) = lexical {
        push(lexical.clone());
        if let Ok(relative) = lexical.strip_prefix(&lexical_cwd)
            && !relative.as_os_str().is_empty()
        {
            push(relative.to_path_buf());
        }
    }
    if let Ok(relative) = path.strip_prefix(&lexical_cwd)
        && !relative.as_os_str().is_empty()
    {
        push(relative.to_path_buf());
    }
    if let Ok(canonical) = path.canonicalize() {
        push(canonical.clone());
        if let Some(cwd) = canonical_cwd
            && let Ok(relative) = canonical.strip_prefix(cwd)
            && !relative.as_os_str().is_empty()
        {
            push(relative.to_path_buf());
        }
    }
    variants
}

/// 触发文件在 `/context` 中优先显示 cwd 相对路径，分隔符统一为 `/`。
fn trigger_display(path: &Path, cwd: &Path) -> String {
    let lexical_cwd = absolute_lexical_path(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let lexical = if path.is_absolute() {
        absolute_lexical_path(path)
    } else {
        absolute_lexical_path(&cwd.join(path))
    };
    let shown = lexical
        .as_deref()
        .and_then(|path| path.strip_prefix(&lexical_cwd).ok())
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| path.to_path_buf());
    shown.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_string_patterns_on_lines_and_top_level_commas() {
        assert_eq!(
            split_string_patterns("migrations/**, src/**/*.sql\n{\"a,b\",c}"),
            vec!["migrations/**", "src/**/*.sql", "{\"a,b\",c}"]
        );
        assert!(split_string_patterns(" , \n ").is_empty());
    }

    #[test]
    fn locates_paths_and_pattern_lines() {
        let content = "---\npaths:\n  - \"migrations/**\"\n  - \"src/*.sql\"\n---\nbody";
        let lines = FrontmatterLines::new(content);
        assert_eq!(lines.paths_line(), 2);
        assert_eq!(lines.pattern_line("migrations/**"), Some(3));
        assert_eq!(lines.pattern_line("src/*.sql"), Some(4));
        assert_eq!(lines.pattern_line("missing/**"), None);
    }

    #[test]
    fn locates_inline_paths_line() {
        let content = "\u{feff}---\npaths: \"a/**, b/**\"\n---\n";
        let lines = FrontmatterLines::new(content);
        assert_eq!(lines.paths_line(), 2);
        assert_eq!(lines.pattern_line("b/**"), Some(2));
    }

    #[test]
    fn match_variants_include_cwd_relative_new_file() {
        let cwd = Path::new("/tmp/project");
        let variants = match_variants(Path::new("migrations/001.sql"), cwd, None);
        assert!(variants.contains(&PathBuf::from("migrations/001.sql")));
        assert!(variants.contains(&PathBuf::from("/tmp/project/migrations/001.sql")));
    }
}
