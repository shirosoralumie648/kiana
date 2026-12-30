use super::*;

/// 字符串命令怎么交给 shell：`Argv` 把脚本作为 `-c` 的参数；`Stdin` 用 `-s` 并把脚本
/// 写进子进程 stdin（旧版 WSL 的 `System32\bash.exe`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::remote::env::node) enum CommandTransport {
    Argv,
    Stdin,
}

/// shell 的可执行路径、固定参数（`-c` 或 `-s`）与脚本传输方式。
#[derive(Debug, Clone)]
pub(in crate::remote::env::node) struct ShellConfig {
    pub(in crate::remote::env::node) shell: String,
    pub(in crate::remote::env::node) args: Vec<String>,
    pub(in crate::remote::env::node) transport: CommandTransport,
}

/// `/^[a-z]:[\\/]/i`：判断字符串是否以 `C:\` / `D:/` 这样的盘符前缀开头。
///
/// 这里用于非空 `SystemRoot` 的合法性检查：`is_legacy_wsl_bash_path_with` 先用
/// `filter(|value| !value.is_empty())` 滤掉空串，只有非空值才走到这里；非空且不是盘符
/// 前缀时直接返回 `false`（与 spec §2.23 记录的 TS 行为一致），不会退回
/// `legacy_wsl_fallback` 的正则匹配。空串按未设置处理，仍走 `legacy_wsl_fallback`。
fn is_windows_drive_root(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// `isLegacyWslBashPath(path)`（`SystemRoot` 由调用方给出，便于单测）。
///
/// `SystemRoot` 为空串时按 TS 的 `process.env.SystemRoot` 假值处理：走常规路径的回退匹配。
pub(in crate::remote::env::node) fn is_legacy_wsl_bash_path_with(
    path: &str,
    system_root: Option<&str>,
) -> bool {
    let normalized = win32::normalize(path).to_lowercase();
    if let Some(system_root) = system_root.filter(|value| !value.is_empty()) {
        if !is_windows_drive_root(system_root) {
            return false;
        }
        return ["System32", "Sysnative"].iter().any(|directory| {
            let candidate = win32::join(&[system_root, directory, "bash.exe"]).to_lowercase();
            normalized == candidate
        });
    }
    legacy_wsl_fallback(&normalized)
}

/// `/^[a-z]:\\windows\\(?:system32|sysnative)\\bash\.exe$/`。
fn legacy_wsl_fallback(normalized: &str) -> bool {
    let bytes = normalized.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return false;
    }
    let Some(rest) = normalized.get(2..) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix('\\') else {
        return false;
    };
    // `^[a-z]:\\windows\\(?:system32|sysnative)\\bash\.exe$`
    let Some(rest) = rest.strip_prefix("windows\\") else {
        return false;
    };
    for directory in ["system32", "sysnative"] {
        if let Some(tail) = rest.strip_prefix(directory)
            && let Some(tail) = tail.strip_prefix('\\')
            && tail == "bash.exe"
        {
            return true;
        }
    }
    false
}

fn is_legacy_wsl_bash_path(path: &str) -> bool {
    let system_root = std::env::var("SystemRoot").ok();
    is_legacy_wsl_bash_path_with(path, system_root.as_deref())
}

/// `getBashShellConfig(shell)`：判定传输方式并给出固定参数。
///
/// 只有 `is_legacy_wsl_bash_path` 命中的旧版 WSL bash 用 `-s` + stdin；其他路径一律
/// `-c`，脚本在 `exec` 里追加为最后一个参数。
pub(in crate::remote::env::node) fn get_bash_shell_config(shell: &str) -> ShellConfig {
    if is_legacy_wsl_bash_path(shell) {
        ShellConfig {
            shell: shell.to_owned(),
            args: vec!["-s".to_owned()],
            transport: CommandTransport::Stdin,
        }
    } else {
        ShellConfig {
            shell: shell.to_owned(),
            args: vec!["-c".to_owned()],
            transport: CommandTransport::Argv,
        }
    }
}

