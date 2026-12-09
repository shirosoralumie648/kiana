//! 进程级文件系统/网络沙箱。
//!
//! # 这个 crate 解决什么问题
//!
//! `bash` 工具默认直接在宿主进程的权限下跑命令：模型可以写任意路径、读 `~/.ssh`、
//! 访问网络。本 crate 把「一条命令」包进一个受控的执行环境，提供三种后端：
//!
//! - **bubblewrap（Linux 主后端）**：用 `bwrap` 构造挂载命名空间。默认只读绑定 `/`，
//!   再绑回可写根、屏蔽敏感路径，并使用 seccomp 及独立网络命名空间限制子进程。
//! - **Landlock（Linux 回退）**：内核的 unprivileged LSM。以路径白名单保护敏感
//!   内容并约束写入，结合 seccomp 对禁网策略限制 socket 创建。禁网要求 ABI 4+。
//!   Landlock 没有减法规则，无法在「可写整个根」之后再让
//!   `.git` / `.kiana` 只读。**自动选择**在 `bwrap` 不可用时会降级到 Landlock：
//!   通过 [`SandboxManager::degradation`] 暴露结构化降级信息。显式选择 bubblewrap
//!   或 Landlock 时保持该后端。两种后端
//!   都不可用时 fail-closed，错误文本给出安装 bubblewrap 与逃生舱指引
//!   （见 [`SandboxManager::new`]）。
//!
//! - **Seatbelt（macOS）**：用固定路径的 `sandbox-exec` 加载内存中的 SBPL 策略，
//!   约束写入与网络访问，并保护可写根内的只读子路径。
//!
//! # 设计边界
//!
//! - **不做审批**。本 crate 只回答「这条命令在什么沙箱里跑」，不回答「用户是否允许」。
//!   审批/权限策略属于 `kiana-policy`（后续）。
//! - **不替换 bash 执行器**。调用方仍然负责超时、流式输出、进程树清理与错误文案；
//!   本 crate 只提供 [`SandboxManager::spawn`] 与 [`SandboxManager::wrap_command`]。
//! - **fail-closed**。策略需要沙箱但后端不可用时，`spawn` 返回错误；只有显式
//!   `KIANA_SANDBOX=none` 或 `SandboxType::None` 才会放行。
//!
//! # 环境变量
//!
//! - 旧版 `KIANA_SANDBOX`：`auto`（默认）/ `bwrap` / `landlock` / `none`。
//! - `KIANA_SANDBOX_POLICY`：`read-only` / `workspace-write` / `danger-full-access`。
//!   [`SandboxManager::from_env`] 使用统一的工作区写入默认策略。
//! - `KIANA_BWRAP`：显式指定 `bwrap` 可执行文件路径。
//!
#![deny(clippy::print_stdout, clippy::print_stderr)]

mod bwrap_diagnostic;
#[cfg(target_os = "linux")]
mod bwrap_manager;
mod degradation;
pub mod env_policy;
mod error;
mod git_worktree;
mod hardening;
pub mod network_policy;
mod policy;
mod preset;
mod probe;
pub mod proxy;
mod retry;
mod spawn;
mod summary;
mod violation;

#[cfg(target_os = "linux")]
#[doc(hidden)]
pub mod bwrap;
mod execution_policy;
#[cfg(target_os = "linux")]
mod landlock;
#[cfg(target_os = "linux")]
mod landlock_read;
mod relay;
pub mod seatbelt;
#[cfg(target_os = "linux")]
pub mod seccomp;
#[cfg(windows)]
mod windows_relay;

pub use bwrap_diagnostic::{BwrapProbeDiagnostic, BwrapProbeFailure};
pub use degradation::SandboxDegradation;
pub use error::SandboxError;
pub use execution_policy::{
    ExecutionPolicy, ExecutionStatus, SandboxDecision, SandboxDenial, ToolInput,
    case_insensitive_filesystem, normalize_lexical, path_is_within, resolve_real_path,
};
pub use hardening::{disable_process_dumping, pre_main_hardening};
pub use network_policy::{DestinationGroup, NetworkPolicy, classify_destination};
pub use policy::{DEFAULT_PROTECTED_SUBDIR_NAMES, SandboxPolicy, default_protected_subpaths};
pub use preset::{SandboxExclude, SandboxToml, SandboxTomlError};
pub use probe::{SandboxProbe, SandboxProbeReport, invalidate_probe_cache};
pub use relay::{RelayedChild, parse_status};
pub use spawn::{SpawnOptions, StdioMode};
pub use summary::{SandboxReadScope, SandboxSummary};
pub use violation::{
    DenialEvidence, DenialInput, RetryPermission, SandboxViolation, SandboxViolationKind,
    SuggestedRetry, classify_denial,
};

use degradation::{bubblewrap_guidance, no_backend_guidance};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 实际使用的沙箱后端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxType {
    /// 不沙箱。可能来自 `DangerFullAccess`、显式 `none`，或「后端不可用」。
    None,
    /// Linux bubblewrap（挂载命名空间 + 可选网络命名空间）。
    LinuxBubblewrap,
    /// Linux Landlock 与 seccomp。
    LinuxLandlock,
    /// macOS Seatbelt（sandbox-exec）。
    MacosSeatbelt,
}

