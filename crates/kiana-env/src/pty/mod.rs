//! Terminal requests and handles. A PTY owns an input queue and platform
//! terminal handle until its dedicated process request completes.

use crate::errors::Failure;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Count both queued input and bytes being written to a slow terminal.
const INPUT_BUDGET: usize = 32 * 1024 * 1024;
// Keep short keystroke bursts pipelined without acknowledgements working.
const INPUT_QUEUE: usize = 4096;
const INPUT_RETRY: Duration = Duration::from_millis(5);
const DEFAULT_INPUT_WAIT_MS: u64 = 100;
const MAX_INPUT_WAIT_MS: u64 = 1_000;

/// Largest terminal size accepted, in cells.
///
/// 对 `cols` 与 `rows` 分别生效（各自 1..=4096），不是两者乘积的上限。
const MAX_CELLS: u64 = 4096;

/// What `ptyWrite`, `ptyResize` and `ptyForeground` reach: the terminal of one running `pty` request.
///
/// The running PTY request registers the handle before publishing its started event.
pub struct Terminal {
    input: SyncSender<Input>,
    #[cfg(windows)]
    console: Arc<windows::PseudoConsole>,
    /// 终端 master 描述符：读取线程从这里读程序输出，`resize`/`foreground` 对它做 ioctl。
    #[cfg(unix)]
    master: Arc<std::fs::File>,
    /// The program's process id, which is also its process group's (it leads the terminal's session).
    #[cfg(unix)]
    pid: u32,
}

/// Active terminal handles and the connection-wide input memory budget.
#[derive(Default)]
pub struct Terminals {
    handles: Mutex<HashMap<u32, Arc<Terminal>>>,
    input_bytes: Arc<AtomicUsize>,
}

impl Terminals {
    pub fn input_bytes(&self) -> usize {
        self.input_bytes.load(Ordering::Relaxed)
    }
}

struct Input {
    bytes: Vec<u8>,
    budget: Arc<AtomicUsize>,
}

impl Input {
    #[cfg(test)]
    fn reserve(bytes: Vec<u8>, budget: &Arc<AtomicUsize>) -> Result<Self, Failure> {
        Self::try_reserve(bytes, budget)
            .map_err(|_| Failure::new("EAGAIN", "terminal input byte budget is full"))
    }

    fn try_reserve(bytes: Vec<u8>, budget: &Arc<AtomicUsize>) -> Result<Self, Vec<u8>> {
        if budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes.capacity())
                    .filter(|next| *next <= INPUT_BUDGET)
            })
            .is_err()
        {
            return Err(bytes);
        }
        Ok(Self {
            bytes,
            budget: budget.clone(),
        })
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.budget
            .fetch_sub(self.bytes.capacity(), Ordering::Relaxed);
    }
}

/// 一次 `pty` 请求解析后的参数。
///
/// 字段语义：
/// - `argv`：`None` 表示不指定程序，`run` 会以登录 shell 启动（见 `unix::command`）；
/// - `cwd`：必填，`run` 在启动前检查其存在；
/// - `env`：请求携带的环境变量，值保留原始 JSON 类型，非字符串值在真正构建子进程环境时被忽略；
/// - `inherit_env`：`inheritEnv` 缺省或不是布尔值时按 `true` 处理；
/// - `cols`/`rows`：终端尺寸，已在此处校验为 1..=4096。
///
pub struct PtyRequest {
    /// 要运行的程序；`None` 表示用户的登录 shell。
    argv: Option<Vec<String>>,
    /// 程序的工作目录（必填）。
    cwd: String,
    /// 请求指定的环境变量；非字符串值保留在这里，构建环境时被筛选掉。
    env: Map<String, Value>,
    /// 是否继承守护进程自身环境（对应协议字段 `inheritEnv`，默认 `true`）。
    inherit_env: bool,
    /// 终端列数，1..=4096 个字符单元。
    cols: u16,
    /// 终端行数，1..=4096 个字符单元。
    rows: u16,
    grace: Option<Duration>,
    timeout: Option<Duration>,
}

/// 解析并校验一个终端维度（`cols` 或 `rows`）：只接受 1..=4096 的 JSON 整数。
///
/// 错误消息里带上字段名（`key`），调用方不需要自己拼接；小数、负数、字符串、布尔、null
/// 与缺失一律视为同一类错误 `EINVAL`。
fn size(json: &Value, key: &str) -> Result<u16, Failure> {
    match json[key].as_u64() {
        Some(value) if (1..=MAX_CELLS).contains(&value) => Ok(value as u16),
        _ => Err(Failure::new(
            "EINVAL",
            format!("{key} must be between 1 and {MAX_CELLS}"),
        )),
    }
}

