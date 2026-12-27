//! 发现 Linux bubblewrap 启动器，并在实际使用前探测隔离能力。
//!
//! 沙箱构建方传入策略、工作目录和可选的显式路径。发现过程逐级核验启动器和探测程序的
//! 路径、所有者及可写权限，再按请求的网络策略启动短时探测。候选不可用时返回有大小上限的
//! stderr 等诊断，平台和策略错误可直接返回 `SandboxError`。探测超时或观测失败时尝试回收子进程。
//!
//! # 缓存和并发
//! `Mutex` 保护按已解析路径和网络开关索引的缓存与代次。成功条目保留到显式清理，失败
//! 条目在两秒内复用。执行子进程时释放锁，因此并发查询可能同时探测。清理递增代次，
//! 使清理前启动的探测无法把旧结果写回缓存。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStderr, Command, ExitStatus, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::{
    BwrapProbeDiagnostic, BwrapProbeFailure, SandboxError, SandboxPolicy, normalize_lexical,
    resolve_real_path, seccomp,
};

const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
const PROBE_RETRY_AFTER: Duration = Duration::from_secs(2);
const PROBE_STDERR_LIMIT: usize = 16 * 1024;
const MAX_SYMLINKS: usize = 40;

pub(crate) enum BwrapDiscovery {
    Available(PathBuf),
    Unavailable(BwrapProbeDiagnostic),
}

pub(crate) fn working_bwrap(
    policy: &SandboxPolicy,
    cwd: &Path,
    override_path: Option<&Path>,
) -> Result<BwrapDiscovery, SandboxError> {
    super::ensure_supported_wsl(policy)?;
    let path_env = std::env::var_os("PATH");
    let candidates = override_path.into_iter().map(Path::to_path_buf).chain(
        path_env
            .iter()
            .flat_map(std::env::split_paths)
            .filter_map(|directory| {
                (override_path.is_none() && directory.is_absolute())
                    .then(|| directory.join("bwrap"))
            }),
    );
    let trust = ExecutableTrust::new(cwd, policy.writable_roots()).ok();
    let mut seen = HashSet::new();
    let mut rejected = None;
    let mut failed = None;
    for candidate in candidates {
        let missing = candidate.symlink_metadata().is_err_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            )
        });
        if missing && candidate.is_absolute() {
            if override_path.is_some() {
                rejected = Some(diagnostic(
                    Some(candidate),
                    BwrapProbeFailure::OverrideNotFound,
                ));
            }
            continue;
        }
        let Some((trust, path)) = trust
            .as_ref()
            .and_then(|trust| Some((trust, trust.executable(&candidate)?)))
        else {
            rejected.get_or_insert_with(|| {
                diagnostic(Some(candidate), BwrapProbeFailure::RejectedByTrustCheck)
            });
            continue;
        };
        if seen.insert(path.clone()) {
            match probe_cached(&path, policy.network_access(), trust)? {
                Ok(()) => return Ok(BwrapDiscovery::Available(path)),
                Err(error) => {
                    failed.get_or_insert(error);
                }
            }
        }
    }
    Ok(BwrapDiscovery::Unavailable(
        failed
            .or(rejected)
            .unwrap_or_else(|| diagnostic(None, BwrapProbeFailure::NotInstalled)),
    ))
}

/// Resolve a launcher and verify its file, link hops and directories before using it.
pub fn trusted_executable(
    candidate: &Path,
    cwd: &Path,
    writable_roots: &[PathBuf],
) -> Option<PathBuf> {
    ExecutableTrust::new(cwd, writable_roots)
        .ok()?
        .executable(candidate)
}

struct ExecutableTrust {
    user: u32,
    system: u32,
    root_cwd: bool,
    excluded: Vec<PathBuf>,
}

