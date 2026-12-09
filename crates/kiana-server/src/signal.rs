//! Restorable Unix shutdown signal handlers backed by a nonblocking self-pipe.
//!
//! Each signal has one active registration. Registration publishes a process-lifetime pipe
//! descriptor before installing the handler. Restoration clears that slot before restoring
//! the previous disposition, so subsequent signals reach the original handler or default action.
//! The signal handler preserves `errno` and attempts a single async-signal-safe write. A pending
//! byte is sufficient to wake the async task, so a full pipe can coalesce repeated notifications.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use std::sync::atomic::{AtomicI32, Ordering};

/// 本单元用到的信号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignalKind {
    /// SIGTERM。
    Term,
    /// SIGHUP（非 win32）。
    Hup,
}

impl SignalKind {
    /// 信号编号。
    pub(crate) fn number(self) -> libc::c_int {
        match self {
            SignalKind::Term => libc::SIGTERM,
            SignalKind::Hup => libc::SIGHUP,
        }
    }
}

/// SIGHUP(1)/SIGTERM(15) 都落在这个范围内；槽位按信号号索引。
const WAKE_FD_SLOTS: usize = 32;

/// 每个信号号一个写端 fd（-1 = 未注册）。信号处理器只能访问静态数据。
static WAKE_FDS: [AtomicI32; WAKE_FD_SLOTS] = [const { AtomicI32::new(-1) }; WAKE_FD_SLOTS];

/// 信号处理器本体：只做 async-signal-safe 的单字节 `write`。
extern "C" fn wake(signal: libc::c_int) {
    let slot = signal as usize;
    if slot >= WAKE_FD_SLOTS {
        return;
    }
    // A published descriptor stays valid for the lifetime of the process.
    let fd = WAKE_FDS[slot].load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    let byte = 1u8;
    // SAFETY: the byte is readable, the pipe is nonblocking, and the calls are signal-safe.
    unsafe {
        let saved = errno::errno();
        libc::write(fd, std::ptr::addr_of!(byte).cast(), 1);
        errno::set_errno(saved);
    }
}

/// 一次注册的全部产物：清理所需的旧处置 + 唤醒管道的两端。
pub(crate) struct Registration {
    /// 信号编号。
    pub(crate) signal_number: libc::c_int,
    /// Disposition to restore during cleanup.
    pub(crate) previous: libc::sigaction,
    /// 管道读端（交给 `AsyncFd`）。
    pub(crate) read_end: OwnedFd,
    /// Cloned pipe writer retained by the listener task.
    pub(crate) write_end: OwnedFd,
}

/// Installs a handler for a signal and returns `None` if registration fails.
pub(crate) fn register(kind: SignalKind) -> Option<Registration> {
    let signal_number = kind.number();
    let slot = signal_number as usize;
    if slot >= WAKE_FD_SLOTS {
        return None;
    }
    static PIPES: [std::sync::OnceLock<(OwnedFd, OwnedFd)>; WAKE_FD_SLOTS] =
        [const { std::sync::OnceLock::new() }; WAKE_FD_SLOTS];
    let pipe = &PIPES[slot];
    if pipe.get().is_none() {
        let _ = pipe.set(wake_pipe().ok()?);
    }
    let (reader, writer) = pipe.get()?;
    let read_end = reader.try_clone().ok()?;
    let write_end = writer.try_clone().ok()?;
    // SAFETY: a zeroed sigaction is valid storage for initialization.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = wake as *const () as usize;
    action.sa_flags = libc::SA_RESTART;
    // SAFETY: action.sa_mask is live and writable.
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
    }
    // 先发布写端再安装处理器：安装与发布之间到达的信号不会丢（处理器读到 fd）。
    WAKE_FDS[slot].store(writer.as_raw_fd(), Ordering::SeqCst);
    // SAFETY: an all-zero sigaction is valid output storage.
    let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: the new action is initialized, and previous is writable.
    if unsafe { libc::sigaction(signal_number, &action, &mut previous) } != 0 {
        WAKE_FDS[slot].store(-1, Ordering::SeqCst);
        return None;
    }
    Some(Registration {
        signal_number,
        previous,
        read_end,
        write_end,
    })
}

