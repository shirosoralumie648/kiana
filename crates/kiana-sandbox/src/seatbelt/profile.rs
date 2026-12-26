//! 将沙箱策略降为固定顺序的 SBPL 规则和路径参数。
//!
//! 可写根校验符号链接，敏感路径与只读例外同时覆盖配置路径和真实路径。

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::{SandboxPolicy, normalize_lexical, resolve_real_path};

const BASE_POLICY: &str = include_str!("seatbelt_base_policy.sbpl");
const NETWORK_POLICY: &str = include_str!("seatbelt_network_policy.sbpl");
const PREFERENCES_POLICY: &str = include_str!("seatbelt_preferences_policy.sbpl");
const PLATFORM_DEFAULTS: &str = include_str!("seatbelt_read_only_platform_defaults.sbpl");
const PLATFORM_SYSLOG_RULE: &str = concat!(
    "; Allow IPC to the syslog socket for logging.\n",
    "(allow network-outbound (literal \"/private/var/run/syslog\"))\n\n",
);

const DEFAULT_ALIASES: [(&str, &str); 2] = [("/tmp", "/private/tmp"), ("/var", "/private/var")];
const HOST_SCRATCH_ROOTS: [&str; 2] = ["/private/tmp", "/private/var/tmp"];

// Codex formats libc::TIOCSTI on macOS. The profile targets Darwin even on Linux.
const TIOCSTI_IOCTL_COMMAND: u64 = 0x8001_7472;

/// SBPL 路径校验失败。
#[derive(Debug)]
pub enum SeatbeltProfileError {
    /// 路径为空、含控制字符或无效 UTF-8。
    InvalidPath { path: PathBuf },
    /// 路径不是绝对路径。
    NotAbsolute { path: PathBuf },
    /// 别名替换无法收敛。
    AliasCycle { path: PathBuf },
    /// 可写根穿过了未获信任的符号链接。
    WritableRootSymlink {
        path: PathBuf,
        symlink: PathBuf,
        resolved: Option<PathBuf>,
    },
    /// 无法检查路径的真实位置。
    PathUnresolved {
        path: PathBuf,
        component: Option<PathBuf>,
        source: io::Error,
    },
    /// 无法从当前工作目录解析禁止读取的路径。
    UnreadablePathUnresolved { cwd: PathBuf, source: io::Error },
    /// 无法获取进程的工作目录。
    WorkingDirectoryUnavailable { source: io::Error },
}

impl fmt::Display for SeatbeltProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path } => write!(
                f,
                "Reason: Seatbelt paths must be non-empty UTF-8 without control characters.\n\
                 Context: Invalid policy path {path:?}.\n\
                 Next Action: Replace it with the full path of an existing directory. Run `pwd -P` there to copy the path.",
            ),
            Self::NotAbsolute { path } => write!(
                f,
                "Reason: Seatbelt paths must be absolute.\n\
                 Context: Relative policy path {path:?}.\n\
                 Next Action: Run `pwd -P` from the intended directory and use that absolute path.",
            ),
            Self::AliasCycle { path } => write!(
                f,
                "Reason: Seatbelt could not resolve the configured path aliases.\n\
                 Context: Alias expansion for {path:?} did not converge.\n\
                 Next Action: Run `pwd -P` from the intended directory and use that path directly in the policy.",
            ),
            Self::WritableRootSymlink {
                path,
                symlink,
                resolved,
            } => {
                writeln!(
                    f,
                    "Reason: Seatbelt writable roots may not traverse symbolic links."
                )?;
                write!(f, "Context: Writable root {path:?} traverses {symlink:?}.")?;
                if let Some(resolved) = resolved {
                    write!(f, " Canonical path {resolved:?}.")?;
                    if let Some(argument) = shell_path(resolved) {
                        return write!(
                            f,
                            "\nNext Action: Replace the affected writable root with its canonical path in `sandbox.filesystem.writableRoots`, or pass `--add-dir {argument}` in place of the old argument.",
                        );
                    }
                }
                f.write_str("\nNext Action: Choose a writable directory you can reach without a symbolic link. Run `pwd -P` there and use the resulting path.")
            }
            Self::PathUnresolved {
                path,
                component,
                source,
            } => {
                writeln!(f, "Reason: Seatbelt could not resolve a policy path.")?;
                write!(f, "Context: Policy path {path:?}")?;
                if let Some(component) = component {
                    write!(f, " at {component:?}")?;
                }
                writeln!(f, ". {source}.")?;
                if let Some(argument) = shell_path(component.as_deref().unwrap_or(path)) {
                    write!(
                        f,
                        "Next Action: Run `ls -ld -- {argument}` to check the entry, then correct the policy path."
                    )
                } else {
                    f.write_str("Next Action: Run `pwd -P` from an accessible directory and use that path in the policy.")
                }
            }
            Self::UnreadablePathUnresolved { cwd, source } => write!(
                f,
                "Reason: Seatbelt could not resolve a path that should be blocked from reading.\n\
                 Context: Read policy paths were resolved from {cwd:?}. {source}.\n\
                 Next Action: Run `pwd -P` from the intended parent directory and correct the failing path.",
            ),
            Self::WorkingDirectoryUnavailable { source } => write!(
                f,
                "Reason: Seatbelt could not read the current directory.\n\
                 Context: Kiana could not determine the working directory. {source}.\n\
                 Next Action: Run `cd ~` and reopen an accessible workspace directory.",
            ),
        }
    }
}

