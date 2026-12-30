//! 本地分阶段验证运行器：按准备 → 编译 → 测试 → 收尾顺序执行真实命令。
//!
//! 失败阶段只由运行器自己确认（正在执行的阶段失败、被取消或超时），绝不根据
//! 命令输出或报错关键词推断。

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::subagent::result::{FailureStage, ReceiptStatus, ToolReceipt};

/// 默认单阶段超时。
pub const DEFAULT_STAGE_TIMEOUT: Duration = Duration::from_secs(300);
/// 默认每个输出流保留的字节上限。
pub const DEFAULT_STAGE_OUTPUT_CAP_BYTES: usize = 64 * 1024;

/// 一个阶段的命令与成功条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageSpec {
    /// 可执行文件。
    pub program: OsString,
    /// 参数。
    pub args: Vec<OsString>,
    /// 成功退出码；`None` 表示 0。
    pub success_code: Option<i32>,
}

impl StageSpec {
    /// 用退出码 0 作为成功条件。
    pub fn new<I, S>(program: impl Into<OsString>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            success_code: None,
        }
    }

    /// 指定成功退出码。
    pub fn with_success_code(mut self, code: i32) -> Self {
        self.success_code = Some(code);
        self
    }

    fn success_code(&self) -> i32 {
        self.success_code.unwrap_or(0)
    }
}

/// 单个阶段的执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageOutcome {
    /// 阶段。
    pub stage: FailureStage,
    /// 阶段状态（Succeeded / Failed / Cancelled / TimedOut）。
    pub status: ReceiptStatus,
    /// 退出码（启动失败或被信号终止时为 `None`）。
    pub exit_code: Option<i32>,
    /// 标准输出（有界）。
    pub stdout: String,
    /// 标准错误（有界）。
    pub stderr: String,
    /// 输出是否被截断。
    pub truncated: bool,
}

impl StageOutcome {
    fn empty(stage: FailureStage, status: ReceiptStatus) -> Self {
        Self {
            stage,
            status,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            truncated: false,
        }
    }
}

/// 整次分阶段运行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedRunOutcome {
    /// 整次运行状态。
    pub status: ReceiptStatus,
    /// 运行器确认的失败阶段；全部阶段成功时为 `None`。
    pub failure_stage: Option<FailureStage>,
    /// 已执行阶段的结果（失败后不再执行后续阶段）。
    pub stages: Vec<StageOutcome>,
}

impl StagedRunOutcome {
    /// 把运行器确认的阶段附加到工具回执（仅诊断字段，不参与签名）。
    pub fn apply_to_receipt(&self, receipt: &mut ToolReceipt) {
        receipt.failure_stage = self.failure_stage;
    }
}

/// 按 setup → compile → test → finish 顺序执行真实本地命令的运行器。
#[derive(Debug, Clone)]
pub struct StagedRunner {
    stages: [(FailureStage, StageSpec); 4],
    cwd: Option<PathBuf>,
    timeout: Duration,
    output_cap: usize,
}

impl StagedRunner {
    /// 构造四阶段运行器。
    pub fn new(setup: StageSpec, compile: StageSpec, test: StageSpec, finish: StageSpec) -> Self {
        Self {
            stages: [
                (FailureStage::Setup, setup),
                (FailureStage::Compile, compile),
                (FailureStage::Test, test),
                (FailureStage::Finish, finish),
            ],
            cwd: None,
            timeout: DEFAULT_STAGE_TIMEOUT,
            output_cap: DEFAULT_STAGE_OUTPUT_CAP_BYTES,
        }
    }

    /// 设置工作目录。
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// 设置单阶段超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 设置每个输出流保留的字节上限。
    pub fn with_output_cap(mut self, bytes: usize) -> Self {
        self.output_cap = bytes;
        self
    }

