//! OAuth 登录开发 CLI，由 `src/bin/kiana-ai.rs` 调用。
//!
//! `help` 和 `list` 展示支持 OAuth 的提供商，`login [provider]` 执行登录并更新当前
//! 工作目录的 [`AUTH_FILE`]。登录前验证凭据文件，保存前重新读取以保留交互期间发生的修改。
//! 文件诊断只显示原因、位置与修复建议，避免输出凭据内容。
//!
//! 交互在阻塞线程读取 stdin，避免占用 OAuth 流程的异步任务。终端中的密钥与手动授权码
//! 输入关闭回显，读取结束或提示取消时恢复终端设置。输入流关闭时不写入凭据文件。
//! `tests/cli_login.rs` 以子进程验证交互、输出和退出码。

use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value};

mod terminal_echo;
#[cfg(windows)]
mod windows_stdin;

use crate::auth::types::{
    AuthError, AuthEvent, AuthInteraction, AuthPrompt, AuthPromptRequest, Credential, LoginOptions,
    OAuthCredential,
};
use crate::models::Provider;
use crate::providers::all::builtin_providers;
use crate::utils::abort::AbortScope;

/// 独立登录 CLI 使用的凭据文件，相对于进程当前工作目录。
pub const AUTH_FILE: &str = "auth.json";

/// CLI 错误（TS 的普通 `Error`）。
///
/// 只保留 `message`：顶层 [`main`] 打印 `Error: <message>`，所以 [`AuthError`] 的
/// `name`/`code`/`details`、[`crate::error::AiError`] 的分类信息与 `std::io::Error` 的
/// `kind` 在这里都被丢弃、不再可观察。这是刻意的投影——TS 的顶层 `catch` 也只读
/// `error.message`（docs/wiki/reference/spec/ai-core.md §3.1）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    /// `error.message`。
    pub message: String,
}

impl CliError {
    /// `new Error(message)`。
    pub fn new(message: impl Into<String>) -> Self {
        CliError {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

// 三个 `From` 实现都只搬运 message：CLI 的顶层输出只消费这一字段（见 `CliError` 的
// 文档），`AuthError` 的 name/code/details 与 `AiError` 的分类信息在这里被有意丢弃。
impl From<AuthError> for CliError {
    fn from(error: AuthError) -> Self {
        CliError::new(error.message)
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        CliError::new(error.to_string())
    }
}

impl From<crate::error::AiError> for CliError {
    fn from(error: crate::error::AiError) -> Self {
        CliError::new(error.message)
    }
}

/// CLI 的结束方式。
///
/// TS 的 `main()` 只有两种可观察结局：正常返回（退出码 0）或抛错（`Error: …` + 退出码 1）。
/// [`CliOutcome::Eof`] 覆盖第三种情况：stdin 在提示处 EOF，`rl.question` 永不 resolve，
/// 事件循环耗尽后进程以 0 退出（不打印错误、不写 `auth.json`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliOutcome {
    /// 命令执行完毕（`help`/`list`/登录成功）。
    Done,
    /// stdin 在提示处 EOF：什么都不做，进程以 0 退出。
    Eof,
}

/// `PROVIDERS = builtinProviders().filter(p => p.auth.oauth !== undefined)`。
///
/// 顺序即 `builtinProviders()` 的顺序（42 个内置 provider 的固定顺序）。
///
/// 每次调用都会**重新构造**全部 42 个 provider 再过滤，返回其中 `auth().oauth` 非空的
/// 9 个（anthropic、github-copilot、kimi-coding、meta、openai、openai-codex、openrouter、
/// radius、xai）。顺序是可见契约：`run` 的编号菜单与 `list` 的输出都依赖它，本文件的
/// 单元测试 `oauth_provider_list_matches_the_nine_builtin_oauth_providers` 锁定这 9 个
/// id 的顺序。
///
/// 返回 `Arc<dyn Provider>` 而不是引用，是因为 provider 表是临时构造的，调用方需要持有
/// 它们；`Provider` 的 `id()`/`name()`/`auth()` 都只读。
///
/// TS: `cli.ts#PROVIDERS`
pub fn oauth_providers() -> Vec<Arc<dyn Provider>> {
    builtin_providers()
        .into_iter()
        .filter(|provider| provider.auth().oauth.is_some())
        .collect()
}

/// `padEnd(20)`（JS 按 UTF-16 码元计数；内置 id/name 均为 ASCII）。
///
/// 长度不足 20 时补空格，达到或超过 20 时原样返回（`padEnd` 不截断）。
fn pad_end_20(text: &str) -> String {
    let length = text.encode_utf16().count();
    if length >= 20 {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(20 - length))
    }
}

/// 读取提供商凭据。文件不存在时返回空对象，其余错误停止登录。
pub fn load_auth_from(path: &Path) -> Result<Map<String, Value>, CliError> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => {
            return Err(CliError::new(format!(
                "Could not read {} ({error}). Check its permissions and save it as UTF-8, then rerun `kiana-ai login`.",
                path.display()
            )));
        }
    };

    let auth = kiana_json::js_parse::parse_config_json_diagnostic(&content).map_err(|error| {
        CliError::new(format!(
            "Invalid JSON in {} at line {}, column {}. {} Fix that location or back up and move the file, then rerun `kiana-ai login`.",
            path.display(),
            error.line,
            error.column,
            error.kind.summary()
        ))
    })?;
    match auth {
        Value::Object(entries) => Ok(entries),
        _ => Err(invalid_auth_root(path)),
    }
}

/// 读取当前工作目录的 [`AUTH_FILE`]。
pub fn load_auth() -> Result<Map<String, Value>, CliError> {
    load_auth_from(Path::new(AUTH_FILE))
}

