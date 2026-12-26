//! 原生 task suite：隔离目录、确定性 mock 模型、沙箱内测试执行、断点续跑与 replay。
//!
//! # 任务布局
//!
//! ```text
//! suites/<suite>/<task>/
//!   meta.json
//!   solution/...   # 每次 trial 开始前重置进 workspace
//!   tests/...      # 测试文件（同时是运行测试命令时的工作区内容）
//!   examples/...   # 给模型的示例文件
//! ```
//!
//! `meta.json`：
//!
//! ```json
//! {
//!   "id": "write-42",
//!   "language": "shell",
//!   "testCommand": ["sh", "-c", "grep -qx 42 answer.txt"],
//!   "timeoutMs": 60000,
//!   "maxAttempts": 2,
//!   "instructions": "Write 42 into answer.txt.",
//!   "files": [
//!     {"path": "solution/answer.txt", "role": "solution"},
//!     {"path": "tests/check.sh", "role": "test"},
//!     {"path": "examples/example.txt", "role": "example"}
//!   ],
//!   "mock": {"path": "answer.txt", "initial": "41", "repair": "42", "finalText": "done"}
//! }
//! ```
//!
//! `files` 可省略（按 `solution/`、`tests/`、`examples/` 目录自动发现）；角色决定复制到
//! workspace 时是否剥掉角色目录前缀。
//!
//! # 一次 trial
//!
//! 1. 删除并重建 `artifacts/<suite>/workspaces/<task>/trial-<n>/workspace`；
//! 2. 将 solution/example 复制到 Agent 工作区，将 tests 捕获到内存；
//! 3. 用命名 mock 轨迹驱动 `kiana-agent-core` 的完整工具循环（`write_file` / `read_file`
//!    / `bash`）；
//! 4. 在独立验证工作区重建候选与测试真值，并通过 [`CommandRunner`] 执行测试命令；
//! 5. 失败时把测试输出追加到下一次 prompt（`Test failed ... Fix the solution`），再次尝试；
//! 6. 候选结果逐条写入 `results.json`，进程中断后只跳过 `passed/failed/error` 的完整记录。
//!
//! # 结果
//!
//! 每个任务在 `artifacts/<suite>/tasks/<task>/results.json` 写自己的记录，suite 级
//! `artifacts/<suite>/results.json` 汇总 pass@1 / pass@k / well-formed% / cost。记录包含
//! `pass`、`cost`、`durationMs`、`tokens`、`malformed`、`contextExhausted`。
//!
//! # 断点与 replay
//!
//! `fingerprint` 是 suite 文件内容 + meta + 模型配置的 sha256。fingerprint 相同才复用旧记录；
//! `dry_run` 在 fingerprint 相同时直接返回旧结果（零模型调用），不同时拒绝运行。`replay`
//! 只读取既有 results.json，不接触模型与沙箱。

mod cli;
mod filesystem;
mod model;
mod summary;
mod trial;
mod verification;

use std::ffi::OsString;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use kiana_agent_core::types::{
    AgentTool, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::providers::mock::MockLlmAdmin;
use kiana_ai::types::{ModelCost, TextContent, TextKind, UserContentBlock};
use kiana_sandbox::{SandboxManager, SandboxPolicy, SpawnOptions, StdioMode};

pub use cli::{parse_cli, print_summary, run_cli};
pub use model::ModelBackend;
pub use summary::NativeTaskMetrics;

use filesystem::{WorkspaceFiles, is_link, relative_path};
use model::{live_model, mock_model};
use verification::role_relative_path;

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

/// 原生 suite 错误。
#[derive(Debug, thiserror::Error)]
pub enum NativeError {
    /// 参数/配置错误。
    #[error("{0}")]
    Message(String),
    /// 未显式启用沙箱。
    #[error("native task suites require the sandbox; pass --sandbox")]
    SandboxRequired,
    /// 沙箱后端不可用。
    #[error("native task suites require a working sandbox backend: {0}")]
    SandboxUnavailable(String),
    /// suite 不存在。
    #[error("suite `{0}` not found under {1}")]
    SuiteNotFound(String, String),
    /// 任务级错误。
    #[error("task `{0}`: {1}")]
    Task(String, String),
    /// 文件 I/O。
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// JSON 解析/写出。
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl NativeError {
    fn message(message: impl Into<String>) -> Self {
        NativeError::Message(message.into())
    }

    fn task(id: &str, message: impl Into<String>) -> Self {
        NativeError::Task(id.to_string(), message.into())
    }
}

// ---------------------------------------------------------------------------
// 运行选项
// ---------------------------------------------------------------------------

/// 原生 suite 运行选项。
#[derive(Debug, Clone)]
pub struct NativeRunOptions {
    /// suite 名。
    pub suite: String,
    /// suite 根目录（其下是 `<suite>/<task>/meta.json`）。
    pub suite_root: PathBuf,
    /// 每个任务的 trial 数。
    pub trials: u32,
    /// 产物根目录。
    pub artifacts_dir: PathBuf,
    /// 是否要求沙箱；CLI 必须显式传 `--sandbox`。
    pub sandbox: bool,
    /// replay 指定的 results.json；只读，不运行。
    pub replay: Option<PathBuf>,
    /// dry-run：fingerprint 未变时零模型调用直接返回。
    pub dry_run: bool,
    /// 只跑某个任务。
    pub task_filter: Option<String>,
    /// 覆盖任务声明的最大尝试次数。
    pub max_attempts: Option<u32>,
    /// 单条命令超时。
    pub command_timeout: Duration,
    /// mock 模型费用表。
    pub model_cost: ModelCost,
    /// Model used to drive the agent loop.
    pub backend: ModelBackend,
    /// Names of tools to expose to the agent.
    pub tools: Vec<String>,
}

impl Default for NativeRunOptions {
    fn default() -> Self {
        NativeRunOptions {
            suite: "smoke".to_string(),
            suite_root: default_suite_root(),
            trials: 1,
            artifacts_dir: PathBuf::from(".eval-native"),
            sandbox: false,
            replay: None,
            dry_run: false,
            task_filter: None,
            max_attempts: None,
            command_timeout: Duration::from_secs(120),
            model_cost: ModelCost {
                input: 3.0,
                output: 15.0,
                ..Default::default()
            },
            backend: ModelBackend::Mock,
            tools: DEFAULT_TOOLS
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        }
    }
}

const DEFAULT_TOOLS: [&str; 3] = ["write_file", "read_file", "bash"];

/// 默认 suite 根目录：优先 `KIANA_EVAL_SUITE_ROOT`，否则仓库内 `crates/kiana-evals/suites`。
pub fn default_suite_root() -> PathBuf {
    std::env::var_os("KIANA_EVAL_SUITE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("crates/kiana-evals/suites"))
}

// ---------------------------------------------------------------------------
// suite / meta
// ---------------------------------------------------------------------------

/// 文件角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileRole {
    /// 测试文件。
    Test,
    /// 示例文件。
    Example,
    /// 参考解/初始解（每次 trial 前重置）。
    Solution,
}

impl FileRole {
    fn directory(self) -> &'static str {
        match self {
            FileRole::Test => "tests",
            FileRole::Example => "examples",
            FileRole::Solution => "solution",
        }
    }
}

/// `meta.json` 里显式声明的文件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFile {
    /// 相对任务根目录的路径。
    pub path: String,
    /// 角色。
    pub role: FileRole,
}

