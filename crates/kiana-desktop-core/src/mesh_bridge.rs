//! Desktop-side admission, guest write approvals and session persistence for Mesh.

use std::{
    collections::{HashMap, hash_map::Entry},
    ffi::OsStr,
    fs, io,
    net::Ipv6Addr,
    path::{Component, Path, PathBuf, Prefix},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_json::stringify;
pub use kiana_protocol::mesh_sync::status::CeilingDenialReason;
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::{DesktopStateError, DesktopStateV1};

/// Validated relay URL, heartbeat timing, retry bounds, and local policy for the desktop mesh client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopMeshConfig {
    control_url: String,
    heartbeat_interval: Duration,
    reconnect_initial: Duration,
    reconnect_max: Duration,
    local_ceiling: DesktopLocalCeiling,
}

/// Invalid relay URL or timing configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MeshConfigError {
    /// 控制 URL 不是 `ws://`/`wss://`，或主机、端口格式不合法。
    #[error("invalid WebSocket control URL")]
    InvalidControlUrl,
    /// `ws://` 控制 URL 的主机不是 `127.0.0.1`；明文只允许回环地址。
    #[error("unencrypted WebSocket control URLs require 127.0.0.1")]
    InsecureControlUrl,
    /// 心跳间隔为 0。
    #[error("heartbeat interval must be positive")]
    InvalidHeartbeat,
    /// 重连初始延迟为 0，或大于最大延迟。
    #[error("reconnect backoff requires a positive initial delay no greater than its maximum")]
    InvalidBackoff,
}

impl DesktopMeshConfig {
    /// Checks the relay URL and requires positive heartbeat and ordered, positive reconnect delays.
    pub fn new(
        control_url: impl Into<String>,
        heartbeat_interval: Duration,
        reconnect_initial: Duration,
        reconnect_max: Duration,
        local_ceiling: DesktopLocalCeiling,
    ) -> Result<Self, MeshConfigError> {
        let control_url = control_url.into();
        validate_control_url(&control_url)?;
        if heartbeat_interval.is_zero() {
            return Err(MeshConfigError::InvalidHeartbeat);
        }
        if reconnect_initial.is_zero() || reconnect_initial > reconnect_max {
            return Err(MeshConfigError::InvalidBackoff);
        }
        Ok(Self {
            control_url,
            heartbeat_interval,
            reconnect_initial,
            reconnect_max,
            local_ceiling,
        })
    }

    /// Returns the validated WebSocket control endpoint.
    pub fn control_url(&self) -> &str {
        &self.control_url
    }

    /// Returns the configured interval between heartbeats.
    pub fn heartbeat_interval(&self) -> Duration {
        self.heartbeat_interval
    }

    /// Returns the delay for a zero-based retry attempt, with up to 25% jitter
    /// around the exponential delay within the configured minimum and maximum.
    pub fn reconnect_delay(&self, attempt: u32) -> Duration {
        let mut delay = self.reconnect_initial;
        for _ in 0..attempt {
            if delay == self.reconnect_max {
                break;
            }
            delay = delay.saturating_mul(2).min(self.reconnect_max);
        }
        let jitter = delay / 4;
        let lower = delay.saturating_sub(jitter).max(self.reconnect_initial);
        let upper = delay.saturating_add(jitter).min(self.reconnect_max);
        let mut sample = [0; 4];
        if lower == upper || getrandom::fill(&mut sample).is_err() {
            return delay;
        }
        // Duration's nanosecond range leaves room for a 32-bit multiplier in u128.
        let offset = (upper - lower).as_nanos() * u128::from(u32::from_le_bytes(sample))
            / u128::from(u32::MAX);
        lower + Duration::from_nanos_u128(offset)
    }

    /// Returns the local access limits applied to incoming relay dispatches.
    pub fn local_ceiling(&self) -> &DesktopLocalCeiling {
        &self.local_ceiling
    }
}

fn validate_control_url(url: &str) -> Result<(), MeshConfigError> {
    use MeshConfigError::{InsecureControlUrl, InvalidControlUrl};

    let (scheme, rest) = url.split_once("://").ok_or(InvalidControlUrl)?;
    if !matches!(scheme, "ws" | "wss")
        || rest.chars().any(|c| c.is_whitespace() || c.is_control())
        || rest.contains(['\\', '#'])
    {
        return Err(InvalidControlUrl);
    }
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let host = control_host(authority).ok_or(InvalidControlUrl)?;
    if scheme == "ws" && host != "127.0.0.1" {
        return Err(InsecureControlUrl);
    }
    Ok(())
}

