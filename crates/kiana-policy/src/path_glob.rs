//! 路径权限规则的根分类、编译与符号链接感知匹配。

use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::request::{ActionKind, canonical_with_missing, normalize_path};
use crate::rule_parse::{
    ACTION_ORDER, RULE_DIAGNOSTIC_RAW_LIMIT, RuleDiagnostic, RuleDisposition, RuleSeverity,
};

const MAX_PATTERN_BYTES: usize = 1024;
const MAX_PATTERN_SEGMENTS: usize = 64;

pub(crate) const CASE_INSENSITIVE_PATHS: bool =
    cfg!(any(target_os = "windows", target_os = "macos"));

pub(crate) fn strip_path_prefix(
    path: &Path,
    root: &Path,
    case_insensitive: bool,
) -> Option<PathBuf> {
    if !case_insensitive {
        return path.strip_prefix(root).ok().map(Path::to_path_buf);
    }
    let mut path_components = path.components();
    for root_component in root.components() {
        let path_component = path_components.next()?;
        if !path_component
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&root_component.as_os_str().to_string_lossy())
        {
            return None;
        }
    }
    Some(path_components.as_path().to_path_buf())
}

/// 规则模式相对的目录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobRoot {
    /// 主机文件系统根。
    HostAbsolute,
    /// 用户主目录。
    Home,
    /// 第一个工作区根。
    Workspace,
}

/// 编译时显式提供的路径根。
pub struct GlobRoots<'a> {
    /// 第一个工作区根。
    pub workspace_root: Option<&'a Path>,
    /// 用户主目录。
    pub home: Option<&'a Path>,
}

/// 可往返序列化的规则数据和运行期匹配器。
#[derive(Clone)]
pub struct PathGlobPattern {
    source: String,
    root: GlobRoot,
    anchored: bool,
    pattern: String,
    actions: Vec<ActionKind>,
    compiled: Option<Arc<CompiledGlob>>,
}

impl PathGlobPattern {
    /// 用户输入的原始模式，保留显式根前缀。
    pub fn source(&self) -> &str {
        &self.source
    }

    /// 规则的根类型。
    pub fn root(&self) -> GlobRoot {
        self.root
    }

    /// 模式是否有显式根前缀。
    pub fn anchored(&self) -> bool {
        self.anchored
    }

    /// 规则的动作列表，按显示顺序排列。
    pub fn actions(&self) -> &[ActionKind] {
        &self.actions
    }

    /// 匹配限制规则，词法路径或真实路径命中即可。
    pub fn matches_path(&self, path: &Path) -> bool {
        self.compiled
            .as_ref()
            .is_some_and(|compiled| compiled.matches_path(path))
    }

    pub(crate) fn matches_allowed_path(&self, path: &Path) -> bool {
        self.compiled
            .as_ref()
            .is_some_and(|compiled| compiled.matches_allowed_path(path))
    }

    pub(crate) fn unsupported_actions_diagnostic(&self) -> Option<RuleDiagnostic> {
        if self
            .actions
            .iter()
            .any(|action| matches!(action, ActionKind::Read | ActionKind::Write))
        {
            return None;
        }
        Some(RuleDiagnostic {
            severity: RuleSeverity::Warning,
            disposition: RuleDisposition::Accepted,
            ..diagnostic(
                self.source(),
                "glob-without-path-actions",
                "Path glob rules need a read or write action to match file paths.",
            )
        })
    }

    pub(crate) fn is_compiled(&self) -> bool {
        self.compiled
            .as_ref()
            .is_some_and(|compiled| !compiled.invalid)
    }

    /// 模式中第一个通配符之前的固定绝对前缀。
    ///
    /// 供只读 Git 检查判断限制规则是否可能覆盖结果中的文件。未锚定且不含斜杠的
    /// 模式可匹配根下任意深度，返回根目录本身（保守重叠）。根不可用时返回 `None`。
    pub(crate) fn literal_prefix(&self, roots: &GlobRoots<'_>) -> Option<PathBuf> {
        let root = match self.root {
            GlobRoot::HostAbsolute => {
                #[cfg(not(windows))]
                let root = Path::new("/");
                #[cfg(windows)]
                let root = self
                    .source
                    .strip_prefix("//")
                    .and_then(split_drive_root)
                    .map(|(drive, _)| Path::new(drive))?;
                root
            }
            GlobRoot::Home => roots.home.filter(|root| root.is_absolute())?,
            GlobRoot::Workspace => roots.workspace_root.filter(|root| root.is_absolute())?,
        };
        if !self.anchored && !self.pattern.contains('/') {
            return Some(normalize_path(root));
        }
        let prefix: PathBuf = Path::new(&self.pattern)
            .components()
            .take_while(|component| {
                matches!(component, Component::Normal(name) if !name.to_string_lossy().contains(['*', '?', '[', '{']))
            })
            .collect();
        Some(normalize_path(&root.join(prefix)))
    }

