//! Post-exit diagnostics. Child output is evidence for display and review only.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::execution_policy::{case_insensitive_filesystem, normalize_lexical, path_is_within};
use crate::proxy::{ProxyDenial, ProxyDenialReason, canonical_domain};
use crate::{ExecutionPolicy, ExecutionStatus, NetworkPolicy, SandboxType, resolve_real_path};

/// The source of a sandbox denial diagnosis.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DenialEvidence {
    /// A structured denial from the host-side managed proxy for this command.
    ManagedProxy,
    /// The operating system confirmed a bad-system-call signal.
    ExitSignal,
    /// The caller also observed an operating system permission error.
    OsError(io::ErrorKind),
    /// Command stderr and the policy indicate a probable denial.
    Stderr,
}

/// The policy boundary implicated by a failed command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SandboxViolationKind {
    ReadDenied {
        path: PathBuf,
    },
    WriteDenied {
        path: PathBuf,
    },
    NetworkDomainDenied {
        domain: Option<String>,
        port: Option<u16>,
        reason: ProxyDenialReason,
    },
    NetworkDisabled {
        domain: Option<String>,
        port: Option<u16>,
    },
    SyscallDenied,
    SymlinkEscape {
        path: PathBuf,
        resolved: PathBuf,
    },
}

/// The narrow permission to present for host approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RetryPermission {
    WriteDirectory(PathBuf),
    ConnectDomain { domain: String, port: u16 },
}

/// An approval request to retry the same command once.
///
/// This is diagnostic data. Recheck the target and the effective policy, including hard denials,
/// before applying an approved request. A failed command may already have produced side effects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SuggestedRetry {
    pub permission: RetryPermission,
}

/// A structured diagnostic card, suitable for rendering with [`fmt::Display`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SandboxViolation {
    pub kind: SandboxViolationKind,
    pub evidence: DenialEvidence,
    pub sandbox_type: SandboxType,
    pub policy: &'static str,
    pub exit_code: i32,
    /// A caller-supplied, pre-redacted command label.
    pub command: Option<String>,
    pub suggested_retry: Option<SuggestedRetry>,
}

impl fmt::Display for SandboxViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match self.evidence {
            DenialEvidence::ManagedProxy | DenialEvidence::ExitSignal => "Sandbox denial",
            DenialEvidence::OsError(_) | DenialEvidence::Stderr => "Possible sandbox denial",
        };
        write!(
            f,
            "{status} ({} / {}, exit {})",
            self.policy,
            self.sandbox_type.as_str(),
            self.exit_code
        )?;
        if let Some(command) = &self.command {
            write!(f, " for {command:?}")?;
        }
        match &self.kind {
            SandboxViolationKind::ReadDenied { path } => write!(f, ". Read blocked at {path:?}.")?,
            SandboxViolationKind::WriteDenied { path } => {
                write!(f, ". Write blocked at {path:?}.")?
            }
            SandboxViolationKind::NetworkDomainDenied {
                domain,
                port,
                reason,
            } => {
                if let Some(domain) = domain {
                    write!(f, ". Managed proxy blocked {domain}")?;
                    if let Some(port) = port {
                        write!(f, ":{port}")?;
                    }
                } else {
                    write!(f, ". Managed proxy blocked the requested destination")?;
                }
                let reason = match reason {
                    ProxyDenialReason::NotAllowed => "no matching allow rule",
                    ProxyDenialReason::ExplicitlyDenied => "matched a deny rule",
                    ProxyDenialReason::IneligibleDestination => "destination address is ineligible",
                    ProxyDenialReason::BlockedProtocol => "protocol is blocked",
                };
                write!(f, " ({reason}).")?;
            }
            SandboxViolationKind::NetworkDisabled { domain, port } => {
                write!(f, ". Direct network access is disabled")?;
                if let Some(domain) = domain {
                    write!(f, " for {domain}")?;
                    if let Some(port) = port {
                        write!(f, ":{port}")?;
                    }
                }
                write!(f, ".")?;
            }
            SandboxViolationKind::SyscallDenied => write!(f, ". A restricted system call failed.")?,
            SandboxViolationKind::SymlinkEscape { path, resolved } => write!(
                f,
                ". Symbolic link {path:?} resolves outside the permitted paths to {resolved:?}."
            )?,
        }
        if let Some(retry) = &self.suggested_retry {
            match &retry.permission {
                RetryPermission::WriteDirectory(path) => {
                    write!(
                        f,
                        " Request approval to write within {path:?} for one retry."
                    )?;
                }
                RetryPermission::ConnectDomain { domain, port } => {
                    write!(
                        f,
                        " Request approval for managed access to {domain}:{port} for one retry."
                    )?;
                }
            }
        }
        Ok(())
    }
}

