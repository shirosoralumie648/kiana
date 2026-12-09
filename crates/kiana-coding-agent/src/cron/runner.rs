//! Dispatches due jobs through the managed script and isolated turn boundaries.
//!
//! The scheduler is Send + Sync. Agent sessions run on a LocalSet, and the
//! channel transfers only job input and a completion result between them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_policy::PermissionMode;
use kiana_sandbox::SandboxManager;
use kiana_session::agent_session::sandbox_config::{
    SandboxResolveInputs, SandboxResolveSource, resolve_sandbox,
};
use tokio::sync::{mpsc, oneshot};

use super::scheduler::{CronConfig, CronScheduler, DispatchRequest, JobDispatcher, TickReport};
use super::store::{
    CronError, CronJob, CronStore, CronStoreError, FileCronStore, resolve_script_path,
};
use super::time::now_secs;

/// 默认 tick 间隔（秒）。
pub const DEFAULT_TICK_INTERVAL_SECS: u64 = 30;
/// 脚本输出的默认字节上限。
pub const DEFAULT_MAX_SCRIPT_OUTPUT_BYTES: usize = 64 * 1024;
/// 脚本默认超时（秒）。
pub const DEFAULT_SCRIPT_TIMEOUT_SECS: u64 = 300;

/// 一次 cron turn 请求（`AgentSession` 宿主需要的全部字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronTurnRequest {
    /// job id。
    pub job_id: String,
    /// 要提交给模型的 prompt。
    pub prompt: String,
    /// 需要预加载/激活的技能名。
    pub skills: Vec<String>,
    /// 目标模型（`provider/model` 或模型 id；`None` 表示会话当前模型）。
    pub model: Option<String>,
    /// 需要作为上下文加载的会话 id 列表。
    pub context_from: Vec<String>,
    /// 执行目录（job.workdir，缺省为会话 cwd）。
    pub workdir: PathBuf,
    /// 受管脚本输出（已截断）；`None` 表示没有脚本或脚本无误。
    pub script_output: Option<String>,
    /// execution id（用于 delivery/日志关联）。
    pub execution_id: String,
    /// 计划槽位（Unix 秒）。
    pub slot: i64,
}

/// 宿主执行一次 cron turn 的契约。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait CronTurnRunner: Send + Sync {
    /// 执行；`Err` 会写进 execution 并标记 `failed`。
    async fn run_turn(&self, request: CronTurnRequest) -> Result<(), String>;
}

/// 通过通道把请求交给 LocalSet 宿主的 runner。
///
/// 生产用法见模块文档：宿主持有 `mpsc::Receiver<CronTurnRequest>`，执行后通过
/// [`CronTurnRequest`] 之外的 oneshot 回复。为保持 `CronTurnRequest` 可序列化/简单，
/// 回复通道单独放在 [`CronTurnEnvelope`] 里。
pub struct ChannelTurnRunner {
    sender: mpsc::Sender<CronTurnEnvelope>,
}

/// 通道里的一条请求（携带回复）。
pub struct CronTurnEnvelope {
    /// 请求。
    pub request: CronTurnRequest,
    /// 执行结果回执。
    pub reply: oneshot::Sender<Result<(), String>>,
}

impl ChannelTurnRunner {
    /// 新建发送端。
    pub fn new(sender: mpsc::Sender<CronTurnEnvelope>) -> Self {
        Self { sender }
    }
}

/// 创建 runner/worker 通道。
pub fn cron_turn_channel() -> (Arc<ChannelTurnRunner>, mpsc::Receiver<CronTurnEnvelope>) {
    let (sender, receiver) = mpsc::channel(8);
    (Arc::new(ChannelTurnRunner::new(sender)), receiver)
}

/// Execute each queued request with a fresh Cron session on the LocalSet.
pub async fn run_cron_worker(
    host: super::turn::CronSessionHost,
    receiver: mpsc::Receiver<CronTurnEnvelope>,
) {
    run_cron_worker_with(host, receiver).await
}

/// 与 [`run_cron_worker`] 相同，但对任意 [`CronTurnHost`] 工作（测试替身）。
pub async fn run_cron_worker_with<H: CronTurnHost>(
    host: H,
    mut receiver: mpsc::Receiver<CronTurnEnvelope>,
) {
    while let Some(envelope) = receiver.recv().await {
        let result = host.execute_cron_turn(&envelope.request).await;
        let _ = envelope.reply.send(result);
    }
}