impl SandboxType {
    /// 稳定字符串，用于日志、诊断与配置。
    pub fn as_str(self) -> &'static str {
        match self {
            SandboxType::None => "none",
            SandboxType::LinuxBubblewrap => "linux-bubblewrap",
            SandboxType::LinuxLandlock => "linux-landlock",
            SandboxType::MacosSeatbelt => "macos-seatbelt",
        }
    }

    /// 是否真正施加了隔离。
    pub fn is_sandboxed(self) -> bool {
        !matches!(self, SandboxType::None)
    }

    /// 后端是否支持可写根内的只读子路径。
    pub fn enforces_read_only_subpaths(self) -> bool {
        matches!(self, Self::LinuxBubblewrap | Self::MacosSeatbelt)
    }
}

/// 后端选择使用的平台。探针注入时可以与宿主平台不同。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxPlatform {
    Linux,
    Macos,
    Windows,
    Other,
}

impl SandboxPlatform {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "linux" => Self::Linux,
            "macos" => Self::Macos,
            "windows" => Self::Windows,
            _ => Self::Other,
        }
    }
}

/// 类型化配置请求的后端。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SandboxBackend {
    #[default]
    Auto,
    Bubblewrap,
    Landlock,
    Seatbelt,
    None,
}

/// 启动配置。提供探测快照时，构造 manager 不再执行宿主探测。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxLaunchConfig {
    pub requested_backend: SandboxBackend,
    /// 显式配置的 bubblewrap 绝对路径。未指定时搜索 PATH。
    pub bwrap_path: Option<PathBuf>,
    pub probe: Option<SandboxProbe>,
}

/// 包装后的命令：`program` + `args`。
///
/// 对 bubblewrap，`program` 是 `bwrap`，`args` 已包含原始命令；对 Landlock，
/// `program`/`args` 保持原样，隔离在 `pre_exec` 阶段施加。调用方如果只想展示
/// 「最终会执行什么」，用 [`SandboxManager::wrap_command`]；如果真要执行，用
/// [`SandboxManager::spawn`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxCommand {
    /// 最终执行的程序。
    pub program: String,
    /// 最终参数。
    pub args: Vec<String>,
    /// 实际后端。
    pub sandbox_type: SandboxType,
}

/// 沙箱管理器：策略 + 工作目录 + 已选后端。
///
/// 构造时做一次后端探测（bubblewrap 会跑一个 500ms 上限的探针）；之后 clone 只是
/// `Arc` 计数。Landlock 的 ruleset 在**每次 `spawn`** 时按当时的策略与现状新建，
/// 这样构造之后才创建/替换的可写根仍然是可写的。请保留 manager 或其克隆，直到
/// 需要其私有临时目录的子进程退出。
#[derive(Clone)]
pub struct SandboxManager {
    inner: Arc<ManagerInner>,
}

struct ManagerInner {
    policy: SandboxPolicy,
    cwd: PathBuf,
    platform: SandboxPlatform,
    backend: Backend,
    degradation: Option<SandboxDegradation>,
    bwrap_diagnostic: Option<BwrapProbeDiagnostic>,
    #[cfg(target_os = "linux")]
    landlock_scratch: landlock::SessionScratch,
    #[cfg(target_os = "linux")]
    managed_proxy: Option<Arc<proxy::ManagedProxy>>,
    #[cfg(target_os = "linux")]
    proxy_stop: tokio::sync::watch::Sender<()>,
    #[cfg(target_os = "macos")]
    seatbelt_scratch: seatbelt::SessionScratch,
}

#[derive(Clone)]
enum Backend {
    /// 调用方明确关闭隔离。
    Disabled,
    /// 后端不可用或配置非法：`spawn`/`wrap_command` 一律 fail-closed。
    Unavailable {
        reason: String,
    },
    Unsupported(&'static str),
    Bubblewrap {
        path: PathBuf,
    },
    /// Linux Landlock。ruleset 在每次 `spawn` 时新建（见 [`SandboxManager::spawn`]）。
    Landlock,
    Seatbelt {
        executable: PathBuf,
    },
}

impl std::fmt::Debug for SandboxManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SandboxManager")
            .field("policy", &self.inner.policy)
            .field("cwd", &self.inner.cwd)
            .field("platform", &self.inner.platform)
            .field("sandbox_type", &self.sandbox_type())
            .finish()
    }
}

impl SandboxManager {
    /// 按平台、策略及 `KIANA_SANDBOX` 和 `KIANA_BWRAP` 选择后端。
    /// Linux 自动降级时报告 [`SandboxManager::degradation`]，显式后端不可用时拒绝启动。
    /// bubblewrap 探测结果会被缓存，单次探测最多阻塞 500ms。
    pub fn new(policy: SandboxPolicy, cwd: impl Into<PathBuf>) -> Self {
        let cwd = cwd.into();
        if !policy.requires_sandbox() {
            return Self::disabled(policy, cwd);
        }

        let preference = parse_backend_preference(std::env::var("KIANA_SANDBOX").ok().as_deref());
        if preference == SandboxBackend::None
            && !matches!(policy.network_policy(), NetworkPolicy::ProxyOnly { .. })
        {
            return Self::disabled(policy, cwd);
        }

        Self::from_config(
            policy,
            cwd,
            SandboxLaunchConfig {
                requested_backend: preference,
                bwrap_path: std::env::var_os("KIANA_BWRAP").map(PathBuf::from),
                probe: None,
            },
        )
    }

