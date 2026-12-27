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

/// 非 TTY stdin 尚未关闭时给出的提示（只写 stderr，不污染 stdout / JSON 输出）。
const STDIN_WAITING_HINT: &str = "Reading additional input from stdin. Close stdin to start the turn (or redirect with < /dev/null).";
/// 已给问题但 3 秒内没有任何 stdin 字节时的提示。
const STDIN_FIRST_BYTE_TIMEOUT_HINT: &str = "No input on stdin after 3s; starting without it. Close stdin or use < /dev/null to skip this wait.";
/// 已给问题时等待 stdin 第一个字节的上限（#463）。
const STDIN_FIRST_BYTE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
/// 零超时轮询间隔：只探测首个字节，不消费任何字节。
const STDIN_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// `readPipedStdin()`：TTY → `None`；否则读尽 stdin 并 `trim()`，空串 → `None`。
///
/// `has_cli_prompt` 为 true（命令行已经给了问题）且 stdin 是空管道、写端未关时：
/// 先在 stderr 说明正在等 stdin，最多等 [`STDIN_FIRST_BYTE_TIMEOUT`] 第一个字节，
/// 超时仍无数据就直接开始；一旦 3 秒内来了第一个字节，照常读完到 EOF 再开始，
/// 后续慢慢写入的数据不会中途截断（#463）。
pub(super) async fn read_piped_stdin(output: &Output, has_cli_prompt: bool) -> PipedStdin {
    if std::io::stdin().is_terminal() {
        return PipedStdin::Content(None);
    }
    // `promptConfirm` 的 readline 已经消费过一行：只有流还没走到 EOF 时，
    // `readPipedStdin` 才能等到 `end`（见 [`PROMPT_CONSUMED_STDIN`]）。
    let prompt_consumed = PROMPT_CONSUMED_STDIN.swap(false, Ordering::SeqCst);
    if prompt_consumed {
        let read = tokio::task::spawn_blocking(|| {
            if stdin_reached_eof() {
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
        return PipedStdin::Content((!trimmed.is_empty()).then(|| trimmed.to_string()));
    }

    if !stdin_readable_or_eof() {
        output.write_line_stderr(STDIN_WAITING_HINT);
        let timeout = has_cli_prompt.then_some(STDIN_FIRST_BYTE_TIMEOUT);
        if !wait_for_stdin_data(timeout).await {
            output.write_line_stderr(STDIN_FIRST_BYTE_TIMEOUT_HINT);
            return PipedStdin::Content(None);
        }
    }

    let read = tokio::task::spawn_blocking(|| {
        let mut buffer = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut buffer);
        String::from_utf8_lossy(&buffer).into_owned()
    })
    .await
    .unwrap_or_default();
    let trimmed = kiana_tui::text::trim_js(&read);
    PipedStdin::Content((!trimmed.is_empty()).then(|| trimmed.to_string()))
}

/// 轮询等待 stdin 出现首个字节或到达 EOF（不消费字节）。
///
/// 返回 `true` 表示可以进入阻塞 `read_to_end`；`false` 表示 `timeout` 内一直没数据。
async fn wait_for_stdin_data(timeout: Option<std::time::Duration>) -> bool {
    wait_for_data_with(timeout, stdin_readable_or_eof).await
}

async fn wait_for_data_with<F>(timeout: Option<std::time::Duration>, mut ready: F) -> bool
where
    F: FnMut() -> bool,
{
    let deadline = timeout.map(|duration| tokio::time::Instant::now() + duration);
    loop {
        if ready() {
            return true;
        }
        if deadline.is_some_and(|limit| tokio::time::Instant::now() >= limit) {
            return false;
        }
        tokio::time::sleep(STDIN_POLL_INTERVAL).await;
    }
}

/// stdin 当前是否已有可读字节或已到达 EOF。
///
/// Unix 用零超时 `poll(2)`：不消费管道里的字节，因此 3 秒内到达的数据之后仍会完整读走；
/// 非 Unix 平台没有同样的零超时探测，退化为直接读取（不打印等待提示、不超时放弃）。
#[cfg(unix)]
fn stdin_readable_or_eof() -> bool {
    use std::os::fd::AsRawFd;

    fd_readable_or_eof(std::io::stdin().as_raw_fd())
}

#[cfg(not(unix))]
fn stdin_readable_or_eof() -> bool {
    true
}

/// `poll(2)` 报告 `POLLIN`（有数据）或 `POLLHUP`/`POLLERR`/`POLLNVAL`（写端已关/异常）。
///
/// 普通文件或重定向 `< file` 总是 `POLLIN`；空管道且写端打开时返回 0（不可读）。
#[cfg(unix)]
pub(super) fn fd_readable_or_eof(fd: std::os::fd::RawFd) -> bool {
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `descriptor` 是调用期间有效的单个 `pollfd`。
    let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
    ready > 0
        && descriptor.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::time::Duration;

    #[tokio::test]
    async fn empty_open_pipe_times_out_without_consuming_stdin() {
        let (read_end, write_end) = std::io::pipe().unwrap();
        assert!(!fd_readable_or_eof(read_end.as_raw_fd()));
        let ready = wait_for_data_with(Some(Duration::from_millis(200)), || {
            fd_readable_or_eof(read_end.as_raw_fd())
        })
        .await;
        assert!(!ready);
        // Timeout left nothing consumed and did not block the pipe: closing writer yields EOF.
        drop(write_end);
        assert!(fd_readable_or_eof(read_end.as_raw_fd()));
    }

    #[tokio::test]
    async fn pipe_with_delayed_first_chunk_becomes_readable_and_keeps_bytes() {
        let (mut read_end, mut write_end) = std::io::pipe().unwrap();
        assert!(!fd_readable_or_eof(read_end.as_raw_fd()));
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            std::io::Write::write_all(&mut write_end, b"hello\nworld\n").unwrap();
            std::thread::sleep(Duration::from_millis(200));
            std::io::Write::write_all(&mut write_end, b"tail\n").unwrap();
            drop(write_end);
        });
        assert!(
            wait_for_data_with(Some(Duration::from_secs(2)), || {
                fd_readable_or_eof(read_end.as_raw_fd())
            })
            .await
        );
        // First byte is available, so the blocking read_to_end path reads everything up to EOF.
        let mut buffer = Vec::new();
        std::io::Read::read_to_end(&mut read_end, &mut buffer).unwrap();
        writer.join().unwrap();
        assert_eq!(String::from_utf8_lossy(&buffer), "hello\nworld\ntail\n");
    }

    #[test]
    fn closed_pipe_is_immediately_readable_or_eof() {
        let (read_end, write_end) = std::io::pipe().unwrap();
        drop(write_end);
        assert!(fd_readable_or_eof(read_end.as_raw_fd()));
        assert!(fd_reached_eof(read_end.as_raw_fd()));
    }
}