/// 测试命令：字符串或 argv 数组。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TestCommandSpec {
    /// 交给 `sh -c` 的字符串。
    Shell(String),
    /// 直接 argv。
    Argv(Vec<String>),
}

/// 确定性 mock agent 的脚本。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MockTaskSpec {
    /// 写入/修复的目标路径（相对 workspace）。
    pub path: String,
    /// 第一次尝试写入的内容。
    pub initial: String,
    /// 收到失败反馈后写入的内容。
    pub repair: String,
    /// 写完后返回的最终文本。
    #[serde(default = "default_final_text")]
    pub final_text: String,
}

fn default_final_text() -> String {
    "done".to_string()
}

/// `meta.json`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskMeta {
    /// 任务 id；缺省用目录名。
    #[serde(default)]
    pub id: Option<String>,
    /// 语言标签。
    #[serde(default)]
    pub language: Option<String>,
    /// 测试命令；缺省按语言选默认值。
    #[serde(default)]
    pub test_command: Option<TestCommandSpec>,
    /// 单条命令超时。
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// 最大尝试次数（默认取运行选项）。
    #[serde(default)]
    pub max_attempts: Option<u32>,
    /// 任务说明。
    #[serde(default)]
    pub instructions: Option<String>,
    /// 显式文件清单；缺省按角色目录发现。
    #[serde(default)]
    pub files: Option<Vec<TaskFile>>,
    /// 确定性 mock 脚本。
    #[serde(default)]
    pub mock: Option<MockTaskSpec>,
}

/// 一个任务的完整规格。
#[derive(Debug, Clone)]
pub struct TaskSpec {
    /// 任务 id。
    pub id: String,
    /// 任务根目录。
    pub root: PathBuf,
    /// meta。
    pub meta: TaskMeta,
    /// 文件清单。
    pub files: Vec<TaskFile>,
    /// 解析后的测试命令 argv。
    pub test_command: Vec<String>,
    /// 任务级超时。
    pub timeout: Duration,
    /// 任务级最大尝试次数。
    pub max_attempts: u32,
}

/// 一个 suite。
#[derive(Debug, Clone)]
pub struct SuiteSpec {
    /// suite 名。
    pub name: String,
    /// suite 根目录。
    pub root: PathBuf,
    /// 任务（按 id 排序）。
    pub tasks: Vec<TaskSpec>,
}

impl SuiteSpec {
    /// 发现 suite。
    pub fn discover(suite_root: &Path, suite: &str) -> Result<Self, NativeError> {
        validate_identifier(suite)?;
        let root = suite_root.join(suite);
        if !std::fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_dir() && !is_link(&meta)) {
            return Err(NativeError::SuiteNotFound(
                suite.to_string(),
                suite_root.display().to_string(),
            ));
        }
        let mut tasks = Vec::new();
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&root)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_link(&meta))
            })
            .collect();
        entries.sort();
        for task_root in entries {
            let meta_path = task_root.join("meta.json");
            if !meta_path.is_file() {
                continue;
            }
            let filesystem = WorkspaceFiles::open(&task_root)?;
            let meta: TaskMeta =
                serde_json::from_str(&filesystem.read_text(Path::new("meta.json"))?)?;
            let id = meta
                .id
                .clone()
                .or_else(|| {
                    task_root
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_string)
                })
                .ok_or_else(|| NativeError::message("task directory has no name"))?;
            validate_identifier(&id)?;
            let files = collect_files(&task_root, &meta, &id)?;
            let test_command = resolve_test_command(&meta, &id)?;
            let timeout = Duration::from_millis(meta.timeout_ms.unwrap_or(120_000).max(1));
            let max_attempts = meta.max_attempts.unwrap_or(2).max(1);
            tasks.push(TaskSpec {
                id,
                root: task_root,
                meta,
                files,
                test_command,
                timeout,
                max_attempts,
            });
        }
        tasks.sort_by(|left, right| left.id.cmp(&right.id));
        let mut seen = std::collections::BTreeSet::new();
        for task in &tasks {
            if !seen.insert(task.id.clone()) {
                return Err(NativeError::message(format!(
                    "duplicate task id `{}` in suite `{suite}`",
                    task.id
                )));
            }
        }
        if tasks.is_empty() {
            return Err(NativeError::message(format!(
                "suite `{suite}` contains no tasks (missing meta.json?)"
            )));
        }
        Ok(SuiteSpec {
            name: suite.to_string(),
            root,
            tasks,
        })
    }

    /// suite 内容指纹：所有任务文件 + meta + 模型配置。
    pub fn fingerprint(&self, model_cost: &ModelCost) -> Result<String, NativeError> {
        let mut hasher = Sha256::new();
        hasher.update(b"native-workspace-verification-v2\0");
        hasher.update(self.name.as_bytes());
        for task in &self.tasks {
            hasher.update(task.id.as_bytes());
            hasher.update(crate::stringify(&task.meta)?);
            let mut files = Vec::new();
            collect_all_files(&task.root, &task.root, &mut files)?;
            files.sort_by(|left, right| left.0.cmp(&right.0));
            for (relative, bytes) in files {
                hasher.update(relative.as_bytes());
                hasher.update((bytes.len() as u64).to_le_bytes());
                hasher.update(&bytes);
            }
        }
        hasher.update(model_cost.input.to_bits().to_le_bytes());
        hasher.update(model_cost.output.to_bits().to_le_bytes());
        hasher.update(model_cost.cache_read.to_bits().to_le_bytes());
        hasher.update(model_cost.cache_write.to_bits().to_le_bytes());
        Ok(hex::encode(hasher.finalize()))
    }
}