/// LocalSet 宿主执行一次 cron turn 的契约。
///
/// `AgentSession` 是 `!Send`（扩展运行时是线程本地的），因此这里用
/// `async_trait(?Send)`；调用方必须在 LocalSet 上 `spawn_local`。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性。
#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait CronTurnHost {
    /// 执行；`Err` 会写进 execution 并标记 `failed`。
    async fn execute_cron_turn(&self, request: &CronTurnRequest) -> Result<(), String>;
}

pub(super) fn append_xml_data(prompt: &mut String, tag: &str, value: &str) {
    use std::fmt::Write as _;

    let _ = write!(prompt, "\n\n<{tag}>\n");
    for character in value.chars() {
        match character {
            '&' => prompt.push_str("&amp;"),
            '<' => prompt.push_str("&lt;"),
            '>' => prompt.push_str("&gt;"),
            '"' => prompt.push_str("&quot;"),
            '\'' => prompt.push_str("&apos;"),
            character => prompt.push(character),
        }
    }
    let _ = write!(prompt, "\n</{tag}>");
}

#[async_trait]
impl CronTurnRunner for ChannelTurnRunner {
    async fn run_turn(&self, request: CronTurnRequest) -> Result<(), String> {
        let (reply, receiver) = oneshot::channel();
        self.sender
            .send(CronTurnEnvelope { request, reply })
            .await
            .map_err(|_| "cron turn worker is not running".to_string())?;
        receiver
            .await
            .map_err(|_| "cron turn worker dropped the reply".to_string())?
    }
}

/// 生产 dispatcher：校验 job、执行受管脚本，然后交给 [`CronTurnRunner`]。
pub struct SessionJobDispatcher {
    runner: Arc<dyn CronTurnRunner>,
    managed_script_dir: Option<PathBuf>,
    sandbox_layers: ConfigLayers,
    default_workdir: Option<PathBuf>,
    script_timeout_secs: u64,
    max_script_output_bytes: usize,
}

impl std::fmt::Debug for SessionJobDispatcher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionJobDispatcher")
            .field("managed_script_dir", &self.managed_script_dir)
            .field("script_timeout_secs", &self.script_timeout_secs)
            .finish_non_exhaustive()
    }
}

impl SessionJobDispatcher {
    /// 新建。`managed_script_dir` 必须与 `CronConfig::managed_script_dir` 一致。
    pub fn new(runner: Arc<dyn CronTurnRunner>, managed_script_dir: Option<PathBuf>) -> Self {
        Self {
            runner,
            managed_script_dir,
            sandbox_layers: restrict_sandbox_layers(ConfigLayers::new()),
            default_workdir: None,
            script_timeout_secs: DEFAULT_SCRIPT_TIMEOUT_SECS,
            max_script_output_bytes: DEFAULT_MAX_SCRIPT_OUTPUT_BYTES,
        }
    }

    /// Set the trusted settings and CLI sandbox layers for unattended runs.
    pub(crate) fn with_sandbox_layers(mut self, layers: ConfigLayers) -> Self {
        self.sandbox_layers = layers;
        self
    }

    /// Use the invocation workspace when a job does not select a workdir.
    pub(crate) fn with_default_workdir(mut self, workdir: PathBuf) -> Self {
        self.default_workdir = Some(workdir);
        self
    }

    /// 覆盖脚本超时。
    pub fn with_script_timeout_secs(mut self, seconds: u64) -> Self {
        self.script_timeout_secs = seconds.max(1);
        self
    }

    /// 覆盖脚本输出上限。
    pub fn with_max_script_output_bytes(mut self, bytes: usize) -> Self {
        self.max_script_output_bytes = bytes.max(1);
        self
    }

    async fn run_script(&self, job: &CronJob, workdir: &Path) -> Result<Option<String>, String> {
        let Some(script) = job.script.as_deref() else {
            return Ok(None);
        };
        let Some(directory) = self.managed_script_dir.as_deref() else {
            return Err("script is set but no managed script directory is configured".to_string());
        };
        let path = resolve_script_path(directory, script).map_err(|error| error.to_string())?;
        let layers = self.sandbox_layers.clone();
        let workdir = workdir.to_owned();
        let manager =
            tokio::task::spawn_blocking(move || resolve_cron_script_sandbox(&layers, &workdir))
                .await
                .map_err(|error| format!("cannot probe the cron sandbox: {error}"))??;
        let output = run_script_with_cap(
            &manager,
            &path,
            self.script_timeout_secs,
            self.max_script_output_bytes,
        )
        .await?;
        if output.status_success {
            Ok(Some(output.text))
        } else {
            Err(format!(
                "managed script {} failed with {}: {}",
                path.display(),
                output
                    .exit_code
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "signal".to_string()),
                output.text
            ))
        }
    }
}