fn control_host(authority: &str) -> Option<&str> {
    let (host, port) = if let Some(ipv6) = authority.strip_prefix('[') {
        let (address, suffix) = ipv6.split_once(']')?;
        address.parse::<Ipv6Addr>().ok()?;
        let port = if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix(':')?)
        };
        (address, port)
    } else {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        let dns = host.strip_suffix('.').unwrap_or(host);
        if dns.len() > 253
            || !dns.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return None;
        }
        (host, port)
    };
    if let Some(port) = port
        && (!port.bytes().all(|c| c.is_ascii_digit()) || port.parse::<u16>().ok()? == 0)
    {
        return None;
    }
    Some(host)
}

/// Local policy governing which remote requests can access the desktop or its workspaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopLocalCeiling {
    /// 允许远程访问的工作区根目录。
    pub workspace_roots: Vec<PathBuf>,
    /// 是否允许远程请求写入工作区。
    pub allow_write: bool,
    /// 是否允许远程请求执行 shell。
    pub allow_shell: bool,
    /// 同时可存在的远程任务上限；0 表示禁用远程派发。
    pub max_concurrent_tasks: usize,
    /// 是否要求远程连接通过端到端加密认证。
    pub require_e2ee: bool,
}

impl Default for DesktopLocalCeiling {
    fn default() -> Self {
        Self {
            workspace_roots: Vec::new(),
            allow_write: false,
            allow_shell: false,
            max_concurrent_tasks: 0,
            require_e2ee: true,
        }
    }
}

/// A dispatch assembled by the device. The task count and encryption status are
/// local facts. Sandbox availability includes whether the request accepts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDispatchRequest {
    /// 本次派发要访问的工作区路径。
    pub workspace_paths: Vec<PathBuf>,
    /// 本次派发是否需要写权限。
    pub requests_write: bool,
    /// 本次派发是否需要 shell 权限。
    pub requests_shell: bool,
    /// 请求方是否接受在沙箱中执行。
    pub sandbox_enabled: bool,
    /// 当前已占用的远程任务数。
    pub active_remote_tasks: usize,
    /// 本次连接是否已通过端到端加密认证。
    pub authenticated_e2ee: bool,
}

/// The host must reserve the task slot atomically with admission and enforce
/// the approved workspace and capabilities on actual I/O in the sandbox.
pub fn evaluate_remote_dispatch(
    ceiling: &DesktopLocalCeiling,
    request: &RemoteDispatchRequest,
) -> Result<(), CeilingDenialReason> {
    use CeilingDenialReason::*;

    if ceiling.max_concurrent_tasks == 0 && ceiling.workspace_roots.is_empty() {
        return Err(RemoteDispatchDisabled);
    }
    if !request.sandbox_enabled {
        return Err(SandboxRequired);
    }
    if request.active_remote_tasks >= ceiling.max_concurrent_tasks {
        return Err(ConcurrencyLimitReached {
            limit: ceiling.max_concurrent_tasks,
        });
    }
    if request.requests_write && !ceiling.allow_write {
        return Err(WriteDenied);
    }
    if request.requests_shell && !ceiling.allow_shell {
        return Err(ShellDenied);
    }
    if ceiling.require_e2ee && !request.authenticated_e2ee {
        return Err(E2eeRequired);
    }
    if request.workspace_paths.is_empty() {
        return Err(InvalidWorkspacePath);
    }
    for path in &request.workspace_paths {
        check_workspace(path, &ceiling.workspace_roots)?;
    }
    Ok(())
}

fn check_workspace(path: &Path, allowed_roots: &[PathBuf]) -> Result<(), CeilingDenialReason> {
    use CeilingDenialReason::{InvalidWorkspacePath, WorkspaceOutsideCeiling};

    if !is_local_absolute(path) {
        return Err(InvalidWorkspacePath);
    }
    // Check lexical containment before attempting I/O on a remote path.
    let mut roots = allowed_roots
        .iter()
        .filter(|root| is_local_absolute(root) && path.starts_with(root))
        .filter_map(|root| canonical_directory(root))
        .peekable();
    if roots.peek().is_none() {
        return Err(WorkspaceOutsideCeiling);
    }
    let canonical = fs::canonicalize(path).map_err(|_| InvalidWorkspacePath)?;
    if !roots.any(|root| canonical.starts_with(root)) {
        return Err(WorkspaceOutsideCeiling);
    }
    canonical.is_dir().then_some(()).ok_or(InvalidWorkspacePath)
}

fn canonical_directory(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().filter(|path| path.is_dir())
}

