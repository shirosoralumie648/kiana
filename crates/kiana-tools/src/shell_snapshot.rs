//! 为同一会话生成并复用 Bash 恢复脚本。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_config::settings::ShellSnapshotSettings;
use kiana_core::child_process::{SpawnOptions, StdioMode, spawn_process};
use kiana_core::shell::shell_quote;
use kiana_ext_api::BoxFuture;

use crate::bash::security::{ChildCleanupGuard, RunningChild, bash_home, scrub_process_env};

const FILE_PREFIX: &str = "snapshot-bash-";
const FILE_SUFFIX: &str = ".sh";
const CLEANUP_GRACE: Duration = Duration::from_secs(3600);
const SNAPSHOT_MISSING: &str = "shell snapshot file missing, recreating";
const SNAPSHOT_UNAVAILABLE: &str = "shell snapshot unavailable; falling back to login shell";

// 多个本地会话可以使用同一目录。进程内唯一的文件名也用于识别仍在使用的快照。
static FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 快照生成器收到的命令和目标文件。
pub struct SnapshotCommandRequest {
    /// 目标快照文件的绝对路径，由 [`ShellSnapshot::prepare`] 填写。
    pub path: PathBuf,
    /// 运行生成脚本的 Bash 程序。
    pub shell: String,
    /// 传给程序的参数，生成脚本由 [`ShellSnapshot::prepare`] 追加。
    pub args: Vec<String>,
    /// 生成脚本，由 [`ShellSnapshot::prepare`] 填写。
    pub script: String,
    /// 运行生成脚本时使用的工作目录。
    pub cwd: String,
    /// 生成进程应使用的完整环境。
    pub env: Vec<(OsString, OsString)>,
}

type CommandRunner =
    Box<dyn Fn(SnapshotCommandRequest) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

/// 会话级快照提供者，串行化首次生成和缺失后的重建。
pub struct ShellSnapshot {
    dir: PathBuf,
    timeout_ms: u64,
    state: tokio::sync::Mutex<SnapshotState>,
    runner: CommandRunner,
    created_once: AtomicBool,
}

enum SnapshotState {
    Uninitialized,
    Ready(SnapshotFile),
    Unavailable,
}

/// 为下一条命令准备快照的结果。
pub struct SnapshotPrepareOutcome {
    /// 可用于命令前置加载的快照文件。
    pub path: Option<PathBuf>,
    /// 快照不可用时请求以登录模式运行命令。
    pub fallback_login: bool,
    /// 应写入工具执行详情的诊断消息。
    pub diagnostics: Vec<String>,
}

impl ShellSnapshot {
    /// 按会话设置创建提供者。禁用时返回 `None`。
    pub fn from_settings(settings: &ShellSnapshotSettings) -> Option<Self> {
        settings.enabled.then(|| Self {
            dir: settings.dir.clone(),
            timeout_ms: settings.timeout_ms,
            state: tokio::sync::Mutex::new(SnapshotState::Uninitialized),
            runner: Box::new(default_command_runner),
            created_once: AtomicBool::new(false),
        })
    }

    /// 注入快照生成器，用于验证超时、失败和缓存行为。
    #[doc(hidden)]
    pub fn with_command_runner<F>(mut self, runner: F) -> Self
    where
        F: Fn(SnapshotCommandRequest) -> BoxFuture<'static, Result<(), String>>
            + Send
            + Sync
            + 'static,
    {
        self.runner = Box::new(runner);
        self
    }