/// Evidence captured for a single command execution.
#[derive(Clone, Copy, Debug)]
pub struct DenialInput<'a> {
    pub status: &'a ExecutionStatus,
    pub stderr: &'a str,
    pub os_error: Option<&'a io::Error>,
    /// Use only evidence correlated by the host to this execution.
    pub proxy_denial: Option<&'a ProxyDenial>,
    /// Supply a pre-redacted label if the card should identify the command.
    pub command: Option<&'a str>,
}

impl<'a> DenialInput<'a> {
    pub fn new(status: &'a ExecutionStatus, stderr: &'a str) -> Self {
        Self {
            status,
            stderr,
            os_error: None,
            proxy_denial: None,
            command: None,
        }
    }
}

/// Attribute a confirmed failure if the evidence agrees with the effective policy.
///
/// Heuristics deliberately leave ambiguous errors unclassified. Diagnostic stderr can be forged by
/// a command. It never supplies a managed proxy denial or authorization to relax a policy.
pub fn classify_denial(
    sandbox_type: SandboxType,
    policy: &ExecutionPolicy,
    input: DenialInput<'_>,
) -> Option<SandboxViolation> {
    let exit_code = input.status.exit_code()?;
    if exit_code == 0 || !sandbox_type.is_sandboxed() || !policy.policy().requires_sandbox() {
        return None;
    }
    let network = policy.policy().network_policy();
    let card = |kind, evidence, permission: Option<RetryPermission>| SandboxViolation {
        kind,
        evidence,
        sandbox_type,
        policy: policy.policy().label(),
        exit_code,
        command: input
            .command
            .map(|command| command.chars().take(512).collect()),
        suggested_retry: permission.map(|permission| SuggestedRetry { permission }),
    };

    if matches!(network, NetworkPolicy::ProxyOnly { .. })
        && let Some(denial) = input.proxy_denial
    {
        let domain = denial
            .domain
            .as_deref()
            .and_then(|domain| canonical_domain(domain).ok());
        let port = denial.port;
        let permission = match (&domain, port, &denial.reason) {
            (Some(domain), Some(port @ (80 | 443)), ProxyDenialReason::NotAllowed) => {
                Some(RetryPermission::ConnectDomain {
                    domain: domain.clone(),
                    port,
                })
            }
            _ => None,
        };
        return Some(card(
            SandboxViolationKind::NetworkDomainDenied {
                domain,
                port,
                reason: denial.reason,
            },
            DenialEvidence::ManagedProxy,
            permission,
        ));
    }

    let linux = matches!(
        sandbox_type,
        SandboxType::LinuxBubblewrap | SandboxType::LinuxLandlock
    );
    if linux && is_bad_syscall_signal(input.status.signal()) {
        return Some(card(
            SandboxViolationKind::SyscallDenied,
            DenialEvidence::ExitSignal,
            None,
        ));
    }
    let os_error = input.os_error.map(io::Error::kind).filter(|kind| {
        matches!(
            kind,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
        )
    });
    let evidence = os_error.map_or(DenialEvidence::Stderr, DenialEvidence::OsError);
    // Put a ceiling on diagnostic work and skip oversized lines from untrusted output.
    let start = input
        .stderr
        .ceil_char_boundary(input.stderr.len().saturating_sub(64 * 1024));
    for line in input.stderr[start..]
        .lines()
        .filter(|line| line.len() <= 4096)
        .rev()
    {
        let lower = line.to_ascii_lowercase();
        let failure = PermissionFailure::from_line(&lower, os_error);
        if linux && syscall_failure(&lower, failure, exit_code) {
            return Some(card(SandboxViolationKind::SyscallDenied, evidence, None));
        }
        if !matches!(network, NetworkPolicy::FullAccess) && network_failure(&lower, failure) {
            let (domain, port) = curl_target(&lower);
            return Some(card(
                SandboxViolationKind::NetworkDisabled { domain, port },
                evidence,
                None,
            ));
        }
        if let Some(failure) = failure
            && let Some(path) = diagnostic_path(line, failure.marker)
            && let Some((kind, permission)) =
                filesystem_failure(sandbox_type, policy, &path, &lower, failure)
        {
            return Some(card(kind, evidence, permission));
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn is_bad_syscall_signal(signal: Option<i32>) -> bool {
    signal == Some(libc::SIGSYS)
}

#[cfg(not(target_os = "linux"))]
fn is_bad_syscall_signal(_signal: Option<i32>) -> bool {
    false
}

#[derive(Clone, Copy)]
struct PermissionFailure {
    marker: Option<(usize, usize)>,
    read_only: bool,
}

impl PermissionFailure {
    fn from_line(line: &str, error: Option<io::ErrorKind>) -> Option<Self> {
        for (markers, read_only) in [
            (
                &[
                    "read-only file system",
                    "只读文件系统",
                    "erofs",
                    "os error 30)",
                    "[errno 30]",
                ][..],
                true,
            ),
            (
                &[
                    "permission denied",
                    "operation not permitted",
                    "access is denied",
                    "access denied",
                    "权限不够",
                    "权限不足",
                    "拒绝访问",
                    "不允许的操作",
                    "不允许操作",
                    "不被允许的操作",
                    "eacces",
                    "eperm",
                    "os error 13)",
                    "os error 1)",
                    "[errno 13]",
                    "[errno 1]",
                ][..],
                false,
            ),
        ] {
            if let Some((index, marker)) = markers.iter().find_map(|marker| {
                line.match_indices(marker).find(|(index, marker)| {
                    let (before, after) = (&line[..*index], &line[index + marker.len()..]);
                    // A permission phrase inside a quoted path is not a permission error.
                    !before.ends_with(['/', '\\', '\'', '"', '‘'])
                        && !after.starts_with(['/', '\\', '\'', '"', '’'])
                        && !before.ends_with(|c: char| c.is_ascii_alphanumeric())
                        && !after.starts_with(|c: char| c.is_ascii_alphanumeric())
                })
            }) {
                return Some(Self {
                    marker: Some((index, marker.len())),
                    read_only,
                });
            }
        }
        error.map(|kind| Self {
            marker: None,
            read_only: kind == io::ErrorKind::ReadOnlyFilesystem,
        })
    }
}

fn syscall_failure(line: &str, failure: Option<PermissionFailure>, exit_code: i32) -> bool {
    #[cfg(target_os = "linux")]
    if exit_code == 128 + libc::SIGSYS && line.contains("bad system call") {
        return true;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = exit_code;
    failure.is_some()
        && (line.contains("seccomp")
            || line.starts_with("unshare: unshare failed:")
            || line.starts_with("strace: ") && line.contains("ptrace("))
}

fn network_failure(line: &str, failure: Option<PermissionFailure>) -> bool {
    [
        "network is unreachable",
        "network is down",
        "could not resolve host:",
        "temporary failure in name resolution",
        "name or service not known",
        "网络不可达",
    ]
    .iter()
    .any(|message| line.contains(message))
        || line.starts_with("curl: (7) failed to connect to ")
        || failure.is_some()
            && (["connect(", "socket("]
                .iter()
                .any(|operation| line.contains(operation))
                && line.contains("af_inet")
                || ["failed to connect to", "couldn't connect to"]
                    .iter()
                    .any(|operation| line.contains(operation)))
}

fn curl_target(line: &str) -> (Option<String>, Option<u16>) {
    if let Some(host) = line.strip_prefix("curl: (6) could not resolve host: ") {
        return (canonical_domain(host.trim()).ok(), None);
    }
    let Some((host, rest)) = line
        .strip_prefix("curl: (7) failed to connect to ")
        .and_then(|target| target.split_once(" port "))
    else {
        return (None, None);
    };
    let domain = canonical_domain(host).ok();
    let port = rest
        .split_ascii_whitespace()
        .next()
        .and_then(|port| port.trim_end_matches(':').parse().ok());
    (domain, port)
}

fn diagnostic_path(line: &str, marker: Option<(usize, usize)>) -> Option<PathBuf> {
    let (before, after) = match marker {
        Some((index, length)) => (&line[..index], &line[index + length..]),
        None => (line, ""),
    };
    let before = before.trim_end_matches([':', ' ', '\t', '(']);
    let quoted = |field: &str| quoted_path(field).map(PathBuf::from);
    quoted(before)
        .or_else(|| quoted(after))
        .or_else(|| {
            let (_, field) = before.rsplit_once(": ")?;
            unquoted_path(field).or_else(|| {
                WRITE_DIAGNOSTICS.iter().find_map(|operation| {
                    // Retain the original capitalization of the reported path.
                    let prefix = field.get(..operation.len())?;
                    if prefix.eq_ignore_ascii_case(operation) {
                        return unquoted_path(&field[operation.len()..]);
                    }
                    None
                })
            })
        })
        .or_else(|| after.strip_prefix(": ").and_then(unquoted_path))
}

fn quoted_path(text: &str) -> Option<&str> {
    for (start, end) in [('‘', '’'), ('\'', '\''), ('"', '"')] {
        let Some((text, tail)) = text.rsplit_once(end) else {
            continue;
        };
        let Some((_, path)) = text.rsplit_once(start) else {
            continue;
        };
        if tail.trim().is_empty() && !path.is_empty() && !path.chars().any(char::is_control) {
            return Some(path);
        }
    }
    None
}

fn unquoted_path(field: &str) -> Option<PathBuf> {
    let field = field.trim();
    let path = Path::new(field);
    (!field.is_empty()
        && !field.chars().any(char::is_control)
        && !field.contains(['\'', '"', '=', '<', '>', '|'])
        && (path.is_absolute() || !field.chars().any(char::is_whitespace)))
    .then(|| path.to_path_buf())
}

fn filesystem_failure(
    sandbox_type: SandboxType,
    policy: &ExecutionPolicy,
    path: &Path,
    line: &str,
    failure: PermissionFailure,
) -> Option<(SandboxViolationKind, Option<RetryPermission>)> {
    let path = std::path::absolute(policy.cwd().join(path)).ok()?;
    let lexical = normalize_lexical(&path);
    let resolved = resolve_real_path(&path).ok()?;
    let write = failure.read_only || write_operation(line);
    let read_error = policy
        .policy()
        .check_read_paths(policy.cwd(), std::slice::from_ref(&path))
        .err();
    let unreadable = read_error.is_some_and(|error| error.code == "UNREADABLE_PATH");
    let write_error = if write {
        policy.check_write_path(&path).err()
    } else {
        None
    };
    let write_denial = write_error.as_ref().filter(|error| {
        matches!(
            error.code,
            "OUTSIDE_WORKSPACE" | "READ_ONLY" | "UNREADABLE_PATH"
        ) || error.code == "PROTECTED_PATH" && sandbox_type.enforces_read_only_subpaths()
    });
    if !unreadable && write_denial.is_none() {
        return None;
    }
    let insensitive = case_insensitive_filesystem();
    let leaves_root = |root: &Path| {
        let root = policy.cwd().join(root);
        let Ok(root) = std::path::absolute(root) else {
            return false;
        };
        let Ok(real_root) = resolve_real_path(&root) else {
            return false;
        };
        path_is_within(&normalize_lexical(&root), &lexical, insensitive)
            && !path_is_within(&real_root, &resolved, insensitive)
    };
    if lexical != resolved
        && std::iter::once(Path::new(""))
            .chain(
                policy
                    .policy()
                    .writable_roots()
                    .iter()
                    .map(PathBuf::as_path),
            )
            .any(leaves_root)
    {
        return Some((
            SandboxViolationKind::SymlinkEscape {
                path: lexical,
                resolved,
            },
            None,
        ));
    }
    if write {
        let permission = write_denial
            .filter(|error| {
                sandbox_type.enforces_read_only_subpaths()
                    && matches!(error.code, "OUTSIDE_WORKSPACE" | "READ_ONLY")
                    && !unreadable
            })
            .and_then(|_| writable_retry_scope(policy, &resolved));
        Some((
            SandboxViolationKind::WriteDenied { path: lexical },
            permission,
        ))
    } else {
        Some((SandboxViolationKind::ReadDenied { path: lexical }, None))
    }
}

const WRITE_DIAGNOSTICS: &[&str] = &[
    "cannot create ",
    "can't create ",
    "unable to create ",
    "cannot touch ",
    "cannot write ",
    "unable to write ",
    "write file ",
    "无法创建",
    "无法写入",
];

fn write_operation(line: &str) -> bool {
    let program = line
        .split_once(": ")
        .and_then(|(program, _)| Path::new(program).file_name()?.to_str());
    matches!(
        program,
        Some("touch" | "mkdir" | "rmdir" | "rm" | "chmod" | "chown" | "ln" | "mv")
    ) || WRITE_DIAGNOSTICS
        .iter()
        .any(|operation| line.contains(operation))
}

fn writable_retry_scope(policy: &ExecutionPolicy, resolved: &Path) -> Option<RetryPermission> {
    let dir = resolved.parent()?;
    // An immediate, existing parent is the narrowest concrete directory rule we can propose.
    // Avoid filesystem roots and any directory containing a protected read path.
    if dir.parent().is_none() || !dir.is_dir() {
        return None;
    }
    if resolved.components().any(|component| {
        crate::DEFAULT_PROTECTED_SUBDIR_NAMES.iter().any(|name| {
            component
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
        })
    }) {
        return None;
    }
    let insensitive = case_insensitive_filesystem();
    let overlaps = |protected: &Path| {
        path_is_within(dir, protected, insensitive) || path_is_within(protected, dir, insensitive)
    };
    let blocked = policy
        .policy()
        .unreadable_path_variants(policy.cwd())
        .ok()?;
    if blocked.iter().any(|blocked| overlaps(blocked))
        || policy.policy().read_only_subpaths().iter().any(|blocked| {
            resolve_real_path(&policy.cwd().join(blocked)).map_or(true, |path| overlaps(&path))
        })
    {
        return None;
    }
    Some(RetryPermission::WriteDirectory(dir.to_path_buf()))
}

#[cfg(test)]
mod tests;