fn is_local_absolute(path: &Path) -> bool {
    path.is_absolute()
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            Component::Prefix(prefix) => {
                matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            }
            Component::Normal(name) if cfg!(windows) => {
                let bytes = name.as_encoded_bytes();
                !bytes.iter().any(|byte| matches!(byte, b':' | b'/' | b'\\'))
                    && !bytes.ends_with(b".")
                    && !bytes.ends_with(b" ")
            }
            _ => true,
        })
}

/// Original guest write request held while a local approval is pending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestWriteApproval {
    /// 该审批所属的任务标识。
    pub task_id: String,
    /// 等待本地批准的原始远程派发请求。
    pub request: RemoteDispatchRequest,
}

/// A guest write cannot be queued, inspected, or decided within the approval queue's constraints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum StepUpError {
    /// 任务 ID 为空，或请求本身没有写权限。
    #[error("a guest write approval requires a task ID and write request")]
    InvalidRequest,
    /// 审批有效期为零、超过队列上限，或超出单调时钟范围。
    #[error(
        "approval lifetime must be positive, within the queue limit and fit the monotonic clock"
    )]
    InvalidLifetime,
    /// 待审批队列已达到上限 `limit`。
    #[error("approval queue has reached its limit ({limit})")]
    QueueFull {
        /// 审批队列允许的最大待审批条目数。
        limit: usize,
    },
    /// 审批 ID 未知、已过期或已被消费。
    #[error("approval is unknown, expired or already consumed")]
    ExpiredOrConsumed,
    /// 审批队列不可用（锁失效或随机数获取失败）。
    #[error("approval queue unavailable")]
    Unavailable,
}

const DEFAULT_MAX_PENDING: usize = 64;
const DEFAULT_MAX_TTL: Duration = Duration::from_secs(5 * 60);

type PendingApprovals = HashMap<Uuid, (Instant, GuestWriteApproval)>;

/// A volatile queue with a default limit of 64 approvals and a maximum TTL of five minutes.
pub struct DesktopStepUpQueue {
    pending: Mutex<PendingApprovals>,
    clock: Box<dyn Fn() -> Instant + Send + Sync>,
    max_pending: usize,
    max_ttl: Duration,
}

impl Default for DesktopStepUpQueue {
    fn default() -> Self {
        Self::with_clock(Instant::now)
    }
}

impl DesktopStepUpQueue {
    /// A supplied clock must be monotonic, like the default process clock.
    pub fn with_clock(clock: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        Self::with_clock_and_limits(clock, DEFAULT_MAX_PENDING, DEFAULT_MAX_TTL)
    }

    /// Sets the local capacity and maximum accepted TTL. A zero limit disables admission.
    pub fn with_limits(max_pending: usize, max_ttl: Duration) -> Self {
        Self::with_clock_and_limits(Instant::now, max_pending, max_ttl)
    }

    /// Sets the limits and uses a caller-supplied monotonic clock.
    pub fn with_clock_and_limits(
        clock: impl Fn() -> Instant + Send + Sync + 'static,
        max_pending: usize,
        max_ttl: Duration,
    ) -> Self {
        Self {
            pending: Mutex::default(),
            clock: Box::new(clock),
            max_pending,
            max_ttl,
        }
    }

    /// Queues a guest write with a bounded lifetime and returns its single-use approval ID.
    pub fn enqueue_guest_write(
        &self,
        task_id: String,
        request: RemoteDispatchRequest,
        ttl: Duration,
    ) -> Result<Uuid, StepUpError> {
        if task_id.trim().is_empty() || !request.requests_write {
            return Err(StepUpError::InvalidRequest);
        }
        if ttl.is_zero() || ttl > self.max_ttl {
            return Err(StepUpError::InvalidLifetime);
        }
        let (now, mut pending) = self.live_pending()?;
        let deadline = now.checked_add(ttl).ok_or(StepUpError::InvalidLifetime)?;
        if pending.len() >= self.max_pending {
            return Err(StepUpError::QueueFull {
                limit: self.max_pending,
            });
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| StepUpError::Unavailable)?;
        let id = uuid::Builder::from_random_bytes(bytes).into_uuid();
        let Entry::Vacant(entry) = pending.entry(id) else {
            return Err(StepUpError::Unavailable);
        };
        entry.insert((deadline, GuestWriteApproval { task_id, request }));
        Ok(id)
    }

    /// Lists live approvals for the local UI in expiry order, with IDs breaking ties.
    pub fn list_pending(&self) -> Result<Vec<(Uuid, GuestWriteApproval)>, StepUpError> {
        let (_, pending) = self.live_pending()?;
        let mut entries: Vec<_> = pending.iter().collect();
        entries.sort_unstable_by_key(|(id, (deadline, _))| (*deadline, **id));
        Ok(entries
            .into_iter()
            .map(|(id, (_, approval))| (*id, approval.clone()))
            .collect())
    }

