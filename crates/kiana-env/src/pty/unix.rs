//! Unix 平台层：直接封装 `openpty`、`setsid`、`TIOCSCTTY`、`TIOCSWINSZ`、`tcgetpgrp`、`poll`
//! 等 libc 调用。
//!
//! 这里的 `unsafe` 都是对 libc 的 FFI。每个调用点的 SAFETY 注释说明它依赖的指针/描述符
//! 有效性与所有权；调用方必须保证传入的 `File` 在调用期间存活（`Terminal` 用 `Arc` 持有
//! master，引用不会超过调用期）。
//!
//! 读写都依赖 master 上设置的 `O_NONBLOCK`：系统调用返回 `WouldBlock` 时用 `poll` 等待，
//! 从而能在等待间隙检查停止标志，而不是永久阻塞。
use super::PtyRequest;
use crate::sys;
use std::fs::File;
use std::io::{self, Read, Write};
#[cfg(not(any(target_os = "linux", target_os = "android")))]
use std::os::fd::OwnedFd;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

// libc 失败时返回 -1 并设置 errno，其余取值原样返回；调用点统一用 `?` 传播。
fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

// 内核的 `winsize` 只使用行列；像素尺寸字段置 0 表示未知。
fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// 改变内核记录的终端尺寸；内核随后向终端的前台进程组发送 `SIGWINCH`。
pub fn set_size(master: &File, cols: u16, rows: u16) -> io::Result<()> {
    let size = winsize(cols, rows);
    // SAFETY: TIOCSWINSZ reads one winsize from a valid pointer.
    check(unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ as _, &size) })?;
    Ok(())
}

/// The terminal's foreground process group.
pub fn foreground(master: &File) -> io::Result<libc::pid_t> {
    // SAFETY: tcgetpgrp on a descriptor the terminal owns.
    let group = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
    if group < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(group)
    }
}

/// A process's name, if it still runs and the system tells.
///
/// macOS：`proc_name` 最多写 `buffer.len()` 字节并返回写入长度；返回非正数表示取不到。
#[cfg(target_vendor = "apple")]
pub fn process_name(pid: libc::pid_t) -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: proc_name writes at most `buffer.len()` bytes and returns how many.
    let length = unsafe { libc::proc_name(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    (length > 0).then(|| String::from_utf8_lossy(&buffer[..length as usize]).into_owned())
}

/// Linux/Android：读 `/proc/<pid>/comm` 并去掉行尾换行；进程已退出或文件不可读时返回 `None`。
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn process_name(pid: libc::pid_t) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_string()).filter(|name| !name.is_empty())
}

/// 其它 Unix 没有可移植的取进程名方式，返回 `None`（对应 `ptyForeground` 的 `name: null`）。
#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
pub fn process_name(_pid: libc::pid_t) -> Option<String> {
    None
}

/// 给描述符加上 `FD_CLOEXEC`，避免 fork/exec 后子进程额外继承 master/slave。
/// 子进程的 stdin/stdout/stderr 由 `Stdio` 复制并显式传入，不受此标志影响。
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn cloexec(fd: libc::c_int) -> io::Result<()> {
    // SAFETY: fcntl on a descriptor this function's caller owns.
    unsafe {
        let flags = check(libc::fcntl(fd, libc::F_GETFD))?;
        check(libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC))?;
    }
    Ok(())
}

/// 无 `argv` 时的选择顺序：请求 `env.SHELL` → 守护进程自身的 `SHELL` → `/bin/sh`；
/// 前两者还要求非空且路径存在（`sys::path_exists`）。
pub(crate) fn default_program(env: &serde_json::Map<String, Value>) -> String {
    env.get("SHELL")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| std::env::var("SHELL").ok())
        .filter(|shell| !shell.is_empty() && sys::path_exists(shell))
        .unwrap_or_else(|| "/bin/sh".into())
}

#[expect(
    clippy::disallowed_methods,
    reason = "kiana-env 不依赖 kiana-core；PTY 子进程需保留参数与终端设置语义"
)]
fn command(request: &PtyRequest, program: &str) -> Command {
    let mut command = Command::new(program);
    if let Some(argv) = &request.argv {
        command.args(&argv[1..]);
    } else {
        // A leading dash asks the shell to read its login profile.
        let name = program.rsplit('/').next().unwrap_or("sh");
        command.arg0(format!("-{name}"));
    }
    command
}

/// Open both PTY descriptors with close-on-exec set from the moment of creation.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_pair(cols: u16, rows: u16) -> io::Result<(File, File)> {
    const FLAGS: libc::c_int = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    // SAFETY: each successful open returns a fresh descriptor transferred to its File.
    let (master, slave) = unsafe {
        let master = File::from_raw_fd(check(libc::posix_openpt(FLAGS | libc::O_NONBLOCK))?);
        let fd = master.as_raw_fd();
        check(libc::grantpt(fd))?;
        check(libc::unlockpt(fd))?;
        let mut name = [0; 1024];
        let error = libc::ptsname_r(fd, name.as_mut_ptr(), name.len());
        if error != 0 {
            return Err(if error == -1 {
                io::Error::last_os_error()
            } else {
                io::Error::from_raw_os_error(error)
            });
        }
        let slave = File::from_raw_fd(check(libc::open(name.as_ptr(), FLAGS))?);
        (master, slave)
    };
    set_size(&master, cols, rows)?;
    Ok((master, slave))
}