    /// 依次运行四个阶段；某阶段失败、取消或超时后立即停止。
    pub async fn run(&self, cancel: &CancellationToken) -> StagedRunOutcome {
        let mut outcomes = Vec::with_capacity(self.stages.len());
        for (stage, spec) in &self.stages {
            let outcome = self.run_stage(*stage, spec, cancel).await;
            let status = outcome.status;
            outcomes.push(outcome);
            if status != ReceiptStatus::Succeeded {
                return StagedRunOutcome {
                    status,
                    failure_stage: Some(*stage),
                    stages: outcomes,
                };
            }
        }
        StagedRunOutcome {
            status: ReceiptStatus::Succeeded,
            failure_stage: None,
            stages: outcomes,
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "验收脚本子进程需保留 program、参数、环境与输出语义"
    )]
    async fn run_stage(
        &self,
        stage: FailureStage,
        spec: &StageSpec,
        cancel: &CancellationToken,
    ) -> StageOutcome {
        if cancel.is_cancelled() {
            return StageOutcome::empty(stage, ReceiptStatus::Cancelled);
        }
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        #[cfg(unix)]
        command.process_group(0);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return StageOutcome {
                    stage,
                    status: ReceiptStatus::Failed,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: error.to_string(),
                    truncated: false,
                };
            }
        };
        let mut group = ProcessGroupGuard(child.id());
        let stdout = child.stdout.take().expect("stdout was configured as piped");
        let stderr = child.stderr.take().expect("stderr was configured as piped");
        let limit = self.output_cap;
        let capture = async {
            let ((stdout, stdout_truncated), (stderr, stderr_truncated)) =
                tokio::try_join!(read_capped(stdout, limit), read_capped(stderr, limit))?;
            let exit_code = child.wait().await?.code();
            Ok::<_, io::Error>((
                exit_code,
                stdout,
                stderr,
                stdout_truncated || stderr_truncated,
            ))
        };
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(StageWait::Cancelled),
            result = tokio::time::timeout(self.timeout, capture) => match result {
                Ok(Ok(captured)) => Ok(captured),
                Ok(Err(error)) => Err(StageWait::Io(error)),
                Err(_) => Err(StageWait::TimedOut),
            },
        };
        match result {
            Ok((exit_code, stdout, stderr, truncated)) => {
                // 子进程已回收，之后不必再按组结束。
                group.0 = None;
                let status = if exit_code == Some(spec.success_code()) {
                    ReceiptStatus::Succeeded
                } else {
                    ReceiptStatus::Failed
                };
                StageOutcome {
                    stage,
                    status,
                    exit_code,
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&stderr).into_owned(),
                    truncated,
                }
            }
            Err(StageWait::Cancelled) => {
                drop(group);
                let _ = child.kill().await;
                StageOutcome::empty(stage, ReceiptStatus::Cancelled)
            }
            Err(StageWait::TimedOut) => {
                drop(group);
                let _ = child.kill().await;
                StageOutcome::empty(stage, ReceiptStatus::TimedOut)
            }
            Err(StageWait::Io(error)) => {
                drop(group);
                let _ = child.kill().await;
                StageOutcome {
                    stage,
                    status: ReceiptStatus::Failed,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: error.to_string(),
                    truncated: false,
                }
            }
        }
    }
}

enum StageWait {
    Cancelled,
    TimedOut,
    Io(io::Error),
}

async fn read_capped(
    mut reader: impl AsyncRead + Unpin,
    limit: usize,
) -> io::Result<(Vec<u8>, bool)> {
    let mut buffer = [0; 8192];
    let mut output = Vec::new();
    let mut truncated = false;
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            return Ok((output, truncated));
        }
        let keep = count.min(limit.saturating_sub(output.len()));
        output.extend_from_slice(&buffer[..keep]);
        truncated |= keep < count;
    }
}

struct ProcessGroupGuard(Option<u32>);

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self
            .0
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
        {
            // SAFETY: 组号来自刚启动的子进程，killpg 不读取调用方内存。
            unsafe {
                libc::killpg(pid, libc::SIGKILL);
            }
        }
    }
}