    /// 获取或生成快照。调用方传入 Bash 参数、工作目录和环境，`path` 和 `script` 可留空。
    pub async fn prepare(
        &self,
        login: bool,
        request: SnapshotCommandRequest,
    ) -> SnapshotPrepareOutcome {
        if bash_home(&request.env).is_some_and(|home| !home.is_absolute()) {
            return SnapshotPrepareOutcome {
                path: None,
                fallback_login: false,
                diagnostics: vec!["shell snapshot disabled because HOME is not absolute".into()],
            };
        }
        let mut state = self.state.lock().await;
        let mut diagnostics = Vec::new();
        match &*state {
            SnapshotState::Ready(file) if snapshot_exists(&file.path).await => {
                return SnapshotPrepareOutcome {
                    path: Some(file.path.clone()),
                    fallback_login: false,
                    diagnostics,
                };
            }
            SnapshotState::Ready(_) => {
                // 等重建结束再替换状态。取消时保留缺失记录，由下一条命令继续重建。
                diagnostics.push(SNAPSHOT_MISSING.to_owned());
            }
            SnapshotState::Unavailable => {
                return SnapshotPrepareOutcome {
                    path: None,
                    fallback_login: true,
                    diagnostics,
                };
            }
            SnapshotState::Uninitialized => {}
        }

        match self.generate(request).await {
            Ok(file) => {
                let path = file.path.clone();
                *state = SnapshotState::Ready(file);
                SnapshotPrepareOutcome {
                    path: Some(path),
                    fallback_login: false,
                    diagnostics,
                }
            }
            Err(failure) => {
                *state = SnapshotState::Unavailable;
                match failure {
                    SnapshotFailure::Timeout => {
                        diagnostics = vec![format!(
                            "shell snapshot creation timed out after {}ms",
                            self.timeout_ms
                        )];
                    }
                    SnapshotFailure::Failed if !login && diagnostics.is_empty() => {
                        diagnostics.push(SNAPSHOT_UNAVAILABLE.to_owned());
                    }
                    SnapshotFailure::Failed => {}
                }
                SnapshotPrepareOutcome {
                    path: None,
                    fallback_login: true,
                    diagnostics,
                }
            }
        }
    }

    async fn generate(
        &self,
        mut request: SnapshotCommandRequest,
    ) -> Result<SnapshotFile, SnapshotFailure> {
        let dir = std::path::absolute(&self.dir)?;
        create_snapshot_directory(&dir).await?;
        let mut file = SnapshotFile::reserve(&dir, !self.created_once.swap(true, Ordering::SeqCst));
        request.path.clone_from(&file.path);
        let path = request.path.to_str().ok_or(SnapshotFailure::Failed)?;
        let bashrc = bashrc_path(&request).await;
        scrub_process_env(&mut request.env, true, false);
        request.script = generation_script(path, bashrc.as_deref());
        request.args.push(request.script.clone());

        let timeout = Duration::from_millis(self.timeout_ms);
        tokio::time::timeout(timeout, (self.runner)(request))
            .await
            .map_err(|_| SnapshotFailure::Timeout)?
            .map_err(|_| SnapshotFailure::Failed)?;
        if !snapshot_exists(&file.path).await {
            return Err(SnapshotFailure::Failed);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            tokio::fs::set_permissions(&file.path, std::fs::Permissions::from_mode(0o600)).await?;
        }
        file.complete = true;
        Ok(file)
    }
}

enum SnapshotFailure {
    Timeout,
    Failed,
}

impl From<std::io::Error> for SnapshotFailure {
    fn from(_: std::io::Error) -> Self {
        Self::Failed
    }
}

async fn create_snapshot_directory(dir: &Path) -> std::io::Result<()> {
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).await?;
    }
    Ok(())
}

async fn snapshot_exists(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_file())
}

// 保留已完成的文件供后续命令使用。生成取消、超时或失败时，释放路径并清除半成品。
struct SnapshotFile {
    path: PathBuf,
    complete: bool,
}

impl SnapshotFile {
    fn reserve(dir: &Path, clean_old_files: bool) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let pid = std::process::id();
        let seq = FILE_SEQUENCE.fetch_add(1, Ordering::SeqCst);
        let name = format!("{FILE_PREFIX}{timestamp}-{pid}-{seq}{FILE_SUFFIX}");
        if clean_old_files && let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| is_stale_snapshot(name, timestamp))
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        Self {
            path: dir.join(name),
            complete: false,
        }
    }
}