    pub(crate) fn is_unparsed(&self) -> bool {
        self.compiled.is_none()
    }

    pub(crate) fn set_compiled(&mut self, compiled: CompiledGlob) {
        self.compiled = Some(Arc::new(compiled));
    }

    /// 为非法的限制规则保留文本和动作，供引擎按 fail-closed 处理。
    pub(crate) fn unparsed(source: String, actions: Vec<ActionKind>) -> Self {
        Self {
            source,
            root: GlobRoot::Workspace,
            anchored: false,
            pattern: String::new(),
            actions: ordered_actions(&actions),
            compiled: None,
        }
    }
}

impl PartialEq for PathGlobPattern {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
            && self.root == other.root
            && self.anchored == other.anchored
            && self.pattern == other.pattern
            && self.actions == other.actions
    }
}

impl Eq for PathGlobPattern {}

impl fmt::Debug for PathGlobPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathGlobPattern")
            .field("source", &self.source)
            .field("root", &self.root)
            .field("anchored", &self.anchored)
            .field("pattern", &self.pattern)
            .field("actions", &self.actions)
            .finish()
    }
}

/// 针对单个绝对根编译的路径 matcher。
#[derive(Debug)]
pub struct CompiledGlob {
    root: PathBuf,
    canonical_root: Option<PathBuf>,
    canonical_prefix: Option<(PathBuf, PathBuf)>,
    matcher: Gitignore,
    invalid: bool,
    matches_root: bool,
    case_insensitive: bool,
}

impl CompiledGlob {
    pub(crate) fn invalid() -> Self {
        Self {
            root: PathBuf::new(),
            canonical_root: None,
            canonical_prefix: None,
            matcher: Gitignore::empty(),
            invalid: true,
            matches_root: false,
            case_insensitive: CASE_INSENSITIVE_PATHS,
        }
    }

    /// 为限制规则匹配词法路径、真实路径或规则固定前缀的真实目标。
    pub fn matches_path(&self, path: &Path) -> bool {
        if self.invalid || !path.is_absolute() {
            return false;
        }
        let lexical = normalize_path(path);
        // Shell 按内核语义处理父目录；文件工具先做词法折叠，再由内核打开结果。
        self.matches_lexical_path(&lexical)
            || self.matches_resolved_path(path)
            || (path != lexical && self.matches_resolved_path(&lexical))
    }

    fn matches_allowed_path(&self, path: &Path) -> bool {
        if self.invalid || !path.is_absolute() {
            return false;
        }
        let lexical = normalize_path(path);
        let allowed = |path: &Path| {
            let Some(root) = &self.canonical_root else {
                return false;
            };
            canonical_with_missing(path).is_some_and(|real| {
                strip_path_prefix(&real, root, self.case_insensitive)
                    .is_some_and(|relative| self.matches_relative(&relative))
            })
        };
        self.matches_lexical_path(&lexical)
            && allowed(path)
            && (path == lexical || allowed(&lexical))
    }

    fn matches_resolved_path(&self, path: &Path) -> bool {
        canonical_with_missing(path).is_some_and(|real| {
            self.matches_lexical_path(&real)
                || self
                    .canonical_prefix
                    .as_ref()
                    .is_some_and(|(prefix, real_prefix)| {
                        strip_path_prefix(&real, real_prefix, self.case_insensitive)
                            .is_some_and(|suffix| self.matches_relative(&prefix.join(suffix)))
                    })
        })
    }

    fn matches_lexical_path(&self, path: &Path) -> bool {
        [Some(&self.root), self.canonical_root.as_ref()]
            .into_iter()
            .flatten()
            .any(|root| {
                strip_path_prefix(path, root, self.case_insensitive)
                    .is_some_and(|relative| self.matches_relative(&relative))
            })
    }

    fn matches_relative(&self, relative: &Path) -> bool {
        if relative.as_os_str().is_empty() {
            return self.matches_root;
        }
        if relative.has_root() {
            return false;
        }
        self.matcher
            .matched_path_or_any_parents(relative, false)
            .is_ignore()
    }
}

fn ordered_actions(actions: &[ActionKind]) -> Vec<ActionKind> {
    ACTION_ORDER
        .into_iter()
        .filter(|action| actions.contains(action))
        .collect()
}

