use crate::errors::{Failure, diagnostic_value};
use crate::sys::{ShellConfig, path_exists};
use serde_json::{Map, Value, json};
use std::path::Path;

/// libuv's `search_path` for an argv command: a name with a directory is tried as given, otherwise the working
/// directory and then each `PATH` entry; a name without an extension also tries `.com` and `.exe`. Node refuses
/// batch files without a shell.
///
/// 具体规则：
/// - `program` 含 `\`、`/` 或 `:` 时视为路径，用 `cwd.join(program)` 得到候选（`join` 遇到
///   绝对路径会直接替换 `cwd`）；
/// - 否则先查 `cwd`，再按 `PATH` 的每个目录查找（`PATH` 优先取请求 `env` 里大小写不敏感的
///   同名项，否则用守护进程自己的 `PATH`）；
/// - 每个候选目录生成“原路径（仅当已有扩展名）+ 原路径`.com` + 原路径`.exe`”，因此无扩展名
///   的 `foo` 实际匹配 `foo.com`/`foo.exe`；
/// - 找到 `.bat`/`.cmd` 时拒绝：Windows 不能不经 shell 直接执行批处理，错误是
///   `spawn_error` + 文本 `spawn {program} EINVAL`（注意不是错误码 `EINVAL`）；
/// - 找不到报 `spawn_error` + `spawn {program} ENOENT`。
pub fn resolve_program(
    program: &str,
    cwd: &str,
    env: &Map<String, Value>,
) -> Result<String, Failure> {
    let not_found = || {
        Failure::new(
            "spawn_error",
            format!("spawn {} ENOENT", diagnostic_value(program)),
        )
    };
    let has_extension = Path::new(program).extension().is_some();
    let candidates = |base: &Path| -> Vec<std::path::PathBuf> {
        let mut names = Vec::new();
        // 只有本来带扩展名才按原样尝试；无扩展名时按 libuv 的规则只补 .com/.exe。
        if has_extension {
            names.push(base.to_path_buf());
        }
        for extension in ["com", "exe"] {
            let mut name = base.as_os_str().to_owned();
            name.push(".");
            name.push(extension);
            names.push(name.into());
        }
        names
    };
    let found = if program.contains(['\\', '/', ':']) {
        candidates(&Path::new(cwd).join(program))
            .into_iter()
            .find(|path| path.is_file())
    } else {
        let path_variable = env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            .and_then(|(_, value)| value.as_str().map(str::to_string))
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        std::iter::once(std::path::PathBuf::from(cwd))
            .chain(std::env::split_paths(&path_variable))
            .flat_map(|directory| candidates(&directory.join(program)))
            .find(|path| path.is_file())
    };
    let found = found.ok_or_else(not_found)?;
    let lower = found.to_string_lossy().to_lowercase();
    if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        return Err(Failure::new(
            "spawn_error",
            format!("spawn {} EINVAL", diagnostic_value(program)),
        ));
    }
    Ok(found.to_string_lossy().into_owned())
}

/// Node's `isLegacyWslBashPath`: `^[a-z]:\\windows\\(system32|sysnative)\\bash\.exe$`, case-insensitive.
///
/// 旧版 WSL 的 `bash.exe` 用 `-s` 并从 stdin 读脚本，而不是把命令作为 `-c` 的参数，
/// 因此需要在解析 shell 时单独识别。先把 `/` 统一成 `\` 再转小写，然后要求“盘符 +
/// `\windows\system32\bash.exe`”或“盘符 + `\windows\sysnative\bash.exe`”的精确形状。
fn is_legacy_wsl_bash(path: &str) -> bool {
    let normalized = path.replace('/', "\\").to_lowercase();
    let mut characters = normalized.chars();
    characters
        .next()
        .is_some_and(|drive| drive.is_ascii_lowercase())
        && matches!(
            characters.as_str(),
            ":\\windows\\system32\\bash.exe" | ":\\windows\\sysnative\\bash.exe"
        )
}

/// 根据 `program` 是否旧版 WSL `bash.exe` 生成 `ShellConfig`：旧版用 `-s` + stdin，
/// 其他 bash 用 `-c` + 命令行参数。
fn bash_config(program: &str) -> ShellConfig {
    if is_legacy_wsl_bash(program) {
        ShellConfig {
            program: program.into(),
            args: vec!["-s".into()],
            command_on_stdin: true,
        }
    } else {
        ShellConfig {
            program: program.into(),
            args: vec!["-c".into()],
            command_on_stdin: false,
        }
    }
}

fn find_bash() -> Option<String> {
    let search = std::env::var_os("PATH").unwrap_or_default();
    std::env::current_dir()
        .into_iter()
        .chain(std::env::split_paths(&search))
        .map(|directory| directory.join("bash.exe"))
        .find(|path| path.is_file())
        .and_then(|path| std::path::absolute(path).ok())
        .and_then(|path| path.into_os_string().into_string().ok())
}

