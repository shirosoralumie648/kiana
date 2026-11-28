//! 进程级文件系统/网络沙箱。
//!
//! # 这个 crate 解决什么问题
//!
//! `bash` 工具默认直接在宿主进程的权限下跑命令：模型可以写任意路径、读 `~/.ssh`、
//! 访问网络。本 crate 把「一条命令」包进一个受控的执行环境，提供三种后端：
//!
//! - **bubblewrap（Linux 主后端）**：用 `bwrap` 构造挂载命名空间。默认只读绑定 `/`，
//!   再把策略允许的根目录以读写方式绑回去；网络用 `--unshare-net` 关闭。这是最完整的
//!   一层：写与网络都受约束；读取仍然是全盘可读（见下方边界说明）。
//! - **Landlock（Linux 回退）**：内核 5.13+ 的 unprivileged LSM。只处理写类访问，
//!   因此它限制「写哪里」，不限制「读哪里」；ABI 4+ 还能拒绝 TCP bind/connect，
//!   但 UDP、ICMP、Unix socket 不在覆盖范围内。在 `bwrap` 不可用（容器、无 user
//!   namespace）时仍然能挡住最危险的写操作；需要完整网络隔离时应使用 bubblewrap。
//!   策略禁止网络而内核 ABI < 4 时，Landlock 后端会拒绝启用（fail-closed），不会
//!   静默放行网络。Landlock 也没有减法规则，无法在「可写整个根」之后再让
//!   `.git` / `.kiana` 只读。**自动选择**在 `bwrap` 不可用时会降级到 Landlock：
//!   stderr 打印一次显眼警告，并通过 [`SandboxManager::degradation`] 暴露结构化
//!   降级信息；显式 `KIANA_SANDBOX=bwrap` / `landlock` 不会静默换后端。两种后端
//!   都不可用时 fail-closed，错误文本给出安装 bubblewrap 与逃生舱指引
//!   （见 [`SandboxManager::new`]）。
//!
//! - **Seatbelt（macOS）**：用固定路径的 `sandbox-exec` 加载内存中的 SBPL 策略，
//!   约束写入与网络访问，并保护可写根内的只读子路径。
//!
//! # 设计边界
//!
//! - **不做审批**。本 crate 只回答「这条命令在什么沙箱里跑」，不回答「用户是否允许」。
//!   审批/权限策略属于 `kiana-permissions`（后续）。
//! - **不替换 bash 执行器**。调用方仍然负责超时、流式输出、进程树清理与错误文案；
//!   本 crate 只提供 [`SandboxManager::spawn`] 与 [`SandboxManager::wrap_command`]。
//! - **fail-closed**。策略需要沙箱但后端不可用时，`spawn` 返回错误；只有显式
//!   `KIANA_SANDBOX=none` 或 `SandboxType::None` 才会放行。
//!
//! # 环境变量
//!
//! - `KIANA_SANDBOX`：`auto`（默认）/ `bwrap` / `landlock` / `none`。
//! - `KIANA_SANDBOX_POLICY`：`read-only` / `workspace-write` / `danger-full-access`。
//!   设置后 [`SandboxManager::from_env`] 会为 `bash` 工具自动构造沙箱；未设置时保持
//!   现有行为（不启用沙箱）。
//! - `KIANA_BWRAP`：显式指定 `bwrap` 可执行文件路径。
//!
//! # 与 Codex 的关系
//!
//! 架构取自 `reference_project/codex/codex-rs/sandboxing` 与 `linux-sandbox`：
//! `SandboxManager` 负责选择后端、构造命令；bubblewrap 参数遵循其「先只读绑定 `/`，
//! 再逐层绑定可写根与只读子路径」的顺序。Kiana 侧刻意缩小了策略模型（三种策略而不是
//! Codex 的完整 permission profile），避免把 `codex-protocol` 的类型带进来。

pub mod env_policy;
mod error;
mod policy;
mod spawn;

#[cfg(target_os = "linux")]
mod bwrap;
mod execution_policy;
#[cfg(target_os = "linux")]
mod landlock;
mod relay;
pub mod seatbelt;

