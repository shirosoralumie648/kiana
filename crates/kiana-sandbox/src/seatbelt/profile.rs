//! 将沙箱策略降为固定顺序的 SBPL 规则和路径参数。
//!
//! 调用方负责解析文件系统路径。这里做词法校验、别名映射和转义，构建结果与磁盘状态无关。

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::{SandboxPolicy, normalize_lexical};

const BASE_POLICY: &str = include_str!("seatbelt_base_policy.sbpl");
const NETWORK_POLICY: &str = include_str!("seatbelt_network_policy.sbpl");
const PREFERENCES_POLICY: &str = include_str!("seatbelt_preferences_policy.sbpl");
const PLATFORM_DEFAULTS: &str = include_str!("seatbelt_read_only_platform_defaults.sbpl");
const PLATFORM_SYSLOG_RULE: &str = concat!(
    "; Allow IPC to the syslog socket for logging.\n",
    "(allow network-outbound (literal \"/private/var/run/syslog\"))\n\n",
);

const DEFAULT_ALIASES: [(&str, &str); 2] = [("/tmp", "/private/tmp"), ("/var", "/private/var")];
const SCRATCH_ROOTS: [&str; 2] = ["/private/tmp", "/private/var/tmp"];

// Codex formats libc::TIOCSTI on macOS. The profile targets Darwin even on Linux.
const TIOCSTI_IOCTL_COMMAND: u64 = 0x8001_7472;

/// SBPL 路径校验失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeatbeltProfileError {
    /// 路径为空、含控制字符或无效 UTF-8，或者别名替换无法收敛。
    InvalidPath,
    /// 路径不是绝对路径。
    NotAbsolute,
}

impl fmt::Display for SeatbeltProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPath => "invalid Seatbelt path or non-terminating path alias",
            Self::NotAbsolute => "Seatbelt paths must be absolute",
        })
    }
}

impl std::error::Error for SeatbeltProfileError {}

/// 组合 Seatbelt profile 的选项。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatbeltProfileOptions {
    /// 是否允许策略中的网络授权进入 profile。
    pub network: bool,
    /// 是否启用系统共享 scratch 目录的写入。
    pub scratch: bool,
    /// 是否包含 macOS 平台默认规则及 Applications 读取规则。
    pub platform_defaults: bool,
    /// 绝对路径前缀与其规范路径，按最长匹配前缀替换。
    pub aliases: Vec<(PathBuf, PathBuf)>,
}

impl Default for SeatbeltProfileOptions {
    fn default() -> Self {
        Self {
            network: true,
            scratch: true,
            platform_defaults: true,
            aliases: DEFAULT_ALIASES
                .into_iter()
                .map(|(source, target)| (source.into(), target.into()))
                .collect(),
        }
    }
}

/// 策略原文及供 sandbox-exec 绑定的参数。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatbeltProfile {
    /// 完整的 SBPL 原文。
    pub text: String,
    /// 按 argv 顺序排列的参数名和值。
    pub definitions: Vec<(String, String)>,
}

/// 词法归一化绝对路径，并应用调用方提供的别名表。
///
/// 别名基于完整的路径组件匹配。路径与别名表均经过校验，返回的路径可以重复归一化。
pub fn normalize_seatbelt_path(
    path: &Path,
    aliases: &[(PathBuf, PathBuf)],
) -> Result<PathBuf, SeatbeltProfileError> {
    normalize_with_aliases(path, &normalize_aliases(aliases)?)
}

fn normalize_path(path: &Path) -> Result<PathBuf, SeatbeltProfileError> {
    let text = path.to_str().ok_or(SeatbeltProfileError::InvalidPath)?;
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(SeatbeltProfileError::InvalidPath);
    }
    if !path.is_absolute() {
        return Err(SeatbeltProfileError::NotAbsolute);
    }
    Ok(normalize_lexical(path))
}

fn normalize_aliases(
    aliases: &[(PathBuf, PathBuf)],
) -> Result<Vec<(PathBuf, PathBuf)>, SeatbeltProfileError> {
    aliases
        .iter()
        .map(|(source, target)| Ok((normalize_path(source)?, normalize_path(target)?)))
        .collect()
}

fn normalize_with_aliases(
    path: &Path,
    aliases: &[(PathBuf, PathBuf)],
) -> Result<PathBuf, SeatbeltProfileError> {
    let mut path = normalize_path(path)?;
    // A chain can traverse each alias once before reaching its canonical prefix.
    for _ in 0..=aliases.len() {
        let Some((source, target)) = aliases
            .iter()
            .filter(|(source, _)| path.starts_with(source))
            .max_by_key(|(source, _)| source.as_os_str().len())
        else {
            return Ok(path);
        };
        if source == target {
            return Ok(path);
        }
        let suffix = path.strip_prefix(source).expect("matched alias prefix");
        path = if suffix.as_os_str().is_empty() {
            target.clone()
        } else {
            target.join(suffix)
        };
    }
    Err(SeatbeltProfileError::InvalidPath)
}

