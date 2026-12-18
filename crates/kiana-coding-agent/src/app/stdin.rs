//! 协调管道输入和交互确认对 stdin 的使用，区分没有管道、已消费和到达 EOF 的情况。

use crate::cli::setup::Output;
use std::io::{IsTerminal, Read};
use std::sync::atomic::{AtomicBool, Ordering};

/// `promptConfirm` 是否已通过 `readline` 消费并关闭了管道 stdin。
///
/// TS 的 `promptConfirm` 在回答后调用 `rl.close()`：readline 暂停 `process.stdin`，
/// 并把首个数据块中行终止符之后的字节留在内部缓冲区里丢弃。之后 `readPipedStdin`
/// 挂 `data`/`end` 监听器并 `resume()`：
/// - 流尚未读到 EOF（管道里还有数据，或写端仍然打开）→ 读取剩余内容后 resolve，
///   `main` 继续启动流程；
/// - EOF 在监听器挂上之前就已经发生 → `end` 不会再次触发，promise 永不 resolve，
///   Node 事件循环耗尽后进程静默退出 0。
///
/// 标记只在 stdin 不是 TTY 时置位；[`read_piped_stdin`] 消费后清零。
static PROMPT_CONSUMED_STDIN: AtomicBool = AtomicBool::new(false);

/// Node 从管道读取的数据块大小（`libuv` 的 64 KiB 读缓冲）。
const READLINE_CHUNK_BYTES: usize = 65_536;

/// [`read_piped_stdin`] 的结果。
pub(super) enum PipedStdin {
    /// 读到（可能为空）的 stdin 内容：`None` 等价 TS 的 `undefined`。
    Content(Option<String>),
    /// stdin 在 [`prompt_confirm`] 之后已经 EOF：TS 的 `readPipedStdin` 永不 resolve。
    ClosedByPrompt,
}

/// `readPipedStdin()`：TTY → `None`；否则读尽 stdin 并 `trim()`，空串 → `None`。
pub(super) async fn read_piped_stdin() -> PipedStdin {
    if std::io::stdin().is_terminal() {
        return PipedStdin::Content(None);
    }
    // `promptConfirm` 的 readline 已经消费过一行：只有流还没走到 EOF 时，
    // `readPipedStdin` 才能等到 `end`（见 [`PROMPT_CONSUMED_STDIN`]）。
    let prompt_consumed = PROMPT_CONSUMED_STDIN.swap(false, Ordering::SeqCst);
    let read = tokio::task::spawn_blocking(move || {
        if prompt_consumed && stdin_reached_eof() {
            return None;
        }
        let mut buffer = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut buffer);
        Some(String::from_utf8_lossy(&buffer).into_owned())
    })
    .await;
    let data = match read {
        Ok(Some(data)) => data,
        // EOF 早于监听器：TS 的 promise 永不 resolve，调用方按进程退出语义返回 0。
        Ok(None) => return PipedStdin::ClosedByPrompt,
        // 阻塞任务 panic 时保持旧的“空 stdin”行为。
        Err(_) => String::new(),
    };
    let trimmed = kiana_tui::text::trim_js(&data);
    PipedStdin::Content((!trimmed.is_empty()).then(|| trimmed.to_string()))
}

/// 管道 stdin 是否已经到达 EOF 且没有待读数据。
///
/// 零超时 `poll(2)`：`POLLIN` 说明还有可读数据（即使写端已关闭也要继续读）；
/// 只有 `POLLHUP`/`POLLERR`/`POLLNVAL` 而没有 `POLLIN` 才等价于 Node 已经发出
/// `end`。`poll` 返回 0（写端仍打开、暂无数据）不算 EOF —— TS 此时也会挂上监听器
/// 继续等待后续数据或迟到的 EOF。
#[cfg(unix)]
fn stdin_reached_eof() -> bool {
    use std::os::fd::AsRawFd;

    fd_reached_eof(std::io::stdin().as_raw_fd())
}