fn invalid_auth_root(path: &Path) -> CliError {
    CliError::new(format!(
        "Invalid credentials in {} at the root field ($). Use a JSON object keyed by provider ID. Fix the file or back it up and move it, then rerun `kiana-ai login`.",
        path.display()
    ))
}

/// 用相邻暂存文件原子替换凭据文件。Unix 下凭据文件仅允许当前用户读写。
pub fn save_auth_to(path: &Path, auth: &Value) -> Result<(), CliError> {
    if !auth.is_object() {
        return Err(invalid_auth_root(path));
    }

    let write_error = |error| {
        CliError::new(format!(
            "Could not save {} ({error}). Check that its directory is writable, then rerun `kiana-ai login`.",
            path.display()
        ))
    };
    let staged_path = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }

    let mut file = options.open(&staged_path).map_err(write_error)?;
    let serialized = kiana_json::js_object::stringify_pretty(auth, 2);
    let staged = file
        .write_all(serialized.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = staged.and_then(|()| std::fs::rename(&staged_path, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&staged_path);
    }
    result.map_err(write_error)
}

/// 写入当前工作目录的 [`AUTH_FILE`]。
pub fn save_auth(auth: &Value) -> Result<(), CliError> {
    save_auth_to(Path::new(AUTH_FILE), auth)
}

/// `Number.parseInt(text, 10)`：`None` 表示 `NaN`。
///
/// JS 语义：跳过前导空白，可选的 `+`/`-`，然后取尽可能长的十进制数字序列；没有数字即
/// `NaN`（后续的 `- 1` 仍是 `NaN`）。超出 `i64` 的范围在实际输入里不可能出现。
///
/// 两个调用点（`answer_prompt` 的 `select` 与 `run` 的交互选择）都用 `- 1` 把 1-based
/// 编号转成 0-based 下标；`None` 经 `map` 自然传播，最终落到 `Invalid selection` 或
/// `Unknown provider: `。
fn parse_int_js(text: &str) -> Option<i64> {
    let trimmed = text.trim_start();
    let bytes = trimmed.as_bytes();
    let (sign, rest) = match bytes.first() {
        Some(b'-') => (-1i64, &trimmed[1..]),
        Some(b'+') => (1i64, &trimmed[1..]),
        _ => (1i64, trimmed),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok().map(|value| sign * value)
}

/// stdin 的全局 EOF 状态：Node 的输入流只会发一次 `'end'`；在它之后新建的 readline
/// 接口收不到 `'close'`，其问题永不 resolve。
///
/// 只置位、不清除。注意只有“问题等待期间读到 EOF”这条路径会置位（`ask` 的读取循环）；
/// 其余路径（`drain_available` 排空时发现 EOF）只关闭当前接口，不更新这个全局量。之后
/// 新建的接口在**管道/文件**这类已经结束的输入上，会在自己的第一次读取中立刻看到 EOF，
/// 可观察结果相同（提示照常打印、问题挂起）；而在 TTY 上 Ctrl-D 只让当前 `read` 返回 0，
/// 之后的 `read` 会重新阻塞，新接口的第一次提问会正常等待用户输入——TS 里已结束的流上
/// 新建接口的 question 则永不 resolve，这一点两者并不相同。集成测试为每个用例启动独立
/// 子进程，因为全局量无法重置。
static STDIN_EOF: AtomicBool = AtomicBool::new(false);

/// 一次性从 stdin 读取的字节数。
///
/// 必须 >= `std::io::stdin()` 内部 `BufReader` 的容量（8192），这样 [`Read::read`] 会绕开
/// 标准库的行缓冲直接读 fd 0 —— [`poll_stdin`] 看到的可读状态才与 readline 的实际输入
/// 一致（否则数据可能滞留在标准库的缓冲区里，poll 报告“不可读”）。
const STDIN_READ_BUFFER: usize = 8192;

/// 读取/排空一次 stdin 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadOutcome {
    /// 读到了字节，或当前没有立即可读的数据。
    Data,
    /// stdin 已 EOF（或读取失败；Node 的 readline 在 error 后同样 close）。
    Eof,
}

/// 单次 readline 接口的共享状态（`Arc` 跨 `spawn_blocking` 线程）。
///
/// 锁协议：`pending` 是唯一需要互斥的数据；`closed`/`started` 用原子量，这样
/// `close()` 与“判断是否已关闭”都不必去等一个可能仍阻塞在 stdin 上的读取线程。
/// `pending` 的临界区只做内存扫描/追加，不在持锁期间做 IO。
struct ReadlineShared {
    /// `rl.close()`，或本接口在打开期间观察到 EOF。用原子量：关闭不应等待可能仍阻塞在
    /// stdin 上的读取线程。
    closed: AtomicBool,
    /// 是否已经问过至少一个问题（Node 的 `question` 会 `resume()` 输入流；此后到达且
    /// 没有 pending question 的行会被丢弃）。
    started: AtomicBool,
    /// readline 自己的行缓冲（Node 的 `kLine_buffer`：按接口隔离、`close()` 时丢弃）。
    ///
    /// 中毒（持锁线程 panic）时读取路径统一用 `unwrap_or_else(|error| error.into_inner())`
    /// 取回内部数据继续，而不是再次 panic：这里存的只是字节串，部分更新不会破坏内存
    /// 安全；换成 `unwrap` 会让一次 panic 把之后所有提问都变成崩溃。`close()` 是例外：
    /// 它用 `try_lock()`，中毒时跳过清空，同样不会 panic。
    pending: Mutex<Vec<u8>>,
}