    /// 用类型化配置选择后端，不读取旧的 KIANA_SANDBOX 环境变量。
    pub fn from_config(policy: SandboxPolicy, cwd: PathBuf, config: SandboxLaunchConfig) -> Self {
        if !policy.requires_sandbox() {
            let platform = config
                .probe
                .map_or_else(SandboxPlatform::current, |probe| probe.platform);
            return Self::with_backend(policy, cwd, platform, Backend::Disabled, None, None);
        }

        let SandboxLaunchConfig {
            requested_backend,
            bwrap_path,
            probe,
        } = config;
        if let Err(error) = ensure_launch_policy(&policy) {
            return Self::fail_closed(policy, cwd, error.to_string());
        }
        let report = match probe.map_or_else(
            || SandboxProbe::detect_for(requested_backend, &policy, &cwd, bwrap_path.as_deref()),
            |probe| {
                Ok(SandboxProbeReport {
                    probe,
                    bwrap_diagnostic: None,
                })
            },
        ) {
            Ok(probe) => probe,
            Err(error) => return Self::fail_closed(policy, cwd, error.to_string()),
        };
        Self::from_probe(
            policy,
            cwd,
            requested_backend,
            report.probe,
            report.bwrap_diagnostic,
        )
    }

    fn from_probe(
        policy: SandboxPolicy,
        cwd: PathBuf,
        preference: SandboxBackend,
        probe: SandboxProbe,
        bwrap_diagnostic: Option<BwrapProbeDiagnostic>,
    ) -> Self {
        use SandboxBackend::{Auto, Bubblewrap, Landlock, Seatbelt};
        use SandboxPlatform::{Linux, Macos, Other, Windows};

        let mut degradation = None;
        let backend = match (probe.platform, preference) {
            (_, SandboxBackend::None) => Backend::Unavailable {
                reason: format!(
                    "sandbox.backend=none requires danger-full-access for {}. Next action: set sandbox.backend to \"auto\" or use `kiana --no-sandbox` for a trusted command.",
                    policy.label()
                ),
            },
            (Linux, Auto | Bubblewrap | Landlock) => {
                match (preference, probe.bwrap, probe.landlock_supported) {
                    (Auto | Bubblewrap, Some(path), _) => Backend::Bubblewrap { path },
                    (Auto, None, true) => {
                        let details = SandboxDegradation {
                            policy: policy.label(),
                            expected: SandboxType::LinuxBubblewrap,
                            actual: SandboxType::LinuxLandlock,
                            unprotected_subpaths: policy.read_only_subpaths().to_vec(),
                        };
                        degradation = Some(details);
                        Backend::Landlock
                    }
                    (Landlock, _, true) => Backend::Landlock,
                    (Auto, None, false) => Backend::Unavailable {
                        reason: no_backend_guidance(bwrap_diagnostic.as_ref()),
                    },
                    (Bubblewrap, None, _) => Backend::Unavailable {
                        reason: bubblewrap_guidance(bwrap_diagnostic.as_ref()),
                    },
                    _ => Backend::Unavailable {
                        reason: LANDLOCK_UNAVAILABLE.into(),
                    },
                }
            }
            (Linux, Seatbelt) => Backend::Unavailable {
                reason: "seatbelt is only available on macOS. Next action: set sandbox.backend to \"auto\".".to_string(),
            },
            (Macos, Auto | Seatbelt) => match probe.seatbelt {
                Some(executable) => Backend::Seatbelt { executable },
                None => Backend::Unavailable {
                    reason: format!(
                        "Seatbelt executable {} is unavailable",
                        seatbelt::SEATBELT_EXECUTABLE
                    ),
                },
            },
            (_, Bubblewrap) => Backend::Unsupported("linux-bubblewrap"),
            (_, Landlock) => Backend::Unsupported("linux-landlock"),
            (Windows | Other, Seatbelt) => Backend::Unsupported("macos-seatbelt"),
            (Windows | Other, Auto) => Backend::Unavailable {
                reason: concat!(
                    "sandboxing is unavailable on this platform; run Kiana under WSL2 on Windows ",
                    "or use --no-sandbox to run without OS isolation"
                )
                .to_string(),
            },
        };
        Self::with_backend(
            policy,
            cwd,
            probe.platform,
            backend,
            degradation,
            bwrap_diagnostic,
        )
    }

    /// Parse the legacy environment with the same default workspace guards as
    /// [`ExecutionPolicy::from_env`]. Explicit OS opt-out returns no manager.
    pub fn from_env(cwd: impl AsRef<Path>) -> Option<Self> {
        let cwd = cwd.as_ref().to_path_buf();
        if sandbox_explicitly_disabled() {
            return None;
        }
        let execution = ExecutionPolicy::from_env(&cwd);
        if let Some(reason) = execution.invalid_reason() {
            return Some(Self::fail_closed(
                SandboxPolicy::read_only(),
                cwd,
                reason.to_owned(),
            ));
        }
        let policy = execution.policy().clone();
        policy.requires_sandbox().then(|| Self::new(policy, cwd))
    }