impl ExecutableTrust {
    fn new(cwd: &Path, writable_roots: &[PathBuf]) -> io::Result<Self> {
        let mut excluded = Vec::with_capacity(writable_roots.len() * 2 + 2);
        let lexical_cwd = std::path::absolute(cwd)?;
        let real_cwd = resolve_real_path(&lexical_cwd)?;
        let root_cwd = real_cwd == Path::new("/");
        if !root_cwd {
            excluded.push(real_cwd);
        }
        let lexical_cwd = normalize_lexical(&lexical_cwd);
        if lexical_cwd != Path::new("/") {
            excluded.push(lexical_cwd);
        }
        for root in writable_roots {
            let absolute = std::path::absolute(root)?;
            excluded.push(resolve_real_path(&absolute)?);
            excluded.push(normalize_lexical(&absolute));
        }
        Ok(Self {
            // SAFETY: effective UID lookup has no preconditions.
            user: unsafe { libc::geteuid() },
            system: fs::metadata("/")?.uid(),
            root_cwd,
            excluded,
        })
    }

    fn executable(&self, candidate: &Path) -> Option<PathBuf> {
        if !candidate.is_absolute() || candidate.to_str().is_none() {
            return None;
        }
        let (resolved, metadata) = self.resolve(candidate, 0)?;
        (metadata.is_file()
            && metadata.mode() & 0o111 != 0
            && resolved.to_str().is_some()
            && candidate.canonicalize().ok()? == resolved)
            .then_some(resolved)
    }

    fn resolve(&self, path: &Path, links: usize) -> Option<(PathBuf, fs::Metadata)> {
        if links > MAX_SYMLINKS {
            return None;
        }
        let mut resolved = PathBuf::from("/");
        let mut metadata = fs::symlink_metadata(&resolved).ok()?;
        if !self.trusted_entry(&resolved, &metadata, false) {
            return None;
        }
        let mut private = vec![metadata.mode() & 0o077 == 0];
        let mut components = path.components().peekable();
        while let Some(component) = components.next() {
            match component {
                Component::Normal(name) => resolved.push(name),
                Component::ParentDir => {
                    resolved.pop();
                    if private.len() > 1 {
                        private.pop();
                    }
                    metadata = fs::symlink_metadata(&resolved).ok()?;
                    continue;
                }
                _ => continue,
            }
            metadata = fs::symlink_metadata(&resolved).ok()?;
            let private_parent = *private.last()?;
            if !self.trusted_entry(&resolved, &metadata, private_parent) {
                return None;
            }
            if metadata.is_symlink() {
                let target = fs::read_link(&resolved).ok()?;
                resolved.pop();
                let mut expanded = resolved.join(target);
                expanded.extend(components.map(|component| component.as_os_str()));
                return self.resolve(&expanded, links + 1);
            }
            if components.peek().is_some() && !metadata.is_dir() {
                return None;
            }
            private.push(private_parent || metadata.mode() & 0o077 == 0);
        }
        Some((resolved, metadata))
    }

    fn trusted_entry(&self, path: &Path, metadata: &fs::Metadata, private_parent: bool) -> bool {
        // A parent accessible only to its trusted owner also protects entries with a group-write bit.
        let safe_mode = metadata.is_symlink()
            || metadata.mode() & 0o002 == 0 && (private_parent || metadata.mode() & 0o020 == 0);
        let owner = metadata.uid();
        // Containers may start at /. Allow the trusted package tree in that case,
        // while the independently checked policy write roots still take precedence.
        let package_path = matches!(path.to_str(), Some("/" | "/etc"))
            || ["/bin", "/sbin", "/usr", "/etc/alternatives"]
                .iter()
                .any(|prefix| path.starts_with(prefix));
        // User namespaces can present system packages and their root with the same mapped UID.
        let system_entry = owner == self.system && (package_path || path == Path::new("/home"));
        let trusted_owner = owner == self.user || owner == 0 || system_entry;
        safe_mode
            && trusted_owner
            && (!self.root_cwd || package_path && (owner == 0 || system_entry))
            && (path == Path::new("/") || !self.excluded.iter().any(|root| path.starts_with(root)))
    }
}