#[async_trait]
impl JobDispatcher for SessionJobDispatcher {
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
        let job = &request.job;
        job.validate(self.managed_script_dir.as_deref())
            .map_err(|error| error.to_string())?;
        let workdir = match (&job.workdir, &self.default_workdir) {
            (Some(workdir), _) => PathBuf::from(workdir),
            (None, Some(workdir)) => workdir.clone(),
            (None, None) => std::env::current_dir()
                .map_err(|error| format!("cannot resolve current directory: {error}"))?,
        };
        let workdir = workdir.canonicalize().map_err(|error| {
            format!("cannot resolve cron workdir {}: {error}", workdir.display())
        })?;
        if !workdir.is_dir() {
            return Err(format!(
                "cron workdir {} is not a directory",
                workdir.display()
            ));
        }
        let script_output = self.run_script(job, &workdir).await?;
        self.runner
            .run_turn(CronTurnRequest {
                job_id: job.id.clone(),
                prompt: job.prompt.clone(),
                skills: job.skills.clone(),
                model: job.model.clone(),
                context_from: job.context_from.clone(),
                workdir,
                script_output,
                execution_id: request.execution_id,
                slot: request.slot,
            })
            .await
    }
}

#[derive(Debug)]
struct ScriptOutput {
    status_success: bool,
    exit_code: Option<i32>,
    text: String,
}

async fn drain_capped<R>(reader: &mut Option<R>, max_bytes: usize) -> Vec<u8>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut kept = Vec::new();
    let mut chunk = [0u8; 8192];
    if let Some(reader) = reader {
        loop {
            match reader.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if kept.len() < max_bytes {
                        let take = (max_bytes - kept.len()).min(read);
                        kept.extend_from_slice(&chunk[..take]);
                    }
                }
            }
        }
    }
    kept
}

pub(crate) fn restrict_sandbox_layers(layers: ConfigLayers) -> ConfigLayers {
    layers.with_layer(ConfigLayer::new(
        ConfigLayerSource::Session,
        serde_json::json!({"sandbox": {"network": {"enabled": false}}}),
    ))
}

fn resolve_cron_script_sandbox(
    layers: &ConfigLayers,
    workdir: &Path,
) -> Result<SandboxManager, String> {
    let inputs = SandboxResolveInputs {
        cwd: workdir.to_owned(),
        workspace_roots: vec![workdir.to_owned()],
        additional_roots: Vec::new(),
        session_override: Default::default(),
        env: Default::default(),
        platform: kiana_session::agent_session::sandbox_config::SandboxPlatform::current(),
        probe: Default::default(),
    };
    let resolution = resolve_sandbox(
        layers,
        PermissionMode::ReadOnly,
        SandboxResolveSource::Host(&inputs),
    );
    resolution
        .manager
        .native_manager()
        .map_err(|error| error.to_string())
}

/// Run a managed script under a resolved sandbox and drain both output streams within its deadline.
async fn run_script_with_cap(
    manager: &SandboxManager,
    script: &Path,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<ScriptOutput, String> {
    use tokio::time::timeout;

    let mut child = ManagedScriptChild(
        spawn_managed_script(manager, script)
            .map_err(|error| format!("cannot start managed script: {error}"))?,
    );

    let mut stdout = child.0.stdout.take();
    let mut stderr = child.0.stderr.take();
    // 持续排空管道（超过上限后只丢弃，不再写入 buffer），否则脚本写满 pipe 会阻塞在
    // 写端。**read 与 wait 必须在同一个 timeout 内**：脚本关闭 stdout/stderr 后继续运行
    // 时排空会立即 EOF，若 wait 在超时之外，一个静默长跑脚本会永久挂住 tick 循环。
    let wait_and_read = async {
        let (out, err) = tokio::join!(
            drain_capped(&mut stdout, max_bytes),
            drain_capped(&mut stderr, max_bytes),
        );
        let status = child.0.wait().await;
        (out, err, status)
    };
    let (out, err, status) = match timeout(Duration::from_secs(timeout_secs), wait_and_read).await {
        Ok((out, err, status)) => (out, err, status),
        Err(_) => {
            child.terminate();
            let _ = child.0.wait().await;
            return Err(format!(
                "managed script {} timed out after {timeout_secs}s",
                script.display()
            ));
        }
    };
    let status = status.map_err(|error| format!("cannot wait for managed script: {error}"))?;
    let mut text = String::from_utf8_lossy(&out).into_owned();
    let stderr_text = String::from_utf8_lossy(&err);
    if !stderr_text.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr_text);
    }
    if text.len() > max_bytes {
        let mut cut = max_bytes;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[script output truncated]");
    }
    Ok(ScriptOutput {
        status_success: status.success(),
        exit_code: status.code(),
        text,
    })
}

