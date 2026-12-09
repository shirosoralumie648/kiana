use crate::exec::Signal;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, ChildStdin, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};

/// Serializes the openpty-to-CLOEXEC window on Unix versions without atomic PTY opens.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn spawn_lock() -> std::sync::MutexGuard<'static, ()> {
    static SPAWN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn spawn(command: &mut Command) -> io::Result<Child> {
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _lock = spawn_lock();
    command.spawn()
}

pub fn configure_child(command: &mut Command, controlling_tty: bool) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let parent_pid = std::process::id() as libc::pid_t;
    // SAFETY: the closure only uses async-signal-safe operations before exec.
    unsafe {
        command.pre_exec(move || {
            for signal in 1..32 {
                if signal != libc::SIGKILL && signal != libc::SIGSTOP {
                    libc::signal(signal, libc::SIG_DFL);
                }
            }
            if libc::setsid() == -1
                || (controlling_tty && libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1)
            {
                return Err(io::Error::last_os_error());
            }
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent_pid {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                // Older kernels may not implement close_range. The daemons' pipe
                // and PTY descriptors are already opened CLOEXEC in that case.
                #[cfg(target_os = "linux")]
                libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                );
            }
            let mut mask: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut mask);
            if libc::sigprocmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut()) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Observe termination while leaving the child waitable, so its PID remains reserved.
pub fn observe_exit(pid: u32) -> io::Result<ExitStatus> {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    loop {
        // SAFETY: pid is the owned child, and info points to appropriately sized storage.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if result == 0 {
            // SAFETY: waitid reported a child exit and initialized siginfo for SIGCHLD.
            let (code, status) = unsafe {
                let info = info.assume_init();
                (info.si_code, info.si_status())
            };
            let raw = match code {
                libc::CLD_EXITED => status << 8,
                libc::CLD_KILLED => status,
                libc::CLD_DUMPED => status | 0x80,
                _ => return Err(io::Error::other("waitid did not report process exit")),
            };
            return Ok(ExitStatus::from_raw(raw));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Signal the process group while its leader's PID is still reserved.
pub fn signal_tree(pid: u32, signal: Signal, terminal: Option<&File>) -> io::Result<()> {
    let pid = i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 1)
        .ok_or_else(|| crate::sys::synthetic("ESRCH"))?;
    let signal = match signal {
        Signal::Interrupt => libc::SIGINT,
        Signal::Terminate => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: the caller holds the group's lifecycle lock, excluding reaping of the
    // leader. The terminal master is owned by the group and belongs to this child.
    unsafe {
        if let Some(terminal) = terminal {
            let foreground = libc::tcgetpgrp(terminal.as_raw_fd());
            if foreground > 1 && foreground != pid && libc::getsid(foreground) == pid {
                libc::kill(-foreground, signal);
            }
        }
        if libc::kill(-pid, signal) == 0 || libc::kill(pid, signal) == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

pub fn write_stdin(stdin: &mut ChildStdin, mut bytes: &[u8], stop: &AtomicBool) -> io::Result<()> {
    let fd = stdin.as_raw_fd();
    // SAFETY: stdin owns this descriptor for the duration of the write.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags == -1 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    while !bytes.is_empty() && !stop.load(Ordering::Relaxed) {
        match stdin.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(length) => bytes = &bytes[length..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                let mut target = libc::pollfd {
                    fd,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: target is valid for one pollfd, and fd remains open.
                if unsafe { libc::poll(&mut target, 1, 100) } == -1 {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