/// `rl.question` 的可观察结果。
#[derive(Debug, Clone, PartialEq, Eq)]
enum QuestionOutcome {
    /// 读到一行回答（已去掉行终止符）。
    Line(String),
    /// 等待回答时 stdin EOF：TS 的 promise 永不 resolve（没有其它 handle 时进程以 0 退出）。
    Eof,
    /// 接口已 close：TS 的 `rl.question` 抛 `ERR_USE_AFTER_CLOSE`（`readline was closed`）。
    Closed,
}

/// `node:readline` 的 `createInterface({ input: process.stdin })` + `rl.question` /
/// `rl.close` 的最小复刻。语义见模块文档。
///
/// `Clone` 只复制 `Arc`，所以 `question` 能把接口移进阻塞线程而调用方仍保留句柄；同一
/// 接口的所有方法都取 `&self`。它不拥有 stdin（进程级资源），也不做终端行编辑。
#[derive(Clone)]
struct ReadlineInterface {
    shared: Arc<ReadlineShared>,
    /// 创建时 stdin 是否已经 EOF（新接口挂在已结束的流上，收不到 `'close'`）。
    eof_at_creation: bool,
}

impl ReadlineInterface {
    /// `createInterface({ input: process.stdin, output: process.stdout })`。
    fn new() -> Self {
        ReadlineInterface {
            shared: Arc::new(ReadlineShared {
                closed: AtomicBool::new(false),
                started: AtomicBool::new(false),
                pending: Mutex::new(Vec::new()),
            }),
            eof_at_creation: STDIN_EOF.load(Ordering::SeqCst),
        }
    }

    /// `rl.close()`。
    fn close(&self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        // Node 的 readline 在 close 时丢弃接口自己缓冲的未完成行。
        if let Ok(mut pending) = self.shared.pending.try_lock() {
            pending.clear();
        }
    }

    async fn question(
        &self,
        question: String,
        visibility: InputVisibility,
    ) -> Result<QuestionOutcome, AuthError> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Ok(QuestionOutcome::Closed);
        }
        if self.shared.started.load(Ordering::SeqCst) && self.drain_available() == ReadOutcome::Eof
        {
            self.shared.closed.store(true, Ordering::SeqCst);
            return Ok(QuestionOutcome::Closed);
        }

        // Keep the terminal guard in the async task so that a browser callback or Ctrl+C
        // restores the terminal even while the prompt worker is blocked on input.
        let hidden_terminal =
            visibility == InputVisibility::Hidden && std::io::stdin().is_terminal();
        let outcome = {
            let _echo_guard = hidden_terminal
                .then(terminal_echo::EchoGuard::hide)
                .transpose()
                .map_err(|error| {
                    AuthError::new(format!(
                        "Could not hide the credential input ({error}). Retry login in a terminal that supports hidden input."
                    ))
                })?;

            {
                let mut stdout = std::io::stdout().lock();
                write!(stdout, "{question}")
                    .and_then(|()| stdout.flush())
                    .map_err(|error| AuthError::new(error.to_string()))?;
            }
            self.shared.started.store(true, Ordering::SeqCst);

            let interface = self.clone();
            tokio::task::spawn_blocking(move || interface.read_answer())
                .await
                .map_err(|error| AuthError::new(error.to_string()))
        };
        if hidden_terminal {
            // cpo-allow: 独立登录 CLI 为无回显的终端输入补一个换行。
            println!();
        }
        outcome
    }

    fn read_answer(&self) -> QuestionOutcome {
        if self.eof_at_creation {
            return QuestionOutcome::Eof;
        }
        // 阶段 4：循环到缓冲里出现完整一行或 stdin EOF。`take_line` 只消费接口自己的
        // 缓冲，`read_chunk` 才真正读 stdin（可能阻塞）。
        loop {
            if let Some(line) = self.take_line() {
                // Node 的 ondata 在一个 chunk 内同步处理所有行：回答之后、同一 chunk 里
                // 剩下的行没有 pending question，被丢弃；EOF 也在这里确定。
                //
                // 这一步对应 Node 在“回答所在 chunk 之后紧跟 EOF”时的接口 close：这里与
                // Node 一样在观察到 EOF 后立即 close。在管道/文件这类 EOF 持续可读的输入
                // 上，即使不在此处置位，下一次提问的阶段 2 也会在同一个 EOF 上排空到
                // `Eof` 并返回 `readline was closed`（TTY 上 Ctrl-D 只对当前 read 有效，
                // 下一次提问可能重新阻塞），所以 tests/cli_login.rs 的
                // login_provider_prompt_after_stdin_eof_reports_readline_was_closed 只能
                // 锁定“下一次提问报错”这个可观察结果，无法区分 `closed` 在哪一步置位。
                if self.drain_available() == ReadOutcome::Eof {
                    self.shared.closed.store(true, Ordering::SeqCst);
                }
                return QuestionOutcome::Line(line);
            }
            match self.read_chunk() {
                ReadOutcome::Data => {}
                ReadOutcome::Eof => {
                    // 问题正在等待时 EOF：接口 close，但 promise 永不 resolve。
                    self.shared.closed.store(true, Ordering::SeqCst);
                    // 置位进程级 STDIN_EOF，让之后新建的接口进入“创建时已 EOF”状态。
                    STDIN_EOF.store(true, Ordering::SeqCst);
                    return QuestionOutcome::Eof;
                }
            }
        }
    }

    /// 从接口缓冲取出一整行（`\r?\n` 终止；与 Node 的非 terminal readline 一致）。
    ///
    /// 返回的字符串已去掉 `\n` 与紧邻的 `\r`。非 UTF-8 字节经 `from_utf8_lossy` 替换为
    /// U+FFFD；stdin 正常是 UTF-8 文本，这一步只在异常输入下可观察。
    fn take_line(&self) -> Option<String> {
        let mut pending = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let position = pending.iter().position(|byte| *byte == b'\n')?;
        let mut line: Vec<u8> = pending.drain(..=position).collect();
        line.pop();
        let line = String::from_utf8_lossy(&line).into_owned();
        Some(match line.strip_suffix('\r') {
            Some(line) => line.to_string(),
            None => line,
        })
    }

    /// 丢弃缓冲里所有完整的行（保留未完成的行，即 Node 的 `kLine_buffer`）。
    ///
    /// 末尾没有 `\n` 的尾部字节必须保留：它可能是下一行的一部分，丢掉会让下一次读取从
    /// 一个残缺的行开始。
    fn drop_complete_lines(&self) {
        let mut pending = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(last) = pending.iter().rposition(|byte| *byte == b'\n') {
            pending.drain(..=last);
        }
    }

    /// 读一批 stdin 字节到接口缓冲。
    ///
    /// 用 8192 字节的栈缓冲直接读 stdin（见 `STDIN_READ_BUFFER`）。`Ok(0)`（EOF）与任何
    /// `Err` 都归为 `Eof`：Node 的 readline 在流 error 后同样 close，二者都会让后续提问
    /// 失败或挂起。若真有读取错误，错误文本不会出现在任何输出里——这正是 TS 的行为。
    fn read_chunk(&self) -> ReadOutcome {
        let mut buffer = [0u8; STDIN_READ_BUFFER];
        match std::io::stdin().lock().read(&mut buffer) {
            Ok(0) | Err(_) => ReadOutcome::Eof,
            Ok(count) => {
                self.shared
                    .pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .extend_from_slice(&buffer[..count]);
                ReadOutcome::Data
            }
        }
    }

    /// 排空当前**立即可读**的输入并丢弃其中的整行；EOF 时返回 [`ReadOutcome::Eof`]。
    ///
    /// 算法：先丢掉接口缓冲里已有的完整行；再循环用 `poll_stdin`（timeout=0）检查内核
    /// 里是否还有数据，有就读一块并再丢整行，直到 poll 报告不可读。返回值 `Data` 同时
    /// 表示“读到了数据”和“当前没有更多数据”，调用方只关心是否 EOF。
    ///
    /// 它不做阻塞等待（poll 立即返回），所以不会卡住 runtime；也正因为如此，它看不到
    /// “马上会到达”的数据，那部分留给下一次 `read_chunk`。
    fn drain_available(&self) -> ReadOutcome {
        self.drop_complete_lines();
        while poll_stdin() {
            match self.read_chunk() {
                ReadOutcome::Data => self.drop_complete_lines(),
                ReadOutcome::Eof => return ReadOutcome::Eof,
            }
        }
        ReadOutcome::Data
    }
}