    /// 显式指定后端，主要用于测试与上层配置。
    ///
    /// `SandboxType::None` 表示明确关闭 OS 沙箱。受管代理要求有效的隔离后端。
    pub fn with_type(
        sandbox_type: SandboxType,
        policy: SandboxPolicy,
        cwd: impl Into<PathBuf>,
    ) -> Result<Self, SandboxError> {
        let cwd = cwd.into();
        if matches!(sandbox_type, SandboxType::None) || !policy.requires_sandbox() {
            if matches!(policy.network_policy(), NetworkPolicy::ProxyOnly { .. }) {
                return Err(unsupported_managed_proxy(&policy));
            }
            return Ok(Self::disabled(policy, cwd));
        }
        ensure_launch_policy(&policy)?;
        if sandbox_type != SandboxType::LinuxBubblewrap && policy.managed_proxy().is_some() {
            return Err(unsupported_managed_proxy(&policy));
        }

        match sandbox_type {
            SandboxType::None => Ok(Self::disabled(policy, cwd)),
            SandboxType::LinuxBubblewrap => {
                #[cfg(target_os = "linux")]
                {
                    let path = explicit_bwrap_path(&policy, &cwd)?;
                    Ok(Self::with_backend(
                        policy,
                        cwd,
                        SandboxPlatform::Linux,
                        Backend::Bubblewrap { path },
                        None,
                        None,
                    ))
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = policy;
                    Err(SandboxError::Unsupported("linux-bubblewrap"))
                }
            }
            SandboxType::LinuxLandlock => {
                #[cfg(target_os = "linux")]
                {
                    landlock::LandlockRuleset::new(&policy, &cwd, None, None)?.ok_or_else(
                        || SandboxError::Unavailable {
                            policy: policy.label(),
                            reason: LANDLOCK_UNAVAILABLE.to_string(),
                        },
                    )?;
                    Ok(Self::with_backend(
                        policy,
                        cwd,
                        SandboxPlatform::Linux,
                        Backend::Landlock,
                        None,
                        None,
                    ))
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = policy;
                    Err(SandboxError::Unsupported("linux-landlock"))
                }
            }
            SandboxType::MacosSeatbelt => Self::with_seatbelt(policy, cwd),
        }
    }

    fn with_seatbelt(policy: SandboxPolicy, cwd: PathBuf) -> Result<Self, SandboxError> {
        if SandboxPlatform::current() != SandboxPlatform::Macos {
            return Err(SandboxError::Unsupported("macos-seatbelt"));
        }
        let executable = seatbelt::probe_seatbelt().ok_or_else(|| SandboxError::Unavailable {
            policy: policy.label(),
            reason: format!(
                "Seatbelt executable {} is unavailable",
                seatbelt::SEATBELT_EXECUTABLE
            ),
        })?;
        Ok(Self::with_backend(
            policy,
            cwd,
            SandboxPlatform::Macos,
            Backend::Seatbelt { executable },
            None,
            None,
        ))
    }

    fn disabled(policy: SandboxPolicy, cwd: PathBuf) -> Self {
        Self::with_backend(
            policy,
            cwd,
            SandboxPlatform::current(),
            Backend::Disabled,
            None,
            None,
        )
    }

    /// 构造一个必然 fail-closed 的 manager。
    fn fail_closed(policy: SandboxPolicy, cwd: PathBuf, reason: String) -> Self {
        Self::with_backend(
            policy,
            cwd,
            SandboxPlatform::current(),
            Backend::Unavailable { reason },
            None,
            None,
        )
    }

    fn with_backend(
        mut policy: SandboxPolicy,
        cwd: PathBuf,
        platform: SandboxPlatform,
        mut backend: Backend,
        degradation: Option<SandboxDegradation>,
        bwrap_diagnostic: Option<BwrapProbeDiagnostic>,
    ) -> Self {
        if let Err(error) = policy.anchor_unreadable_paths(&cwd) {
            backend = Backend::Unavailable {
                reason: format!("cannot anchor sandbox unreadable paths: {error}"),
            };
        }
        #[cfg(target_os = "linux")]
        let mut managed_proxy = None;
        if let Some(config) = policy.managed_proxy()
            && !matches!(
                backend,
                Backend::Unavailable { .. } | Backend::Unsupported(_)
            )
        {
            if cfg!(target_os = "linux")
                && platform == SandboxPlatform::Linux
                && matches!(backend, Backend::Bubblewrap { .. })
            {
                #[cfg(target_os = "linux")]
                match proxy::ManagedProxy::new(config.clone(), policy.network_policy()) {
                    Ok(proxy) => managed_proxy = Some(Arc::new(proxy)),
                    Err(error) => {
                        backend = Backend::Unavailable {
                            reason: error.to_string(),
                        }
                    }
                }
            } else {
                let _ = config;
                backend = Backend::Unavailable {
                    reason: unsupported_managed_proxy(&policy).to_string(),
                };
            }
        }
        Self {
            inner: Arc::new(ManagerInner {
                policy,
                cwd,
                platform,
                backend,
                degradation,
                bwrap_diagnostic,
                #[cfg(target_os = "linux")]
                landlock_scratch: landlock::SessionScratch::default(),
                #[cfg(target_os = "linux")]
                managed_proxy,
                #[cfg(target_os = "linux")]
                proxy_stop: tokio::sync::watch::channel(()).0,
                #[cfg(target_os = "macos")]
                seatbelt_scratch: seatbelt::SessionScratch::default(),
            }),
        }
    }

    /// 当前策略。
    pub fn policy(&self) -> &SandboxPolicy {
        &self.inner.policy
    }

    /// 把本 manager 的策略与工作目录投影成统一执行策略。
    ///
    /// 所有执行路径（bash / PowerShell / `execute_bash` / MCP 子进程）都应先调用
    /// [`ExecutionPolicy::resolve`] 再 [`SandboxManager::spawn`] /
    /// [`SandboxManager::spawn_relayed`]，这样文件写入的门禁与 shell 使用同一份策略，
    /// 不会出现「shell 写不进、write/edit 写得进」的绕过。
    pub fn execution_policy(&self) -> ExecutionPolicy {
        ExecutionPolicy::new(self.inner.policy.clone(), self.inner.cwd.clone())
    }

    /// Attribute a completed command failure to this manager's active policy.
    pub fn classify_denial(&self, input: DenialInput<'_>) -> Option<SandboxViolation> {
        classify_denial(self.sandbox_type(), &self.execution_policy(), input)
    }

    /// 策略绑定的工作目录（bubblewrap 的 `--chdir`）。
    pub fn cwd(&self) -> &Path {
        &self.inner.cwd
    }