fn collect_files(
    task_root: &Path,
    meta: &TaskMeta,
    id: &str,
) -> Result<Vec<TaskFile>, NativeError> {
    if let Some(files) = &meta.files {
        let mut collected = Vec::new();
        let source = WorkspaceFiles::open(task_root)?;
        for file in files {
            let path = Path::new(&file.path);
            relative_path(path)
                .map_err(|_| NativeError::task(id, format!("unsafe file path `{}`", file.path)))?;
            if source.read_file(path).is_err() {
                return Err(NativeError::task(
                    id,
                    format!("file `{}` does not exist", file.path),
                ));
            }
            collected.push(file.clone());
        }
        if !collected.iter().any(|file| file.role == FileRole::Solution) {
            return Err(NativeError::task(id, "task has no solution file"));
        }
        return Ok(collected);
    }
    let mut collected = Vec::new();
    for role in [FileRole::Solution, FileRole::Test, FileRole::Example] {
        let directory = task_root.join(role.directory());
        if !std::fs::symlink_metadata(&directory).is_ok_and(|meta| meta.is_dir() && !is_link(&meta))
        {
            continue;
        }
        let mut files = Vec::new();
        collect_all_files(&directory, task_root, &mut files)?;
        for (relative, _) in files {
            collected.push(TaskFile {
                path: relative,
                role,
            });
        }
    }
    if !collected.iter().any(|file| file.role == FileRole::Solution) {
        return Err(NativeError::task(id, "task has no solution file"));
    }
    collected.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(collected)
}

fn resolve_test_command(meta: &TaskMeta, id: &str) -> Result<Vec<String>, NativeError> {
    if let Some(spec) = &meta.test_command {
        return match spec {
            TestCommandSpec::Shell(command) => {
                Ok(vec!["sh".to_string(), "-c".to_string(), command.clone()])
            }
            TestCommandSpec::Argv(argv) if !argv.is_empty() => Ok(argv.clone()),
            TestCommandSpec::Argv(_) => Err(NativeError::task(id, "testCommand is empty")),
        };
    }
    match meta.language.as_deref().unwrap_or("shell") {
        "python" | "py" => Ok(vec![
            "python3".to_string(),
            "-m".to_string(),
            "pytest".to_string(),
            "-q".to_string(),
        ]),
        "rust" => Ok(vec![
            "cargo".to_string(),
            "test".to_string(),
            "--quiet".to_string(),
        ]),
        language => Err(NativeError::task(
            id,
            format!("language `{language}` needs an explicit testCommand"),
        )),
    }
}

fn collect_all_files(
    directory: &Path,
    base: &Path,
    output: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), NativeError> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)?;
        if is_link(&metadata) {
            return Err(NativeError::message(format!(
                "suite fixture cannot be a symlink: {}",
                path.display()
            )));
        }
        if metadata.is_dir() {
            collect_all_files(&path, base, output)?;
        } else if metadata.is_file() {
            let relative = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            output.push((relative, std::fs::read(&path)?));
        }
    }
    Ok(())
}