/// `poll(fd 0, timeout=0)`：当前是否有立即可读的数据（含挂断）。
///
/// `timeout = 0` 表示立即返回，只用于“现在有没有数据”的判断，不承担等待。poll 自身
/// 失败（例如被信号中断）与超时都返回 false。
#[cfg(unix)]
fn poll_stdin() -> bool {
    let mut descriptor = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `poll` 只读写这一个 `pollfd` 结构；fd 0 是标准输入，本模块不会关闭它。
    // 即使它已无效，poll 也只在 `revents` 里报告 POLLNVAL，不会解引用任何用户指针。
    (unsafe { libc::poll(&mut descriptor, 1, 0) }) > 0
}

#[cfg(windows)]
use windows_stdin::poll_stdin;

#[cfg(not(any(unix, windows)))]
fn poll_stdin() -> bool {
    false
}

/// `rl.question` 在接口 close 后抛出的 `ERR_USE_AFTER_CLOSE` 的 `message`（Node 26）。
fn closed_error() -> AuthError {
    AuthError::new("readline was closed")
}

/// Selects whether the terminal may echo the answer to an interactive prompt.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputVisibility {
    Visible,
    Hidden,
}

async fn answer_prompt(
    auth_prompt: &AuthPrompt,
    interaction: &CliInteraction,
) -> Result<String, AuthError> {
    match auth_prompt {
        AuthPrompt::Select { message, options } => {
            // 编号从 1 开始；下面把用户输入减 1 后当作 0-based 下标。
            // cpo-allow: 独立登录 CLI 的交互式选单标题。
            println!("\n{message}");
            for (index, option) in options.iter().enumerate() {
                // cpo-allow: 独立登录 CLI 显示可选择的登录方式。
                println!("  {}. {}", index + 1, option.label);
            }
            let question = format!("Enter number (1-{}): ", options.len());
            let line = match interaction
                .readline
                .question(question, InputVisibility::Visible)
                .await?
            {
                QuestionOutcome::Line(line) => line,
                QuestionOutcome::Eof => return Err(interaction.eof_error()),
                QuestionOutcome::Closed => return Err(closed_error()),
            };
            // `parse_int_js` 的 `None`（非数字）与越界/负数下标都落到 `Invalid selection`；
            // `usize::try_from` 同时挡掉 `-1` 之类的负值（TS 里 `options[-2]` 为 undefined）。
            let choice = parse_int_js(&line).map(|value| value - 1);
            let selected = choice.and_then(|index| {
                usize::try_from(index)
                    .ok()
                    .and_then(|index| options.get(index))
            });
            match selected {
                Some(selected) => Ok(selected.id.clone()),
                None => Err(AuthError::new("Invalid selection")),
            }
        }
        AuthPrompt::Text {
            message,
            placeholder,
        }
        | AuthPrompt::Secret {
            message,
            placeholder,
        }
        | AuthPrompt::ManualCode {
            message,
            placeholder,
        } => {
            let is_secret = matches!(auth_prompt, AuthPrompt::Secret { .. });
            let visibility = if matches!(auth_prompt, AuthPrompt::Text { .. }) {
                InputVisibility::Visible
            } else {
                InputVisibility::Hidden
            };
            // A provider may put a saved credential in the placeholder of a secret prompt.
            let suffix = placeholder
                .as_deref()
                .filter(|_| !is_secret)
                .filter(|placeholder| !placeholder.is_empty())
                .map(|placeholder| format!(" ({placeholder})"))
                .unwrap_or_default();
            match interaction
                .readline
                .question(format!("{message}{suffix}: "), visibility)
                .await?
            {
                QuestionOutcome::Line(line) => Ok(line),
                QuestionOutcome::Eof => Err(interaction.eof_error()),
                QuestionOutcome::Closed => Err(closed_error()),
            }
        }
    }
}

