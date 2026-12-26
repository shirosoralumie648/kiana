//! Dispatches due jobs through the managed script and isolated turn boundaries.
//!
//! The scheduler is Send + Sync. Agent sessions run on a LocalSet, and the
//! channel transfers only job input and a completion result between them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use kiana_config::settings::layers::ConfigLayers;
use kiana_sandbox::SandboxManager;
use tokio::sync::{mpsc, oneshot};

use super::scheduler::{CronConfig, CronScheduler, DispatchRequest, JobDispatcher, TickReport};
use super::script_protocol::{ScriptDecision, ScriptProtocol, parse_script_protocol};
pub(super) use super::script_sandbox::resolve_cron_script_sandbox;
pub(crate) use super::script_sandbox::restrict_sandbox_layers;
#[cfg(all(test, unix))]
pub(super) use super::script_sandbox::spawn_managed_script;
use super::script_sandbox::spawn_managed_script_with_env;
use super::store::{
    CronError, CronJob, CronStore, CronStoreError, DispatchOutcome, FileCronStore,
    resolve_script_path,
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
    state_root: Option<PathBuf>,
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
        let state_root = managed_script_dir
            .as_ref()
            .and_then(|directory| directory.parent())
            .map(|root| root.join("state"));
        Self {
            runner,
            managed_script_dir,
            state_root,
            sandbox_layers: restrict_sandbox_layers(ConfigLayers::new()),
            default_workdir: None,
            script_timeout_secs: DEFAULT_SCRIPT_TIMEOUT_SECS,
            max_script_output_bytes: DEFAULT_MAX_SCRIPT_OUTPUT_BYTES,
        }
    }

    /// 覆盖任务状态目录根路径（默认是受管脚本目录旁边的 `state`）。
    pub(crate) fn with_state_root(mut self, state_root: PathBuf) -> Self {
        self.state_root = Some(state_root);
        self
    }

    pub(super) fn managed_script_dir(&self) -> Option<&Path> {
        self.managed_script_dir.as_deref()
    }

    pub(super) fn state_root(&self) -> Option<&Path> {
        self.state_root.as_deref()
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

    pub(super) fn resolve_workdir(&self, job: &CronJob) -> Result<PathBuf, String> {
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
        Ok(workdir)
    }

    async fn run_script(&self, job: &CronJob, workdir: &Path) -> Result<Option<ScriptRun>, String> {
        self.run_script_in(job, workdir, None, &[]).await
    }

    /// 执行受管脚本；`state_dir_override` 用于试跑，`extra_env` 追加到脚本环境。
    pub(super) async fn run_script_in(
        &self,
        job: &CronJob,
        workdir: &Path,
        state_dir_override: Option<&Path>,
        extra_env: &[(String, String)],
    ) -> Result<Option<ScriptRun>, String> {
        let Some(script) = job.script.as_deref() else {
            return Ok(None);
        };
        let Some(directory) = self.managed_script_dir.as_deref() else {
            return Err("script is set but no managed script directory is configured".to_string());
        };
        let path = resolve_script_path(directory, script).map_err(|error| error.to_string())?;
        let state_dir = match state_dir_override {
            Some(directory) => {
                super::security_fs::ensure_private_directory(directory).map_err(|error| {
                    format!(
                        "cannot prepare cron state directory {}: {error}",
                        directory.display()
                    )
                })?;
                directory.canonicalize().map_err(|error| {
                    format!(
                        "cannot resolve cron state directory {}: {error}",
                        directory.display()
                    )
                })?
            }
            None => {
                let root = self
                    .state_root
                    .as_deref()
                    .ok_or("script is set but no cron state directory is configured")?;
                super::security_fs::ensure_job_state_directory(root, &job.id)
                    .map_err(|error| format!("cannot prepare cron state directory: {error}"))?
            }
        };
        let layers = self.sandbox_layers.clone();
        let workdir = workdir.to_owned();
        let manager = tokio::task::spawn_blocking(move || {
            resolve_cron_script_sandbox(&layers, &workdir, &state_dir)
        })
        .await
        .map_err(|error| format!("cannot probe the cron sandbox: {error}"))??;
        let output = run_script_with_cap_env(
            &manager,
            &path,
            self.script_timeout_secs,
            self.max_script_output_bytes,
            extra_env,
        )
        .await?;
        if output.status_success {
            let protocol = if output.stdout_truncated {
                None
            } else {
                parse_script_protocol(&output.stdout)
            };
            Ok(Some(ScriptRun {
                text: output.text,
                protocol,
            }))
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

/// 一次脚本执行结果：原始展示文本和解析出的约定（非约定输出为 `None`）。
pub(super) struct ScriptRun {
    pub(super) text: String,
    pub(super) protocol: Option<ScriptProtocol>,
}

/// 把脚本结果转成给模型的 `script_output` 和调度结果。
fn script_turn_input(script: Option<ScriptRun>) -> (Option<String>, DispatchOutcome) {
    let Some(run) = script else {
        return (None, DispatchOutcome::default());
    };
    let Some(protocol) = run.protocol else {
        return (Some(run.text), DispatchOutcome::default());
    };
    match protocol.decision {
        ScriptDecision::Skip => (
            None,
            DispatchOutcome {
                skipped: true,
                finish: protocol.finish,
                reason: protocol.reason,
            },
        ),
        ScriptDecision::Wake => (
            protocol.payload_text(),
            DispatchOutcome {
                skipped: false,
                finish: protocol.finish,
                reason: protocol.reason,
            },
        ),
    }
}

#[async_trait]
impl JobDispatcher for SessionJobDispatcher {
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
        self.dispatch_with_outcome(request).await.map(|_| ())
    }

    async fn dispatch_with_outcome(
        &self,
        request: DispatchRequest,
    ) -> Result<DispatchOutcome, String> {
        let job = &request.job;
        job.validate(self.managed_script_dir.as_deref())
            .map_err(|error| error.to_string())?;
        let workdir = self.resolve_workdir(job)?;
        let script = self.run_script(job, &workdir).await?;
        let (script_output, outcome) = script_turn_input(script);
        if outcome.skipped {
            return Ok(outcome);
        }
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
            .await?;
        Ok(outcome)
    }
}

#[derive(Debug)]
struct ScriptOutput {
    status_success: bool,
    exit_code: Option<i32>,
    text: String,
    stdout: String,
    stdout_truncated: bool,
}

async fn drain_capped<R>(reader: &mut Option<R>, max_bytes: usize) -> (Vec<u8>, bool)
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    if let Some(reader) = reader {
        loop {
            match reader.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if kept.len() < max_bytes {
                        let take = (max_bytes - kept.len()).min(read);
                        kept.extend_from_slice(&chunk[..take]);
                        if take < read {
                            truncated = true;
                        }
                    } else {
                        truncated = true;
                    }
                }
            }
        }
    }
    (kept, truncated)
}