pub use error::SandboxError;
pub use execution_policy::{
    ExecutionPolicy, ExecutionStatus, SandboxDecision, SandboxDenial, ToolInput,
    case_insensitive_filesystem, normalize_lexical, path_is_within, resolve_real_path,
};
pub use policy::{DEFAULT_PROTECTED_SUBDIR_NAMES, SandboxPolicy, default_protected_subpaths};
pub use relay::{RelayedChild, parse_status};
pub use spawn::{SpawnOptions, StdioMode};

use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

/// 实际使用的沙箱后端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxType {
    /// 不沙箱。可能来自 `DangerFullAccess`、显式 `none`，或「后端不可用」。
    None,
    /// Linux bubblewrap（挂载命名空间 + 可选网络命名空间）。
    LinuxBubblewrap,
    /// Linux Landlock（只限制写类文件系统访问）。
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

/// 后端探测快照。可执行文件路径应为绝对路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxProbe {
    pub platform: SandboxPlatform,
    pub bwrap: Option<PathBuf>,
    pub landlock_supported: bool,
    pub seatbelt: Option<PathBuf>,
}

impl SandboxProbe {
    /// 探测宿主上可用于默认只读策略的后端。
    pub fn detect() -> Self {
        let policy = SandboxPolicy::read_only();
        let probe = Self::detect_for(SandboxBackend::Auto, &policy, None);
        #[cfg(target_os = "linux")]
        if probe.bwrap.is_some() {
            return Self {
                landlock_supported: landlock_available(&policy),
                ..probe
            };
        }
        probe
    }

    fn detect_for(
        backend: SandboxBackend,
        policy: &SandboxPolicy,
        bwrap_path: Option<&Path>,
    ) -> Self {
        let mut probe = Self::default();
        match probe.platform {
            #[cfg(target_os = "linux")]
            SandboxPlatform::Linux => {
                if matches!(backend, SandboxBackend::Auto | SandboxBackend::Bubblewrap) {
                    probe.bwrap = probe_configured_bwrap(bwrap_path);
                }
                if backend == SandboxBackend::Landlock
                    || (backend == SandboxBackend::Auto && probe.bwrap.is_none())
                {
                    probe.landlock_supported = landlock_available(policy);
                }
            }
            SandboxPlatform::Macos
                if matches!(backend, SandboxBackend::Auto | SandboxBackend::Seatbelt) =>
            {
                probe.seatbelt = seatbelt::probe_seatbelt();
            }
            _ => {}
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (policy, bwrap_path);
        probe
    }
}

impl Default for SandboxProbe {
    fn default() -> Self {
        Self {
            platform: SandboxPlatform::current(),
            bwrap: None,
            landlock_supported: false,
            seatbelt: None,
        }
    }
}

/// 启动配置。提供探测快照时，构造 manager 不再执行宿主探测。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxLaunchConfig {
    pub requested_backend: SandboxBackend,
    /// 优先探测的 bubblewrap 绝对路径，随后搜索 PATH。
    pub bwrap_path: Option<PathBuf>,
    pub probe: Option<SandboxProbe>,
}

/// 自动降级到 Landlock 时的结构化描述。
///
/// 只有**自动选择**（`KIANA_SANDBOX` 未设置、为 `auto` 或其它无法识别的值）在
/// bubblewrap 不可用、而 Landlock 可用时才会产生：这是唯一一条允许换后端的路径。
/// 显式 `KIANA_SANDBOX=bwrap` / `landlock` 不会降级，也不会产生本结构。
///
/// 构造 manager 时本 crate 会向 stderr 打印一次人类可读警告；不希望解析文本的
/// 上层（会话事件、遥测）应读取 [`SandboxManager::degradation`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxDegradation {
    /// 策略名称（`read-only` / `workspace-write`）。
    pub policy: &'static str,
    /// 本来应使用的后端。
    pub expected: SandboxType,
    /// 实际使用的后端。
    pub actual: SandboxType,
    /// 在 Landlock 下不再受只读保护的子路径（通常是 `.git` / `.kiana`）。
    ///
    /// 对没有可写根的策略（`read-only`）为空。
    pub unprotected_subpaths: Vec<PathBuf>,
}

impl SandboxDegradation {
    /// 稳定事件名，供上层写入日志/会话事件时匹配。
    pub const EVENT_NAME: &'static str = "sandbox.degraded";

