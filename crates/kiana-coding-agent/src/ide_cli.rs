//! `kiana ide install jetbrains` / `kiana ide uninstall jetbrains`：维护 JetBrains IDE 的 ACP 入口。
//!
//! 配置文件默认在 `~/.jetbrains/acp.json`（Windows 为 `%USERPROFILE%\.jetbrains\acp.json`），
//! 顶层 `agent_servers` 里放各 ACP 代理的启动命令。这里只增删名为 `Kiana` 的条目，
//! 其余内容（`default_mcp_settings`、别的 `agent_servers`、未知键）原样保留。

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use serde_json::{Map, Value, json};

use crate::cli::setup::Output;

const USAGE: &str = "\
Usage: kiana ide install jetbrains [--config <path>] [--command <path>] [--dry-run] [--yes]
       kiana ide uninstall jetbrains [--config <path>] [--dry-run] [--yes]

  --config <path>    ACP 配置文件路径（默认 ~/.jetbrains/acp.json）
  --command <path>   kiana 可执行文件路径（默认当前可执行文件）
  --dry-run          只打印将要做的修改，不写文件
  --yes              不询问确认，直接写入
  --help             显示这段帮助";

const ENTRY_NAME: &str = "Kiana";

#[derive(Default)]
struct InstallOptions {
    config: Option<PathBuf>,
    command: Option<PathBuf>,
    dry_run: bool,
    yes: bool,
}

#[derive(Default)]
struct UninstallOptions {
    config: Option<PathBuf>,
    dry_run: bool,
    yes: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    New,
    Update,
    Unchanged,
}

impl Change {
    fn label(self) -> &'static str {
        match self {
            Self::New => "新增",
            Self::Update => "更新",
            Self::Unchanged => "已配置",
        }
    }
}

enum UninstallPlan {
    MissingFile,
    NoEntry,
    Remove(Value),
}

/// `kiana ide ...` 的入口：从 stdin 的 TTY 状态与读行确认构造真实 IO。
pub fn run(args: &[String], output: &Output) -> i32 {
    let stdin_is_terminal = std::io::stdin().is_terminal();
    let mut confirm = || -> Option<bool> {
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(matches!(
                line.trim().to_ascii_lowercase().as_str(),
                "y" | "yes" | "是"
            )),
        }
    };
    run_with(args, output, stdin_is_terminal, &mut confirm)
}

fn run_with(
    args: &[String],
    output: &Output,
    stdin_is_terminal: bool,
    confirm: &mut dyn FnMut() -> Option<bool>,
) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        output.write_line_stdout(USAGE);
        return 0;
    }
    let Some(action) = args.first().map(String::as_str) else {
        output.write_line_stderr(USAGE);
        return 1;
    };
    let result = match action {
        "install" => run_install(&args[1..], output, stdin_is_terminal, confirm),
        "uninstall" => run_uninstall(&args[1..], output, stdin_is_terminal, confirm),
        other => Err(format!("未知的 ide 子命令：{other}\n{USAGE}")),
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            output.write_line_stderr(&format!("kiana ide: {message}"));
            1
        }
    }
}

fn parse_install(args: &[String]) -> Result<InstallOptions, String> {
    require_jetbrains(args)?;
    let mut options = InstallOptions::default();
    let mut index = 1;
    while index < args.len() {
        let arg = args[index].as_str();
        if let Some(value) = arg.strip_prefix("--config=") {
            if value.is_empty() {
                return Err(format!("--config 缺少参数\n{USAGE}"));
            }
            options.config = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--command=") {
            if value.is_empty() {
                return Err(format!("--command 缺少参数\n{USAGE}"));
            }
            options.command = Some(PathBuf::from(value));
        } else {
            match arg {
                "--config" => {
                    options.config = Some(PathBuf::from(next_value(args, &mut index, "--config")?))
                }
                "--command" => {
                    options.command =
                        Some(PathBuf::from(next_value(args, &mut index, "--command")?))
                }
                "--dry-run" => options.dry_run = true,
                "--yes" => options.yes = true,
                other => return Err(format!("未知参数：{other}\n{USAGE}")),
            }
        }
        index += 1;
    }
    Ok(options)
}

fn parse_uninstall(args: &[String]) -> Result<UninstallOptions, String> {
    require_jetbrains(args)?;
    let mut options = UninstallOptions::default();
    let mut index = 1;
    while index < args.len() {
        let arg = args[index].as_str();
        if let Some(value) = arg.strip_prefix("--config=") {
            if value.is_empty() {
                return Err(format!("--config 缺少参数\n{USAGE}"));
            }
            options.config = Some(PathBuf::from(value));
        } else {
            match arg {
                "--config" => {
                    options.config = Some(PathBuf::from(next_value(args, &mut index, "--config")?))
                }
                "--dry-run" => options.dry_run = true,
                "--yes" => options.yes = true,
                other => return Err(format!("未知参数：{other}\n{USAGE}")),
            }
        }
        index += 1;
    }
    Ok(options)
}

fn require_jetbrains(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("jetbrains") => Ok(()),
        Some(other) => Err(format!("未知的 IDE：{other}\n{USAGE}")),
        None => Err(format!("缺少 IDE 名称\n{USAGE}")),
    }
}

fn next_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or_else(|| format!("{flag} 缺少参数\n{USAGE}"))
}

