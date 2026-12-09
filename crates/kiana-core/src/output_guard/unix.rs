use std::fs::File;
use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::OUTPUT_TIMEOUT;

pub(super) struct Redirect {
    original: Option<Arc<File>>,
}

impl Redirect {
    pub(super) fn take_over() -> io::Result<Self> {
        let original = if same_pipe(libc::STDOUT_FILENO, libc::STDERR_FILENO) {
            // The host may have already redirected both streams to its console pipe.
            // Retaining a new writer for it would prevent its shutdown drain seeing EOF.
            Ok(None)
        } else {
            duplicate(libc::STDOUT_FILENO).map(Arc::new).map(Some)
        };
        if let Err(error) = replace(libc::STDERR_FILENO, libc::STDOUT_FILENO) {
            // SAFETY: This process owns its standard descriptor. If we cannot
            // redirect ordinary writes, close their path to the protocol stream.
            unsafe { libc::close(libc::STDOUT_FILENO) };
            return Err(error);
        }
        Ok(Self {
            original: original?,
        })
    }

    pub(super) fn restore(&self) -> io::Result<()> {
        if let Some(original) = &self.original {
            replace(original.as_raw_fd(), libc::STDOUT_FILENO)?;
        }
        Ok(())
    }
}

pub(super) fn flush_ordinary_stdout(stdout: &mut io::StdoutLock<'_>) -> io::Result<()> {
    stdout.flush()?;
    // Flush buffered C stdout while fd 1 still points at stderr.
    // SAFETY: the stream is C stdout (or null, which flushes all output streams).
    if unsafe { libc::fflush(c_stdout()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn c_stdout() -> *mut libc::FILE {
    unsafe extern "C" {
        #[cfg_attr(target_os = "linux", link_name = "stdout")]
        #[cfg_attr(target_vendor = "apple", link_name = "__stdoutp")]
        static mut C_STDOUT: *mut libc::FILE;
    }
    // SAFETY: the C runtime holds the process-global stdout stream.
    unsafe { C_STDOUT }
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
fn c_stdout() -> *mut libc::FILE {
    std::ptr::null_mut()
}

pub(super) struct Destination(Arc<File>);

impl Destination {
    pub(super) fn capture(redirect: Option<&Redirect>) -> io::Result<Self> {
        match redirect.and_then(|redirect| redirect.original.as_ref()) {
            Some(original) => Ok(Self(Arc::clone(original))),
            None => duplicate(libc::STDOUT_FILENO).map(Arc::new).map(Self),
        }
    }

    pub(super) fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        let mut file = self.0.as_ref();
        let fd = file.as_raw_fd();
        let mode = stat(fd)?.st_mode & libc::S_IFMT;
        let pipe_chunk = (mode == libc::S_IFIFO).then(|| pipe_buf(fd));
        let deadline = Instant::now() + OUTPUT_TIMEOUT;
        while !bytes.is_empty() {
            wait_writable(fd, deadline)?;
            let result = if mode == libc::S_IFSOCK {
                send_nonblocking(fd, bytes)
            } else {
                // A pipe write at or below PIPE_BUF needs only the space poll
                // reports ready. No O_NONBLOCK flag is changed on the shared fd.
                let len = pipe_chunk.map_or(bytes.len(), |size| bytes.len().min(size));
                file.write(&bytes[..len])
            };
            match result {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => bytes = &bytes[written..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.raw_os_error() == Some(libc::ENOBUFS) =>
                {
                    // A readiness race may leave poll reporting writable again.
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

pub(super) fn prepare_writer() -> io::Result<()> {
    // SAFETY: these operations initialize a local signal set and change only this
    // writer thread's mask. A closed pipe must be reported as EPIPE to the writer.
    unsafe {
        let mut signals = MaybeUninit::uninit();
        if libc::sigemptyset(signals.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut signals = signals.assume_init();
        if libc::sigaddset(&mut signals, libc::SIGPIPE) != 0 {
            return Err(io::Error::last_os_error());
        }
        let error = libc::pthread_sigmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut());
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
    }
    Ok(())
}

fn duplicate(fd: RawFd) -> io::Result<File> {
    // SAFETY: This is dup with close-on-exec set atomically, so concurrent child
    // launches cannot inherit the saved protocol destination.
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if duplicate < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fcntl returned a newly owned descriptor.
    Ok(unsafe { File::from_raw_fd(duplicate) })
}

fn replace(from: RawFd, to: RawFd) -> io::Result<()> {
    loop {
        // SAFETY: the caller owns the process's standard fd and requests an
        // atomic replacement. dup2 validates both fd numbers.
        if unsafe { libc::dup2(from, to) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn stat(fd: RawFd) -> io::Result<libc::stat> {
    let mut info = MaybeUninit::uninit();
    // SAFETY: fstat initializes the writable stat structure on success.
    if unsafe { libc::fstat(fd, info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat succeeded.
    Ok(unsafe { info.assume_init() })
}

fn same_pipe(left: RawFd, right: RawFd) -> bool {
    let (Ok(left), Ok(right)) = (stat(left), stat(right)) else {
        return false;
    };
    left.st_mode & libc::S_IFMT == libc::S_IFIFO
        && right.st_mode & libc::S_IFMT == libc::S_IFIFO
        && left.st_ino != 0
        && left.st_ino == right.st_ino
        && left.st_dev == right.st_dev
}

fn pipe_buf(fd: RawFd) -> usize {
    // SAFETY: fpathconf reads the pipe's atomic write size.
    let size = unsafe { libc::fpathconf(fd, libc::_PC_PIPE_BUF) };
    usize::try_from(size)
        .ok()
        .filter(|size| *size > 0)
        .unwrap_or(512)
}

fn wait_writable(fd: RawFd, deadline: Instant) -> io::Result<()> {
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "raw stdout is blocked",
            ));
        }
        let millis = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: descriptor is a valid pollfd for the full call.
        let ready = unsafe { libc::poll(&mut descriptor, 1, millis) };
        if ready > 0 {
            if descriptor.revents & (libc::POLLERR | libc::POLLHUP) != 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if descriptor.revents & libc::POLLNVAL != 0 {
                return Err(io::Error::from_raw_os_error(libc::EBADF));
            }
            return Ok(());
        }
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

fn send_nonblocking(fd: RawFd, bytes: &[u8]) -> io::Result<usize> {
    // SAFETY: bytes provides a valid read-only buffer for the call, which does
    // not change the descriptor's shared blocking flags.
    let count = unsafe { libc::send(fd, bytes.as_ptr().cast(), bytes.len(), libc::MSG_DONTWAIT) };
    usize::try_from(count).map_err(|_| io::Error::last_os_error())
}
