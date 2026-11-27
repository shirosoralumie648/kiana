//! 路径权限规则的根分类、编译与词法匹配。

use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::request::ActionKind;
use crate::rule_parse::{
    ACTION_ORDER, RULE_DIAGNOSTIC_RAW_LIMIT, RuleDiagnostic, RuleDisposition, RuleSeverity,
};

const MAX_PATTERN_BYTES: usize = 1024;
const MAX_PATTERN_SEGMENTS: usize = 64;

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

    /// 用规则已编译的 matcher 匹配路径。
    pub fn matches_path(&self, path: &Path) -> bool {
        self.compiled
            .as_ref()
            .is_some_and(|compiled| compiled.matches_path(path))
    }

    pub(crate) fn is_compiled(&self) -> bool {
        self.compiled
            .as_ref()
            .is_some_and(|compiled| !compiled.invalid)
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
    matcher: Gitignore,
    invalid: bool,
    matches_root: bool,
}

impl CompiledGlob {
    pub(crate) fn invalid() -> Self {
        Self {
            root: PathBuf::new(),
            matcher: Gitignore::empty(),
            invalid: true,
            matches_root: false,
        }
    }

    /// 按组件相对化请求路径，再匹配路径本身及其父目录。
    pub fn matches_path(&self, path: &Path) -> bool {
        if self.invalid {
            return false;
        }
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        // ignore 会剥掉前导 ./。先处理它，再验证交给 matcher 的路径。
        let relative = relative.strip_prefix(".").unwrap_or(relative);
        if relative.has_root()
            || relative
                .components()
                .any(|component| matches!(component, Component::Prefix(_) | Component::ParentDir))
        {
            return false;
        }
        if relative.as_os_str().is_empty() {
            return self.matches_root;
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
        .add_line(None, &line)
        .and_then(|builder| builder.build())
        .map_err(|err| error("invalid-glob", &format!("路径 glob 编译失败：{err}")))?;
    if matcher.is_empty() {
        return Err(error("invalid-glob", "路径 glob 模式为空"));
    }
    Ok(CompiledGlob {
        root: root.to_path_buf(),
        matcher,
        invalid: false,
        matches_root: pattern.anchored && pattern.pattern == "**",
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
