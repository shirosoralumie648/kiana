//! Owns the terminal PTY and mediates resize, I/O, and foreground process signals.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::process::Stdio;

use tokio::io::unix::AsyncFd;
use tokio::process::Child;

use super::plan::LaunchPlan;

pub(super) struct Pty {
    master: AsyncFd<File>,
    pub(super) child: Child,
}

impl Pty {
    pub(super) fn spawn(plan: &LaunchPlan) -> io::Result<Self> {
        let (master, slave) = open_pair()?;
        // SAFETY: AsyncFd takes ownership of the File and the descriptor is never replaced.
        let master = unsafe { AsyncFd::register(master) }?;
        resize(&master, plan.cols, plan.rows)?;
        let mut command = plan.command()?;
        command
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: The hook runs in the fresh child with the PTY slave already
        // installed as its stdin. Both libc calls affect only the child session.
        unsafe {
            command.pre_exec(|| {
                check(libc::setsid())?;
                check(libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0))?;
                Ok(())
            });
        }
        Ok(Self {
            child: command.spawn()?,
            master,
        })
    }

    pub(super) fn master(&mut self) -> (&AsyncFd<File>, &mut Child) {
        (&self.master, &mut self.child)
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.child.id().is_some() {
            // Closing the master also hangs up the controlling terminal. Signal
            // a foreground job before kill_on_drop terminates the launcher.
            let _ = signal_foreground(&self.master, libc::SIGHUP);
        }
    }
}

pub(super) fn resize(master: &AsyncFd<File>, cols: u16, rows: u16) -> io::Result<()> {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCSWINSZ reads one winsize through the initialized pointer.
    check(unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ as _, &raw const size) })?;
    Ok(())
}

pub(super) fn signal_foreground(master: &AsyncFd<File>, signal: libc::c_int) -> io::Result<()> {
    // SAFETY: The descriptor belongs to this dedicated terminal. A positive
    // group comes from that same terminal, and a negative kill target is a group.
    unsafe {
        let group = check(libc::tcgetpgrp(master.as_raw_fd()))?;
        if group > 0 {
            check(libc::kill(-group, signal))?;
        }
    }
    Ok(())
}

pub(super) async fn read(master: &AsyncFd<File>, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        let mut guard = master.readable().await?;
        match guard.try_io(|fd| fd.get_ref().read(buf)) {
            // Linux reports EIO after the last slave descriptor closes.
            Ok(Err(error)) if error.raw_os_error() == Some(libc::EIO) => return Ok(0),
            Ok(result) => return result,
            Err(_) => continue,
        }
    }
}

pub(super) async fn write(master: &AsyncFd<File>, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        let mut guard = master.writable().await?;
        match guard.try_io(|fd| fd.get_ref().write(data)) {
            Ok(Ok(0)) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(result) => data = &data[result?..],
            Err(_) => continue,
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn open_pair() -> io::Result<(File, File)> {
    const FLAGS: libc::c_int = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    // SAFETY: A successful posix_openpt transfers ownership of the master.
    // TIOCGPTPEER opens its exact slave, atomically setting close-on-exec.
    unsafe {
        let master = File::from_raw_fd(check(libc::posix_openpt(FLAGS | libc::O_NONBLOCK))?);
        check(libc::grantpt(master.as_raw_fd()))?;
        check(libc::unlockpt(master.as_raw_fd()))?;
        let slave = check(libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, FLAGS))?;
        Ok((master, File::from_raw_fd(slave)))
    }
}

#[cfg(target_os = "macos")]
fn open_pair() -> io::Result<(File, File)> {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty writes both descriptors and its optional pointers are null.
    // Wrap the descriptors immediately so failure during setup closes both.
    unsafe {
        check(libc::openpty(
            &raw mut master,
            &raw mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ))?;
        let (master, slave) = (File::from_raw_fd(master), File::from_raw_fd(slave));
        for file in [&master, &slave] {
            check(libc::fcntl(
                file.as_raw_fd(),
                libc::F_SETFD,
                libc::FD_CLOEXEC,
            ))?;
        }
        let flags = check(libc::fcntl(master.as_raw_fd(), libc::F_GETFL))?;
        check(libc::fcntl(
            master.as_raw_fd(),
            libc::F_SETFL,
            flags | libc::O_NONBLOCK,
        ))?;
        Ok((master, slave))
    }
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}
