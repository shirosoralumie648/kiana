//! Catch termination and continuation using one process-lifetime self-pipe per signal.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

use tokio::io::unix::AsyncFd;

use super::Cleanup;

const SLOT_COUNT: usize = 32;
static WRITE_FDS: [AtomicI32; SLOT_COUNT] = [const { AtomicI32::new(-1) }; SLOT_COUNT];
static PIPES: [OnceLock<(OwnedFd, OwnedFd)>; SLOT_COUNT] = [const { OnceLock::new() }; SLOT_COUNT];

extern "C" fn wake(signal: libc::c_int) {
    if let Some(slot) = WRITE_FDS.get(signal as usize) {
        let fd = slot.load(Ordering::Relaxed);
        if fd >= 0 {
            let byte = 1u8;
            // SAFETY: write is async-signal-safe and the process owns each published descriptor.
            unsafe {
                let saved = errno::errno();
                libc::write(fd, std::ptr::addr_of!(byte).cast(), 1);
                errno::set_errno(saved);
            }
        }
    }
}

pub(super) fn register(signal: libc::c_int) -> io::Result<(AsyncFd<OwnedFd>, Cleanup)> {
    let slot = signal as usize;
    let Some(pipe) = PIPES.get(slot) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported signal",
        ));
    };
    if pipe.get().is_none() {
        let _ = pipe.set(wake_pipe()?);
    }
    let Some((reader, writer)) = pipe.get() else {
        return Err(io::Error::other("signal pipe unavailable"));
    };
    let reader = reader.try_clone()?;
    // SAFETY: OwnedFd keeps its descriptor open and stable for the lifetime of AsyncFd.
    let reader = unsafe { AsyncFd::register_with_interest(reader, tokio::io::Interest::READABLE) }?;
    let mut stale = [0u8; 256];
    while read(reader.get_ref(), &mut stale).is_ok_and(|count| count > 0) {}

    // SAFETY: zero is a valid initial sigaction storage and sigemptyset initializes the mask.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = wake as *const () as usize;
    action.sa_flags = libc::SA_RESTART;
    let mut previous = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    WRITE_FDS[slot].store(writer.as_raw_fd(), Ordering::Relaxed);
    // SAFETY: the mask and old-action storage are writable, and wake has the C signal ABI.
    let registered = unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(signal, &action, previous.as_mut_ptr()) == 0
    };
    if !registered {
        WRITE_FDS[slot].store(-1, Ordering::Relaxed);
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful sigaction wrote the previous disposition.
    let previous = unsafe { previous.assume_init() };
    let cleanup = Cleanup::new(move || {
        WRITE_FDS[slot].store(-1, Ordering::Relaxed);
        // SAFETY: previous came from the successful registration for this signal.
        unsafe { libc::sigaction(signal, &previous, std::ptr::null_mut()) };
    });
    Ok((reader, cleanup))
}

pub(super) async fn received(reader: &AsyncFd<OwnedFd>) -> io::Result<()> {
    let mut bytes = [0u8; 256];
    loop {
        let mut ready = reader.readable().await?;
        match ready.try_io(|fd| read(fd.get_ref(), &mut bytes)) {
            Ok(Ok(0)) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(Ok(_)) => return Ok(()),
            Ok(Err(error)) if error.kind() != io::ErrorKind::Interrupted => return Err(error),
            _ => {}
        }
    }
}

fn read(fd: &OwnedFd, bytes: &mut [u8]) -> io::Result<usize> {
    // SAFETY: bytes points to a writable buffer of the supplied length.
    let count = unsafe { libc::read(fd.as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len()) };
    if count < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(count as usize)
    }
}

fn wake_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: pipe can write two descriptors to fds.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful pipe returned two owned descriptors.
    let (reader, writer) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in fds {
        // SAFETY: both descriptors are valid and fcntl accepts these flags.
        let flags_set = unsafe {
            libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) >= 0
                && libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) >= 0
        };
        if !flags_set {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((reader, writer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn registrations_keep_the_signal_fd_and_preserve_errno_on_a_full_pipe() {
        let (reader, cleanup) = register(libc::SIGHUP).unwrap();
        let slot = &WRITE_FDS[libc::SIGHUP as usize];
        let fd = slot.load(Ordering::Relaxed);
        drop((reader, cleanup));
        let (reader, _cleanup) = register(libc::SIGHUP).unwrap();
        assert_eq!(slot.load(Ordering::Relaxed), fd);
        let byte = 0u8;
        // SAFETY: fd names the live pipe writer and byte is readable for one byte.
        while unsafe { libc::write(fd, std::ptr::addr_of!(byte).cast(), 1) } == 1 {}
        errno::set_errno(errno::Errno(libc::ENOENT));
        wake(libc::SIGHUP);
        assert_eq!(errno::errno(), errno::Errno(libc::ENOENT));
        received(&reader).await.unwrap();
    }

    #[tokio::test]
    async fn sigcont_wakes_the_receiver() {
        let (reader, _cleanup) = register(libc::SIGCONT).unwrap();
        // SAFETY: SIGCONT is registered above and can be delivered to this process.
        assert_eq!(unsafe { libc::raise(libc::SIGCONT) }, 0);
        tokio::time::timeout(std::time::Duration::from_secs(1), received(&reader))
            .await
            .unwrap()
            .unwrap();
    }
}