/// `runCommand(program, args, timeoutMs)`：stdout 文本与退出码；超时/启动失败时退出码为 `None`。
///
/// 只用于探测 shell 路径：stderr 丢弃，stdout 用 `from_utf8_lossy` 解码；超时后
/// `command.output()` 的 future 被丢弃，`kill_on_drop(true)` 随之杀掉这个子进程。
#[expect(
    clippy::disallowed_methods,
    reason = "node shell 配置命令需保留 program、参数与超时语义"
)]
async fn run_command(program: &str, args: &[&str], timeout_ms: u64) -> (String, Option<i32>) {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // TS 在超时时 killProcessTree(child.pid)；单进程等价于 drop 即杀。
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // TS: `windowsHide: true`。
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = tokio::time::timeout(Duration::from_millis(timeout_ms), command.output()).await;
    match output {
        Ok(Ok(output)) => (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            output.status.code(),
        ),
        Ok(Err(_)) => (String::new(), None),
        Err(_) => (String::new(), None),
    }
}

/// `findBashOnPath()`：`where bash.exe`（Windows）或 `which bash`（其他平台）。
///
/// 5 秒超时；命令失败或 stdout 为空返回 `None`；否则取 stdout 第一行、去掉行尾 `\r`，
/// 再用 `path_exists` 复核该路径确实存在。
async fn find_bash_on_path() -> Option<String> {
    let (stdout, status) = if cfg!(windows) {
        run_command("where", &["bash.exe"], 5000).await
    } else {
        run_command("which", &["bash"], 5000).await
    };
    if status != Some(0) || stdout.is_empty() {
        return None;
    }
    let trimmed = stdout.trim();
    let first = trimmed
        .split('\n')
        .next()
        .unwrap_or("")
        .trim_end_matches('\r');
    if !first.is_empty() && path_exists(first).await {
        Some(first.to_owned())
    } else {
        None
    }
}

/// `getShellConfig(customShellPath)`：决定字符串命令用哪个 shell。
///
/// 探测顺序固定：
/// - 显式路径：存在 → 用该路径；不存在 → `shell_unavailable`，**不再**回退
///   （空串按未配置处理，见下方注释）。
/// - Windows：`%ProgramFiles%\Git\bin\bash.exe` → `%ProgramFiles(x86)%\Git\bin\bash.exe`
///   → `where bash.exe` 的第一行；全部失败返回 `shell_unavailable`，消息里列出尝试过的
///   Git Bash 候选路径。
/// - 其他平台：`/bin/bash` → `which bash` 的第一行 → 直接使用 `sh`（成功返回，不是错误）。
///
/// 无论路径来自显式配置还是探测，最终都交给 `get_bash_shell_config`，由
/// `is_legacy_wsl_bash_path` 决定用 `-c` 还是 `-s`。
pub(super) async fn get_shell_config(
    custom_shell_path: Option<&str>,
) -> Result<ShellConfig, ExecutionError> {
    // TS 的 `if (customShellPath)` 把空串当作未配置；否则 `shellPath: ""` 会把所有
    // 字符串命令变成 `Custom shell path not found: `。
    let custom_shell_path = custom_shell_path.filter(|path| !path.is_empty());
    if let Some(custom_shell_path) = custom_shell_path {
        if path_exists(custom_shell_path).await {
            return Ok(get_bash_shell_config(custom_shell_path));
        }
        return Err(ExecutionError::new(
            ExecutionErrorCode::ShellUnavailable,
            format!("Custom shell path not found: {custom_shell_path}"),
        ));
    }
    if cfg!(windows) {
        let mut candidates: Vec<String> = Vec::new();
        if let Ok(program_files) = std::env::var("ProgramFiles") {
            candidates.push(format!("{program_files}\\Git\\bin\\bash.exe"));
        }
        if let Ok(program_files_x86) = std::env::var("ProgramFiles(x86)") {
            candidates.push(format!("{program_files_x86}\\Git\\bin\\bash.exe"));
        }
        for candidate in &candidates {
            if path_exists(candidate).await {
                return Ok(get_bash_shell_config(candidate));
            }
        }
        if let Some(bash_on_path) = find_bash_on_path().await {
            return Ok(get_bash_shell_config(&bash_on_path));
        }
        let searched = candidates
            .iter()
            .map(|path| format!("  {path}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(ExecutionError::new(
            ExecutionErrorCode::ShellUnavailable,
            format!(
                "No bash shell found. Options:\n  1. Install Git for Windows: https://git-scm.com/download/win\n  2. Add your bash to PATH (Cygwin, MSYS2, etc.)\n  3. Configure an explicit shellPath\n\nSearched Git Bash in:\n{searched}"
            ),
        ));
    }
    if path_exists("/bin/bash").await {
        return Ok(get_bash_shell_config("/bin/bash"));
    }
    if let Some(bash_on_path) = find_bash_on_path().await {
        return Ok(get_bash_shell_config(&bash_on_path));
    }
    Ok(ShellConfig {
        shell: "sh".to_owned(),
        args: vec!["-c".to_owned()],
        transport: CommandTransport::Argv,
    })
}

