//! 执行配置值中的命令替换。分别限制命令、输出及缓存容量，避免把敏感输出带入普通诊断。

use std::collections::HashMap;
use std::io;
use std::path::Path;
#[cfg(unix)]
use std::process::Stdio;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use kiana_sandbox::env_policy::{StdioEnvPolicy, process_env, sanitized_env};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt};
#[cfg(unix)]
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use super::{ConfigLayerSource, js_trim};

#[cfg(windows)]
use kiana_sandbox::{
    RelayedChild as HelperChild, SandboxManager, SandboxPolicy, SpawnOptions, StdioMode,
};

const MAX_COMMAND_BYTES: usize = 16 * 1024;
const MAX_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_CACHED_SECRET_BYTES: usize = 16 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;
const CACHE_TTL: Duration = Duration::from_secs(30);

type CacheKey = (ConfigLayerSource, [u8; 32]);

struct CachedSecret {
    serial: u64,
    expires_at: Instant,
    value: String,
}

impl Drop for CachedSecret {
    fn drop(&mut self) {
        clear_secret(&mut self.value);
    }
}

#[derive(Default)]
struct Cache {
    entries: HashMap<CacheKey, CachedSecret>,
    generation: u64,
    serial: u64,
}

fn cache() -> MutexGuard<'static, Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(|| Mutex::new(Cache::default()))
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

/// Wipe cached helper outputs and invalidate results from helpers still running.
pub fn clear_config_value_cache() {
    let mut cache = cache();
    cache.entries.clear();
    cache.generation = cache.generation.wrapping_add(1);
}

fn clear_secret(value: &mut String) {
    // SAFETY: replacing each byte with zero leaves valid UTF-8 at the end of the wipe.
    clear_bytes(unsafe { value.as_bytes_mut() });
    value.clear();
}

fn clear_bytes(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: The slice uniquely owns a valid byte. Volatile stores preserve the wipe.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

struct ExpireEntry {
    key: CacheKey,
    serial: u64,
}

impl Drop for ExpireEntry {
    fn drop(&mut self) {
        let mut cache = cache();
        if cache
            .entries
            .get(&self.key)
            .is_some_and(|entry| entry.serial == self.serial)
        {
            cache.entries.remove(&self.key);
        }
    }
}

fn remember(key: CacheKey, generation: u64, value: &str) {
    if value.len() > MAX_CACHED_SECRET_BYTES {
        return;
    }
    let (expiry, expires_at) = {
        let mut cache = cache();
        // A clear performed during execution invalidates this result for all later callers.
        if cache.generation != generation || cache.entries.contains_key(&key) {
            return;
        }
        if cache.entries.len() >= MAX_CACHE_ENTRIES {
            let oldest = cache
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at);
            if let Some(key) = oldest.map(|(key, _)| *key) {
                cache.entries.remove(&key);
            }
        }
        cache.serial = cache.serial.wrapping_add(1);
        let serial = cache.serial;
        let expires_at = Instant::now() + CACHE_TTL;
        cache.entries.insert(
            key,
            CachedSecret {
                serial,
                expires_at,
                value: value.to_owned(),
            },
        );
        (ExpireEntry { key, serial }, expires_at)
    };
    // Dropping this task during runtime shutdown also wipes its still-current entry.
    tokio::spawn(async move {
        tokio::time::sleep_until(expires_at.into()).await;
        drop(expiry);
    });
}

#[derive(Debug)]
pub(super) struct Failure {
    pub(super) message: &'static str,
    pub(super) exit_code: Option<i32>,
}

impl Failure {
    fn new(message: &'static str) -> Self {
        Self {
            message,
            exit_code: None,
        }
    }
}

fn helper_arguments(command: &str) -> Option<Vec<String>> {
    if command.len() > MAX_COMMAND_BYTES || command.contains(['\0', '\n', '\r']) {
        return None;
    }
    let mut args = Vec::new();
    let mut part = String::new();
    let mut chars = command.chars().peekable();
    let mut quote = None;
    let mut started = false;
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some(open), close) if open == close => quote = None,
            (None, '\'' | '"') => {
                quote = Some(ch);
                started = true;
            }
            (None, ' ') => {
                if started {
                    args.push(std::mem::take(&mut part));
                    started = false;
                }
            }
            // Preserve path separators, including Windows paths outside quotes.
            (None, '\\')
                if chars
                    .peek()
                    .is_some_and(|ch| matches!(*ch, ' ' | '\'' | '"')) =>
            {
                part.push(chars.next()?);
                started = true;
            }
            _ => {
                part.push(ch);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        args.push(part);
    }
    let executable = Path::new(args.first()?);
    if !executable.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if !executable
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    Some(args)
}