fn diagnostic(path: Option<PathBuf>, failure: BwrapProbeFailure) -> BwrapProbeDiagnostic {
    BwrapProbeDiagnostic {
        path,
        failure,
        exit_code: None,
        signal: None,
        stderr: String::new(),
        stderr_truncated: false,
    }
}

type ProbeResult = Result<(), BwrapProbeDiagnostic>;

struct CachedProbe {
    checked_at: Instant,
    result: ProbeResult,
}

#[derive(Default)]
struct ProbeCache {
    generation: u64,
    entries: HashMap<(PathBuf, bool), CachedProbe>,
}

fn probe_cache() -> &'static Mutex<ProbeCache> {
    static CACHE: OnceLock<Mutex<ProbeCache>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

pub(crate) fn invalidate_probe_cache() {
    let mut cache = probe_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    cache.generation = cache.generation.wrapping_add(1);
    cache.entries.clear();
}

fn probe_cached(
    path: &Path,
    network_access: bool,
    trust: &ExecutableTrust,
) -> Result<ProbeResult, SandboxError> {
    let path_env = std::env::var_os("PATH");
    let programs = [PathBuf::from("/bin/true"), PathBuf::from("/usr/bin/true")]
        .into_iter()
        .chain(
            path_env
                .iter()
                .flat_map(std::env::split_paths)
                .map(|directory| directory.join("true")),
        );
    let Some(program) = programs
        .into_iter()
        .find_map(|candidate| trust.executable(&candidate))
    else {
        return Ok(Err(diagnostic(
            Some(path.into()),
            BwrapProbeFailure::MissingProbeProgram,
        )));
    };
    cached_probe(path, network_access, || {
        probe(path, &program, network_access)
    })
}

fn cached_probe(
    path: &Path,
    network_access: bool,
    run: impl FnOnce() -> Result<ProbeResult, SandboxError>,
) -> Result<ProbeResult, SandboxError> {
    let key = (path.to_path_buf(), network_access);
    let generation = {
        let cache = probe_cache()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(cached) = cache.entries.get(&key)
            && (cached.result.is_ok() || cached.checked_at.elapsed() < PROBE_RETRY_AFTER)
        {
            return Ok(cached.result.clone());
        }
        cache.generation
    };
    let result = run()?;
    let mut cache = probe_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if generation == cache.generation {
        cache.entries.insert(
            key,
            CachedProbe {
                checked_at: Instant::now(),
                result: result.clone(),
            },
        );
    }
    Ok(result)
}

#[expect(
    clippy::disallowed_methods,
    reason = "kiana-sandbox 不依赖 kiana-core；bwrap 探针需保留隔离参数与输出解析"
)]
fn probe(path: &Path, program: &Path, network_access: bool) -> Result<ProbeResult, SandboxError> {
    let filter = seccomp::bwrap_filter(network_access)?;
    let fd = filter.as_raw_fd();
    let mut command = Command::new(path);
    command.args([
        "--new-session",
        "--die-with-parent",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--perms",
        "0755",
        "--tmpfs",
        "/tmp",
        "--unshare-user",
        "--unshare-pid",
        "--unshare-ipc",
    ]);
    if !network_access {
        command.arg("--unshare-net");
    }
    command
        .args(["--cap-drop", "ALL", "--seccomp"])
        .arg(fd.to_string())
        .arg("--")
        .arg(program)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: the closure only clears the inherited descriptor's flags in the child.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(run_probe(&mut command, path))
}