/// [`stdin_reached_eof`] 的 fd 版本（便于用管道/文件做单元测试）。
///
/// 普通文件（`kiana ... < file`）的 `poll(2)` 总是报告可读，EOF 只能通过文件偏移
/// 判断：当前偏移已到文件末尾时，Node 的流在之后的事件循环轮次里必然已经发出
/// `end`；仍有剩余字节时则继续读取。
#[cfg(unix)]
pub(super) fn fd_reached_eof(fd: std::os::fd::RawFd) -> bool {
    // SAFETY: `stat` 只在调用成功后读取。
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` 有效，`stat` 指向可写内存。
    if unsafe { libc::fstat(fd, &mut stat) } == 0 && stat.st_mode & libc::S_IFMT == libc::S_IFREG {
        // SAFETY: `SEEK_CUR` 只查询当前偏移，不移动文件指针。
        let offset = unsafe { libc::lseek(fd, 0, libc::SEEK_CUR) };
        return offset >= 0 && offset >= stat.st_size;
    }

    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `descriptor` 是调用期间有效的单个 `pollfd`。
    let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
    ready > 0
        && descriptor.revents & libc::POLLIN == 0
        && descriptor.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
}

/// 非 Unix 平台没有零超时 `poll(2)`：不预判 EOF，总是继续读取 stdin。
#[cfg(not(unix))]
fn stdin_reached_eof() -> bool {
    false
}

pub(super) fn reset_prompt_stdin() {
    PROMPT_CONSUMED_STDIN.store(false, Ordering::SeqCst);
}

/// `promptConfirm(message)`：读一行 stdin，`y`/`yes` 为真。
///
/// TS 用 `readline.createInterface().question()`：stdin 关闭（EOF）时回调**永远不会**
/// 被调用，Node 的事件循环自然耗尽并以 0 退出。因此 Rust 侧用 [`Option`] 表达“没有
/// 答案”，调用方不得再打印 `Aborted.`。
pub(super) async fn prompt_confirm(message: &str, output: &Output) -> Option<bool> {
    output.write_stdout(&format!("{message} [y/N] "));
    let stdin_is_terminal = std::io::stdin().is_terminal();
    let line = tokio::task::spawn_blocking(read_readline_line)
        .await
        .unwrap_or_default()?;
    // TS 的 `rl.close()` 暂停了管道 stdin；随后 `readPipedStdin` 只在 EOF 尚未
    // 发生时才可能 resolve（TTY 上 readline 只是暂停，不置位）。
    if !stdin_is_terminal {
        PROMPT_CONSUMED_STDIN.store(true, Ordering::SeqCst);
    }
    let answer = line.to_lowercase();
    Some(answer == "y" || answer == "yes")
}

/// Node `readline` 的“一行”语义。
///
/// `rl.question()` 的回调只在收到行终止符时触发：`\n`、`\r`、`\r\n` 都结束一行；
/// 若流在终止符之前 EOF，readline 丢弃缓冲区里的残留字节，回调**永远不会**被调用
/// （调用方据此静默退出 0）。返回的行不含终止符。
///
/// 读取按 Node 管道的数据块大小（64 KiB）进行：readline 会把同一个数据块里行终止符
/// 之后的字节存入内部缓冲，`rl.close()` 时一并丢弃；之后的 [`read_piped_stdin`]
/// 只能看到尚未从管道读出的剩余数据。逐字节读取会把同一块里的剩余内容留给
/// `readPipedStdin`，与 TS 不符。
fn read_readline_line() -> Option<String> {
    let mut stdin = std::io::stdin().lock();
    let mut bytes: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; READLINE_CHUNK_BYTES];
    loop {
        let read = match stdin.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(read) => read,
        };
        let slice = &chunk[..read];
        if let Some(position) = slice
            .iter()
            .position(|byte| *byte == b'\n' || *byte == b'\r')
        {
            bytes.extend_from_slice(&slice[..position]);
            // 终止符之后的同一块数据随 `rl.close()` 丢弃。
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        bytes.extend_from_slice(slice);
    }
}