fn helper_environment() -> Vec<(String, String)> {
    let mut policy = StdioEnvPolicy::default();
    if cfg!(windows) {
        policy.extra_allow = [
            "SystemRoot",
            "WINDIR",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
    }
    let mut environment = sanitized_env(process_env(), [], &policy);
    environment.retain(|(name, value)| {
        name != "SHELL"
            && (name != "PATH" || std::env::split_paths(value).all(|path| path.is_absolute()))
    });
    environment.sort_unstable_by(|first, second| first.0.cmp(&second.0));
    environment
}

fn cache_key(
    source: ConfigLayerSource,
    command: &str,
    environment: &[(String, String)],
) -> CacheKey {
    let mut digest = Sha256::new();
    digest.update(command.as_bytes());
    for (name, value) in environment {
        // Environment names and values from the OS cannot contain NUL.
        digest.update([0]);
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(value.as_bytes());
    }
    (source, digest.finalize().into())
}

pub(super) async fn execute(
    command: &str,
    source: ConfigLayerSource,
    timeout: Duration,
    cancellation: Option<&CancellationToken>,
    cache_success: bool,
) -> Result<String, Failure> {
    if cancellation.is_some_and(CancellationToken::is_cancelled) {
        return Err(Failure::new("helper cancelled"));
    }
    if timeout.is_zero() {
        return Err(Failure::new("helper timed out"));
    }
    let args = helper_arguments(command)
        .ok_or_else(|| Failure::new("use an absolute executable path and literal arguments"))?;
    let environment = helper_environment();
    let cache_state = if cache_success {
        let key = cache_key(source, command, &environment);
        let mut cache = cache();
        let now = Instant::now();
        cache.entries.retain(|_, entry| entry.expires_at > now);
        if let Some(entry) = cache.entries.get(&key) {
            return Ok(entry.value.clone());
        }
        Some((key, cache.generation))
    } else {
        None
    };
    let operation = tokio::time::timeout(timeout, run_helper(&args, environment));
    let result = if let Some(cancellation) = cancellation {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(Failure::new("helper cancelled")),
            result = operation => result,
        }
    } else {
        operation.await
    };
    let value = result.map_err(|_| Failure::new("helper timed out"))??;
    if let Some((key, generation)) = cache_state {
        remember(key, generation, &value);
    }
    Ok(value)
}

struct SecretOutput(Vec<u8>);

impl Drop for SecretOutput {
    fn drop(&mut self) {
        clear_bytes(&mut self.0);
    }
}

async fn read_stdout(mut stdout: impl AsyncRead + Unpin) -> io::Result<SecretOutput> {
    let mut output = SecretOutput(vec![0; MAX_STDOUT_BYTES + 1]);
    let mut len = 0;
    while len < output.0.len() {
        let bytes_read = stdout.read(&mut output.0[len..]).await?;
        if bytes_read == 0 {
            output.0.truncate(len);
            return Ok(output);
        }
        len += bytes_read;
    }
    Err(io::Error::other("helper output limit exceeded"))
}

async fn run_helper(
    args: &[String],
    environment: Vec<(String, String)>,
) -> Result<String, Failure> {
    let mut helper = spawn_helper(args, environment)?;
    let child = helper.child_mut();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Failure::new("helper stdout unavailable"))?;
    let output = read_stdout(stdout)
        .await
        .map_err(|_| Failure::new("helper output read failed or exceeded its limit"))?;
    let status = wait_helper(&mut helper)
        .await
        .map_err(|_| Failure::new("helper wait failed"))?;
    if !status.success() {
        return Err(Failure {
            message: "helper failed",
            exit_code: status.code(),
        });
    }
    let text =
        std::str::from_utf8(&output.0).map_err(|_| Failure::new("helper output is not UTF-8"))?;
    let value = js_trim(text);
    if value.is_empty() || value.contains('\0') {
        return Err(Failure::new("helper returned no usable value"));
    }
    Ok(value.to_owned())
}

#[cfg(unix)]
struct HelperChild {
    child: Child,
    group: Option<libc::pid_t>,
}

#[cfg(unix)]
impl HelperChild {
    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

#[cfg(unix)]
impl Drop for HelperChild {
    fn drop(&mut self) {
        if let Some(group) = self.group {
            // SAFETY: setpgid gave the helper its own group; its PID has not been reaped.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
    }
}

#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "命令替换子进程需保留 shell 参数、环境透传与输出语义"
)]
fn spawn_helper(
    args: &[String],
    environment: Vec<(String, String)>,
) -> Result<HelperChild, Failure> {
    let executable = Path::new(&args[0]);
    let child = Command::new(executable)
        .args(&args[1..])
        .current_dir(executable.parent().unwrap_or(executable))
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .map_err(|_| Failure::new("helper could not be started"))?;
    let pid = child
        .id()
        .ok_or_else(|| Failure::new("helper process id unavailable"))?;
    Ok(HelperChild {
        child,
        group: Some(pid as libc::pid_t),
    })
}

#[cfg(unix)]
async fn wait_helper(helper: &mut HelperChild) -> io::Result<std::process::ExitStatus> {
    let status = helper.child.wait().await?;
    // After reaping the leader, its PID may be reused if the group is empty.
    helper.group = None;
    Ok(status)
}

#[cfg(windows)]
async fn wait_helper(helper: &mut HelperChild) -> io::Result<std::process::ExitStatus> {
    helper.child_mut().wait().await
}

#[cfg(windows)]
fn spawn_helper(
    args: &[String],
    environment: Vec<(String, String)>,
) -> Result<HelperChild, Failure> {
    let executable = Path::new(&args[0]);
    let cwd = executable.parent().unwrap_or(executable).to_owned();
    // Reuse the sandbox supervisor's suspended launch and private kill-on-close Job Object.
    let supervisor = SandboxManager::new(SandboxPolicy::danger_full_access(), &cwd);
    supervisor
        .spawn_relayed(
            &args[0],
            &args[1..],
            &SpawnOptions {
                cwd: Some(cwd),
                stdin: StdioMode::Ignore,
                stdout: StdioMode::Pipe,
                stderr: StdioMode::Ignore,
                windows_hide: true,
                env: Some(
                    environment
                        .into_iter()
                        .map(|(name, value)| (name.into(), value.into()))
                        .collect(),
                ),
                ..SpawnOptions::default()
            },
        )
        .map_err(|_| Failure::new("helper could not be started"))
}