/// Restores the previous signal disposition while any active shutdown task runs to completion.
pub(crate) fn restore(signal_number: libc::c_int, previous: libc::sigaction) {
    let slot = signal_number as usize;
    if slot >= WAKE_FD_SLOTS {
        return;
    }
    // 先断开处理器与写端的关联，再还原处置：还原之后到达的信号走默认动作。
    WAKE_FDS[slot].store(-1, Ordering::SeqCst);
    // SAFETY: previous came from sigaction, and a null output pointer discards the old action.
    unsafe {
        libc::sigaction(signal_number, &previous, std::ptr::null_mut());
    }
}

/// 等信号处理器写入一个字节（或 EOF/读错误）。返回即表示“处理器已触发”。
///
/// 一次 `read` 使用 8 字节缓冲（信号处理器每次只写 1 字节，因此一次调用通常只取到其中
/// 一部分）；只要有任意结果就返回，不做字节计数。返回类型是 `()`：调用方无法区分“真的
/// 收到了信号字节”“读到 EOF”与“读失败”——三者都意味着等待结束。`would_block` 表示
/// readiness 已不再成立，循环回到 `readable().await` 重新等待。
pub(crate) async fn read_wake_byte(reader: &tokio::io::unix::AsyncFd<OwnedFd>) {
    let mut byte = [0u8; 8];
    loop {
        let mut ready = match reader.readable().await {
            Ok(ready) => ready,
            Err(_) => return,
        };
        let result = ready.try_io(|inner| {
            // SAFETY: inner owns an open descriptor and byte is writable for byte.len() bytes.
            let written =
                unsafe { libc::read(inner.as_raw_fd(), byte.as_mut_ptr().cast(), byte.len()) };
            if written < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(written)
            }
        });
        match result {
            // 读到 ≥1 字节（或 EOF）都是“读端已就绪”的终态。
            Ok(Ok(_)) => return,
            Ok(Err(_)) => return,
            Err(_would_block) => continue,
        }
    }
}

fn wake_pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: fds provides writable space for both descriptor outputs.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `pipe` 成功时两个 fd 都归本函数所有。
    let read_end = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    // SAFETY: the second descriptor is open, distinct, and has no other owner.
    let write_end = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    // 两端都必须非阻塞：tokio 的 `AsyncFd` 要求 fd 处于非阻塞模式（其类型文档明说），
    // 而写端由信号处理器写，也可能因管道满被内核拒绝。CLOEXEC 防止 fork+exec 泄漏。
    for fd in [&read_end, &write_end] {
        set_nonblocking_cloexec(fd.as_raw_fd())?;
    }
    Ok((read_end, write_end))
}

/// 给 fd 同时设置 `O_NONBLOCK` 与 `FD_CLOEXEC`（各用一次 `F_GETFL`/`F_SETFL` 与
/// `F_GETFD`/`F_SETFD`）。任何一步失败都返回 `last_os_error()`，调用方（`wake_pipe`）
/// 随之丢弃已创建的 `OwnedFd`（`?` 让它们析构并关闭）。
fn set_nonblocking_cloexec(fd: libc::c_int) -> std::io::Result<()> {
    // SAFETY: F_GETFL takes a descriptor and requires no variadic argument.
    let status = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if status < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: F_SETFL takes the integer status flags returned by F_GETFL.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, status | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: F_GETFD takes a descriptor and requires no variadic argument.
    let descriptor = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: F_SETFD takes the integer descriptor flags returned by F_GETFD.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, descriptor | libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod pipe_lifetime_tests {
    use super::*;

    #[test]
    fn registrations_keep_the_signal_fd_and_preserve_errno_on_a_full_pipe() {
        let signal = SignalKind::Hup.number();
        let slot = &WAKE_FDS[signal as usize];
        let first = register(SignalKind::Hup).unwrap();
        let fd = slot.load(Ordering::SeqCst);
        restore(signal, first.previous);
        drop(first);
        let second = register(SignalKind::Hup).unwrap();
        assert_eq!(slot.load(Ordering::SeqCst), fd);
        let byte = 0u8;
        // SAFETY: fd names the live pipe writer and byte is readable for one byte.
        while unsafe { libc::write(fd, std::ptr::addr_of!(byte).cast(), 1) } == 1 {}
        errno::set_errno(errno::Errno(libc::ENOENT));
        wake(signal);
        assert_eq!(errno::errno(), errno::Errno(libc::ENOENT));
        restore(signal, second.previous);
        let mut bytes = [0u8; 256];
        // SAFETY: second owns the reader and bytes is writable for its full length.
        while unsafe {
            libc::read(
                second.read_end.as_raw_fd(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        } > 0
        {}
    }
}