fn run_probe(command: &mut Command, path: &Path) -> ProbeResult {
    let mut child = command.spawn().map_err(|error| {
        diagnostic(
            Some(path.into()),
            BwrapProbeFailure::SpawnFailed(error.to_string()),
        )
    })?;
    let mut capture = StderrCapture::default();
    let stderr = child
        .stderr
        .take()
        .expect("probe stderr was configured as a pipe");
    let mut status = None;
    let failure = match capture.capture(&mut child, stderr) {
        Ok(Some(exit)) if exit.success() => return Ok(()),
        Ok(Some(exit)) => {
            status = Some(exit);
            classify_probe_failure(&capture.bytes)
        }
        Ok(None) => BwrapProbeFailure::TimedOut,
        Err(error) => BwrapProbeFailure::ObservationFailed(error.to_string()),
    };
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let mut details = diagnostic(Some(path.into()), failure);
    details.exit_code = status.and_then(|exit| exit.code());
    details.signal = status.as_ref().and_then(ExitStatusExt::signal);
    details.stderr = String::from_utf8_lossy(&capture.bytes).into_owned();
    details.stderr_truncated = capture.truncated || details.stderr.len() > PROBE_STDERR_LIMIT;
    details
        .stderr
        .truncate(details.stderr.floor_char_boundary(PROBE_STDERR_LIMIT));
    Err(details)
}

fn classify_probe_failure(stderr: &[u8]) -> BwrapProbeFailure {
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if stderr.contains("apparmor") {
        BwrapProbeFailure::AppArmorRestricted
    } else if stderr.contains("seccomp") {
        BwrapProbeFailure::SeccompDenied
    } else if [
        "create a new namespace",
        "create new namespace",
        "creating new namespace",
        "uid map",
        "user namespace",
    ]
    .iter()
    .any(|hint| stderr.contains(hint))
    {
        BwrapProbeFailure::UserNamespaceDenied
    } else {
        BwrapProbeFailure::UnsuccessfulExit
    }
}

#[derive(Default)]
struct StderrCapture {
    bytes: Vec<u8>,
    truncated: bool,
}

impl StderrCapture {
    fn capture(
        &mut self,
        child: &mut Child,
        mut stderr: ChildStderr,
    ) -> io::Result<Option<ExitStatus>> {
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let fd = stderr.as_raw_fd();
        // SAFETY: fd is the owned read end of the stderr pipe, valid for fcntl.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        loop {
            self.drain(&mut stderr)?;
            if let Some(status) = child.try_wait()? {
                self.drain(&mut stderr)?;
                return Ok(Some(status));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            std::thread::sleep((deadline - now).min(Duration::from_millis(5)));
        }
    }