fn validate_identifier(id: &str) -> Result<(), NativeError> {
    let path = Path::new(id);
    relative_path(path)?;
    if id.contains(['/', '\\']) || !matches!(path.components().next(), Some(Component::Normal(_))) {
        return Err(NativeError::message(format!(
            "invalid suite or task ID `{id}`"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 命令执行
// ---------------------------------------------------------------------------

/// 一条命令的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandOutput {
    /// argv。
    pub command: Vec<String>,
    /// 退出码（被信号杀死时为 None）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// 是否超时。
    pub timed_out: bool,
    /// stdout（已截断到 64 KiB）。
    pub stdout: String,
    /// stderr（已截断到 64 KiB）。
    pub stderr: String,
    /// 耗时。
    pub duration_ms: u64,
}

impl CommandOutput {
    /// 是否成功。
    pub fn success(&self) -> bool {
        !self.timed_out && self.exit_code == Some(0)
    }
}

/// 在指定工作目录执行命令。CLI 用 [`SandboxCommandRunner`]，测试可注入假实现。
#[async_trait]
pub trait CommandRunner: Send + Sync {
    #[must_use = "await the returned future to execute the command"]
    async fn run(
        &self,
        command: &[String],
        cwd: &Path,
        timeout: Duration,
    ) -> Result<CommandOutput, NativeError>;

    /// Run an agent command while hiding the test suite source directory.
    #[must_use = "await the returned future to execute the command"]
    async fn run_agent(
        &self,
        command: &[String],
        cwd: &Path,
        timeout: Duration,
        _unreadable_paths: &[PathBuf],
    ) -> Result<CommandOutput, NativeError> {
        self.run(command, cwd, timeout).await
    }

    /// Run a grading command against an immutable verification workspace.
    #[must_use = "await the returned future to execute the command"]
    async fn run_verification(
        &self,
        command: &[String],
        cwd: &Path,
        timeout: Duration,
    ) -> Result<CommandOutput, NativeError> {
        self.run(command, cwd, timeout).await
    }
}

/// 所有命令都走 `kiana-sandbox` 的执行器。
#[derive(Debug, Clone)]
pub struct SandboxCommandRunner {
    probe_type: String,
}

impl SandboxCommandRunner {
    /// 探测当前平台可用的沙箱后端；不可用时返回 [`NativeError::SandboxUnavailable`]。
    pub fn probe() -> Result<Self, NativeError> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let manager = SandboxManager::new(SandboxPolicy::workspace_write(cwd.clone()), cwd.clone());
        if !manager.sandbox_type().is_sandboxed() {
            return Err(NativeError::SandboxUnavailable(format!(
                "sandbox backend selected `{}`; set KIANA_SANDBOX=bwrap/landlock or install bwrap",
                manager.sandbox_type().as_str()
            )));
        }
        Ok(SandboxCommandRunner {
            probe_type: manager.sandbox_type().as_str().to_string(),
        })
    }

    /// 探测到的后端名。
    pub fn backend(&self) -> &str {
        &self.probe_type
    }
}

#[async_trait]
impl CommandRunner for SandboxCommandRunner {
    async fn run(
        &self,
        command: &[String],
        cwd: &Path,
        timeout: Duration,
    ) -> Result<CommandOutput, NativeError> {
        self.run_sandboxed(
            command,
            cwd,
            timeout,
            SandboxPolicy::workspace_write(cwd),
            None,
        )
        .await
    }

    async fn run_agent(
        &self,
        command: &[String],
        cwd: &Path,
        timeout: Duration,
        unreadable_paths: &[PathBuf],
    ) -> Result<CommandOutput, NativeError> {
        let policy =
            SandboxPolicy::workspace_write(cwd).with_unreadable_paths(unreadable_paths.to_vec());
        self.run_sandboxed(command, cwd, timeout, policy, None)
            .await
    }

    async fn run_verification(
        &self,
        command: &[String],
        cwd: &Path,
        timeout: Duration,
    ) -> Result<CommandOutput, NativeError> {
        let scratch = cwd.join(format!(".kiana-eval-tmp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&scratch)?;
        let policy = SandboxPolicy::workspace_write(&scratch);
        self.run_sandboxed(command, cwd, timeout, policy, Some(&scratch))
            .await
    }
}

impl SandboxCommandRunner {
    async fn run_sandboxed(
        &self,
        command: &[String],
        cwd: &Path,
        timeout: Duration,
        policy: SandboxPolicy,
        verification_scratch: Option<&Path>,
    ) -> Result<CommandOutput, NativeError> {
        if command.is_empty() {
            return Err(NativeError::message("refusing to run an empty command"));
        }
        std::fs::create_dir_all(cwd)?;
        let manager = SandboxManager::new(policy, cwd);
        if !manager.sandbox_type().is_sandboxed() {
            return Err(NativeError::SandboxUnavailable(format!(
                "sandbox backend selected `{}`",
                manager.sandbox_type().as_str()
            )));
        }
        let started = Instant::now();
        let deadline = tokio::time::Instant::now() + timeout;
        let child = manager
            .spawn(
                &command[0],
                &command[1..],
                &SpawnOptions {
                    cwd: Some(cwd.to_path_buf()),
                    stdin: StdioMode::Ignore,
                    stdout: StdioMode::Pipe,
                    stderr: StdioMode::Pipe,
                    detached: cfg!(unix),
                    windows_hide: true,
                    env: Some(sandbox_env(cwd, verification_scratch)),
                    ..SpawnOptions::default()
                },
            )
            .map_err(|error| NativeError::SandboxUnavailable(error.to_string()))?;

        let (status, timed_out, stdout, stderr) = capture_child(child, deadline).await;
        let duration = started.elapsed();
        Ok(CommandOutput {
            command: command.to_vec(),
            exit_code: status.and_then(|status| status.code()),
            timed_out,
            stdout,
            stderr,
            duration_ms: duration.as_millis() as u64,
        })
    }
}

async fn capture_child(
    mut child: tokio::process::Child,
    deadline: tokio::time::Instant,
) -> (Option<std::process::ExitStatus>, bool, String, String) {
    #[cfg(unix)]
    let _group = ProcessGroup(child.id().and_then(|id| i32::try_from(id).ok()));
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_capture = Arc::new(Mutex::new(BoundedPipeCapture::default()));
    let stderr_capture = Arc::new(Mutex::new(BoundedPipeCapture::default()));
    let stdout_sink = Arc::clone(&stdout_capture);
    let stderr_sink = Arc::clone(&stderr_capture);
    let read_stdout = tokio::spawn(async move {
        read_pipe_bounded(stdout_pipe, OUTPUT_LIMIT_BYTES, stdout_sink).await;
    });
    let read_stderr = tokio::spawn(async move {
        read_pipe_bounded(stderr_pipe, OUTPUT_LIMIT_BYTES, stderr_sink).await;
    });
    let status = tokio::time::timeout_at(deadline, child.wait()).await;
    let (stdout, stdout_timed_out) =
        collect_bounded_pipe(read_stdout, stdout_capture, deadline).await;
    let (stderr, stderr_timed_out) =
        collect_bounded_pipe(read_stderr, stderr_capture, deadline).await;
    let timed_out = status.is_err() || stdout_timed_out || stderr_timed_out;
    if status.is_err() {
        let _ = child.kill().await;
    }
    (
        status.ok().and_then(Result::ok),
        timed_out,
        format_bounded_output(stdout),
        format_bounded_output(stderr),
    )
}

#[cfg(unix)]
struct ProcessGroup(Option<i32>);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.filter(|pid| *pid > 1) {
            // SAFETY: the child was spawned in its own process group. Terminate residual
            // commands on success, timeout and cancellation of the tool future.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

fn sandbox_env(cwd: &Path, verification_scratch: Option<&Path>) -> Vec<(OsString, OsString)> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin"));
    let mut environment = vec![
        (OsString::from("PATH"), path),
        (OsString::from("HOME"), cwd.as_os_str().to_os_string()),
        (OsString::from("TMPDIR"), cwd.join(".tmp").into_os_string()),
        (OsString::from("LANG"), OsString::from("C.UTF-8")),
        (OsString::from("LC_ALL"), OsString::from("C.UTF-8")),
    ];
    if let Some(scratch) = verification_scratch {
        environment[1].1 = scratch.as_os_str().to_owned();
        environment[2].1 = scratch.as_os_str().to_owned();
        environment.push((
            OsString::from("CARGO_TARGET_DIR"),
            scratch.join("target").into_os_string(),
        ));
        environment.push((
            OsString::from("PYTHONPYCACHEPREFIX"),
            scratch.join("pycache").into_os_string(),
        ));
        if let Some(toolchains) = std::env::var_os("RUSTUP_HOME")
            .or_else(|| dirs::home_dir().map(|home| home.join(".rustup").into_os_string()))
        {
            environment.push((OsString::from("RUSTUP_HOME"), toolchains));
        }
    }
    environment
}

const OUTPUT_LIMIT_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct BoundedPipeCapture {
    bytes: Vec<u8>,
    truncated: bool,
}

async fn read_pipe_bounded<R>(pipe: Option<R>, limit: usize, sink: Arc<Mutex<BoundedPipeCapture>>)
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;

    let Some(mut pipe) = pipe else {
        return;
    };
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let mut capture = sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if capture.bytes.len() < limit {
                    let remaining = limit - capture.bytes.len();
                    let keep = read.min(remaining);
                    capture.bytes.extend_from_slice(&chunk[..keep]);
                    if read > keep {
                        capture.truncated = true;
                    }
                } else {
                    capture.truncated = true;
                }
            }
        }
    }
}

async fn collect_bounded_pipe(
    mut handle: tokio::task::JoinHandle<()>,
    sink: Arc<Mutex<BoundedPipeCapture>>,
    deadline: tokio::time::Instant,
) -> (BoundedPipeCapture, bool) {
    let timed_out = match tokio::time::timeout_at(deadline, &mut handle).await {
        Ok(_) => false,
        Err(_) => {
            handle.abort();
            let _ = handle.await;
            true
        }
    };
    let mut capture =
        std::mem::take(&mut *sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    if timed_out {
        capture.truncated = true;
    }
    (capture, timed_out)
}

fn format_bounded_output(capture: BoundedPipeCapture) -> String {
    let mut text = String::from_utf8_lossy(&capture.bytes).into_owned();
    if capture.truncated {
        text.push_str("\n… (truncated)");
        return text;
    }
    truncate_output(text)
}

fn truncate_output(mut text: String) -> String {
    if text.len() <= OUTPUT_LIMIT_BYTES {
        return text;
    }
    let mut split = OUTPUT_LIMIT_BYTES;
    while split > 0 && !text.is_char_boundary(split) {
        split -= 1;
    }
    text.truncate(split);
    text.push_str("\n… (truncated)");
    text
}

// ---------------------------------------------------------------------------
// 结果
// ---------------------------------------------------------------------------

/// trial 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrialStatus {
    /// 正在运行（进程中断时保留该状态，下次会重跑）。
    Running,
    /// 通过。
    Passed,
    /// 测试失败。
    Failed,
    /// Historical infrastructure error, accepted when replaying older results.
    Error,
    /// Infrastructure failure. It is unscored and eligible for retry on resume.
    InfraError,
    /// The model hit LoopGuard's hard stop.
    LoopDetected,
    /// A protected test path was shadowed or modified.
    Tampered,
}

impl TrialStatus {
    /// 是否是完整记录（断点续跑只跳过这些）。
    pub fn is_complete(self) -> bool {
        matches!(
            self,
            TrialStatus::Passed
                | TrialStatus::Failed
                | TrialStatus::LoopDetected
                | TrialStatus::Tampered
        )
    }
}

/// 一次尝试的记录。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptResult {
    /// 1-based 尝试序号。
    pub attempt: u32,
    /// 本轮 prompt 的末尾预览。
    pub prompt_preview: String,
    /// assistant 消息数。
    pub assistant_turns: u32,
    /// 调用的工具名（按调用顺序）。
    pub tools: Vec<String>,
    /// 测试命令结果（agent loop 硬失败时可能没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<CommandOutput>,
    /// token 合计。
    pub tokens: u64,
    /// 费用。
    pub cost: f64,
    /// 价格未知。
    pub cost_unknown: bool,
    /// 格式错误次数。
    pub malformed: u32,
    /// 是否上下文耗尽。
    pub context_exhausted: bool,
    /// 耗时。
    pub duration_ms: u64,
    /// 失败原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 一个 task × trial 的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialResult {
    /// 任务 id。
    pub task: String,
    /// 1-based trial 序号。
    pub trial: u32,
    /// 状态。
    pub status: TrialStatus,
    /// 是否通过。
    pub pass: bool,
    /// 尝试记录。
    pub attempts: Vec<AttemptResult>,
    /// 总耗时。
    pub duration_ms: u64,
    /// token 合计。
    pub tokens: u64,
    /// cost 合计。
    pub cost: f64,
    /// 价格未知。
    pub cost_unknown: bool,
    /// 格式错误总数。
    pub malformed: u32,
    /// 是否上下文耗尽。
    pub context_exhausted: bool,
    /// 错误文本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// workspace 路径。
    pub workspace: String,
}

