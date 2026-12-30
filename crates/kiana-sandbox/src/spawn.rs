//! 沙箱子进程启动。
//!
//! 这里只负责「把 `tokio::process::Command` 配好并 spawn」；等待、超时、流式输出
//! 与进程树清理仍由调用方（`kiana-tools` 的 bash 执行器）负责。

#[cfg(unix)]
use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;

use crate::error::SandboxError;

/// 子进程 stdio 模式（与 Kiana `kiana_core::child_process::StdioMode` 对齐）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StdioMode {
    /// 空设备。
    Ignore,
    /// 父进程持有管道（默认）。
    #[default]
    Pipe,
    /// 继承父进程句柄。
    Inherit,
}

/// 启动沙箱子进程的选项。
///
/// 与 `kiana_core::child_process::SpawnOptions` 形状相同但**不复用**：本 crate 需要在
/// `pre_exec` 里做 Landlock `restrict_self`，而 `kiana-core` 的 `spawn_process` 没有这个
/// 注入点；同时本 crate 刻意只依赖 `tokio`/`libc`，不把 `kiana-core` 带进沙箱后端。
/// 两边字段一旦分叉，需要同时修改调用方（`kiana-tools` 的 bash 执行器）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnOptions {
    /// 工作目录；`None` 继承当前进程 cwd。
    pub cwd: Option<PathBuf>,
    /// stdin。
    pub stdin: StdioMode,
    /// stdout。
    pub stdout: StdioMode,
    /// stderr。
    pub stderr: StdioMode,
    /// Unix 上调用 `setsid()`；Windows 上设置 `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`。
    pub detached: bool,
    /// 仅 Windows：设置 `CREATE_NO_WINDOW`。
    pub windows_hide: bool,
    /// `Some` 时清空并整体替换环境；`None` 继承。
    pub env: Option<Vec<(OsString, OsString)>>,
    /// W3C `traceparent`；`Some` 时注入子进程环境变量 `TRACEPARENT`。
    ///
    /// 该变量在 `env` 的替换（`env_clear`）之后写入，因此即使调用方提供了完整
    /// 环境清单也不会丢失；值为调用方从 `kiana_telemetry::w3c::TraceContext` 生成的
    /// 字符串（沙箱 crate 不依赖遥测 crate，避免把 telemetry 带进 L0 后端）。
    pub traceparent: Option<String>,
    /// W3C `tracestate`；`Some` 时注入 `TRACESTATE`。
    pub tracestate: Option<String>,
}

impl SpawnOptions {
    /// 注入 W3C `traceparent`（builder 风格）。
    pub fn with_traceparent(mut self, traceparent: impl Into<String>) -> Self {
        self.traceparent = Some(traceparent.into());
        self
    }

    /// 注入 W3C `tracestate`（builder 风格）。
    pub fn with_tracestate(mut self, tracestate: impl Into<String>) -> Self {
        self.tracestate = Some(tracestate.into());
        self
    }
}

#[derive(Default)]
pub(crate) struct SpawnAttachments {
    pub(crate) landlock_fd: Option<i32>,
    #[cfg(unix)]
    pub(crate) status_fd: Option<i32>,
    #[cfg(target_os = "linux")]
    pub(crate) seccomp: Option<seccompiler::BpfProgram>,
    #[cfg(target_os = "linux")]
    pub(crate) bwrap_filter_fd: Option<i32>,
    #[cfg(target_os = "linux")]
    pub(crate) managed_network: Option<crate::bwrap::proxy_transport::ChildNetwork>,
}

pub(crate) fn spawn_command(
    program: &str,
    args: &[String],
    options: &SpawnOptions,
) -> Result<tokio::process::Child, SandboxError> {
    spawn_with_attachments(program, args, options, SpawnAttachments::default())
}

pub(crate) fn spawn_with_attachments(
    program: &str,
    args: &[String],
    options: &SpawnOptions,
    attachments: SpawnAttachments,
) -> Result<tokio::process::Child, SandboxError> {
    let mut command = configured_command(program, args, options)?;
    #[cfg(unix)]
    {
        let relay_background = attachments.status_fd.is_some()
            && options.env.as_ref().is_some_and(|env| {
                env.iter()
                    .any(|(key, value)| key == OsStr::new("KIANA_RELAY_PARENT") && value.is_empty())
            });
        if attachments.status_fd.is_some() && !relay_background {
            command.env("KIANA_RELAY_PARENT", std::process::id().to_string());
        }
        let child_options = UnixChildOptions {
            detached: options.detached,
            #[cfg(target_os = "linux")]
            parent_death: !relay_background,
            #[cfg(target_os = "linux")]
            parent_pid: std::process::id() as libc::pid_t,
        };
        // SAFETY: The child hook uses stack data and async-signal-safe calls only.
        unsafe {
            command.pre_exec(move || prepare_unix_child(child_options, &attachments));
        }
    }
    #[cfg(not(unix))]
    let _ = attachments.landlock_fd;
    #[cfg(windows)]
    command.creation_flags(windows_creation_flags(options));
    command.spawn().map_err(SandboxError::Spawn)
}