impl PtyRequest {
    /// 把 `pty` 请求的 JSON 解析成 `PtyRequest`，并按固定顺序校验（`argv` → `cwd` → 尺寸）。
    ///
    /// - `argv` 缺失或为 `null` → `None`；否则必须是非空字符串数组，任何非字符串元素、空数组
    ///   或非数组值都会得到 `EINVAL("argv must be a non-empty array of strings")`；
    /// - `cwd` 必须是字符串，否则 `EINVAL("pty needs cwd")`；该校验先于尺寸校验，
    ///   所以同时缺 `cwd` 且尺寸非法时报告前者（测试固定了这一行为）；
    /// - `cols`/`rows` 必需，缺失也按错误处理，因为协议要求终端尺寸；
    /// - `env` 缺失或不是对象时为空表；`inheritEnv` 非布尔时回到默认 `true`。
    pub fn from_json(json: &Value) -> Result<PtyRequest, Failure> {
        let argv = match &json["argv"] {
            Value::Null => None,
            value => Some(
                value
                    .as_array()
                    .and_then(|items| {
                        items
                            .iter()
                            .map(|item| item.as_str().map(str::to_string))
                            .collect()
                    })
                    .filter(|argv: &Vec<String>| !argv.is_empty())
                    .ok_or_else(|| {
                        Failure::new("EINVAL", "argv must be a non-empty array of strings")
                    })?,
            ),
        };
        Ok(PtyRequest {
            argv,
            cwd: json["cwd"]
                .as_str()
                .ok_or_else(|| Failure::new("EINVAL", "pty needs cwd"))?
                .to_string(),
            env: json["env"].as_object().cloned().unwrap_or_default(),
            inherit_env: json["inheritEnv"].as_bool().unwrap_or(true),
            cols: size(json, "cols")?,
            rows: size(json, "rows")?,
            grace: crate::exec::grace_period(json)?,
            timeout: timeout(json)?,
        })
    }
}

pub(super) fn timeout(json: &Value) -> Result<Option<Duration>, Failure> {
    if json["timeoutMs"].is_null() {
        return Ok(None);
    }
    json["timeoutMs"]
        .as_u64()
        .filter(|ms| *ms <= 10 * 365 * 24 * 60 * 60 * 1_000)
        .map(|ms| Some(Duration::from_millis(ms)))
        .ok_or_else(|| {
            Failure::new(
                "EINVAL",
                "timeoutMs must be an integer between zero and 10 years",
            )
        })
}

fn default_term(
    env: &mut Map<String, Value>,
    inherit_env: bool,
    inherited: Option<&std::ffi::OsStr>,
) {
    let explicit = env.iter().any(|(name, value)| {
        let is_term = if cfg!(windows) {
            name.eq_ignore_ascii_case("TERM")
        } else {
            name == "TERM"
        };
        is_term && value.is_string()
    });
    if inherit_env && !explicit && inherited.is_none_or(std::ffi::OsStr::is_empty) {
        env.insert("TERM".into(), json!("xterm-256color"));
    }
}

/// 按 `target` 查找运行中的终端。
///
/// `target` 缺失或不是 `u64` → `EINVAL`；查不到 → `EBADF("no running terminal with this id")`。
/// 协议规定请求 id 是 `u32`，所以这里截断后查表（测试覆盖了 `2^32 + 7` 命中 `7` 的情况）。
/// 返回 `Arc` 克隆而不是借用，使调用方可以在不持有 `Terminals` 锁的情况下完成后续 IO。
fn find(terminals: &Terminals, json: &Value) -> Result<Arc<Terminal>, Failure> {
    let target = json["target"]
        .as_u64()
        .ok_or_else(|| Failure::new("EINVAL", "missing field target"))?;
    terminals
        .handles
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(target as u32))
        .cloned()
        .ok_or_else(|| Failure::new("EBADF", "no running terminal with this id"))
}