/// suite 汇总。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSummary {
    /// Tasks represented by recorded trials.
    pub tasks: usize,
    /// Total tasks in the discovered suite, including filtered-out tasks.
    #[serde(default)]
    pub planned_tasks: usize,
    /// Planned trials per task.
    pub trials: u32,
    /// Pooled successful scored trials divided by all scored trials.
    pub pass_at_1: f64,
    /// Average unbiased pass@k among tasks with sufficient scored trials.
    pub pass_at_k: f64,
    /// Average unbiased pass^k among tasks with sufficient scored trials.
    #[serde(default)]
    pub pass_pow_k: Option<f64>,
    /// Wilson 95% interval over the pooled scored trials.
    #[serde(default)]
    pub pass_at_1_ci: Option<crate::metrics::WilsonInterval>,
    /// Number of trials sampled by the pass@k and pass^k metrics.
    pub k: u32,
    /// Tasks with enough scored results to estimate pass@k and pass^k.
    #[serde(default)]
    pub eligible_tasks_at_k: usize,
    /// Number of scored trials across the evaluated tasks.
    #[serde(default)]
    pub scored_trials: usize,
    /// Number of current records with infrastructure errors.
    #[serde(default)]
    pub infra_errors: usize,
    /// Number of provider requests made across resumed invocations.
    #[serde(default)]
    pub total_model_calls: u64,
    /// Percentage of observed assistant turns that were well formed.
    pub well_formed_percent: f64,
    /// Total known cost in USD.
    pub total_cost: f64,
    /// Indicates that at least one record has unknown prices.
    pub cost_unknown: bool,
    /// Every planned task is fully scored and has a successful trial.
    pub all_passed: bool,
    /// Observed statistical coverage by task ID.
    #[serde(default)]
    pub per_task: std::collections::BTreeMap<String, NativeTaskMetrics>,
}