#[expect(
    clippy::disallowed_methods,
    reason = "kiana-sandbox 不依赖 kiana-core；沙箱子进程需保留参数、环境与 stdio 配置"
)]
pub(crate) fn configured_command(
    program: &str,
    args: &[String],
    options: &SpawnOptions,
) -> Result<tokio::process::Command, SandboxError> {
    if program.is_empty() {
        return Err(SandboxError::EmptyCommand);
    }

    let mut command = tokio::process::Command::new(program);
    command.args(args);
    if let Some(cwd) = &options.cwd
        && !cwd.as_os_str().is_empty()
    {
        command.current_dir(cwd);
    }
    command
        .stdin(to_stdio(options.stdin))
        .stdout(to_stdio(options.stdout))
        .stderr(to_stdio(options.stderr));
    if let Some(env) = &options.env {
        command.env_clear();
        command.envs(
            env.iter()
                .filter(|(key, _)| !crate::hardening::is_injection_env(key))
                .map(|(key, value)| (key, value)),
        );
    } else {
        for (key, _) in std::env::vars_os() {
            if crate::hardening::is_injection_env(&key) {
                command.env_remove(key);
            }
        }
    }
    if let Some(traceparent) = &options.traceparent {
        command.env("TRACEPARENT", traceparent);
    }
    if let Some(tracestate) = &options.tracestate {
        command.env("TRACESTATE", tracestate);
    }
    Ok(command)
}

#[cfg(unix)]
#[derive(Clone, Copy)]
struct UnixChildOptions {
    detached: bool,
    #[cfg(target_os = "linux")]
    parent_death: bool,
    #[cfg(target_os = "linux")]
    parent_pid: libc::pid_t,
}

#[cfg(unix)]
fn prepare_unix_child(
    options: UnixChildOptions,
    attachments: &SpawnAttachments,
) -> std::io::Result<()> {
    // SAFETY: A new session only affects the freshly forked child.
    if options.detached && unsafe { libc::setsid() } == -1 {
        return Err(std::io::Error::last_os_error());
    }

    crate::hardening::disable_core_dumps()?;
    #[cfg(target_os = "linux")]
    prepare_linux_child(options, attachments)?;
    #[cfg(not(target_os = "linux"))]
    let _ = (options, attachments.landlock_fd);

    if let Some(fd) = attachments.status_fd {
        crate::relay::inherit_writer(fd)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn prepare_linux_child(
    options: UnixChildOptions,
    attachments: &SpawnAttachments,
) -> std::io::Result<()> {
    if options.parent_death {
        // SAFETY: prctl is async-signal-safe in the forked child; a parent that
        // exited before the hook ran is detected by the ppid check.
        unsafe {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != options.parent_pid {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
        }
    }
    if let Some(network) = &attachments.managed_network {
        network.enter()?;
    }
    if let Some(fd) = attachments.landlock_fd {
        // SAFETY: Both calls only restrict this child; the ruleset fd is still open.
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::syscall(libc::SYS_landlock_restrict_self, fd, 0u32) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    if let Some(filter) = &attachments.seccomp {
        crate::seccomp::apply_in_child(filter)?;
    }
    if let Some(fd) = attachments.bwrap_filter_fd {
        // SAFETY: The caller owns fd throughout spawn and only the child changes its flags.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn windows_creation_flags(options: &SpawnOptions) -> u32 {
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    };
    let mut flags = 0;
    if options.windows_hide {
        flags |= CREATE_NO_WINDOW;
    }
    if options.detached {
        flags |= DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    }
    flags
}

fn to_stdio(mode: StdioMode) -> Stdio {
    match mode {
        StdioMode::Ignore => Stdio::null(),
        StdioMode::Pipe => Stdio::piped(),
        StdioMode::Inherit => Stdio::inherit(),
    }
}