/// Queue each frame intact and in arrival order, allowing a brief delay for a slow reader.
pub fn write(terminals: &Terminals, json: &Value, payload: Vec<u8>) -> Result<Value, Failure> {
    let terminal = find(terminals, json)?;
    let wait = match &json["waitMs"] {
        Value::Null => DEFAULT_INPUT_WAIT_MS,
        value => value
            .as_u64()
            .filter(|wait| *wait <= MAX_INPUT_WAIT_MS)
            .ok_or_else(|| {
                Failure::new(
                    "EINVAL",
                    format!("waitMs must be between 0 and {MAX_INPUT_WAIT_MS}"),
                )
            })?,
    };
    queue_input(&terminal.input, &terminals.input_bytes, payload, wait)?;
    Ok(json!({}))
}

fn queue_input(
    sender: &SyncSender<Input>,
    budget: &Arc<AtomicUsize>,
    payload: Vec<u8>,
    wait: u64,
) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_millis(wait);
    let mut bytes = payload;
    let mut input = loop {
        match Input::try_reserve(bytes, budget) {
            Ok(input) => break input,
            Err(payload) if wait_for_input_room(deadline) => bytes = payload,
            Err(_) => return Err(Failure::new("EAGAIN", "terminal input byte budget is full")),
        }
    };
    loop {
        match sender.try_send(input) {
            Ok(()) => break,
            Err(TrySendError::Full(pending)) if wait_for_input_room(deadline) => input = pending,
            Err(TrySendError::Full(_)) => {
                return Err(Failure::new("EAGAIN", "terminal input queue is full"));
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err(Failure::new("EBADF", "the terminal has ended"));
            }
        }
    }
    Ok(())
}

fn wait_for_input_room(deadline: Instant) -> bool {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return false;
    }
    std::thread::sleep(remaining.min(INPUT_RETRY));
    true
}

/// Change the terminal's size; the program receives `SIGWINCH`.
///
/// 先查找目标（找不到就是 `EBADF`，早于尺寸校验，测试锁定），再校验 `cols`/`rows`，最后发 ioctl：
/// 非法尺寸不会到达终端。Unix 上 `TIOCSWINSZ` 失败会映射成 `Failure::io`（syscall 记为 `ioctl`、
/// path 记为 `pty`）。Windows 调用 ResizePseudoConsole。
pub fn resize(terminals: &Terminals, json: &Value) -> Result<Value, Failure> {
    let terminal = find(terminals, json)?;
    let (cols, rows) = (size(json, "cols")?, size(json, "rows")?);
    #[cfg(unix)]
    unix::set_size(&terminal.master, cols, rows)
        .map_err(|error| Failure::io(&error, "ioctl", "pty"))?;
    #[cfg(windows)]
    windows::set_size(&terminal.console, cols, rows)
        .map_err(|error| Failure::io(&error, "ResizePseudoConsole", "pty"))?;
    Ok(json!({}))
}

/// The process group in the terminal's foreground when it is not the program's own: a job a shell started, such as an
/// editor. `{ foreground: null }` while the program itself is in front (a shell at its prompt).
///
/// 返回值：程序自身在前台，或 `tcgetpgrp` 报告非正数时，为 `{ foreground: null }`；否则为
/// `{ foreground: { pid, name } }`，其中 `pid` 是前台进程组 id（会话首进程的 pid 也是它的进程组 id），
/// `name` 是该组首进程的名字，取不到时为 `null`。终端已结束时 `find` 返回 `EBADF`；
/// `tcgetpgrp` 失败映射为 syscall 错误。非 Unix 平台总是返回 `null`。
pub fn foreground(terminals: &Terminals, json: &Value) -> Result<Value, Failure> {
    let terminal = find(terminals, json)?;
    #[cfg(unix)]
    {
        let group = unix::foreground(&terminal.master)
            .map_err(|error| Failure::io(&error, "tcgetpgrp", "pty"))?;
        if group <= 0 || group as u32 == terminal.pid {
            return Ok(json!({ "foreground": null }));
        }
        let name = unix::process_name(group);
        Ok(json!({ "foreground": { "pid": group, "name": name } }))
    }
    #[cfg(not(unix))]
    {
        let _ = terminal;
        Ok(json!({ "foreground": null }))
    }
}

mod run;
pub use run::run;
#[cfg(unix)]
mod bash;
#[cfg(unix)]
pub(super) use bash::{BashInput, BashTerminal};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use self::unix as platform;
#[cfg(windows)]
use self::windows as platform;

pub(super) use platform::default_program as default_shell;

pub(super) fn probe() -> std::io::Result<()> {
    platform::probe()
}

#[cfg(test)]
mod tests;