/// suite 结果文件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSuiteResults {
    /// suite 名。
    pub suite: String,
    /// 内容指纹。
    pub fingerprint: String,
    /// 模型 id。
    pub model: String,
    /// 计划 trial 数。
    pub trials: u32,
    /// 开始时间（RFC3339）。
    pub started_at: String,
    /// 结束时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// 全部记录。
    pub records: Vec<TrialResult>,
    /// 汇总。
    pub summary: NativeSummary,
    /// Provider requests made by the latest invocation.
    pub model_calls: u64,
}

/// 每个任务的 results.json。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResults {
    /// suite 名。
    pub suite: String,
    /// 任务 id。
    pub task: String,
    /// 指纹。
    pub fingerprint: String,
    /// 记录。
    pub records: Vec<TrialResult>,
}

impl NativeSuiteResults {
    fn new(suite: &str, fingerprint: &str, trials: u32) -> Self {
        NativeSuiteResults {
            suite: suite.to_string(),
            fingerprint: fingerprint.to_string(),
            model: "mock".to_string(),
            trials,
            started_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
            records: Vec::new(),
            summary: NativeSummary {
                trials,
                k: trials,
                ..NativeSummary::default()
            },
            model_calls: 0,
        }
    }

    fn record_for(&mut self, task: &str, trial: u32) -> Option<&mut TrialResult> {
        self.records
            .iter_mut()
            .find(|record| record.task == task && record.trial == trial)
    }
}

// ---------------------------------------------------------------------------
// runner
// ---------------------------------------------------------------------------

/// 原生 suite 运行器。
pub struct NativeRunner {
    options: NativeRunOptions,
    admin: MockLlmAdmin,
    command_runner: Arc<dyn CommandRunner>,
}

impl NativeRunner {
    /// 注入命令执行器（测试）。
    pub fn with_command_runner(
        options: NativeRunOptions,
        command_runner: Arc<dyn CommandRunner>,
    ) -> Self {
        NativeRunner {
            options,
            admin: MockLlmAdmin::new(),
            command_runner,
        }
    }

    /// 使用沙箱执行器（CLI）。
    pub fn with_sandbox(options: NativeRunOptions) -> Result<Self, NativeError> {
        if !options.sandbox {
            return Err(NativeError::SandboxRequired);
        }
        let runner = SandboxCommandRunner::probe()?;
        Ok(NativeRunner::with_command_runner(options, Arc::new(runner)))
    }