struct ManagedScriptChild(tokio::process::Child);

impl ManagedScriptChild {
    fn terminate(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self
            .0
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .filter(|id| *id > 1)
        {
            // SAFETY: The unreaped child leads the process group created at spawn.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
        let _ = self.0.start_kill();
    }
}

impl Drop for ManagedScriptChild {
    fn drop(&mut self) {
        if self.0.id().is_some() {
            self.terminate();
        }
    }
}

fn spawn_managed_script(
    manager: &SandboxManager,
    script: &Path,
) -> Result<tokio::process::Child, String> {
    use kiana_sandbox::{SpawnOptions, StdioMode};

    if !manager.sandbox_type().is_sandboxed()
        || !manager.policy().requires_sandbox()
        || manager.policy().network_access()
        || !manager.policy().writable_roots().is_empty()
    {
        return Err(
            "managed Cron scripts require a read-only sandbox without network access".to_owned(),
        );
    }
    let script_arg = script.to_str().ok_or("managed script path must be UTF-8")?;
    let metadata = std::fs::symlink_metadata(script).map_err(|error| error.to_string())?;
    super::security_fs::validate_file(&metadata)
        .and_then(|()| super::security_fs::validate_trusted_permissions(&metadata))
        .map_err(|error| error.to_string())?;
    let options = SpawnOptions {
        cwd: Some(manager.cwd().to_owned()),
        detached: cfg!(unix),
        stdin: StdioMode::Ignore,
        stdout: StdioMode::Pipe,
        stderr: StdioMode::Pipe,
        env: Some(vec![(
            "PATH".into(),
            "/usr/bin:/bin:/usr/sbin:/sbin".into(),
        )]),
        ..Default::default()
    };
    manager
        .spawn("/bin/sh", &[script_arg.to_owned()], &options)
        .map_err(|error| error.to_string())
}

/// 启动 cron 调度循环：立即 tick 一次，之后每 `interval` tick 一次，直到
/// `shutdown` 变为 `true` 或发送端被丢弃。
///
/// `on_report` 在每次 tick 后收到 `TickReport`/错误；调用方负责写日志（本 crate 的
/// stdout 纪律要求用户可见输出走 `Output`）。
pub async fn run_cron_loop<S, F>(
    scheduler: Arc<CronScheduler<S>>,
    interval: Duration,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    mut on_report: F,
) where
    S: CronStore + 'static,
    F: FnMut(Result<TickReport, CronError>),
{
    let interval = interval.max(Duration::from_millis(1));
    loop {
        // `changed()` 只在“之后再次变化”时返回；启动时已经是 `true` 的 receiver 不能靠
        // 它退出（否则循环会一直 tick）。
        if *shutdown.borrow() {
            break;
        }
        let report = scheduler.tick(now_secs()).await;
        on_report(report);
        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
}

/// 构造生产 scheduler（`FileCronStore` + `SessionJobDispatcher`）。
pub fn build_cron_scheduler(
    cron_root: impl AsRef<Path>,
    dispatcher: Arc<dyn JobDispatcher>,
) -> Result<CronScheduler<FileCronStore>, CronError> {
    let root = cron_root.as_ref();
    validate_cron_directories(root)?;
    Ok(file_cron_scheduler(FileCronStore::new(root)?, dispatcher))
}

pub(crate) async fn build_cron_scheduler_async(
    root: PathBuf,
    dispatcher: Arc<dyn JobDispatcher>,
) -> Result<CronScheduler<FileCronStore>, CronError> {
    let validation_root = root.clone();
    tokio::task::spawn_blocking(move || validate_cron_directories(&validation_root))
        .await
        .map_err(|error| CronStoreError::io(&root, std::io::Error::other(error)))??;
    Ok(file_cron_scheduler(
        FileCronStore::new_async(root).await?,
        dispatcher,
    ))
}

fn validate_cron_directories(root: &Path) -> Result<(), CronStoreError> {
    for directory in [
        root,
        &root.join("jobs"),
        &root.join("executions"),
        &root.join("scripts"),
    ] {
        super::security_fs::ensure_private_directory(directory)
            .map_err(|error| CronStoreError::io(directory, error))?;
    }
    Ok(())
}

fn file_cron_scheduler(
    store: FileCronStore,
    dispatcher: Arc<dyn JobDispatcher>,
) -> CronScheduler<FileCronStore> {
    let scripts = store.root().join("scripts");
    CronScheduler::new(
        Arc::new(store),
        super::store::ProcessFingerprint::current(),
        CronConfig {
            managed_script_dir: Some(scripts),
            ..Default::default()
        },
        dispatcher,
    )
}

#[cfg(test)]
mod tests;