/// Node's shell resolution on Windows: a configured shell, Git Bash, `bash.exe` on `PATH`, or an error.
///
/// 顺序：显式 `shellPath`（存在则按 `bash_config` 判断是否旧版 WSL）→ `%ProgramFiles%` 与
/// `%ProgramFiles(x86)%` 下的 `Git\bin\bash.exe` → 当前目录及 `PATH` 下的 `bash.exe` → 失败。
/// 失败消息里会列出搜索过的 Git Bash 路径与安装建议（消息只作诊断，客户端只看
/// `shell_unavailable`）。argv 命令不经过这里：`exec.rs` 对 argv 直接调用 `resolve_program`。
pub fn shell_config(shell_path: Option<&str>) -> Result<ShellConfig, Failure> {
    if let Some(configured) = shell_path {
        if path_exists(configured) {
            return Ok(bash_config(configured));
        }
        return Err(Failure::new(
            "shell_unavailable",
            format!(
                "Custom shell path not found: {}. Verify the path on the remote host or omit shellPath to auto-detect bash.",
                diagnostic_value(configured)
            ),
        ));
    }
    let mut candidates = Vec::new();
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(directory) = std::env::var(variable) {
            candidates.push(format!("{directory}\\Git\\bin\\bash.exe"));
        }
    }
    if let Some(found) = candidates.iter().find(|candidate| path_exists(candidate)) {
        return Ok(bash_config(found));
    }
    if let Some(found) = find_bash() {
        return Ok(bash_config(&found));
    }
    let searched: String = candidates
        .iter()
        .map(|candidate| format!("  {candidate}\n"))
        .collect();
    Err(Failure::new(
        "shell_unavailable",
        format!(
            "No bash shell found. Options:\n  1. Install Git for Windows: https://git-scm.com/download/win\n  2. Add your bash to PATH (Cygwin, MSYS2, etc.)\n  3. Configure an explicit shellPath\n\nSearched Git Bash in:\n{}",
            searched.trim_end()
        ),
    ))
}

/// Shell used for plain string execution, reported without running user startup scripts.
pub fn default_shell() -> Value {
    shell_config(None).map_or(Value::Null, |config| {
        let name = Path::new(&config.program)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        json!({ "name": name, "path": config.program })
    })
}

/// An available login shell declared by the remote user's environment.
pub fn login_shell() -> Option<String> {
    let shell = std::env::var("SHELL").ok()?;
    let path = Path::new(&shell);
    (path.is_absolute() && path.is_file()).then_some(shell)
}

pub fn login_shell_config(shell_path: Option<&str>) -> Result<ShellConfig, Failure> {
    let detected = login_shell();
    login_bash_config(shell_path.or(detected.as_deref()))
}

pub fn login_bash_config(shell_path: Option<&str>) -> Result<ShellConfig, Failure> {
    let mut config = shell_config(shell_path)?;
    if config.command_on_stdin {
        return Err(Failure::new(
            "shell_unavailable",
            "Login shell execution needs Git Bash or a compatible shell on Windows. Configure shellPath to select it.",
        ));
    }
    config.args = vec!["-lc".into()];
    Ok(config)
}

/// libuv's `quote_cmd_arg`: how one argument is written into the command line the child splits again.
///
/// 为什么需要它：Windows 进程只收到一整条命令行字符串，子进程的 C 运行时会再按 MSVC 规则
/// 拆分；`Command::raw_arg` 原样写入、不会代为加引号，所以这里逐字复刻 libuv 的转义算法。
/// 规则：空串变成 `""`；不含空格/制表符/双引号时原样；含空格但不含双引号与反斜杠时整体
/// 加引号；其余情况反向扫描，把引号前的反斜杠加倍、把引号写成 `\"`，最后整体加引号。
pub fn quote_argument(argument: &str) -> String {
    if argument.is_empty() {
        return "\"\"".into();
    }
    if !argument.contains([' ', '\t', '"']) {
        return argument.into();
    }
    if !argument.contains(['"', '\\']) {
        return format!("\"{argument}\"");
    }
    // Walk backwards: backslashes before a quote (or the closing quote) are doubled, and quotes are escaped.
    let mut reversed = Vec::new();
    let mut quote_hit = true;
    for character in argument.chars().rev() {
        reversed.push(character);
        if quote_hit && character == '\\' {
            reversed.push('\\');
        } else if character == '"' {
            quote_hit = true;
            reversed.push('\\');
        } else {
            quote_hit = false;
        }
    }
    let mut quoted = String::from("\"");
    quoted.extend(reversed.into_iter().rev());
    quoted.push('"');
    quoted
}