    /// 实际后端。
    pub fn sandbox_type(&self) -> SandboxType {
        match &self.inner.backend {
            Backend::Disabled | Backend::Unavailable { .. } | Backend::Unsupported(_) => {
                SandboxType::None
            }
            Backend::Bubblewrap { .. } => SandboxType::LinuxBubblewrap,
            Backend::Landlock => SandboxType::LinuxLandlock,
            Backend::Seatbelt { .. } => SandboxType::MacosSeatbelt,
        }
    }

    /// 自动降级到 Landlock 时的结构化描述；没有降级时为 `None`。
    ///
    /// 上层可直接使用此结构发布会话事件或记录诊断。
    pub fn degradation(&self) -> Option<&SandboxDegradation> {
        self.inner.degradation.as_ref()
    }

    /// 本次后端选择中 bubblewrap 发现或探针失败的结构化诊断。
    pub fn bwrap_probe_diagnostic(&self) -> Option<&BwrapProbeDiagnostic> {
        self.inner.bwrap_diagnostic.as_ref()
    }

    /// 策略要求沙箱时，后端是否真的可用。
    ///
    /// 显式关闭（`KIANA_SANDBOX=none` / `SandboxType::None`）也算可用：调用方已经
    /// 明确选择不隔离，`spawn` 不会因此失败。
    pub fn is_available(&self) -> bool {
        !matches!(
            self.inner.backend,
            Backend::Unavailable { .. } | Backend::Unsupported(_)
        )
    }

    /// 后端是否支持「可写根内的只读子路径」这种减法规则。
    ///
    /// bubblewrap 使用后置的 `--ro-bind`，Seatbelt 在 SBPL 写规则中排除受保护路径。
    /// Landlock 的 path-beneath 规则只有加法，无法在可写根内添加只读例外。
    pub fn enforces_read_only_subpaths(&self) -> bool {
        self.sandbox_type().enforces_read_only_subpaths()
    }

    /// 预览后端命令和参数。实际执行须使用 [`SandboxManager::spawn`] 或
    /// [`SandboxManager::spawn_relayed`]，由启动入口安装继承 FD、Landlock 和私有临时目录。
    ///
    /// `--chdir` 使用 [`SandboxManager::cwd`]；需要让命令在别的工作目录里跑时用
    /// [`SandboxManager::spawn`]（它读取 [`SpawnOptions::cwd`]）。
    pub fn wrap_command(
        &self,
        program: &str,
        args: &[String],
    ) -> Result<SandboxCommand, SandboxError> {
        self.wrap_command_in(program, args, &self.inner.cwd, None)
    }

