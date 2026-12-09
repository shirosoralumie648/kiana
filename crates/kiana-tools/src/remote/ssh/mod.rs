//! SSH host trust, platform detection, and deployment of the remote kiana-env daemon.
//!
//! SSH commands use the target's dedicated known-hosts file. Scanning and accepting a host key
//! are separate operations so callers can verify a fingerprint before trusting it.
//! Platform detection normally uses POSIX shell commands. The PowerShell probe requires evidence
//! of a Windows shell or a missing POSIX shell after authentication.
//!
//! Daemon deployment verifies the SHA-256 hash before moving a freshly uploaded binary into
//! place. An existing binary with the matching hash is reused. [`connect_ssh`] probes and deploys
//! before returning, while [`ssh_connection`] waits for the first request. Both start the daemon
//! and complete the protocol handshake on demand.
//!
//! [`SshOperationControl`] reports lifecycle stages and uploaded bytes, and accepts cancellation
//! during initialization. Separate SSH processes handle each step and are terminated on timeout
//! or cancellation. Errors identify the operation and connection target with redacted details.

mod arguments;
mod connection;
mod daemon;
mod error;
mod host_key;
mod platform;
mod process;
mod progress;
mod shell;

#[cfg(test)]
mod tests;

use std::sync::{Mutex, MutexGuard};

pub use arguments::{SshTarget, ssh_arguments, ssh_arguments_with};
pub use connection::{ConnectedSsh, SshConnectOptions, SshConnection, connect_ssh, ssh_connection};
pub use daemon::{deploy_daemon, deploy_daemon_with_control, local_daemon, packaged_daemon};
pub use error::{HostKeyChangedError, HostKeyUnknownError, SshError, SshFailure};
pub use host_key::{accept_host_key, forget_host_key, scan_host_key};
pub use platform::{
    RemoteArch, RemotePlatform, RemotePlatformName, RemoteShell, detect_platform,
    detect_platform_with_control,
};
pub use progress::{SshOperationControl, SshProgress, SshProgressCallback, SshProgressStage};

/// 取锁守卫；mutex 被 poison 时继续使用内部数据。
///
/// poison 只可能来自持锁线程 panic。本模块的临界区都很短（追加读取缓冲、克隆缓存、查锁表），
/// 继续工作比让一次 panic 永久毒化整条 SSH 路径更合适，所以不复用 `unwrap`。
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// JS 正则 `\s` 的字符集（含 BOM；Rust 的 `char::is_whitespace` 不含 U+FEFF）。
fn is_js_space(character: char) -> bool {
    matches!(
        character,
        ' ' | '\t' | '\n' | '\u{000b}' | '\u{000c}' | '\r' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// JS 的 `String.prototype.trim()`：去掉两端的空白（`is_js_space`；不含 U+0085，含 U+FEFF）。
fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// JS 的 `text.trim().split(/\s+/)`：按 `\s` 的连续片段切分，丢掉空片段。
fn js_whitespace_fields(text: &str) -> Vec<&str> {
    js_trim(text)
        .split(is_js_space)
        .filter(|field| !field.is_empty())
        .collect()
}