/// 兼容旧调用：不附加额外环境变量。
#[cfg(test)]
async fn run_script_with_cap(
    manager: &SandboxManager,
    script: &Path,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<ScriptOutput, String> {
    run_script_with_cap_env(manager, script, timeout_secs, max_bytes, &[]).await
}

/// Run a managed script under a resolved sandbox and drain both output streams within its deadline.
async fn run_script_with_cap_env(
    manager: &SandboxManager,
    script: &Path,
    timeout_secs: u64,
    max_bytes: usize,
    extra_env: &[(String, String)],
) -> Result<ScriptOutput, String> {
    use tokio::time::timeout;

    let mut child = ManagedScriptChild(
        spawn_managed_script_with_env(manager, script, extra_env)
            .map_err(|error| format!("cannot start managed script: {error}"))?,
    );

    let mut stdout = child.0.stdout.take();
    let mut stderr = child.0.stderr.take();
    // 持续排空管道（超过上限后只丢弃，不再写入 buffer），否则脚本写满 pipe 会阻塞在
    // 写端。**read 与 wait 必须在同一个 timeout 内**：脚本关闭 stdout/stderr 后继续运行
    // 时排空会立即 EOF，若 wait 在超时之外，一个静默长跑脚本会永久挂住 tick 循环。
    let wait_and_read = async {
        let ((out, out_truncated), (err, _err_truncated)) = tokio::join!(
            drain_capped(&mut stdout, max_bytes),
            drain_capped(&mut stderr, max_bytes),
        );
        let status = child.0.wait().await;
        (out, out_truncated, err, status)
    };
    let (out, out_truncated, err, status) =
        match timeout(Duration::from_secs(timeout_secs), wait_and_read).await {
            Ok(result) => result,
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
    let stdout_text = String::from_utf8_lossy(&out).into_owned();
    let mut text = stdout_text.clone();
    let stderr_text = String::from_utf8_lossy(&err);
    if !stderr_text.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr_text);
    }
    let mut combined_truncated = false;
    if text.len() > max_bytes {
        let mut cut = max_bytes;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[script output truncated]");
        combined_truncated = true;
    }
    Ok(ScriptOutput {
        status_success: status.success(),
        exit_code: status.code(),
        text,
        stdout: stdout_text,
        stdout_truncated: out_truncated || combined_truncated,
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
        &root.join("state"),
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