    fn wrap_command_in(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
        scratch: Option<&Path>,
    ) -> Result<SandboxCommand, SandboxError> {
        if program.is_empty() {
            return Err(SandboxError::EmptyCommand);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = cwd;
        let sandbox_type = self.sandbox_type();
        let (program, args) = match &self.inner.backend {
            Backend::Unavailable { reason } => return Err(self.unavailable_reason(reason)),
            Backend::Unsupported(backend) => return Err(SandboxError::Unsupported(backend)),
            #[cfg(target_os = "linux")]
            Backend::Bubblewrap { path } => (
                path.to_str()
                    .ok_or_else(|| SandboxError::NonUtf8Path(path.clone()))?
                    .to_owned(),
                bwrap::build_args(&self.inner.policy, cwd, program, args)?,
            ),
            #[cfg(not(target_os = "linux"))]
            Backend::Bubblewrap { path } => {
                let _ = path;
                return Err(SandboxError::Unsupported("linux-bubblewrap"));
            }
            #[cfg(not(target_os = "linux"))]
            Backend::Landlock => return Err(SandboxError::Unsupported("linux-landlock")),
            Backend::Seatbelt { executable } => {
                let executable = executable
                    .to_str()
                    .filter(|_| executable.is_absolute())
                    .ok_or_else(|| {
                        self.unavailable_reason(
                            "Seatbelt requires an absolute UTF-8 executable path",
                        )
                    })?;
                let (_, args) = seatbelt::build_command_with_scratch(
                    &self.inner.policy,
                    &seatbelt::SeatbeltProfileOptions::default(),
                    program,
                    args,
                    &self.inner.cwd,
                    scratch,
                )?;
                (executable.to_owned(), args)
            }
            #[cfg(target_os = "linux")]
            Backend::Landlock => (program.to_owned(), args.to_vec()),
            Backend::Disabled => (program.to_owned(), args.to_vec()),
        };
        Ok(SandboxCommand {
            program,
            args,
            sandbox_type,
        })
    }

    fn prepare_launch(
        &self,
        program: &str,
        args: &[String],
        options: &mut SpawnOptions,
    ) -> Result<SandboxCommand, SandboxError> {
        #[cfg(target_os = "macos")]
        let scratch = if self.sandbox_type() == SandboxType::MacosSeatbelt {
            let path = self.inner.seatbelt_scratch.path()?;
            seatbelt::set_scratch_environment(options, &path);
            Some(path)
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        let scratch: Option<PathBuf> = None;

        let cwd = self.launch_cwd(options);
        let command = self.wrap_command_in(program, args, cwd, scratch.as_deref())?;
        match &self.inner.backend {
            #[cfg(target_os = "linux")]
            Backend::Bubblewrap { path } => {
                let trusted =
                    bwrap::trusted_executable(path, cwd, self.inner.policy.writable_roots())
                        .filter(|trusted| {
                            bwrap::trusted_executable(
                                trusted,
                                &self.inner.cwd,
                                self.inner.policy.writable_roots(),
                            )
                            .is_some()
                        })
                        .ok_or_else(|| {
                            self.unavailable_reason(
                                "bubblewrap executable is not in a trusted location",
                            )
                        })?;
                let program = trusted
                    .to_str()
                    .ok_or_else(|| SandboxError::NonUtf8Path(trusted.clone()))?
                    .to_owned();
                return Ok(SandboxCommand { program, ..command });
            }
            Backend::Seatbelt { executable }
                if seatbelt::probe_seatbelt_at(executable).is_none() =>
            {
                return Err(self.unavailable_reason(&format!(
                    "Seatbelt executable {} is unavailable",
                    executable.display()
                )));
            }
            _ => {}
        }
        Ok(command)
    }

    fn launch_cwd<'a>(&'a self, options: &'a SpawnOptions) -> &'a Path {
        options
            .cwd
            .as_deref()
            .filter(|cwd| !cwd.as_os_str().is_empty())
            .unwrap_or(&self.inner.cwd)
    }

    /// 在沙箱中启动进程。
    ///
    /// 调用方仍负责等待、超时、`kill` 与输出读取。
    /// [`SpawnOptions::cwd`] 同时决定 bubblewrap 的 `--chdir` 与子进程的工作目录。
    pub fn spawn(
        &self,
        program: &str,
        args: &[String],
        options: &SpawnOptions,
    ) -> Result<tokio::process::Child, SandboxError> {
        let mut options = options.clone();
        let command = self.prepare_launch(program, args, &mut options)?;
        #[cfg(target_os = "linux")]
        match command.sandbox_type {
            SandboxType::LinuxLandlock => {
                let rules = self.landlock_rules(&mut options)?;
                let filter = seccomp::compile_landlock(self.inner.policy.network_access())?;
                return spawn::spawn_with_attachments(
                    &command.program,
                    &command.args,
                    &options,
                    spawn::SpawnAttachments {
                        landlock_fd: Some(rules.fd()),
                        seccomp: Some(filter),
                        ..Default::default()
                    },
                );
            }
            SandboxType::LinuxBubblewrap => {
                let mut command = command;
                let (_filter, attachments, transport) =
                    self.prepare_bubblewrap(&mut command, &mut options)?;
                let mut child = spawn::spawn_with_attachments(
                    &command.program,
                    &command.args,
                    &options,
                    attachments,
                )?;
                self.activate_proxy(transport, &mut child);
                return Ok(child);
            }
            _ => {}
        }
        spawn::spawn_command(&command.program, &command.args, &options)
    }

    /// 启动沙箱命令并提供可在等待后查询的执行结果。
    ///
    /// Unix 监督进程在启动受包装命令前写入 started 记录，在等待完成后写入退出码。
    /// 启动记录只表明已经尝试执行包装命令。监督进程在写退出记录前被强制终止时，
    /// [`RelayedChild::outcome`] 返回 [`ExecutionStatus::Unconfirmed`]。
    /// Windows 使用私有 Job Object 监督进程树，并从内核查询退出状态。
    pub fn spawn_relayed(
        &self,
        program: &str,
        args: &[String],
        options: &SpawnOptions,
    ) -> Result<RelayedChild, SandboxError> {
        let mut options = options.clone();
        let command = self.prepare_launch(program, args, &mut options)?;
        #[cfg(unix)]
        {
            #[cfg(target_os = "linux")]
            if command.sandbox_type == SandboxType::LinuxLandlock {
                let ruleset = self.landlock_rules(&mut options)?;
                let seccomp = seccomp::compile_landlock(self.inner.policy.network_access())?;
                return Self::spawn_relay_process(
                    &command,
                    &options,
                    spawn::SpawnAttachments {
                        landlock_fd: Some(ruleset.fd()),
                        seccomp: Some(seccomp),
                        ..Default::default()
                    },
                    relay::RelayStatus::landlock_pipe()?,
                );
            }
            #[cfg(target_os = "linux")]
            if command.sandbox_type == SandboxType::LinuxBubblewrap {
                let mut command = command;
                let (_filter, attachments, transport) =
                    self.prepare_bubblewrap(&mut command, &mut options)?;
                let mut child = Self::spawn_relay_process(
                    &command,
                    &options,
                    attachments,
                    relay::RelayStatus::pipe()?,
                )?;
                child.proxy_log = self.activate_proxy(transport, child.child_mut());
                return Ok(child);
            }
            Self::spawn_relay_process(
                &command,
                &options,
                spawn::SpawnAttachments::default(),
                relay::RelayStatus::pipe()?,
            )
        }
        #[cfg(windows)]
        {
            windows_relay::spawn_relayed(&command.program, &command.args, &options)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = command;
            Err(SandboxError::Unsupported("sandbox relay"))
        }
    }

    #[cfg(unix)]
    fn spawn_relay_process(
        command: &SandboxCommand,
        options: &SpawnOptions,
        mut attachments: spawn::SpawnAttachments,
        channel: (relay::RelayStatus, std::os::fd::OwnedFd),
    ) -> Result<RelayedChild, SandboxError> {
        use std::os::fd::AsRawFd;
        let (status, writer) = channel;
        let (relay_program, relay_args) = relay::relay_command(&command.program, &command.args);
        attachments.status_fd = Some(writer.as_raw_fd());
        let child =
            spawn::spawn_with_attachments(relay_program, &relay_args, options, attachments)?;
        Ok(RelayedChild::new(child, status))
    }

    #[cfg(target_os = "linux")]
    fn landlock_rules(
        &self,
        options: &mut SpawnOptions,
    ) -> Result<landlock::LandlockRuleset, SandboxError> {
        let scratch = self.inner.landlock_scratch.path()?;
        let home = landlock::launch_home(options);
        let rules = landlock::LandlockRuleset::new(
            &self.inner.policy,
            self.launch_cwd(options),
            Some(&scratch),
            home.as_deref(),
        )?
        .ok_or_else(|| self.unavailable_reason(LANDLOCK_UNAVAILABLE))?;
        landlock::set_scratch_environment(options, &scratch);
        Ok(rules)
    }

    fn unavailable_reason(&self, reason: &str) -> SandboxError {
        SandboxError::Unavailable {
            policy: self.inner.policy.label(),
            reason: reason.to_string(),
        }
    }
}

fn ensure_launch_policy(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    if let NetworkPolicy::ProxyOnly { endpoint, .. } = policy.network_policy() {
        let managed = policy.managed_proxy().is_some();
        if managed && endpoint.is_ipv4() && endpoint.ip().is_loopback() && endpoint.port() != 0 {
            return Ok(());
        }
        return Err(SandboxError::Unavailable {
            policy: policy.label(),
            reason: "proxy-only networking requires a managed proxy transport with a numeric IPv4 loopback endpoint".into(),
        });
    }
    Ok(())
}

fn unsupported_managed_proxy(policy: &SandboxPolicy) -> SandboxError {
    SandboxError::Unavailable {
        policy: policy.label(),
        reason: "managed proxy transport requires isolated Linux bubblewrap networking".into(),
    }
}

#[cfg(target_os = "linux")]
fn explicit_bwrap_path(policy: &SandboxPolicy, cwd: &Path) -> Result<PathBuf, SandboxError> {
    let override_path = std::env::var_os("KIANA_BWRAP").map(PathBuf::from);
    match bwrap::working_bwrap(policy, cwd, override_path.as_deref())? {
        bwrap::BwrapDiscovery::Available(path) => Ok(path),
        bwrap::BwrapDiscovery::Unavailable(diagnostic) => Err(SandboxError::Unavailable {
            policy: policy.label(),
            reason: bubblewrap_guidance(Some(&diagnostic)),
        }),
    }
}

const LANDLOCK_UNAVAILABLE: &str = "the running kernel does not support Landlock or cannot enforce this policy's network restriction. Next action: set sandbox.backend to \"auto\" to try bubblewrap.";

/// 解析 `KIANA_SANDBOX`；去空白、大小写不敏感，无法识别的值按自动处理（与现状一致）。
fn parse_backend_preference(value: Option<&str>) -> SandboxBackend {
    match value
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("none" | "off" | "disabled" | "false") => SandboxBackend::None,
        Some("bwrap" | "bubblewrap") => SandboxBackend::Bubblewrap,
        Some("landlock") => SandboxBackend::Landlock,
        Some("seatbelt") => SandboxBackend::Seatbelt,
        _ => SandboxBackend::Auto,
    }
}

/// `KIANA_SANDBOX` 是否被显式设成「关闭沙箱」。
fn sandbox_explicitly_disabled() -> bool {
    std::env::var("KIANA_SANDBOX")
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "none" | "off" | "disabled" | "false"
            )
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn danger_full_access_needs_no_backend() {
        let manager = SandboxManager::new(SandboxPolicy::danger_full_access(), "/tmp");
        assert_eq!(manager.sandbox_type(), SandboxType::None);
        assert!(manager.is_available());
        let command = manager
            .wrap_command("/bin/echo", &["hi".to_string()])
            .expect("passthrough");
        assert_eq!(command.program, "/bin/echo");
        assert_eq!(command.args, vec!["hi".to_string()]);
    }