/// `getShellEnv(baseEnv, extraEnv, inheritEnv)`：算出传给子进程的完整环境。
///
/// 优先级从低到高是 `process.env` < `baseEnv`（构造时的 `shellEnv`）< `extraEnv`
/// （每次 `exec` 的 `options.env`）；同名键后者覆盖前者。
///
/// 关键边界：`inheritEnv === false` 时整段 `process.env` 与 `baseEnv` **都不参与**，
/// 结果只含 `extraEnv`。也就是说关闭继承会连带丢弃构造时配置的 `shellEnv`，这是 TS
/// 的行为，不是遗漏。
pub(super) fn get_shell_env(
    base_env: Option<&IndexMap<String, String>>,
    extra_env: Option<&IndexMap<String, String>>,
    inherit_env: Option<bool>,
) -> IndexMap<String, String> {
    let mut environment: IndexMap<String, String> = IndexMap::new();
    if inherit_env != Some(false) {
        for (key, value) in std::env::vars_os() {
            environment.insert(
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            );
        }
        if let Some(base_env) = base_env {
            for (key, value) in base_env {
                environment.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some(extra_env) = extra_env {
        for (key, value) in extra_env {
            environment.insert(key.clone(), value.clone());
        }
    }
    environment
}

/// `killProcessTree(pid)`：尽力终止一条命令的整棵进程树。
///
/// `pid` 为 `None`（`Child::id()` 取不到 id，例如进程已被回收）时什么也不做，因此
/// 调用点可以在任何阶段无条件调用。Unix 先对进程组 `-pid` 发 `SIGKILL`，失败再回退为只杀 `pid`；
/// Windows 把 `taskkill /F /T /PID` 启动为独立进程、不等待结果。两种实现都是
/// “发信号/启动命令后立即返回”，不会等待目标真正退出。
#[cfg_attr(
    windows,
    expect(
        clippy::disallowed_methods,
        reason = "非 Unix 平台用 taskkill 结束进程树，需保留参数与忽略失败语义"
    )
)]
pub(in crate::remote::env::node) fn kill_process_tree(pid: Option<u32>) {
    let Some(pid) = pid
        .and_then(|pid| i32::try_from(pid).ok())
        .filter(|pid| *pid > 1)
    else {
        return;
    };
    #[cfg(unix)]
    {
        // 子进程在 POSIX 上以 `detached: true` 启动，即自己是进程组的组长。
        // SAFETY: kill accepts integer arguments, and the negative PID selects the group.
        let result = unsafe { libc::kill(-pid, libc::SIGKILL) };
        if result != 0 {
            // SAFETY: kill accepts integer arguments, and the positive PID selects the child.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
        let executable = win32::join(&[&system_root, "System32", "taskkill.exe"]);
        let mut command = std::process::Command::new(executable);
        command
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // TS: `detached: true, windowsHide: true`（libuv 同时设置 DETACHED_PROCESS、
        // CREATE_NEW_PROCESS_GROUP 与 CREATE_NO_WINDOW）。
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        let _ = command.spawn();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}