    /// Inspects a live approval by ID without consuming it.
    pub fn peek(&self, id: Uuid) -> Result<Option<GuestWriteApproval>, StepUpError> {
        let (_, pending) = self.live_pending()?;
        Ok(pending.get(&id).map(|(_, approval)| approval.clone()))
    }

    /// Cancels all live approvals for the task and returns the number removed.
    pub fn cancel_by_task(&self, task_id: &str) -> Result<usize, StepUpError> {
        let (_, mut pending) = self.live_pending()?;
        let before = pending.len();
        pending.retain(|_, (_, approval)| approval.task_id != task_id);
        Ok(before - pending.len())
    }

    /// Accepts a decision from the trusted local approval UI. Only an approval
    /// releases the original operation, which must pass current policy again.
    pub fn decide(
        &self,
        id: Uuid,
        approved: bool,
    ) -> Result<Option<GuestWriteApproval>, StepUpError> {
        let (_, mut pending) = self.live_pending()?;
        let (_, approval) = pending.remove(&id).ok_or(StepUpError::ExpiredOrConsumed)?;
        Ok(approved.then_some(approval))
    }

    fn live_pending(&self) -> Result<(Instant, MutexGuard<'_, PendingApprovals>), StepUpError> {
        let mut pending = self.pending.lock().map_err(|_| StepUpError::Unavailable)?;
        let now = (self.clock)();
        pending.retain(|_, (deadline, _)| now < *deadline);
        Ok((now, pending))
    }
}

/// Owns one desktop session's volatile state. Dropping the guard releases it.
pub struct EphemeralDesktopGuard {
    ephemeral: bool,
    desktop_state: Option<DesktopStateV1>,
    history_index: Option<Value>,
    credentials: HashMap<String, Value>,
}

impl EphemeralDesktopGuard {
    /// Creates an empty guard in persistent or ephemeral mode.
    pub fn new(ephemeral: bool) -> Self {
        Self {
            ephemeral,
            desktop_state: None,
            history_index: None,
            credentials: HashMap::new(),
        }
    }

    /// Enables ephemeral mode when the arguments contain `--ephemeral` before `--`.
    pub fn from_args(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Self {
        Self::new(
            args.into_iter()
                .take_while(|arg| arg.as_ref() != "--")
                .any(|arg| arg.as_ref() == "--ephemeral"),
        )
    }

    /// Reports whether writes are retained in memory for this desktop session.
    pub fn is_ephemeral(&self) -> bool {
        self.ephemeral
    }

    /// Saves compatible desktop preferences through disk persistence or the ephemeral store.
    pub fn save_desktop_state(
        &mut self,
        path: &Path,
        state: DesktopStateV1,
    ) -> Result<(), DesktopStateError> {
        if self.ephemeral {
            if state.version != 1 {
                return Err(DesktopStateError::UnsupportedVersion);
            }
            self.desktop_state = Some(state);
            Ok(())
        } else {
            state.save(path)
        }
    }

    /// Saves the history index privately on disk or retains it in the ephemeral store.
    pub fn save_history_index(&mut self, path: &Path, index: Value) -> io::Result<()> {
        if self.ephemeral {
            self.history_index = Some(index);
            Ok(())
        } else {
            write_atomic(path, stringify(&index).as_bytes(), AtomicWriteMode::Private)
        }
    }

    /// Stores or removes a credential. The persistent backend is invoked only
    /// in a regular session, and may be a file store or an OS credential store.
    pub fn set_credential(
        &mut self,
        key: String,
        value: Option<Value>,
        persist: impl FnOnce(&str, Option<&Value>) -> io::Result<()>,
    ) -> io::Result<()> {
        if !self.ephemeral {
            return persist(&key, value.as_ref());
        }
        if let Some(value) = value {
            self.credentials.insert(key, value);
        } else {
            self.credentials.remove(&key);
        }
        Ok(())
    }

    /// Returns the preferences held in memory by an ephemeral session.
    pub fn desktop_state(&self) -> Option<&DesktopStateV1> {
        self.desktop_state.as_ref()
    }

    /// Returns the history index held in memory by an ephemeral session.
    pub fn history_index(&self) -> Option<&Value> {
        self.history_index.as_ref()
    }

    /// Looks up a credential in the ephemeral store.
    pub fn credential(&self, key: &str) -> Option<&Value> {
        self.credentials.get(key)
    }
}