fn run_install(
    args: &[String],
    output: &Output,
    stdin_is_terminal: bool,
    confirm: &mut dyn FnMut() -> Option<bool>,
) -> Result<i32, String> {
    let options = parse_install(args)?;
    let path = config_path(options.config)?;
    let command = match options.command {
        Some(command) => absolute_path(&command)?,
        None => std::env::current_exe()
            .map_err(|error| format!("无法取得当前可执行文件路径：{error}"))?,
    };
    let entry = json!({
        "command": command.to_string_lossy(),
        "args": ["--acp"],
        "env": {},
    });
    let document = read_document(&path)?;
    let (change, updated) = plan_install(&path, document.as_ref(), &entry)?;

    output.write_line_stdout(&format!("配置文件：{}", path.display()));
    output.write_line_stdout(&format!("状态：{}", change.label()));
    output.write_line_stdout(&kiana_json::stringify_pretty(&entry, 2));

    if change == Change::Unchanged {
        output.write_line_stdout("Kiana 条目已配置，无需修改。");
        return Ok(0);
    }
    if options.dry_run {
        output.write_line_stdout("--dry-run：未写入。");
        return Ok(0);
    }
    if !options.yes {
        if !stdin_is_terminal {
            return Err("非交互环境请加 --yes 确认写入。".to_string());
        }
        output.write_stdout("确认写入？[y/N] ");
        if confirm() != Some(true) {
            output.write_line_stdout("已取消。");
            return Ok(1);
        }
    }
    write_document(&path, &updated)?;
    output.write_line_stdout(&format!("已写入 {}", path.display()));
    Ok(0)
}

fn run_uninstall(
    args: &[String],
    output: &Output,
    stdin_is_terminal: bool,
    confirm: &mut dyn FnMut() -> Option<bool>,
) -> Result<i32, String> {
    let options = parse_uninstall(args)?;
    let path = config_path(options.config)?;
    let document = read_document(&path)?;

    output.write_line_stdout(&format!("配置文件：{}", path.display()));
    let updated = match plan_uninstall(&path, document.as_ref())? {
        UninstallPlan::MissingFile => {
            output.write_line_stdout("状态：无变化");
            output.write_line_stdout("配置文件不存在，无需移除。");
            return Ok(0);
        }
        UninstallPlan::NoEntry => {
            output.write_line_stdout("状态：无变化");
            output.write_line_stdout("没有 Kiana 条目，无需移除。");
            return Ok(0);
        }
        UninstallPlan::Remove(updated) => updated,
    };
    output.write_line_stdout("状态：移除");

    if options.dry_run {
        output.write_line_stdout("--dry-run：未写入。");
        return Ok(0);
    }
    if !options.yes {
        if !stdin_is_terminal {
            return Err("非交互环境请加 --yes 确认移除。".to_string());
        }
        output.write_stdout("确认移除？[y/N] ");
        if confirm() != Some(true) {
            output.write_line_stdout("已取消。");
            return Ok(1);
        }
    }
    write_document(&path, &updated)?;
    output.write_line_stdout(&format!("已写入 {}", path.display()));
    Ok(0)
}

fn config_path(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    default_config_path()
        .ok_or_else(|| "无法确定默认配置路径：请设置 HOME 或用 --config 指定。".to_string())
}

fn default_config_path() -> Option<PathBuf> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME")
    };
    home.map(|home| PathBuf::from(home).join(".jetbrains").join("acp.json"))
}

fn absolute_path(path: &Path) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|error| format!("无法解析路径 {}：{error}", path.display()))
}

fn read_document(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => kiana_json::parse(&text)
            .map(Some)
            .map_err(|error| format!("{} 不是有效的 JSON：{}", path.display(), error.message)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取 {}：{error}", path.display())),
    }
}

fn plan_install(
    path: &Path,
    document: Option<&Value>,
    entry: &Value,
) -> Result<(Change, Value), String> {
    let mut root = match document {
        Some(Value::Object(root)) => root.clone(),
        Some(_) => return Err(format!("{}：配置文件顶层必须是 JSON 对象", path.display())),
        None => Map::new(),
    };
    if !root.contains_key("agent_servers") {
        root.insert("agent_servers".to_string(), Value::Object(Map::new()));
    }
    let Some(Value::Object(servers)) = root.get_mut("agent_servers") else {
        return Err(format!(
            "{}：agent_servers 必须是 JSON 对象",
            path.display()
        ));
    };
    let change = match servers.get(ENTRY_NAME) {
        Some(existing) if existing == entry => Change::Unchanged,
        Some(_) => Change::Update,
        None => Change::New,
    };
    if change != Change::Unchanged {
        servers.insert(ENTRY_NAME.to_string(), entry.clone());
    }
    Ok((change, Value::Object(root)))
}

fn plan_uninstall(path: &Path, document: Option<&Value>) -> Result<UninstallPlan, String> {
    let Some(document) = document else {
        return Ok(UninstallPlan::MissingFile);
    };
    let Value::Object(mut root) = document.clone() else {
        return Err(format!("{}：配置文件顶层必须是 JSON 对象", path.display()));
    };
    let Some(servers) = root.get_mut("agent_servers") else {
        return Ok(UninstallPlan::NoEntry);
    };
    let Value::Object(servers) = servers else {
        return Err(format!(
            "{}：agent_servers 必须是 JSON 对象",
            path.display()
        ));
    };
    if servers.remove(ENTRY_NAME).is_none() {
        return Ok(UninstallPlan::NoEntry);
    }
    // 删掉 Kiana 后只剩空的 agent_servers 时保留文件（写成 {"agent_servers": {}}），不删除。
    Ok(UninstallPlan::Remove(Value::Object(root)))
}

fn write_document(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建目录 {}：{error}", parent.display()))?;
        }
    }
    let mut text = kiana_json::stringify_pretty(value, 2);
    text.push('\n');
    write_atomic(path, text.as_bytes(), AtomicWriteMode::PreserveOrPrivate)
        .map_err(|error| format!("无法写入 {}：{error}", path.display()))
}

#[cfg(test)]
mod tests;