/// 登录期间的回调（`{ signal, prompt, notify }`）。
///
/// 它是 `AuthInteraction` 的 CLI 实现：`prompt` 走 readline，`notify` 直接打印，
/// `signal` 是一个永不主动 abort 的 [`AbortScope`]。每个 [`login`] 创建一个，结束时由
/// 调用方统一 `close()`。
struct CliInteraction {
    signal: AbortScope,
    /// `login()` 里 `createInterface` 得到的 readline 接口（`finally { rl.close() }`）。
    readline: ReadlineInterface,
    /// stdin 是否在某个提示处到达 EOF。
    eof: AtomicBool,
}

impl CliInteraction {
    fn new() -> Self {
        // TS: `new AbortController().signal`（不主动中止）。
        CliInteraction {
            signal: AbortScope::new(),
            readline: ReadlineInterface::new(),
            eof: AtomicBool::new(false),
        }
    }

    /// `rl.close()`（TS 的 `finally`）。
    fn close(&self) {
        self.readline.close();
    }

    /// 记录 EOF。返回的错误只是让挂起的登录流程退出；[`login`] 会把它改写为
    /// [`CliOutcome::Eof`]（TS 的 `rl.question` 永不 resolve，不会抛错）。
    fn eof_error(&self) -> AuthError {
        self.eof.store(true, Ordering::SeqCst);
        AuthError::new("Login cancelled")
    }