/// openpty cannot set FD_CLOEXEC atomically on older Unix. The caller holds
/// the daemon-wide spawn lock until both descriptors are protected.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn open_pair(cols: u16, rows: u16) -> io::Result<(File, File)> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = winsize(cols, rows);
    // SAFETY: openpty writes two descriptors, leaving the unused output pointers null.
    check(unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    })?;
    // SAFETY: take ownership of both descriptors before any fallible setup.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    cloexec(master.as_raw_fd())?;
    cloexec(slave.as_raw_fd())?;
    // SAFETY: fcntl acts on the master's live descriptor.
    unsafe {
        let fd = master.as_raw_fd();
        let flags = check(libc::fcntl(fd, libc::F_GETFL))?;
        check(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK))?;
    }
    Ok((File::from(master), File::from(slave)))
}

/// Configure both descriptors before spawning, so any failure closes them
/// without leaving a process running.
pub fn spawn(request: &PtyRequest, program: &str) -> io::Result<(File, Child)> {
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _lock = sys::spawn_lock();
    let (master, slave) = open_pair(request.cols, request.rows)?;
    let mut command = command(request, program);
    command
        .current_dir(&request.cwd)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    if !request.inherit_env {
        command.env_clear();
    }
    for (key, value) in &request.env {
        if let Some(value) = value.as_str() {
            command.env(key, value);
        }
    }
    sys::configure_child(&mut command, true);
    // On non-Linux Unix, we already hold the lock also taken by sys::spawn.
    Ok((master, command.spawn()?))
}

pub(super) fn probe() -> io::Result<()> {
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _lock = sys::spawn_lock();
    open_pair(80, 24).map(drop)
}

/// 等待 `fd` 就绪，最多 100 ms，返回是否已就绪。
///
/// `poll` 被信号中断（`EINTR`）时返回 `Ok(false)`，让调用方回到循环顶部检查停止标志；
/// 其它错误原样返回。固定 100 ms 超时保证阻塞等待也能定期观察 `stop`。
fn poll(fd: libc::c_int, events: libc::c_short) -> io::Result<bool> {
    poll_for(fd, events, 100)
}

fn poll_for(fd: libc::c_int, events: libc::c_short, timeout_ms: i32) -> io::Result<bool> {
    let mut poll = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    let ready = unsafe { libc::poll(&mut poll, 1, timeout_ms) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(error)
        };
    }
    Ok(ready > 0)
}

pub(super) fn read_once(master: &File, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let timeout_ms = i32::try_from(remaining.as_millis().max(1)).unwrap_or(i32::MAX);
        if !poll_for(master.as_raw_fd(), libc::POLLIN, timeout_ms)? {
            continue;
        }
        match (&*master).read(buffer) {
            Err(error) if error.raw_os_error() == Some(libc::EIO) => return Ok(0),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            result => return result,
        }
    }
}

/// Read until the terminal closes (Linux reports `EIO` once no program holds it), `on_data` returns false, or
/// `stop` is set.
///
/// 每轮先 `poll` 可读（超时就回去检查 `stop`），再读最多 64 KiB。`on_data` 返回 `false`
/// （上层通道已关闭）或终端关闭（`Ok(0)` / `EIO`）时结束；`WouldBlock`/`EINTR` 则继续尝试。
/// 本函数不向外传播错误：读取线程的职责只是把字节送走，读失败等同于终端结束。
pub fn read(master: &File, stop: &AtomicBool, mut on_data: impl FnMut(&[u8]) -> bool) {
    let mut buffer = vec![0u8; 64 * 1024];
    while !stop.load(Ordering::SeqCst) {
        match poll(master.as_raw_fd(), libc::POLLIN) {
            // poll 超时：回到循环顶部检查 stop。
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => return,
        }
        match (&*master).read(&mut buffer) {
            // 所有持有 slave 的进程都关闭了终端。
            Ok(0) => return,
            Ok(read) => {
                if !on_data(&buffer[..read]) {
                    return;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            // Linux 在最后一个 slave 关闭后返回 EIO；其它 IO 错误同样按结束处理。
            Err(_) => return,
        }
    }
}

/// Write all of `bytes`, waiting while the program does not read its input; false once the terminal is gone.
///
/// master 是非阻塞的：一次 `write` 可能只写一部分，剩余部分继续写；`WouldBlock` 时用
/// `poll(POLLOUT)` 等最多 100 ms。`stop` 置位、写 0 字节或真实 IO 错误时返回 `false`。
pub fn write_all(master: &File, mut bytes: &[u8], stop: &AtomicBool) -> bool {
    while !bytes.is_empty() {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        match (&*master).write(bytes) {
            // 写 0 字节说明终端已关闭。
            Ok(0) => return false,
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                // 程序暂时不读输入：等可写；poll 出错说明终端已不可用。
                if poll(master.as_raw_fd(), libc::POLLOUT).is_err() {
                    return false;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pty_descriptors_are_close_on_exec_and_only_the_master_is_nonblocking() {
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _lock = sys::spawn_lock();
        let (master, slave) = open_pair(80, 24).unwrap();
        for descriptor in [&master, &slave] {
            // SAFETY: the descriptor is borrowed from its live File.
            let flags =
                check(unsafe { libc::fcntl(descriptor.as_raw_fd(), libc::F_GETFD) }).unwrap();
            assert_ne!(flags & libc::FD_CLOEXEC, 0);
        }
        // SAFETY: both Files own valid descriptors.
        let (master_flags, slave_flags) = unsafe {
            (
                check(libc::fcntl(master.as_raw_fd(), libc::F_GETFL)).unwrap(),
                check(libc::fcntl(slave.as_raw_fd(), libc::F_GETFL)).unwrap(),
            )
        };
        assert_ne!(master_flags & libc::O_NONBLOCK, 0);
        assert_eq!(slave_flags & libc::O_NONBLOCK, 0);
    }
}