/// 生成固定段落顺序的 Seatbelt profile。
///
/// 可写根与只读例外取自策略。每条写入授权都会保留与它重叠的只读例外，
/// 包括共享 scratch 的授权。路径校验失败时返回错误，调用方无法得到部分策略。
pub fn build_profile(
    policy: &SandboxPolicy,
    opts: &SeatbeltProfileOptions,
) -> Result<SeatbeltProfile, SeatbeltProfileError> {
    let aliases = normalize_aliases(&opts.aliases)?;
    let mut roots = policy
        .writable_roots()
        .iter()
        .map(|path| normalize_with_aliases(path, &aliases))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if opts.scratch {
        roots.extend(SCRATCH_ROOTS.map(PathBuf::from));
    }
    let protected = policy
        .read_only_subpaths()
        .iter()
        .map(|path| normalize_with_aliases(path, &aliases))
        .collect::<Result<BTreeSet<_>, _>>()?;

    let mut text = String::from(BASE_POLICY);
    let mut definitions = Vec::new();
    text.push_str("\n; allow read-only file operations\n(allow file-read*)\n");
    let protected_ancestors = add_write_rules(&mut text, &mut definitions, &roots, &protected);

    // The vendored platform defaults also grant syslog socket access. Move that
    // rule into the gated section so the platform section is identical in both modes.
    let platform_defaults = opts.platform_defaults.then(|| {
        PLATFORM_DEFAULTS
            .split_once(PLATFORM_SYSLOG_RULE)
            .expect("vendored platform defaults contain the syslog rule")
    });
    if opts.network && policy.network_access() {
        text.push_str("\n(allow network-outbound)\n(allow network-inbound)\n");
        text.push_str(NETWORK_POLICY);
        if platform_defaults.is_some() {
            text.push_str(PLATFORM_SYSLOG_RULE);
        }
    }
    text.push('\n');
    text.push_str(PREFERENCES_POLICY);
    if let Some((before, after)) = platform_defaults {
        text.push('\n');
        text.push_str(before);
        text.push_str(after);
        text.push_str("\n(allow file-read* (subpath \"/Applications\"))\n");
    }

    text.push_str("\n(deny mach-lookup (xpc-service-name-prefix \"\"))\n");
    for (index, ancestor) in protected_ancestors.into_iter().enumerate() {
        add_unlink_deny(
            &mut text,
            &mut definitions,
            ancestor,
            format!("PROTECTED_ANCESTOR_{index}"),
        );
    }
    text.push_str("(deny system-fcntl (fcntl-command 80 110))\n");
    text.push_str(&format!(
        "(deny file-ioctl (ioctl-command {TIOCSTI_IOCTL_COMMAND}))\n"
    ));
    Ok(SeatbeltProfile { text, definitions })
}

fn add_write_rules<'a>(
    text: &mut String,
    definitions: &mut Vec<(String, String)>,
    roots: &'a BTreeSet<PathBuf>,
    protected: &'a BTreeSet<PathBuf>,
) -> BTreeSet<&'a Path> {
    let mut protected_ancestors = BTreeSet::new();
    // Ordered roots place each ancestor before its descendants. A later grant
    // cannot reopen an earlier root's anchor, since it only matches a descendant.
    for (index, root) in roots.iter().enumerate() {
        let root_string = sbpl_string(root);
        let mut exclusions = protected
            .iter()
            .filter(|path| path.starts_with(root) || root.starts_with(path))
            .peekable();
        if exclusions.peek().is_none() {
            text.push_str(&format!("(allow file-write* (subpath {root_string}))\n"));
        } else {
            text.push_str(&format!(
                "(allow file-write*\n  (require-all\n    (subpath {root_string})\n"
            ));
            for path in exclusions {
                let exclusion = sbpl_string(path);
                text.push_str(&format!(
                    "    (require-not (literal {exclusion}))\n    (require-not (subpath {exclusion}))\n"
                ));
                // Deny relocating protected descendants under a different name.
                // Writable roots already receive their own unlink deny.
                protected_ancestors.extend(
                    path.ancestors()
                        .skip(1)
                        .take_while(|ancestor| ancestor.starts_with(root))
                        .filter(|ancestor| !roots.contains(*ancestor)),
                );
            }
            text.push_str("  ))\n");
        }
        add_unlink_deny(text, definitions, root, format!("WRITABLE_ROOT_{index}"));
    }
    protected_ancestors
}

fn add_unlink_deny(
    text: &mut String,
    definitions: &mut Vec<(String, String)>,
    path: &Path,
    key: String,
) {
    let value = path.to_str().expect("validated UTF-8 path");
    // Keep each definition in KEY=VALUE form. Paths with whitespace or '='
    // can use the same inline SBPL quoting as the write filters.
    let matcher = if value.contains('=') || value.chars().any(char::is_whitespace) {
        sbpl_string(path)
    } else {
        let matcher = format!("(param \"{key}\")");
        definitions.push((key, value.to_owned()));
        matcher
    };
    text.push_str(&format!(
        "(deny file-write-unlink (require-all (literal {matcher}) (vnode-type DIRECTORY)))\n"
    ));
}

fn sbpl_string(path: &Path) -> String {
    let path = path.to_str().expect("validated UTF-8 path");
    let mut result = String::with_capacity(path.len() + 2);
    result.push('"');
    for character in path.chars() {
        if matches!(character, '"' | '\\') {
            result.push('\\');
        }
        result.push(character);
    }
    result.push('"');
    result
}