    /// 执行或 replay。
    pub async fn run(&mut self) -> Result<NativeSuiteResults, NativeError> {
        if let Some(replay) = self.options.replay.clone() {
            let contents = std::fs::read_to_string(&replay)?;
            let mut results: NativeSuiteResults = serde_json::from_str(&contents)?;
            results.recompute_summary();
            return Ok(results);
        }
        let suite = SuiteSpec::discover(&self.options.suite_root, &self.options.suite)?;
        let fingerprint = self.fingerprint(&suite)?;
        let results_path = self.suite_results_path();
        let existing = read_results(&results_path)?;

        if self.options.dry_run {
            return match existing {
                Some(mut results) if results.fingerprint == fingerprint => {
                    results.summary.planned_tasks = suite.tasks.len();
                    results.recompute_summary();
                    Ok(results)
                }
                Some(_) => Err(NativeError::message(
                    "dry-run fingerprint changed; refusing to call the model",
                )),
                None => Err(NativeError::message(
                    "dry-run found no previous results for this suite",
                )),
            };
        }
        if !self.options.sandbox {
            return Err(NativeError::SandboxRequired);
        }

        let mut results = match existing {
            Some(existing) if existing.fingerprint == fingerprint => existing,
            _ => NativeSuiteResults::new(&suite.name, &fingerprint, self.options.trials),
        };
        results.fingerprint = fingerprint.clone();
        results.trials = self.options.trials;
        results.model = self.options.backend.label(&suite.name);
        results.finished_at = None;

        results.summary.total_model_calls =
            results.summary.total_model_calls.max(results.model_calls);
        results.model_calls = 0;
        results.summary.planned_tasks = suite.tasks.len();
        let live = live_model(&self.options.backend).await?;
        if let Some(filter) = &self.options.task_filter
            && !suite.tasks.iter().any(|task| &task.id == filter)
        {
            return Err(NativeError::task(
                filter,
                "task is not in the selected suite",
            ));
        }
        for task in &suite.tasks {
            if let Some(filter) = &self.options.task_filter
                && filter != &task.id
            {
                continue;
            }
            let mock;
            let provider = if let Some(live) = &live {
                live
            } else {
                mock = mock_model(&self.admin, task, &self.options.model_cost)?;
                &mock
            };
            for trial in 1..=self.options.trials {
                let completed = results
                    .record_for(&task.id, trial)
                    .is_some_and(|record| record.status.is_complete());
                if completed {
                    continue;
                }
                // 先落一条 running 记录：进程中断时它不会被当成完成。
                results
                    .records
                    .retain(|record| !(record.task == task.id && record.trial == trial));
                results.records.push(TrialResult {
                    task: task.id.clone(),
                    trial,
                    status: TrialStatus::Running,
                    pass: false,
                    attempts: Vec::new(),
                    duration_ms: 0,
                    tokens: 0,
                    cost: 0.0,
                    cost_unknown: false,
                    malformed: 0,
                    context_exhausted: false,
                    error: None,
                    workspace: self.workspace_path(&task.id, trial).display().to_string(),
                });
                results.recompute_summary();
                write_results(&results_path, &results)?;
                write_task_results(&self.task_results_path(&task.id), &results, &task.id)?;

                let (record, trial_calls) = self
                    .run_trial(task, provider, trial)
                    .await
                    .map_err(|error| NativeError::task(&task.id, error.to_string()))?;
                results.model_calls += trial_calls;
                results.summary.total_model_calls += trial_calls;
                if let Some(slot) = results.record_for(&task.id, trial) {
                    *slot = record;
                }
                results.recompute_summary();
                write_results(&results_path, &results)?;
                write_task_results(&self.task_results_path(&task.id), &results, &task.id)?;
            }
        }
        results.finished_at = Some(chrono::Utc::now().to_rfc3339());
        results.recompute_summary();
        write_results(&results_path, &results)?;
        Ok(results)
    }

    fn fingerprint(&self, suite: &SuiteSpec) -> Result<String, NativeError> {
        let base = suite.fingerprint(&self.options.model_cost)?;
        if self.options.backend == ModelBackend::Mock
            && self
                .options
                .tools
                .iter()
                .map(String::as_str)
                .eq(DEFAULT_TOOLS)
            && self.options.max_attempts.is_none()
            && self.options.command_timeout == NativeRunOptions::default().command_timeout
        {
            return Ok(base);
        }
        let options = crate::stringify(&(
            &self.options.backend,
            &self.options.tools,
            self.options.max_attempts,
            self.options.command_timeout,
        ))?;
        Ok(hex::encode(Sha256::digest(format!("{base}\n{options}"))))
    }

    /// results.json 路径。
    pub fn suite_results_path(&self) -> PathBuf {
        self.options
            .artifacts_dir
            .join(&self.options.suite)
            .join("results.json")
    }

    fn task_results_path(&self, task: &str) -> PathBuf {
        self.options
            .artifacts_dir
            .join(&self.options.suite)
            .join("tasks")
            .join(task)
            .join("results.json")
    }

    fn workspace_path(&self, task: &str, trial: u32) -> PathBuf {
        self.options
            .artifacts_dir
            .join(&self.options.suite)
            .join("workspaces")
            .join(task)
            .join(format!("trial-{trial}"))
            .join("workspace")
    }
}

fn native_tools(
    workspace: Arc<WorkspaceFiles>,
    unreadable_paths: Vec<PathBuf>,
    runner: Arc<dyn CommandRunner>,
    timeout: Duration,
    selected: &[String],
) -> Vec<AgentTool> {
    let write_workspace = workspace.clone();
    let read_workspace = workspace.clone();
    let bash_workspace = workspace.clone();
    vec![
        make_tool(
            "write_file",
            "Write a UTF-8 file inside the task workspace.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                },
                "required": ["path", "content"]
            }),
            Arc::new(move |params| {
                let path = params
                    .get("path")
                    .and_then(|value| value.as_str())
                    .unwrap_or("");
                let content = params
                    .get("content")
                    .and_then(|value| value.as_str())
                    .unwrap_or("");
                match write_workspace
                    .write_file(Path::new(path))
                    .and_then(|mut file| file.write_all(content.as_bytes()))
                {
                    Ok(()) => text_result(&format!("wrote {} bytes to {path}", content.len())),
                    Err(error) => error_result(&format!("failed to write {path}: {error}")),
                }
            }),
        ),
        make_tool(
            "read_file",
            "Read a UTF-8 file from the task workspace.",
            serde_json::json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            }),
            Arc::new(move |params| {
                let path = params
                    .get("path")
                    .and_then(|value| value.as_str())
                    .unwrap_or("");
                match read_workspace.read_text(Path::new(path)) {
                    Ok(content) => text_result(&content),
                    Err(error) => error_result(&format!("failed to read {path}: {error}")),
                }
            }),
        ),
        AgentTool {
            name: "bash".to_string(),
            label: "bash".to_string(),
            description: "Run a shell command in the task workspace (sandboxed).".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"command": {"type": "string"}},
                "required": ["command"]
            }),
            constrained_sampling: None,
            output_schema: None,
            prepare_arguments: None,
            execution_mode: None,
            replay: None,
            execute: Arc::new(BashExec {
                runner,
                workspace: bash_workspace,
                unreadable_paths,
                timeout,
            }),
        },
    ]
    .into_iter()
    .filter(|tool| selected.contains(&tool.name))
    .collect()
}

/// `bash` 工具：异步等待命令执行器（不阻塞 agent loop 的任务）。
struct BashExec {
    runner: Arc<dyn CommandRunner>,
    workspace: Arc<WorkspaceFiles>,
    unreadable_paths: Vec<PathBuf>,
    timeout: Duration,
}