impl std::error::Error for SeatbeltProfileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::PathUnresolved { source, .. }
            | Self::UnreadablePathUnresolved { source, .. }
            | Self::WorkingDirectoryUnavailable { source } => Some(source),
            _ => None,
        }
    }
}

impl SeatbeltProfileError {
    fn unresolved(path: &Path, source: io::Error) -> Self {
        Self::PathUnresolved {
            path: path.to_path_buf(),
            component: None,
            source,
        }
    }
}

pub(super) fn working_directory() -> Result<PathBuf, SeatbeltProfileError> {
    std::env::current_dir()
        .map_err(|source| SeatbeltProfileError::WorkingDirectoryUnavailable { source })
}

fn path_text(path: &Path) -> Option<&str> {
    path.to_str()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

fn shell_path(path: &Path) -> Option<String> {
    path_text(path).map(|text| format!("'{}'", text.replace('\'', "'\\''")))
}

/// 组合 Seatbelt profile 的选项。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatbeltProfileOptions {
    /// 是否允许策略中的网络授权进入 profile。
    pub network: bool,
    /// 当启动器提供私有 scratch 目录时允许其写入。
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
    if path_text(path).is_none() {
        return Err(SeatbeltProfileError::InvalidPath {
            path: path.to_path_buf(),
        });
    }
    if !path.is_absolute() {
        return Err(SeatbeltProfileError::NotAbsolute {
            path: path.to_path_buf(),
        });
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
    configured_path: &Path,
    aliases: &[(PathBuf, PathBuf)],
) -> Result<PathBuf, SeatbeltProfileError> {
    let mut path = normalize_path(configured_path)?;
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
    Err(SeatbeltProfileError::AliasCycle {
        path: configured_path.to_path_buf(),
    })
}

/// 生成固定段落顺序的 Seatbelt profile。
///
/// 每条写入授权保留与它重叠的只读例外。路径校验失败时返回错误。
pub fn build_profile(
    policy: &SandboxPolicy,
    opts: &SeatbeltProfileOptions,
) -> Result<SeatbeltProfile, SeatbeltProfileError> {
    let cwd = working_directory()?;
    build_profile_with_scratch(policy, opts, &cwd, None)
}

pub(super) fn build_profile_with_scratch(
    policy: &SandboxPolicy,
    opts: &SeatbeltProfileOptions,
    cwd: &Path,
    scratch: Option<&Path>,
) -> Result<SeatbeltProfile, SeatbeltProfileError> {
    let aliases = normalize_aliases(&opts.aliases)?;
    let git = crate::git_worktree::access(policy, cwd);
    let mut roots = policy
        .writable_roots()
        .iter()
        .chain(&git.writable)
        .map(|path| writable_root(path, &aliases))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if let Some(scratch) = scratch.filter(|_| opts.scratch) {
        roots.insert(writable_root(scratch, &aliases)?);
    }
    let protected = policy
        .read_only_subpaths()
        .iter()
        .filter(|path| !git.relaxed.contains(*path))
        .chain(&git.read_only)
        .cloned()
        .collect::<Vec<_>>();
    let protected = path_variants(&protected, &aliases)?;
    let readable = path_variants(policy.readable_paths(), &aliases)?;
    let unreadable = policy
        .unreadable_path_variants(cwd)
        .map_err(|source| SeatbeltProfileError::UnreadablePathUnresolved {
            cwd: cwd.to_path_buf(),
            source,
        })?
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
    let cwd =
        resolve_real_path(cwd).map_err(|source| SeatbeltProfileError::unresolved(cwd, source))?;
    let cwd = normalize_with_aliases(&cwd, &aliases)?;
    add_host_scratch_denies(&mut text, &roots, &cwd, &readable);
    add_unreadable_denies(&mut text, &roots, &unreadable);
    text.push_str("(deny system-fcntl (fcntl-command 80 110))\n");
    text.push_str(&format!(
        "(deny file-ioctl (ioctl-command {TIOCSTI_IOCTL_COMMAND}))\n"
    ));
    Ok(SeatbeltProfile { text, definitions })
}

fn writable_root(
    path: &Path,
    aliases: &[(PathBuf, PathBuf)],
) -> Result<PathBuf, SeatbeltProfileError> {
    let normalized = normalize_with_aliases(path, aliases)?;
    validate_writable_root(path, path, aliases)?;
    if normalized != path {
        validate_writable_root(path, &normalized, aliases)?;
    }
    Ok(normalized)
}

fn validate_writable_root(
    path: &Path,
    candidate: &Path,
    aliases: &[(PathBuf, PathBuf)],
) -> Result<(), SeatbeltProfileError> {
    let ancestors: Vec<_> = candidate.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        if aliases
            .iter()
            .any(|(source, target)| source != target && source == ancestor)
        {
            continue;
        }
        let source = match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() => continue,
            Ok(metadata) if metadata.is_symlink() => {
                return Err(SeatbeltProfileError::WritableRootSymlink {
                    path: path.to_path_buf(),
                    symlink: ancestor.to_path_buf(),
                    resolved: resolve_real_path(candidate).ok(),
                });
            }
            Ok(_) => io::Error::new(
                io::ErrorKind::NotADirectory,
                "writable root requires a directory",
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => error,
        };
        return Err(SeatbeltProfileError::PathUnresolved {
            path: path.to_path_buf(),
            component: Some(ancestor.to_path_buf()),
            source,
        });
    }
    Ok(())
}