    fn drain(&mut self, stderr: &mut ChildStderr) -> io::Result<()> {
        let mut chunk = [0; 4096];
        // Bound work per pass so even a continuously writing child reaches the deadline.
        for _ in 0..16 {
            match stderr.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => {
                    let kept = count.min(PROBE_STDERR_LIMIT - self.bytes.len());
                    self.bytes.extend_from_slice(&chunk[..kept]);
                    self.truncated |= kept != count;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn trusted_system_links_work_for_root_and_regular_users() {
        let policy_cwd = Path::new("/workspace");
        let mut trust = ExecutableTrust::new(policy_cwd, &[]).unwrap();
        let program = Path::new("/bin/true");
        let canonical = program.canonicalize().unwrap();
        assert_eq!(trust.executable(program), Some(canonical.clone()));
        trust.user = 0;
        assert_eq!(trust.executable(program), Some(canonical));
        assert!(trusted_executable(program, Path::new("/"), &[]).is_some());
        assert!(trusted_executable(program, Path::new("/"), &[PathBuf::from("/")]).is_none());
    }

    #[test]
    fn owner_can_install_a_launcher_outside_workspace_but_other_writers_are_rejected() {
        let host = tempfile::tempdir().unwrap();
        let candidate = host.path().join("bwrap");
        fs::write(&candidate, "fixture").unwrap();
        let trust = ExecutableTrust::new(Path::new("/workspace"), &[]).unwrap();
        for (mode, private_parent, expected) in [
            (0o755, false, true),
            (0o775, false, false),
            (0o775, true, true),
            (0o757, true, false),
        ] {
            fs::set_permissions(&candidate, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                trust.trusted_entry(&candidate, &candidate.metadata().unwrap(), private_parent),
                expected,
                "mode {mode:o}, private parent {private_parent}"
            );
        }
    }

    #[test]
    fn rejects_alias_through_workspace_or_public_directory_even_with_safe_target() {
        let directory = tempfile::tempdir().unwrap();
        let alias = directory.path().join("bwrap");
        let target = Path::new("/bin/true");
        symlink(target, &alias).unwrap();
        assert!(trusted_executable(&alias, directory.path(), &[]).is_none());
        assert!(trusted_executable(&alias, Path::new("/workspace"), &[]).is_none());
        assert!(
            trusted_executable(target, Path::new("/workspace"), &[PathBuf::from("/usr")]).is_none()
        );
    }

    fn shell_probe(script: &str) -> ProbeResult {
        run_probe(
            Command::new("/bin/sh")
                .args(["-c", script])
                .stderr(Stdio::piped()),
            Path::new("/bin/sh"),
        )
    }

    #[test]
    fn preserves_probe_stderr_and_exit_status() {
        let error =
            shell_probe("printf 'bwrap: No permissions to create a new namespace\\n' >&2; exit 17")
                .expect_err("probe must report a failed namespace attempt");
        assert_eq!(error.failure, BwrapProbeFailure::UserNamespaceDenied);
        assert_eq!(error.exit_code, Some(17));
        assert_eq!(error.signal, None);
        assert_eq!(
            error.stderr,
            "bwrap: No permissions to create a new namespace\n"
        );
        assert!(!error.stderr_truncated);
        assert!(error.to_string().contains("exit code 17"));
        assert!(
            error
                .to_string()
                .contains("No permissions to create a new namespace")
        );
    }

    #[test]
    fn explicit_probe_failure_reaches_the_manager() {
        let manager = crate::SandboxManager::from_config(
            SandboxPolicy::read_only(),
            PathBuf::from("/workspace"),
            crate::SandboxLaunchConfig {
                requested_backend: crate::SandboxBackend::Bubblewrap,
                // A trusted shell rejects bubblewrap's first namespace option.
                bwrap_path: Some(PathBuf::from("/bin/sh")),
                probe: None,
            },
        );
        assert!(!manager.is_available());
        let failure = manager
            .bwrap_probe_diagnostic()
            .expect("runtime diagnostic");
        assert!(failure.exit_code.is_some_and(|code| code != 0));
        assert!(!failure.stderr.is_empty());
    }

    #[test]
    fn oversized_and_timed_out_stderr_are_bounded() {
        let error = shell_probe(
            "i=0; while [ $i -lt 1024 ]; do printf '%032d' 0 >&2; i=$((i+1)); done; exit 7",
        )
        .expect_err("probe must report failure");
        assert_eq!(error.exit_code, Some(7));
        assert_eq!(error.stderr.len(), PROBE_STDERR_LIMIT);
        assert!(error.stderr_truncated);

        let error = shell_probe("printf 'waiting' >&2; exec /bin/sleep 5")
            .expect_err("probe must time out");
        assert_eq!(error.failure, BwrapProbeFailure::TimedOut);
        assert_eq!(error.exit_code, None);
        assert_eq!(error.stderr, "waiting");
    }

    #[test]
    fn refresh_immediately_rechecks_and_rejects_results_started_before_invalidation() {
        let key = Path::new("/fixture/invalidation-test-bwrap");
        let fail = diagnostic(Some(key.into()), BwrapProbeFailure::UnsuccessfulExit);
        assert_eq!(
            cached_probe(key, true, || Ok(Err(fail.clone()))).unwrap(),
            Err(fail.clone())
        );
        assert_eq!(
            cached_probe(key, true, || panic!("negative cache was not used")).unwrap(),
            Err(fail.clone())
        );
        crate::invalidate_probe_cache();
        assert!(cached_probe(key, true, || Ok(Ok(()))).unwrap().is_ok());

        crate::invalidate_probe_cache();
        assert_eq!(
            cached_probe(key, true, || {
                crate::invalidate_probe_cache();
                Ok(Err(fail.clone()))
            })
            .unwrap(),
            Err(fail)
        );
        assert!(cached_probe(key, true, || Ok(Ok(()))).unwrap().is_ok());
    }
}