    /// 是否观察到 EOF。
    fn eof(&self) -> bool {
        self.eof.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl AuthInteraction for CliInteraction {
    fn signal(&self) -> &AbortScope {
        &self.signal
    }

    async fn prompt(&self, request: AuthPromptRequest) -> Result<String, AuthError> {
        // CLI 只使用提示的显示字段；`request.signal`（单次提示的取消）被忽略——
        // spec §2.1.13 的 `answerPrompt` 同样只接收 rl 与提示内容。整个流程的取消由
        // interaction 的 signal 表达。
        answer_prompt(&request.prompt, self).await
    }

    fn notify(&self, event: &AuthEvent) {
        // 输出文本是契约的一部分（docs/wiki/reference/spec/ai-core.md §3.1）：auth_url 与 device_code 都先打印
        // 一个空行 + `Open this URL in your browser:`；instructions 为空串时不打印；
        // device_code 的 openBrowserOnConfirm/copyCodeOnConfirm/interval/expires 在本 CLI
        // 中不使用：本 crate 没有打开浏览器的代码（无 xdg-open / webbrowser 之类调用），各
        // OAuth 实现也都传 `open_browser_on_confirm: None`（docs/wiki/reference/spec/ai-auth.md §3.4：本单元
        // 从不设置它）；provider 只负责设备码轮询，用户需要自行打开 URL。
        match event {
            AuthEvent::AuthUrl { url, instructions } => {
                // cpo-allow: 独立登录 CLI 展示需在浏览器手动打开的 OAuth 链接。
                println!("\nOpen this URL in your browser:\n{url}");
                if let Some(instructions) = instructions
                    && !instructions.is_empty()
                {
                    // cpo-allow: 独立登录 CLI 提示用户如何在浏览器完成授权。
                    println!("{instructions}");
                }
            }
            AuthEvent::DeviceCode {
                user_code,
                verification_uri,
                ..
            } => {
                // cpo-allow: 独立登录 CLI 展示设备授权网页。
                println!("\nOpen this URL in your browser:\n{verification_uri}");
                // cpo-allow: 独立登录 CLI 展示用户需在网页上输入的一次性设备码。
                println!("Enter code: {user_code}");
            }
            AuthEvent::Info { message, .. } | AuthEvent::Progress { message } => {
                // cpo-allow: 独立登录 CLI 展示 OAuth 进度消息。
                println!("{message}");
            }
        }
    }
}

/// 登录得到的凭证在 `auth.json` 中的条目。
///
/// 形状即 [`Credential::OAuth`] 的 JSON（`type` + `access`/`refresh`/`expires` + 未知字段，
/// 其中 `expires` 按 JS number 写出），但键序复刻各 OAuth 实现返回的对象字面量：
/// anthropic / meta / github-copilot 以 `refresh` 开头，其余 6 个以 `access` 开头，
/// `type` 始终在最前，未知字段（`enterpriseUrl`、`availableModelIds`、`clientId`、
/// `scopes`、`accountId`、`scope`…）保持 `OAuthCredential::extra` 的顺序。
///
/// TS 的 `JSON.stringify` 保留对象字面量的插入顺序（docs/wiki/reference/spec/ai-auth.md §7.15 第 4 条要求
/// `auth.json` 字节一致）；Rust 的 [`OAuthCredential`] 是结构体、字段顺序固定，所以在
/// 写出前按 provider 重排。
///
/// 实现步骤：先用 `Credential::OAuth` 的 serde 表示拿到
/// `type`+`access`+`refresh`+`expires`+未知字段；再用 `shift_remove` 取出四个已知键
/// （`shift_remove` 保持剩余键的原有顺序）；接着按 provider 决定两个 token 的先后；
/// 最后把剩余未知字段按原序追加到 `expires` 之后。provider id 只要不在三个特例里，
/// 一律走 `access` 在前的分支。
///
/// TS: `cli.ts#login`（`auth[providerId] = credential`）+ `auth/oauth/*.ts` 的返回字面量
fn credential_entry(provider_id: &str, credential: &OAuthCredential) -> Result<Value, CliError> {
    let value = serde_json::to_value(Credential::OAuth(credential.clone()))
        .map_err(|error| CliError::new(error.to_string()))?;
    let Value::Object(mut fields) = value else {
        // `Credential` 的序列化一定是对象；保持原样以防未来形状变化。
        return Ok(value);
    };
    let type_value = fields.shift_remove("type");
    let access = fields.shift_remove("access");
    let refresh = fields.shift_remove("refresh");
    let expires = fields.shift_remove("expires");

    let mut entry = Map::new();
    if let Some(type_value) = type_value {
        entry.insert("type".into(), type_value);
    }
    // TS 登录返回值：anthropic / meta / github-copilot 是
    // `{ type, refresh, access, expires, ... }`，其余是 `{ type, access, refresh, expires, ... }`。
    if matches!(provider_id, "anthropic" | "github-copilot" | "meta") {
        if let Some(refresh) = refresh {
            entry.insert("refresh".into(), refresh);
        }
        if let Some(access) = access {
            entry.insert("access".into(), access);
        }
    } else {
        if let Some(access) = access {
            entry.insert("access".into(), access);
        }
        if let Some(refresh) = refresh {
            entry.insert("refresh".into(), refresh);
        }
    }
    if let Some(expires) = expires {
        entry.insert("expires".into(), expires);
    }
    for (key, value) in fields {
        entry.insert(key, value);
    }
    Ok(Value::Object(entry))
}

/// 执行提供商的 OAuth 登录并保存凭据。输入结束时取消登录并保留原文件。
pub async fn login(provider_id: &str) -> Result<CliOutcome, CliError> {
    let providers = oauth_providers();
    let provider = providers
        .iter()
        .find(|provider| provider.id() == provider_id)
        .ok_or_else(|| CliError::new(format!("Unknown provider: {provider_id}")))?;
    // `oauth_providers` 的过滤保证 `oauth` 一定存在；这里用 expect 表达不变式：若它
    // 失败，说明 `filter` 与 `Provider::auth()` 的实现不一致，属于编程错误而不是用户错误。
    let oauth = provider
        .auth()
        .oauth
        .as_ref()
        .expect("oauth_providers only contains providers with oauth auth")
        .clone();
    load_auth()?;
    let interaction = CliInteraction::new();
    let outcome = login_with_oauth(oauth.as_ref(), &interaction, provider_id).await;
    // TS: `finally { rl.close(); }`——成功、登录失败、写文件失败都会关闭接口。
    interaction.close();
    outcome
}

async fn login_with_oauth(
    oauth: &dyn crate::auth::types::OAuthAuth,
    interaction: &CliInteraction,
    provider_id: &str,
) -> Result<CliOutcome, CliError> {
    let options = LoginOptions {
        // TS: `{ getDeviceId: randomUUID }`（node:crypto 的 v4 UUID）。
        get_device_id: Some(Arc::new(|| uuid::Uuid::new_v4().to_string())),
        // TS 只传 getDeviceId，不传 agent name；`None` 让各流程使用自己的内置默认值
        // （例如 Codex originator 的 `kiana`、ChatGPT 的 `AGENT_NAME_HINT`）。
        agent_name: None,
    };
    let credential = match oauth.login(interaction, &options).await {
        Ok(credential) => credential,
        Err(error) => {
            // stdin 在提示处 EOF：TS 的 `rl.question` 永不 resolve，进程以 0 退出。
            if interaction.eof() {
                return Ok(CliOutcome::Eof);
            }
            return Err(error.into());
        }
    };
    let entry = credential_entry(provider_id, &credential)?;
    // 交互期间文件可能被其他进程修改。保存前重新验证并合并。
    let mut auth = load_auth()?;
    auth.insert(provider_id.to_string(), entry);
    save_auth(&Value::Object(auth))?;
    // cpo-allow: OAuth 登录 CLI 告知用户凭据已写入的文件路径。
    println!("\nCredentials saved to {AUTH_FILE}");
    Ok(CliOutcome::Done)
}

fn print_usage(providers: &[Arc<dyn Provider>]) {
    let provider_list = providers
        .iter()
        .map(|provider| format!("  {} {}", pad_end_20(provider.id()), provider.name()))
        .collect::<Vec<_>>()
        .join("\n");
    // cpo-allow: 独立 CLI 的帮助与用法输出。
    println!(
        "Usage: kiana-ai <command> [provider]\n\nCommands:\n  login [provider]  Login to an OAuth provider\n  list              List available providers\n\nExample: kiana-ai login anthropic\n\nProviders:\n{provider_list}"
    );
}

/// `main()`：解析 `process.argv.slice(2)` 并执行命令。
///
/// `args` 不含程序名（[`main`] 传的是 `argv[1..]`）；本函数不写 stderr、不退出进程，
/// 只返回 [`CliOutcome`] 或错误——`Error:` 前缀与退出码由 [`main`] 负责。第一个参数为
/// 空串与缺省行为相同。提供商 ID 由 [`login`] 校验。
///
/// TS: `cli.ts#main`
pub async fn run(args: &[String]) -> Result<CliOutcome, CliError> {
    let providers = oauth_providers();
    // TS 的 `if (!command ...)`：空字符串在 JS 里为假，与无参数走同一分支。
    let command = args
        .first()
        .filter(|value| !value.is_empty())
        .map(String::as_str);
    match command {
        None | Some("help") | Some("--help") | Some("-h") => {
            // 用法与 provider 列表都来自同一个 `providers`，所以 help 和 list 的集合
            // 永远一致。
            print_usage(&providers);
            Ok(CliOutcome::Done)
        }
        Some("list") => {
            // 每行无前导空格（usage 里的 provider 行才有两空格）；id 列宽 20 由
            // `pad_end_20` 按 UTF-16 码元补齐。
            for provider in &providers {
                // cpo-allow: 独立 CLI 的 list 命令输出提供商列表。
                println!("{} {}", pad_end_20(provider.id()), provider.name());
            }
            Ok(CliOutcome::Done)
        }
        Some("login") => {
            let provider_id = match args.get(1).filter(|id| !id.is_empty()) {
                Some(id) => id.clone(),
                None => match select_provider(&providers).await? {
                    Some(id) => id,
                    None => return Ok(CliOutcome::Eof),
                },
            };
            login(&provider_id).await
        }
        // 任何其它首参数（包括只差大小写的 `Login`）都是未知命令。
        Some(other) => Err(CliError::new(format!("Unknown command: {other}"))),
    }
}

async fn select_provider(providers: &[Arc<dyn Provider>]) -> Result<Option<String>, CliError> {
    for (index, provider) in providers.iter().enumerate() {
        // cpo-allow: 独立登录 CLI 的交互式提供商选单。
        println!("  {}. {}", index + 1, provider.name());
    }
    let readline = ReadlineInterface::new();
    let question = format!("Enter number (1-{}): ", providers.len());
    let outcome = readline.question(question, InputVisibility::Visible).await;
    readline.close();

    match outcome? {
        QuestionOutcome::Line(line) => parse_int_js(&line)
            .and_then(|number| usize::try_from(number - 1).ok())
            .and_then(|index| providers.get(index))
            .map(|provider| Some(provider.id().to_string()))
            .ok_or_else(|| CliError::new("Unknown provider: ")),
        QuestionOutcome::Closed => Err(closed_error().into()),
        QuestionOutcome::Eof => Ok(None),
    }
}

/// 独立 CLI 入口。普通错误退出码为 1，Ctrl+C 中断为 130。
pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            // cpo-allow: 独立 CLI 向 stderr 报告启动失败并设置退出码。
            eprintln!("Error: {error}");
            std::process::exit(1);
        }
    };
    let outcome = runtime.block_on(async {
        tokio::select! {
            result = run(&args) => Some(result),
            Ok(()) = tokio::signal::ctrl_c() => None,
        }
    });
    // The terminal mode has already been restored by the prompt future. A cancelled
    // prompt's blocking stdin read should not keep the process alive.
    runtime.shutdown_background();
    match outcome {
        Some(Ok(_)) => {}
        Some(Err(error)) => {
            // cpo-allow: 独立 CLI 向 stderr 报告命令失败并设置退出码。
            eprintln!("Error: {}", error.message);
            std::process::exit(1);
        }
        None => std::process::exit(130),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_matches_number_parse_int() {
        assert_eq!(parse_int_js("1"), Some(1));
        assert_eq!(parse_int_js(" 2 "), Some(2));
        assert_eq!(parse_int_js("2.9"), Some(2));
        assert_eq!(parse_int_js("+3"), Some(3));
        assert_eq!(parse_int_js("-1"), Some(-1));
        assert_eq!(parse_int_js("abc"), None);
        assert_eq!(parse_int_js(""), None);
        assert_eq!(parse_int_js("   "), None);
        assert_eq!(parse_int_js("-"), None);
        // JS: Number.parseInt("1e3", 10) === 1
        assert_eq!(parse_int_js("1e3"), Some(1));
    }

    #[test]
    fn pad_end_pads_ids_to_twenty_columns() {
        assert_eq!(pad_end_20("openai"), "openai              ");
        assert_eq!(pad_end_20("openai").len(), 20);
        assert_eq!(
            pad_end_20("a-very-long-provider-id"),
            "a-very-long-provider-id"
        );
    }

    #[test]
    fn oauth_provider_list_matches_the_nine_builtin_oauth_providers() {
        let ids: Vec<String> = oauth_providers()
            .iter()
            .map(|provider| provider.id().to_string())
            .collect();
        // TS `builtinProviders()` 的过滤结果顺序（cli.ts 的编号列表依赖它）。
        assert_eq!(
            ids,
            [
                "anthropic",
                "github-copilot",
                "kimi-coding",
                "meta",
                "openai",
                "openai-codex",
                "openrouter",
                "radius",
                "xai",
            ]
        );
    }

    /// 每个用例一个唯一的临时文件（不依赖 cwd，测试可并行）。
    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        std::env::temp_dir().join(format!(
            "kiana-ai-cli-unit-{name}-{}-{unique}.json",
            std::process::id()
        ))
    }

    fn pretty(value: &Value) -> String {
        kiana_json::js_object::stringify_pretty(value, 2)
    }

    #[test]
    fn load_auth_returns_empty_for_missing_file() {
        let missing = temp_path("missing");
        assert!(load_auth_from(&missing).expect("missing file").is_empty());
    }

    #[test]
    fn load_auth_rejects_non_object_root_without_showing_its_value() {
        let path = temp_path("non-object");
        for source in [r#""sk-not-for-output""#, "null", "[]", "false", "42"] {
            std::fs::write(&path, source).expect("write invalid auth.json");
            let error = load_auth_from(&path).expect_err("invalid credentials");
            assert!(error.message.contains("root field ($)"));
            assert!(error.message.contains("JSON object keyed by provider ID"));
            assert!(!error.message.contains("sk-not-for-output"));
        }
        let _ = std::fs::remove_file(&path);
    }

    /// 现有 API key 和将来的提供商扩展字段都保留。
    #[test]
    fn load_auth_preserves_api_key_entries_and_unknown_fields() {
        let path = temp_path("preserve");
        let text = r#"{"openai":{"type":"api_key","key":"sk-x"},"anthropic":{"type":"oauth","access":"acc","refresh":"ref","expires":1234567890123,"accountId":"acct"}}"#;
        std::fs::write(&path, text).expect("write auth.json");

        let map = load_auth_from(&path).expect("auth entries");
        assert_eq!(map.len(), 2);
        assert_eq!(map["openai"]["type"], "api_key");
        assert_eq!(map["openai"]["key"], "sk-x");
        assert_eq!(map["anthropic"]["accountId"], "acct");
        let _ = std::fs::remove_file(&path);
    }

    /// 回归（critical）：登录写入 `type: "oauth"` 且保留文件中已有条目；键序是当前稳定契约，改动需同步测试。
    #[test]
    fn save_auth_writes_type_tag_and_preserves_other_credentials() {
        let path = temp_path("save");
        let text = r#"{"openai":{"type":"api_key","key":"sk-x"},"anthropic":{"type":"oauth","access":"acc","refresh":"ref","expires":1234567890123}}"#;
        std::fs::write(&path, text).expect("write auth.json");

        let mut auth = load_auth_from(&path).expect("auth entries");
        let credential = OAuthCredential::new("acc-token", "ref-token", 1234567890123.0);
        let entry = credential_entry("anthropic", &credential).expect("credential entry");
        auth.insert("anthropic".into(), entry);
        // 新 provider 追加到末尾（TS `auth[providerId] = credential`）。
        let entry = credential_entry("meta", &credential).expect("credential entry");
        auth.insert("meta".into(), entry);
        save_auth_to(&path, &Value::Object(auth)).expect("save auth.json");

        // JS: JSON.stringify({ openai, anthropic, meta }, null, 2)
        let expected = "{\n  \"openai\": {\n    \"type\": \"api_key\",\n    \"key\": \"sk-x\"\n  },\n  \"anthropic\": {\n    \"type\": \"oauth\",\n    \"refresh\": \"ref-token\",\n    \"access\": \"acc-token\",\n    \"expires\": 1234567890123\n  },\n  \"meta\": {\n    \"type\": \"oauth\",\n    \"refresh\": \"ref-token\",\n    \"access\": \"acc-token\",\n    \"expires\": 1234567890123\n  }\n}";
        assert_eq!(std::fs::read_to_string(&path).expect("read"), expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o177, 0, "credentials require private permissions");
        }
        let _ = std::fs::remove_file(&path);
    }

    /// 回归（minor）：`Credential` 序列化补上 `type` 后，仍按 TS 对象字面量的键序写出。
    #[test]
    fn credential_entry_matches_ts_literal_key_order() {
        let credential = OAuthCredential::new("acc", "ref", 1234567890123.0);

        // anthropic / meta / github-copilot: { type, refresh, access, expires }
        for provider in ["anthropic", "meta", "github-copilot"] {
            assert_eq!(
                pretty(&credential_entry(provider, &credential).expect("entry")),
                "{\n  \"type\": \"oauth\",\n  \"refresh\": \"ref\",\n  \"access\": \"acc\",\n  \"expires\": 1234567890123\n}",
                "{provider}"
            );
        }
        // 其余 6 个: { type, access, refresh, expires }
        for provider in [
            "kimi-coding",
            "openai",
            "openai-codex",
            "openrouter",
            "radius",
            "xai",
        ] {
            assert_eq!(
                pretty(&credential_entry(provider, &credential).expect("entry")),
                "{\n  \"type\": \"oauth\",\n  \"access\": \"acc\",\n  \"refresh\": \"ref\",\n  \"expires\": 1234567890123\n}",
                "{provider}"
            );
        }
    }

    /// 未知字段按 `OAuthCredential::extra` 的顺序跟在 `expires` 之后
    /// （github-copilot 的 `enterpriseUrl`、`availableModelIds`；openai 的 `clientId`、`scopes`）。
    #[test]
    fn credential_entry_keeps_extra_field_order() {
        let mut copilot = OAuthCredential::new("acc", "ref", 1.0);
        copilot.extra.insert(
            "enterpriseUrl".into(),
            Value::String("company.ghe.com".into()),
        );
        copilot.extra.insert(
            "availableModelIds".into(),
            Value::Array(vec![Value::String("gpt-5.4".into())]),
        );
        assert_eq!(
            pretty(&credential_entry("github-copilot", &copilot).expect("entry")),
            "{\n  \"type\": \"oauth\",\n  \"refresh\": \"ref\",\n  \"access\": \"acc\",\n  \"expires\": 1,\n  \"enterpriseUrl\": \"company.ghe.com\",\n  \"availableModelIds\": [\n    \"gpt-5.4\"\n  ]\n}"
        );

        let mut openai = OAuthCredential::new("acc", "ref", 1.0);
        openai
            .extra
            .insert("clientId".into(), Value::String("cid".into()));
        openai.extra.insert(
            "scopes".into(),
            Value::Array(vec![Value::String("openid".into())]),
        );
        assert_eq!(
            pretty(&credential_entry("openai", &openai).expect("entry")),
            "{\n  \"type\": \"oauth\",\n  \"access\": \"acc\",\n  \"refresh\": \"ref\",\n  \"expires\": 1,\n  \"clientId\": \"cid\",\n  \"scopes\": [\n    \"openid\"\n  ]\n}"
        );
    }
}