    #[test]
    fn explicit_none_disables_a_sandboxed_policy() {
        let manager =
            SandboxManager::with_type(SandboxType::None, SandboxPolicy::read_only(), "/tmp")
                .expect("explicit disable");
        assert_eq!(manager.sandbox_type(), SandboxType::None);
        assert!(manager.is_available());
        assert!(
            manager
                .wrap_command("/bin/echo", &[])
                .expect("explicit disable")
                .args
                .is_empty()
        );
    }

    #[test]
    fn policy_accessors_round_trip() {
        let policy = SandboxPolicy::workspace_write("/workspace")
            .with_network_access(true)
            .with_read_only_subpaths(vec![PathBuf::from("/workspace/.git")]);
        assert!(policy.requires_sandbox());
        assert!(policy.network_access());
        assert_eq!(policy.writable_roots(), &[PathBuf::from("/workspace")]);
        assert_eq!(
            policy.read_only_subpaths(),
            &[PathBuf::from("/workspace/.git")]
        );
        assert_eq!(policy.label(), "workspace-write");
    }

    #[test]
    fn fail_closed_manager_never_spawns_unsandboxed() {
        let manager = SandboxManager::fail_closed(
            SandboxPolicy::workspace_write("/workspace"),
            PathBuf::from("/workspace"),
            "invalid policy".to_string(),
        );
        assert_eq!(manager.sandbox_type(), SandboxType::None);
        assert!(!manager.is_available());
        let error = manager
            .wrap_command("/bin/echo", &[])
            .expect_err("fail-closed must reject");
        assert!(matches!(error, SandboxError::Unavailable { .. }));
        assert!(error.to_string().contains("invalid policy"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_backend_support_for_subtractive_read_only_subpaths() {
        let policy = SandboxPolicy::workspace_write("/tmp");
        if let Ok(manager) =
            SandboxManager::with_type(SandboxType::LinuxBubblewrap, policy.clone(), "/tmp")
        {
            assert!(manager.enforces_read_only_subpaths());
        }
        if let Ok(manager) = SandboxManager::with_type(SandboxType::LinuxLandlock, policy, "/tmp") {
            assert!(!manager.enforces_read_only_subpaths());
        }
    }

    #[test]
    fn backend_preference_parsing_is_case_insensitive_and_trimmed() {
        assert_eq!(parse_backend_preference(None), SandboxBackend::Auto);
        assert_eq!(parse_backend_preference(Some("")), SandboxBackend::Auto);
        assert_eq!(parse_backend_preference(Some("auto")), SandboxBackend::Auto);
        assert_eq!(
            parse_backend_preference(Some("not-a-backend")),
            SandboxBackend::Auto
        );
        for value in ["none", " off ", "DISABLED", "False"] {
            assert_eq!(
                parse_backend_preference(Some(value)),
                SandboxBackend::None,
                "{value:?}"
            );
        }
        for value in ["bwrap", " BUBBLEWRAP "] {
            assert_eq!(
                parse_backend_preference(Some(value)),
                SandboxBackend::Bubblewrap,
                "{value:?}"
            );
        }
        assert_eq!(
            parse_backend_preference(Some("Landlock")),
            SandboxBackend::Landlock
        );
    }

    fn probe(bwrap: bool, landlock: bool) -> SandboxProbe {
        SandboxProbe {
            platform: SandboxPlatform::Linux,
            bwrap: bwrap.then(|| PathBuf::from("/usr/bin/bwrap")),
            landlock_supported: landlock,
            seatbelt: None,
        }
    }

    #[test]
    fn auto_selection_prefers_bubblewrap_and_degrades_to_landlock() {
        for (bwrap, landlock, expected) in [
            (true, true, SandboxType::LinuxBubblewrap),
            (true, false, SandboxType::LinuxBubblewrap),
            (false, true, SandboxType::LinuxLandlock),
            (false, false, SandboxType::None),
        ] {
            let manager = SandboxManager::from_probe(
                SandboxPolicy::read_only(),
                PathBuf::from("/workspace"),
                SandboxBackend::Auto,
                probe(bwrap, landlock),
                None,
            );
            assert_eq!(manager.sandbox_type(), expected);
            assert_eq!(manager.degradation().is_some(), !bwrap && landlock);
        }
    }

    #[test]
    fn explicit_backends_never_switch_silently() {
        for bwrap in [true, false] {
            for landlock in [true, false] {
                for (backend, available, expected) in [
                    (
                        SandboxBackend::Bubblewrap,
                        bwrap,
                        SandboxType::LinuxBubblewrap,
                    ),
                    (
                        SandboxBackend::Landlock,
                        landlock,
                        SandboxType::LinuxLandlock,
                    ),
                ] {
                    let manager = SandboxManager::from_probe(
                        SandboxPolicy::read_only(),
                        PathBuf::from("/workspace"),
                        backend,
                        probe(bwrap, landlock),
                        None,
                    );
                    assert_eq!(manager.is_available(), available);
                    assert_eq!(
                        manager.sandbox_type(),
                        if available {
                            expected
                        } else {
                            SandboxType::None
                        }
                    );
                    assert!(manager.degradation().is_none());
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn auto_selection_degrades_with_structured_event() {
        let manager = SandboxManager::from_probe(
            SandboxPolicy::workspace_write("/workspace"),
            PathBuf::from("/workspace"),
            SandboxBackend::Auto,
            probe(false, true),
            None,
        );
        assert_eq!(manager.sandbox_type(), SandboxType::LinuxLandlock);
        assert!(
            manager.is_available(),
            "degraded backend must still execute"
        );
        assert!(!manager.enforces_read_only_subpaths());
        let degradation = manager
            .degradation()
            .expect("auto degradation must be reported");
        assert_eq!(degradation.policy, "workspace-write");
        assert_eq!(degradation.expected, SandboxType::LinuxBubblewrap);
        assert_eq!(degradation.actual, SandboxType::LinuxLandlock);
        assert!(
            degradation
                .unprotected_subpaths
                .contains(&PathBuf::from("/workspace/.git"))
        );
        assert!(
            degradation
                .unprotected_subpaths
                .contains(&PathBuf::from("/workspace/.kiana"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn auto_selection_without_any_backend_fails_closed_with_guidance() {
        let manager = SandboxManager::from_probe(
            SandboxPolicy::workspace_write("/workspace"),
            PathBuf::from("/workspace"),
            SandboxBackend::Auto,
            probe(false, false),
            None,
        );
        assert!(!manager.is_available());
        assert!(manager.degradation().is_none());
        let error = manager
            .wrap_command("/bin/echo", &[])
            .expect_err("fail-closed must reject");
        let text = error.to_string();
        assert!(text.contains("apt install bubblewrap"), "{text}");
        assert!(
            text.contains("kiana --no-sandbox") && text.contains("isolation"),
            "{text}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn explicit_bubblewrap_failure_does_not_degrade() {
        let manager = SandboxManager::from_probe(
            SandboxPolicy::workspace_write("/workspace"),
            PathBuf::from("/workspace"),
            SandboxBackend::Bubblewrap,
            probe(false, true),
            None,
        );
        assert_eq!(manager.sandbox_type(), SandboxType::None);
        assert!(
            !manager.is_available(),
            "explicit backend failure must fail closed"
        );
        assert!(manager.degradation().is_none());
        let error = manager
            .wrap_command("/bin/echo", &[])
            .expect_err("fail-closed must reject");
        assert!(matches!(error, SandboxError::Unavailable { .. }));
    }
}