    /// 人类可读摘要（stderr 一次性警告的正文）。
    pub fn message(&self) -> String {
        let protection = if self.unprotected_subpaths.is_empty() {
            "Landlock only restricts write-like filesystem access and TCP; UDP, ICMP and \
             Unix-socket traffic is not isolated"
                .to_string()
        } else {
            format!(
                "these protected subpaths are no longer read-only inside writable roots: {}",
                self.unprotected_subpaths
                    .iter()
                    .map(|path| format!("`{}`", path.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        format!(
            "sandbox degraded: `{}` is unavailable, using the weaker `{}` backend for policy \
             `{}`; {protection}; {BUBBLEWRAP_INSTALL_HINT} for full protection, or set \
             KIANA_SANDBOX=none to run unsandboxed (that removes all filesystem and network \
             isolation, so only do it for commands you trust)",
            self.expected.as_str(),
            self.actual.as_str(),
            self.policy,
        )
    }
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
/// 这样构造之后才创建/替换的可写根仍然是可写的。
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
}

#[derive(Clone)]
enum Backend {
    /// 不施加隔离。`explicit` 为真表示调用方明确关闭；为假表示「需要沙箱但没有后端」。
    None {
        explicit: bool,
    },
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
    /// 按平台与环境变量选择后端。
    ///
    /// `DangerFullAccess` 直接返回 `None` 后端。未显式指定后端时，Linux 依次
    /// 尝试 bubblewrap 和 Landlock，macOS 尝试固定系统路径的 Seatbelt。
    ///
    /// **自动选择**（`KIANA_SANDBOX` 未设置、`auto` 或无法识别的值）在 bubblewrap
    /// 不可用时会降级到 Landlock，即使策略要求保护 `.git` / `.kiana`：
    /// - 向 stderr 打印一次进程级警告（不会每条命令刷屏）；
    /// - 通过 [`SandboxManager::degradation`] 暴露结构化降级描述，供上层事件/日志使用。
    ///
    /// 显式 `KIANA_SANDBOX=bwrap` / `landlock` **不会**静默降级到另一个后端：指定的
    /// 后端不可用时保持 fail-closed，第一条命令报错。两种后端都不可用时同样
    /// fail-closed，错误文本包含安装 bubblewrap、显式 `KIANA_SANDBOX=landlock` 与
    /// `KIANA_SANDBOX=none`（含风险提示）的可操作指引。
    ///
    /// 第一次构造会执行 bubblewrap 探针（最多阻塞 500ms）与 Landlock ABI 探测。
    /// 成功结果在进程内永久缓存，失败结果 30 秒后重试；在异步上下文里应尽量在启动
    /// 阶段构造 manager，避免在 worker 上做这次探测。
    pub fn new(policy: SandboxPolicy, cwd: impl Into<PathBuf>) -> Self {
        let cwd = cwd.into();
        if !policy.requires_sandbox() {
            return Self::disabled(policy, cwd, true);
        }

        let preference = parse_backend_preference(std::env::var("KIANA_SANDBOX").ok().as_deref());
        if preference == SandboxBackend::None {
            return Self::disabled(policy, cwd, true);
        }

        let mut probe = SandboxProbe::default();
        #[cfg(target_os = "linux")]
        {
            if matches!(
                preference,
                SandboxBackend::Auto | SandboxBackend::Bubblewrap
            ) {
                probe.bwrap = bwrap::working_bwrap();
            }
            if preference == SandboxBackend::Landlock
                || (preference == SandboxBackend::Auto && probe.bwrap.is_none())
            {
                probe.landlock_supported = landlock_available(&policy);
            }
        }
        if probe.platform == SandboxPlatform::Macos && preference == SandboxBackend::Auto {
            probe.seatbelt = seatbelt::probe_seatbelt();
        }
        if probe.platform != SandboxPlatform::Linux
            && matches!(
                preference,
                SandboxBackend::Bubblewrap | SandboxBackend::Landlock
            )
        {
            return Self::disabled(policy, cwd, false);
        }
        Self::from_probe(policy, cwd, preference, probe)
    }

    /// 用类型化配置选择后端，不读取旧的 KIANA_SANDBOX 环境变量。
    pub fn from_config(policy: SandboxPolicy, cwd: PathBuf, config: SandboxLaunchConfig) -> Self {
        if !policy.requires_sandbox() {
            let platform = config
                .probe
                .map_or_else(SandboxPlatform::current, |probe| probe.platform);
            return Self::with_backend(
                policy,
                cwd,
                platform,
                Backend::None { explicit: true },
                None,
            );
        }

        let SandboxLaunchConfig {
            requested_backend,
            bwrap_path,
            probe,
        } = config;
        let probe = probe.unwrap_or_else(|| {
            SandboxProbe::detect_for(requested_backend, &policy, bwrap_path.as_deref())
        });
        Self::from_probe(policy, cwd, requested_backend, probe)
    }

    fn from_probe(
        policy: SandboxPolicy,
        cwd: PathBuf,
        preference: SandboxBackend,
        probe: SandboxProbe,
    ) -> Self {
        use SandboxBackend::{Auto, Bubblewrap, Landlock, Seatbelt};
        use SandboxPlatform::{Linux, Macos, Other, Windows};

        let mut degradation = None;
        let backend = match (probe.platform, preference) {
            (_, SandboxBackend::None) => Backend::Unavailable {
                reason: format!(
                    "sandbox.backend=none requires danger-full-access for {}",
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
                        warn_degradation_once(&details);
                        degradation = Some(details);
                        Backend::Landlock
                    }
                    (Landlock, _, true) => Backend::Landlock,
                    (Auto, None, false) => Backend::Unavailable {
                        reason: no_backend_guidance(),
                    },
                    _ => Backend::None { explicit: false },
                }
            }
            (Linux, Seatbelt) => Backend::Unavailable {
                reason: "seatbelt is only available on macOS".to_string(),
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
        Self::with_backend(policy, cwd, probe.platform, backend, degradation)
    }

    /// 从 `KIANA_SANDBOX_POLICY` 构造；未设置或为 `danger-full-access` 时返回 `None`。
    ///
    /// 这是给 `bash` 工具的零配置入口：设置
    /// `KIANA_SANDBOX_POLICY=workspace-write` 即可让默认工具表启用沙箱。
    ///
    /// 无法识别的策略名不会被当成「不沙箱」（那会把拼写错误变成 fail-open），而是
    /// 返回一个 `spawn` 必然失败的 manager，让错误在第一条命令上显式暴露。
    /// `KIANA_SANDBOX=none` 在这里仍然有效：它是显式的、整条策略链的关闭开关。
    pub fn from_env(cwd: impl AsRef<Path>) -> Option<Self> {
        let cwd = cwd.as_ref().to_path_buf();
        // 显式关闭优先级最高：错误信息里给出的 `KIANA_SANDBOX=none` 逃生舱对
        // 「策略值非法 / 非 UTF-8」同样有效。
        if sandbox_explicitly_disabled() {
            return None;
        }
        let raw = std::env::var_os("KIANA_SANDBOX_POLICY")?;
        // 非 UTF-8 的值不能被 `.ok()?` 当成「未设置」——那会静默关闭沙箱。
        let policy_name = match raw.into_string() {
            Ok(name) => name,
            Err(_) => {
                return Some(Self::fail_closed(
                    SandboxPolicy::read_only(),
                    cwd,
                    "KIANA_SANDBOX_POLICY is not valid UTF-8; expected read-only, \
                     workspace-write, or danger-full-access (set KIANA_SANDBOX=none to run \
                     unsandboxed)"
                        .to_string(),
                ));
            }
        };
        // 空字符串等价于「未设置」：CI 里常见的 `export KIANA_SANDBOX_POLICY="${X:-}"`
        // 不应让所有 bash 调用 fail-closed。
        if policy_name.trim().is_empty() {
            return None;
        }
        let policy = match policy_name.trim().to_ascii_lowercase().as_str() {
            "read-only" | "readonly" => SandboxPolicy::read_only(),
            "workspace-write" | "workspace" => SandboxPolicy::workspace_write(&cwd),
            "danger-full-access" | "danger" | "none" | "off" | "disabled" => return None,
            _ => {
                return Some(Self::fail_closed(
                    SandboxPolicy::read_only(),
                    cwd,
                    format!(
                        "unrecognized KIANA_SANDBOX_POLICY value {:?}; expected read-only, \
                         workspace-write, or danger-full-access (set KIANA_SANDBOX=none to run \
                         unsandboxed)",
                        policy_name.trim()
                    ),
                ));
            }
        };
        Some(Self::new(policy, cwd))
    }

    /// 显式指定后端，主要用于测试与上层配置。
    ///
    /// `SandboxType::None` 表示明确关闭沙箱（即使策略不是 `DangerFullAccess`）。
    pub fn with_type(
        sandbox_type: SandboxType,
        policy: SandboxPolicy,
        cwd: impl Into<PathBuf>,
    ) -> Result<Self, SandboxError> {
        let cwd = cwd.into();
        if matches!(sandbox_type, SandboxType::None) || !policy.requires_sandbox() {
            return Ok(Self::disabled(policy, cwd, true));
        }

        match sandbox_type {
            SandboxType::None => Ok(Self::disabled(policy, cwd, true)),
            SandboxType::LinuxBubblewrap => {
                #[cfg(target_os = "linux")]
                {
                    let path = bwrap::working_bwrap().ok_or_else(|| SandboxError::Unavailable {
                        policy: policy.label(),
                        reason: "bubblewrap was not found or its user-namespace probe failed"
                            .to_string(),
                    })?;
                    Ok(Self::with_backend(
                        policy,
                        cwd,
                        SandboxPlatform::Linux,
                        Backend::Bubblewrap { path },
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
                    landlock::LandlockRuleset::new(&policy)?.ok_or_else(|| {
                        SandboxError::Unavailable {
                            policy: policy.label(),
                            reason: "the running kernel does not support Landlock".to_string(),
                        }
                    })?;
                    Ok(Self::with_backend(
                        policy,
                        cwd,
                        SandboxPlatform::Linux,
                        Backend::Landlock,
                        None,
                    ))
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = policy;
                    Err(SandboxError::Unsupported("linux-landlock"))
                }
            }
            SandboxType::MacosSeatbelt => {
                if SandboxPlatform::current() != SandboxPlatform::Macos {
                    return Err(SandboxError::Unsupported("macos-seatbelt"));
                }
                let executable =
                    seatbelt::probe_seatbelt().ok_or_else(|| SandboxError::Unavailable {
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
                ))
            }
        }
    }

    fn disabled(policy: SandboxPolicy, cwd: PathBuf, explicit: bool) -> Self {
        Self::with_backend(
            policy,
            cwd,
            SandboxPlatform::current(),
            Backend::None { explicit },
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
        )
    }

    fn with_backend(
        policy: SandboxPolicy,
        cwd: PathBuf,
        platform: SandboxPlatform,
        backend: Backend,
        degradation: Option<SandboxDegradation>,
    ) -> Self {
        Self {
            inner: Arc::new(ManagerInner {
                policy,
                cwd,
                platform,
                backend,
                degradation,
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

    /// 策略绑定的工作目录（bubblewrap 的 `--chdir`）。
    pub fn cwd(&self) -> &Path {
        &self.inner.cwd
    }

    /// 实际后端。
    pub fn sandbox_type(&self) -> SandboxType {
        match &self.inner.backend {
            Backend::None { .. } | Backend::Unavailable { .. } | Backend::Unsupported(_) => {
                SandboxType::None
            }
            Backend::Bubblewrap { .. } => SandboxType::LinuxBubblewrap,
            Backend::Landlock => SandboxType::LinuxLandlock,
            Backend::Seatbelt { .. } => SandboxType::MacosSeatbelt,
        }
    }

    /// 自动降级到 Landlock 时的结构化描述；没有降级时为 `None`。
    ///
    /// 显式选择的后端不会降级，因此显式 `KIANA_SANDBOX=landlock` 返回 `None`——
    /// 调用方当时已知情接受 Landlock 的弱隔离。降级发生时本 crate 已在构造时向
    /// stderr 打印过一次警告；上层如需把降级写入会话事件/遥测，应读取这个结构而
    /// 不是解析 stderr。
    pub fn degradation(&self) -> Option<&SandboxDegradation> {
        self.inner.degradation.as_ref()
    }

    /// 策略要求沙箱时，后端是否真的可用。
    ///
    /// 显式关闭（`KIANA_SANDBOX=none` / `SandboxType::None`）也算可用：调用方已经
    /// 明确选择不隔离，`spawn` 不会因此失败。
    pub fn is_available(&self) -> bool {
        match &self.inner.backend {
            Backend::None { explicit } => *explicit || !self.inner.policy.requires_sandbox(),
            Backend::Unavailable { .. } | Backend::Unsupported(_) => false,
            Backend::Bubblewrap { .. } | Backend::Landlock | Backend::Seatbelt { .. } => true,
        }
    }

    /// 后端是否支持「可写根内的只读子路径」这种减法规则。
    ///
    /// bubblewrap 使用后置的 `--ro-bind`，Seatbelt 在 SBPL 写规则中排除受保护路径。
    /// Landlock 的 path-beneath 规则只有加法，无法在可写根内添加只读例外。
    pub fn enforces_read_only_subpaths(&self) -> bool {
        self.sandbox_type().enforces_read_only_subpaths()
    }

    /// 把 `program args` 包装成最终要执行的命令。
    ///
    /// - bubblewrap 和 Seatbelt：返回沙箱可执行文件及完整参数；
    /// - Landlock：返回原命令（隔离在 [`SandboxManager::spawn`] 的 `pre_exec` 中）；
    /// - 无后端且策略要求沙箱：返回 [`SandboxError::Unavailable`]。
    ///
    /// `--chdir` 使用 [`SandboxManager::cwd`]；需要让命令在别的工作目录里跑时用
    /// [`SandboxManager::spawn`]（它读取 [`SpawnOptions::cwd`]）。
    pub fn wrap_command(
        &self,
        program: &str,
        args: &[String],
    ) -> Result<SandboxCommand, SandboxError> {
        self.wrap_command_in(program, args, &self.inner.cwd)
    }

    fn wrap_command_in(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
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
                let (_, args) = seatbelt::build_command(
                    &self.inner.policy,
                    &seatbelt::SeatbeltProfileOptions::default(),
                    program,
                    args,
                )?;
                (executable.to_owned(), args)
            }
            Backend::None { explicit } if self.inner.policy.requires_sandbox() && !explicit => {
                return Err(self.unavailable());
            }
            #[cfg(target_os = "linux")]
            Backend::Landlock => (program.to_owned(), args.to_vec()),
            Backend::None { .. } => (program.to_owned(), args.to_vec()),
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
        options: &SpawnOptions,
    ) -> Result<SandboxCommand, SandboxError> {
        let cwd = options
            .cwd
            .as_deref()
            .filter(|cwd| !cwd.as_os_str().is_empty())
            .unwrap_or(&self.inner.cwd);
        let command = self.wrap_command_in(program, args, cwd)?;
        if command.sandbox_type == SandboxType::MacosSeatbelt
            && seatbelt::probe_seatbelt_at(Path::new(&command.program)).is_none()
        {
            return Err(self.unavailable_reason(&format!(
                "Seatbelt executable {} is unavailable",
                command.program,
            )));
        }
        Ok(command)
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
        let command = self.prepare_launch(program, args, options)?;
        #[cfg(target_os = "linux")]
        if command.sandbox_type == SandboxType::LinuxLandlock {
            // 规则绑定目录当前的 inode，必须在每次启动时重建。
            let ruleset = landlock::LandlockRuleset::new(&self.inner.policy)?
                .ok_or_else(|| self.landlock_unavailable())?;
            return spawn::spawn_command(
                &command.program,
                &command.args,
                options,
                Some(ruleset.fd()),
            );
        }
        spawn::spawn_command(&command.program, &command.args, options, None)
    }

    /// 在沙箱中启动进程，并额外套一个 relay 监督进程来给出确定状态。
    ///
    /// 与 [`SandboxManager::spawn`] 的区别：
    /// - 实际返回的 `child` 是 relay（`/bin/sh` 脚本），它会启动真正的沙箱命令；
    /// - relay 在命令启动前写 `started`、结束后写 `exit <code>`，调用方在 `wait` 之后用
    ///   [`RelayedChild::outcome`] 获取 [`ExecutionStatus`]；
    /// - relay 被外部杀死（超时/取消的进程树清理）时状态是 `Unconfirmed`，而不是一个
    ///   看似确定的退出码。
    ///
    /// `options` 的 stdio/cwd/env 同时作用于 relay 与命令（命令继承 relay 的 cwd/env）。
    /// 后端不可用时在创建任何临时文件之前返回错误；调用方应把它映射为
    /// [`ExecutionStatus::BackendUnavailable`]。
    pub fn spawn_relayed(
        &self,
        program: &str,
        args: &[String],
        options: &SpawnOptions,
    ) -> Result<RelayedChild, SandboxError> {
        let command = self.prepare_launch(program, args, options)?;

        #[cfg(unix)]
        {
            #[cfg(target_os = "linux")]
            if command.sandbox_type == SandboxType::LinuxLandlock {
                let status_dir = relay::create_status_dir()?;
                // Landlock 在 relay 进程上生效，需额外授权它写入自己的状态目录。
                let ruleset = landlock::LandlockRuleset::new_with_extra_writable_roots(
                    &self.inner.policy,
                    std::slice::from_ref(&status_dir),
                )
                .and_then(|ruleset| ruleset.ok_or_else(|| self.landlock_unavailable()));
                let ruleset = match ruleset {
                    Ok(ruleset) => ruleset,
                    Err(error) => {
                        let _ = std::fs::remove_dir_all(&status_dir);
                        return Err(error);
                    }
                };
                return self.spawn_relay_process(&command, options, Some(ruleset.fd()), status_dir);
            }

            let status_dir = relay::create_status_dir()?;
            self.spawn_relay_process(&command, options, None, status_dir)
        }
        #[cfg(not(unix))]
        {
            let _ = command;
            Err(SandboxError::Unsupported("sandbox relay"))
        }
    }

    #[cfg(unix)]
    fn spawn_relay_process(
        &self,
        command: &SandboxCommand,
        options: &SpawnOptions,
        landlock_fd: Option<i32>,
        status_dir: PathBuf,
    ) -> Result<RelayedChild, SandboxError> {
        let status_file = status_dir.join("status");
        let (relay_program, relay_args) =
            relay::relay_command(&command.program, &command.args, &status_file);
        match spawn::spawn_command(&relay_program, &relay_args, options, landlock_fd) {
            Ok(child) => Ok(RelayedChild::new(child, status_file, status_dir)),
            Err(error) => {
                let _ = std::fs::remove_dir_all(&status_dir);
                Err(error)
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn landlock_unavailable(&self) -> SandboxError {
        self.unavailable_reason(
            "the running kernel does not support Landlock (or cannot enforce the policy's network restriction)",
        )
    }

    fn unavailable_reason(&self, reason: &str) -> SandboxError {
        SandboxError::Unavailable {
            policy: self.inner.policy.label(),
            reason: reason.to_string(),
        }
    }
    fn unavailable(&self) -> SandboxError {
        SandboxError::Unavailable {
            policy: self.inner.policy.label(),
            reason: "no working bubblewrap or Landlock backend is available; \
                     install bubblewrap or set KIANA_SANDBOX=none to run unsandboxed"
                .to_string(),
        }
    }
}

/// bubblewrap 的安装指引。包名在各发行版里都叫 `bubblewrap`，区别只在包管理器。
const BUBBLEWRAP_INSTALL_HINT: &str = "install bubblewrap with your package manager (Debian/Ubuntu: apt install bubblewrap; \
     Fedora: dnf install bubblewrap; Arch: pacman -S bubblewrap)";

/// 自动选择且两种后端都不可用时的错误原因：面向用户的可操作指引。
///
/// 这里刻意不只说「后端不可用」：普通用户看到的第一反应应该是装 bubblewrap，
/// 或者明确选择较弱的后端/显式关闭沙箱。`KIANA_SANDBOX=none` 的风险必须写清楚，
/// 避免把逃生舱变成静默 fail-open。
fn no_backend_guidance() -> String {
    format!(
        "bubblewrap is not installed or cannot create user namespaces, and Landlock is not \
         available on this kernel. Fix one of: {BUBBLEWRAP_INSTALL_HINT} and retry; set \
         KIANA_SANDBOX=landlock to request the weaker write-only backend explicitly (only works \
         if the kernel supports it); or set KIANA_SANDBOX=none to run unsandboxed (this removes \
         all filesystem and network isolation, so only do it if you accept the risk)"
    )
}

/// 进程级一次性 stderr 警告。
///
/// manager 可能在每个会话/每条命令路径上构造；降级是进程级事实，只提示一次，
/// 避免把日志刷满。结构化数据仍通过 [`SandboxManager::degradation`] 对每次构造可见。
fn warn_degradation_once(degradation: &SandboxDegradation) {
    static WARNING: Once = Once::new();
    WARNING.call_once(|| {
        eprintln!("warning: {}", degradation.message());
    });
}

/// 解析 `KIANA_SANDBOX`；去空白、大小写不敏感，无法识别的值按自动处理（与现状一致）。
fn parse_backend_preference(value: Option<&str>) -> SandboxBackend {
    match value
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("none" | "off" | "disabled" | "false") => SandboxBackend::None,
        Some("bwrap" | "bubblewrap") => SandboxBackend::Bubblewrap,
        Some("landlock") => SandboxBackend::Landlock,
        _ => SandboxBackend::Auto,
    }
}

#[cfg(target_os = "linux")]
fn landlock_available(policy: &SandboxPolicy) -> bool {
    matches!(landlock::LandlockRuleset::new(policy), Ok(Some(_)))
}

/// 类型化配置优先使用指定路径，再从 PATH 探测。旧入口继续使用原有探测缓存。
#[cfg(target_os = "linux")]
fn probe_configured_bwrap(override_path: Option<&Path>) -> Option<PathBuf> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let search_path = std::env::var_os("PATH");
    let path_dirs = || search_path.iter().flat_map(std::env::split_paths);
    let shell = [PathBuf::from("/bin/sh"), PathBuf::from("/usr/bin/sh")]
        .into_iter()
        .chain(path_dirs().map(|directory| directory.join("sh")))
        .find_map(|path| seatbelt::probe_seatbelt_at(&path)?.canonicalize().ok())?;
    let args = bwrap::build_args(
        &SandboxPolicy::read_only_with_network(),
        Path::new("/"),
        shell.to_str()?,
        &["-c".to_owned(), "true".to_owned()],
    )
    .ok()?;

    override_path
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .into_iter()
        .chain(path_dirs().map(|directory| directory.join("bwrap")))
        .filter_map(|path| seatbelt::probe_seatbelt_at(&path)?.canonicalize().ok())
        .filter(|path| path.to_str().is_some())
        .find(|path| {
            let Ok(mut child) = Command::new(path)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                return false;
            };
            let deadline = Instant::now() + Duration::from_millis(500);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => return status.success(),
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return false;
                    }
                }
            }
        })
}

/// `KIANA_SANDBOX` 是否被显式设成「关闭沙箱」。
///
/// `from_env` 的未知策略分支用它兑现错误信息里的 `KIANA_SANDBOX=none` 逃生舱。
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

    #[test]
    fn degradation_message_explains_the_protection_gap() {
        let degradation = SandboxDegradation {
            policy: "workspace-write",
            expected: SandboxType::LinuxBubblewrap,
            actual: SandboxType::LinuxLandlock,
            unprotected_subpaths: vec![
                PathBuf::from("/workspace/.git"),
                PathBuf::from("/workspace/.kiana"),
            ],
        };
        let message = degradation.message();
        assert!(message.contains("sandbox degraded"), "{message}");
        assert!(
            message.contains("linux-bubblewrap") && message.contains("linux-landlock"),
            "{message}"
        );
        assert!(
            message.contains("/workspace/.git") && message.contains("/workspace/.kiana"),
            "{message}"
        );
        assert!(message.contains("no longer read-only"), "{message}");
        assert!(message.contains("KIANA_SANDBOX=none"), "{message}");
        assert_eq!(SandboxDegradation::EVENT_NAME, "sandbox.degraded");
    }

    #[test]
    fn degradation_message_without_subpaths_describes_weaker_isolation() {
        let degradation = SandboxDegradation {
            policy: "read-only",
            expected: SandboxType::LinuxBubblewrap,
            actual: SandboxType::LinuxLandlock,
            unprotected_subpaths: Vec::new(),
        };
        let message = degradation.message();
        assert!(message.contains("sandbox degraded"), "{message}");
        assert!(message.contains("not isolated"), "{message}");
    }

    #[test]
    fn no_backend_guidance_is_actionable() {
        let guidance = no_backend_guidance();
        for needle in [
            "apt install bubblewrap",
            "dnf install bubblewrap",
            "pacman -S bubblewrap",
            "KIANA_SANDBOX=landlock",
            "KIANA_SANDBOX=none",
            "isolation",
        ] {
            assert!(
                guidance.contains(needle),
                "missing {needle:?} in {guidance}"
            );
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
        );
        assert!(!manager.is_available());
        assert!(manager.degradation().is_none());
        let error = manager
            .wrap_command("/bin/echo", &[])
            .expect_err("fail-closed must reject");
        let text = error.to_string();
        assert!(text.contains("apt install bubblewrap"), "{text}");
        assert!(
            text.contains("KIANA_SANDBOX=none") && text.contains("isolation"),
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