/// 校验模式的边界和保留字符并分类根，供引擎随后编译。
pub fn parse_glob(
    source: &str,
    actions: Vec<ActionKind>,
) -> Result<PathGlobPattern, RuleDiagnostic> {
    let invalid = || diagnostic(source, "invalid-glob", "路径 glob 模式无效");
    if source.len() > MAX_PATTERN_BYTES {
        return Err(invalid());
    }
    let (root, anchored, pattern) = if let Some(pattern) = source.strip_prefix("//") {
        #[cfg(windows)]
        let pattern = split_drive_root(pattern).map_or(pattern, |(_, relative)| relative);
        (GlobRoot::HostAbsolute, true, pattern)
    } else if let Some(pattern) = source.strip_prefix("~/") {
        (GlobRoot::Home, true, pattern)
    } else if let Some(pattern) = source.strip_prefix('/') {
        (GlobRoot::Workspace, true, pattern)
    } else if let Some(pattern) = source.strip_prefix("./") {
        // 显式 ./ 指明工作区根，避免误匹配任意深度的同名文件。
        (GlobRoot::Workspace, true, pattern)
    } else {
        (GlobRoot::Workspace, false, source)
    };
    if pattern.trim_matches('/').trim().is_empty()
        || pattern.starts_with(['!', '#'])
        || pattern.contains('\\')
        || pattern.split('/').count() > MAX_PATTERN_SEGMENTS
        || pattern.split('/').any(|component| component == "..")
    {
        return Err(invalid());
    }
    Ok(PathGlobPattern {
        source: source.to_owned(),
        root,
        anchored,
        pattern: pattern.to_owned(),
        actions: ordered_actions(&actions),
        compiled: None,
    })
}

#[cfg(windows)]
fn split_drive_root(pattern: &str) -> Option<(&str, &str)> {
    match pattern.as_bytes() {
        [drive, b':', b'/', ..] if drive.is_ascii_alphabetic() => Some(pattern.split_at(3)),
        _ => None,
    }
}

/// 以指定根目录编译匹配器。
pub fn compile(
    pattern: &PathGlobPattern,
    roots: &GlobRoots<'_>,
) -> Result<CompiledGlob, RuleDiagnostic> {
    compile_with_case_sensitivity(pattern, roots, CASE_INSENSITIVE_PATHS)
}

pub(crate) fn compile_with_case_sensitivity(
    pattern: &PathGlobPattern,
    roots: &GlobRoots<'_>,
    case_insensitive: bool,
) -> Result<CompiledGlob, RuleDiagnostic> {
    let error = |code: &str, message: &str| diagnostic(pattern.source(), code, message);
    if pattern.pattern.is_empty() {
        return Err(error("invalid-glob", "路径 glob 模式无效"));
    }
    let root = match pattern.root {
        GlobRoot::HostAbsolute => {
            #[cfg(not(windows))]
            let root = Path::new("/");
            #[cfg(windows)]
            let root = pattern
                .source()
                .strip_prefix("//")
                .and_then(split_drive_root)
                .map(|(drive, _)| Path::new(drive))
                .ok_or_else(|| error("invalid-glob", "Windows 主机绝对 glob 需要指定盘符"))?;
            root
        }
        GlobRoot::Home => roots
            .home
            .filter(|root| root.is_absolute())
            .ok_or_else(|| error("home-unavailable", "路径 glob 缺少可用的主目录"))?,
        GlobRoot::Workspace => roots
            .workspace_root
            .filter(|root| root.is_absolute())
            .ok_or_else(|| error("workspace-root-unavailable", "路径 glob 缺少可用的工作区根"))?,
    };
    let line = if let Some(prefix) = pattern.pattern.strip_suffix("/**") {
        // 由父目录匹配覆盖子树；无尾斜杠也能匹配目录本身。
        format!("/{prefix}")
    } else if pattern.anchored || pattern.pattern.contains('/') {
        format!("/{}", pattern.pattern)
    } else {
        pattern.pattern.clone()
    };
    // 请求已经按真正的根相对化，matcher 不需要再剥一次根。
    let mut builder = GitignoreBuilder::new(".");
    let matcher = builder
        .allow_unclosed_class(false)
        .case_insensitive(case_insensitive)
        .and_then(|builder| builder.add_line(None, &line))
        .and_then(|builder| builder.build())
        .map_err(|err| error("invalid-glob", &format!("路径 glob 编译失败：{err}")))?;
    if matcher.is_empty() {
        return Err(error("invalid-glob", "路径 glob 模式为空"));
    }
    let canonical_root = canonical_with_missing(root);
    // 主机绝对规则如 //tmp/** 也要覆盖 /tmp 指向的真实目录。只有限制规则
    // 使用这份映射，Allow 仍要求目标的真实路径留在原模式的范围内。
    let canonical_prefix = canonical_root.as_ref().and_then(|real_root| {
        if !pattern.anchored && !pattern.pattern.contains('/') {
            return None;
        }
        let prefix: PathBuf = Path::new(&pattern.pattern)
            .components()
            .take_while(|component| {
                matches!(component, Component::Normal(name) if !name.to_string_lossy().contains(['*', '?', '[', '{']))
            })
            .collect();
        if prefix.as_os_str().is_empty() {
            return None;
        }
        let real_prefix = canonical_with_missing(&root.join(&prefix))?;
        (real_prefix != real_root.join(&prefix)).then_some((prefix, real_prefix))
    });
    Ok(CompiledGlob {
        root: normalize_path(root),
        canonical_root,
        canonical_prefix,
        matcher,
        invalid: false,
        matches_root: pattern.anchored && pattern.pattern == "**",
        case_insensitive,
    })
}