impl AgentToolExecute for BashExec {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: serde_json::Value,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<
        'a,
        Result<AgentToolResult<serde_json::Value>, kiana_agent_core::types::AgentToolError>,
    > {
        Box::pin(async move {
            let command = params
                .get("command")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let argv = vec!["sh".to_string(), "-c".to_string(), command.to_string()];
            match self
                .runner
                .run_agent(
                    &argv,
                    self.workspace.root(),
                    self.timeout,
                    &self.unreadable_paths,
                )
                .await
            {
                Ok(output) => {
                    let mut text = output.stdout.clone();
                    if !output.stderr.is_empty() {
                        text.push_str("\nSTDERR:\n");
                        text.push_str(&output.stderr);
                    }
                    let mut result = text_result(&text);
                    if !output.success() {
                        result.is_error = Some(true);
                    }
                    Ok(result)
                }
                Err(error) => Ok(error_result(&error.to_string())),
            }
        })
    }
}

fn make_tool(
    name: &str,
    description: &str,
    schema: serde_json::Value,
    execute: Arc<dyn Fn(serde_json::Value) -> AgentToolResult<serde_json::Value> + Send + Sync>,
) -> AgentTool {
    struct Exec {
        execute: Arc<dyn Fn(serde_json::Value) -> AgentToolResult<serde_json::Value> + Send + Sync>,
    }
    impl AgentToolExecute for Exec {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            params: serde_json::Value,
            _signal: Option<&'a tokio_util::sync::CancellationToken>,
            _on_update: Option<AgentToolUpdateCallback>,
        ) -> BoxFuture<
            'a,
            Result<AgentToolResult<serde_json::Value>, kiana_agent_core::types::AgentToolError>,
        > {
            let result = (self.execute)(params);
            Box::pin(async move { Ok(result) })
        }
    }
    AgentTool {
        name: name.to_string(),
        label: name.to_string(),
        description: description.to_string(),
        parameters: schema,
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(Exec { execute }),
    }
}

fn text_result(text: &str) -> AgentToolResult<serde_json::Value> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })],
        details: serde_json::Value::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn error_result(message: &str) -> AgentToolResult<serde_json::Value> {
    let mut result = text_result(message);
    result.is_error = Some(true);
    result
}

fn build_prompt(task: &TaskSpec, workspace: &Path, tools: &[String], feedback: &str) -> String {
    let mut prompt = String::new();
    prompt.push_str(&format!("# Evaluation task: {}\n\n", task.id));
    if let Some(instructions) = &task.meta.instructions {
        prompt.push_str(instructions);
        prompt.push_str("\n\n");
    }
    prompt.push_str(
        "You are working inside an isolated workspace. Do not use paths outside the workspace. \
         When you are done, reply with a short final message. Tests run automatically.\n\n",
    );
    if !tools.is_empty() {
        prompt.push_str(&format!("Available tools: {}\n\n", tools.join(", ")));
    }
    let mut examples = Vec::new();
    for file in &task.files {
        if file.role == FileRole::Example {
            let destination = role_relative_path(file);
            examples.push(destination);
        }
    }
    if !examples.is_empty() {
        prompt.push_str("Example files in the workspace: ");
        prompt.push_str(&examples.join(", "));
        prompt.push_str("\n\n");
    }
    prompt.push_str(&format!("Workspace: {}\n", workspace.display()));
    if !feedback.is_empty() {
        prompt.push_str("\n---\n\n");
        prompt.push_str(feedback);
        prompt.push('\n');
    }
    prompt
}

fn tail_preview(text: &str, limit: usize) -> String {
    let chars = text.chars().count();
    if chars <= limit {
        return text.to_string();
    }
    let tail: String = text.chars().skip(chars - limit).collect();
    format!("…{tail}")
}

fn truncate_for_prompt(text: &str) -> String {
    const LIMIT: usize = 4_000;
    if text.chars().count() <= LIMIT {
        return text.to_string();
    }
    let kept: String = text.chars().take(LIMIT).collect();
    format!("{kept}\n… (truncated)")
}

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// 结果读写
// ---------------------------------------------------------------------------

fn read_results(path: &Path) -> Result<Option<NativeSuiteResults>, NativeError> {
    if !path.is_file() {
        return Ok(None);
    }
    let contents = std::fs::read_to_string(path)?;
    Ok(Some(serde_json::from_str(&contents)?))
}

fn write_results(path: &Path, results: &NativeSuiteResults) -> Result<(), NativeError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = crate::stringify_pretty(results)?;
    kiana_core::atomic_file::write_atomic(
        path,
        text.as_bytes(),
        kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
    )?;
    Ok(())
}

fn write_task_results(
    path: &Path,
    results: &NativeSuiteResults,
    task: &str,
) -> Result<(), NativeError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let task_results = TaskResults {
        suite: results.suite.clone(),
        task: task.to_string(),
        fingerprint: results.fingerprint.clone(),
        records: results
            .records
            .iter()
            .filter(|record| record.task == task)
            .cloned()
            .collect(),
    };
    let text = crate::stringify_pretty(&task_results)?;
    kiana_core::atomic_file::write_atomic(
        path,
        text.as_bytes(),
        kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
    )?;
    Ok(())
}

/// 生成结果文件的 JSON 文本（测试/文档用）。
pub fn results_json(results: &NativeSuiteResults) -> Result<String, NativeError> {
    Ok(crate::stringify_pretty(results)?)
}

/// replay 入口（CLI 的 `--replay` 路径也走 [`NativeRunner::run`]）。
pub fn replay_results(path: &Path) -> Result<NativeSuiteResults, NativeError> {
    let contents = std::fs::read_to_string(path)?;
    let mut results: NativeSuiteResults = serde_json::from_str(&contents)?;
    results.recompute_summary();
    Ok(results)
}

#[cfg(test)]
mod bounded_pipe_tests;

#[cfg(test)]
mod security_tests;