fn is_stale_snapshot(name: &str, now_ms: u128) -> bool {
    let Some(stem) = name
        .strip_prefix(FILE_PREFIX)
        .and_then(|name| name.strip_suffix(FILE_SUFFIX))
    else {
        return false;
    };
    let mut fields = stem.split('-');
    let (Some(created), Some(pid), Some(sequence), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    // PID 存活时保留文件，即使会话持续时间已经超过清理宽限期。
    created
        .parse::<u128>()
        .is_ok_and(|created| now_ms.saturating_sub(created) > CLEANUP_GRACE.as_millis())
        && sequence.parse::<u64>().is_ok()
        && pid.parse::<u32>().is_ok_and(|pid| {
            (1..=i32::MAX as u32).contains(&pid) && !kiana_core::process::pid_exists(pid)
        })
}

impl Drop for SnapshotFile {
    fn drop(&mut self) {
        if !self.complete {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

async fn bashrc_path(request: &SnapshotCommandRequest) -> Option<String> {
    let home = bash_home(&request.env)?;
    if !home.is_absolute() {
        return None;
    }
    let bashrc = home.join(".bashrc");
    if tokio::fs::metadata(&bashrc)
        .await
        .is_ok_and(|metadata| metadata.is_file())
    {
        bashrc.into_os_string().into_string().ok()
    } else {
        None
    }
}

fn generation_script(path: &str, bashrc: Option<&str>) -> String {
    // 保留登录配置已有的 nounset 状态，避免把生成器临时设置的选项写进恢复脚本。
    let mut script = String::from(
        r#"kiana_snapshot_shell_options=$-
set -u
[[ -n ${BASH_VERSION-} ]] || exit 1
if [[ $kiana_snapshot_shell_options != *u* ]]; then set +u; fi
unset kiana_snapshot_shell_options
kiana_snapshot_initial_path=${PATH-}
"#,
    );
    if let Some(bashrc) = bashrc {
        script.push_str(&format!(
            "\\builtin source {} < /dev/null || true\n",
            shell_quote(bashrc),
        ));
    }
    script.push_str(
        r#"\builtin umask 077
{
    \builtin printf '%s\n' '# Kiana shell snapshot' '# version=1' '# Generated by kiana; sourced before each bash command.'
"#,
    );
    // 只恢复初始化修改过的 PATH，不重放 bashrc 或其中的其他环境变量。
    script.push_str(
        r#"    if [[ ${PATH-} != "$kiana_snapshot_initial_path" ]]; then
        \builtin printf 'export PATH=%q\n' "${PATH-}"
    fi
    \builtin printf '%s\n' '# Unset all aliases to avoid conflicts with functions' 'unalias -a 2>/dev/null || true'
    \builtin printf '%s\n' '# Shell options captured via: shopt -p / set -o'
    \builtin shopt -p || \builtin true
    while IFS=$' \t' \builtin read -r option status; do
        if [[ $status == on ]]; then \builtin printf 'set -o %s\n' "$option"; fi
    done < <(\builtin set -o)
    \builtin printf '%s\n' 'shopt -s expand_aliases' '# Functions captured via: declare -f'
    while IFS=' ' \builtin read -r declaration flags name; do
        if [[ $name != _[^_]* ]]; then \builtin declare -f -- "$name"; fi
    done < <(\builtin declare -F)
    \builtin printf '%s\n' '# Aliases captured via: alias --'
    while IFS= \builtin read -r name; do
        definition=$(\builtin alias -- "$name")
        \builtin printf 'alias -- %s\n' "${definition#alias }"
    done < <(\builtin compgen -a)
"#,
    );
    script.push_str("} >| ");
    script.push_str(&shell_quote(path));
    script.push('\n');
    script
}

/// 以实际的 Bash 进程生成快照，标准输入、输出和错误流均关闭。
#[doc(hidden)]
pub fn default_command_runner(
    request: SnapshotCommandRequest,
) -> BoxFuture<'static, Result<(), String>> {
    Box::pin(async move {
        let child = spawn_process(
            &request.shell,
            &request.args,
            &SpawnOptions {
                cwd: Some(request.cwd.into()),
                stdin: StdioMode::Ignore,
                stdout: StdioMode::Ignore,
                stderr: StdioMode::Ignore,
                detached: !cfg!(windows),
                windows_hide: true,
                env: Some(request.env),
            },
        )
        .map_err(|error| error.to_string())?;
        let mut cleanup = ChildCleanupGuard::new(RunningChild::Direct(child));
        let status = cleanup
            .child_mut()
            .wait()
            .await
            .map_err(|error| error.to_string())?;
        cleanup.disarm();
        if !status.success() {
            return Err(format!("snapshot command exited with {status}"));
        }
        Ok(())
    })
}