fn diagnostic(source: &str, code: &str, message: &str) -> RuleDiagnostic {
    RuleDiagnostic {
        key_path: String::new(),
        raw: source.chars().take(RULE_DIAGNOSTIC_RAW_LIMIT).collect(),
        code: code.to_owned(),
        message: message.to_owned(),
        severity: RuleSeverity::Error,
        disposition: RuleDisposition::Dropped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_glob_matches_mixed_case_roots_and_patterns() {
        let root = Path::new("/Workspace/Repo");
        let roots = GlobRoots {
            workspace_root: Some(root),
            home: None,
        };
        let secrets = parse_glob("./secrets/**", vec![ActionKind::Read]).expect("secrets glob");
        let env_pat = parse_glob(".env*", vec![ActionKind::Read]).expect("env glob");

        let ci_secrets = compile_with_case_sensitivity(&secrets, &roots, true).expect("ci compile");
        let cs_secrets =
            compile_with_case_sensitivity(&secrets, &roots, false).expect("cs compile");
        let ci_env = compile_with_case_sensitivity(&env_pat, &roots, true).expect("ci env");

        assert!(ci_secrets.matches_path(Path::new("/workspace/repo/SECRETS/Token.txt")));
        assert!(!cs_secrets.matches_path(Path::new("/workspace/repo/SECRETS/Token.txt")));
        assert!(!cs_secrets.matches_path(Path::new("/Workspace/Repo/SECRETS/Token.txt")));
        assert!(ci_env.matches_path(Path::new("/WORKSPACE/REPO/.ENV.LOCAL")));
        assert!(!ci_secrets.matches_path(Path::new("/workspace/repo/src/main.rs")));
    }

    #[test]
    fn literal_prefix_reports_the_fixed_absolute_root_for_restriction_checks() {
        #[cfg(not(windows))]
        let (workspace, home) = (Path::new("/Workspace/Repo"), Path::new("/home/tester"));
        #[cfg(windows)]
        let (workspace, home) = (
            Path::new("C:\\Workspace\\Repo"),
            Path::new("C:\\Users\\tester"),
        );
        let roots = GlobRoots {
            workspace_root: Some(workspace),
            home: Some(home),
        };
        let prefix = |source: &str| {
            parse_glob(source, vec![ActionKind::Read])
                .expect(source)
                .literal_prefix(&roots)
        };

        // 未锚定且不含斜杠的模式可以匹配根下任意深度，保守返回根本身。
        assert_eq!(prefix(".env*"), Some(workspace.to_path_buf()));
        assert_eq!(prefix("private.txt"), Some(workspace.to_path_buf()));
        assert_eq!(prefix("./*.txt"), Some(workspace.to_path_buf()));
        assert_eq!(prefix("**/private.txt"), Some(workspace.to_path_buf()));
        assert_eq!(prefix("./private.txt"), Some(workspace.join("private.txt")));
        assert_eq!(prefix("./secrets/**"), Some(workspace.join("secrets")));
        assert_eq!(prefix("src/*.rs"), Some(workspace.join("src")));
        assert_eq!(
            prefix("nested/dir/**/*.rs"),
            Some(workspace.join("nested").join("dir"))
        );
        assert_eq!(prefix("~/.ssh/*"), Some(home.join(".ssh")));
        let host = parse_glob("//tmp/private*/**", vec![ActionKind::Read]).expect("host glob");
        #[cfg(not(windows))]
        assert_eq!(host.literal_prefix(&roots), Some(PathBuf::from("/tmp")));
        #[cfg(windows)]
        assert_eq!(host.literal_prefix(&roots), None);

        let no_workspace = GlobRoots {
            workspace_root: None,
            home: Some(home),
        };
        let workspace_glob =
            parse_glob("./secrets/**", vec![ActionKind::Read]).expect("workspace glob");
        assert_eq!(workspace_glob.literal_prefix(&no_workspace), None);
        let relative_workspace = GlobRoots {
            workspace_root: Some(Path::new("relative")),
            home: Some(home),
        };
        assert_eq!(workspace_glob.literal_prefix(&relative_workspace), None);

        let no_home = GlobRoots {
            workspace_root: Some(workspace),
            home: None,
        };
        let home_glob = parse_glob("~/.ssh/*", vec![ActionKind::Read]).expect("home glob");
        assert_eq!(home_glob.literal_prefix(&no_home), None);
    }
}