fn path_variants(
    paths: &[PathBuf],
    aliases: &[(PathBuf, PathBuf)],
) -> Result<BTreeSet<PathBuf>, SeatbeltProfileError> {
    let mut variants = BTreeSet::new();
    for path in paths {
        variants.insert(normalize_with_aliases(path, aliases)?);
        let real = resolve_real_path(path)
            .map_err(|source| SeatbeltProfileError::unresolved(path, source))?;
        variants.insert(normalize_with_aliases(&real, aliases)?);
    }
    Ok(variants)
}

fn add_host_scratch_denies(
    text: &mut String,
    roots: &BTreeSet<PathBuf>,
    cwd: &Path,
    readable: &BTreeSet<PathBuf>,
) {
    for host_root in HOST_SCRATCH_ROOTS.map(Path::new) {
        let exceptions = roots.iter().map(PathBuf::as_path);
        add_scratch_deny(
            text,
            "file-read*",
            host_root,
            exceptions
                .clone()
                .chain([cwd])
                .chain(readable.iter().map(PathBuf::as_path)),
        );
        add_scratch_deny(text, "file-write*", host_root, exceptions.clone());
        add_scratch_deny(text, "network-outbound", host_root, exceptions);
    }
}

fn add_scratch_deny<'a>(
    text: &mut String,
    operation: &str,
    host_root: &Path,
    exceptions: impl IntoIterator<Item = &'a Path>,
) {
    let filter = |path| {
        let quoted = sbpl_string(path);
        let path_filter = format!("(require-any (literal {quoted}) (subpath {quoted}))");
        if operation == "network-outbound" {
            format!(
                "(require-any (remote unix-socket (literal {quoted})) (remote unix-socket (subpath {quoted})))"
            )
        } else {
            path_filter
        }
    };
    text.push_str(&format!(
        "(deny {operation}\n  (require-all\n    {}\n",
        filter(host_root)
    ));
    let mut exempted = BTreeSet::new();
    for exception in exceptions {
        if exception != host_root && exception.starts_with(host_root) && exempted.insert(exception)
        {
            text.push_str(&format!("    (require-not {})\n", filter(exception)));
        }
    }
    text.push_str("  ))\n");
}

fn add_unreadable_denies(
    text: &mut String,
    roots: &BTreeSet<PathBuf>,
    unreadable: &BTreeSet<PathBuf>,
) {
    text.push_str("\n; deny unreadable paths\n");
    let mut ancestors = BTreeSet::new();
    for path in unreadable {
        let quoted = sbpl_string(path);
        text.push_str(&format!(
            "(deny file-read* file-write* (literal {quoted}) (subpath {quoted}))\n\
             (deny network-outbound (remote unix-socket (literal {quoted})) (remote unix-socket (subpath {quoted})))\n"
        ));
        ancestors.extend(
            path.ancestors()
                .skip(1)
                .filter(|ancestor| roots.iter().any(|root| ancestor.starts_with(root))),
        );
    }
    for ancestor in ancestors {
        let quoted = sbpl_string(ancestor);
        text.push_str(&format!(
            "(deny file-write-unlink (require-all (literal {quoted}) (vnode-type DIRECTORY)))\n"
        ));
    }
    text.push_str("; end unreadable paths\n");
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
