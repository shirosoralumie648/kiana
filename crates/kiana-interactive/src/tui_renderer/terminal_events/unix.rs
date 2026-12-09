use std::cell::Cell;
use std::io;
use std::os::fd::{AsFd, OwnedFd};

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::signal::unix::{Signal, SignalKind, signal};

pub(crate) struct TerminalReadiness {
    pub(crate) input: Option<AsyncFd<OwnedFd>>,
    pub(crate) resize: Option<Signal>,
}

impl TerminalReadiness {
    pub(crate) fn new() -> Self {
        let input = io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .ok()
            .and_then(|fd| {
                // SAFETY: Tokio owns this duplicated fd for the entire registration lifetime.
                unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) }.ok()
            });
        Self {
            input,
            resize: signal(SignalKind::window_change()).ok(),
        }
    }

    pub(crate) async fn input(input: &Option<AsyncFd<OwnedFd>>) {
        if let Some(input) = input
            && let Ok(mut ready) = input.readable().await
        {
            ready.clear_ready();
            return;
        }
        std::future::pending().await
    }

    pub(crate) async fn resize(resize: &mut Option<Signal>) {
        if let Some(resize) = resize
            && resize.recv().await.is_some()
        {
            return;
        }
        std::future::pending().await
    }
}

pub(super) fn read_ready(bytes: &mut [u8], eof: &Cell<bool>) -> Option<usize> {
    let mut input = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: a valid pollfd referring to process stdin. Polling does not consume input.
        match unsafe { libc::poll(&mut input, 1, 0) } {
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => continue,
            status if status <= 0 => return None,
            _ => {}
        }
        // SAFETY: the buffer is writable for its length, and the active terminal is the only
        // reader. Checking readiness preserves the inherited blocking mode for child programs.
        match unsafe { libc::read(input.fd, bytes.as_mut_ptr().cast(), bytes.len()) } {
            n if n > 0 => return Some(n as usize),
            -1 => match io::Error::last_os_error().kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => return None,
                _ => {}
            },
            _ => {}
        }
        eof.set(true);
        return None;
    }
}

pub(super) fn terminal_size() -> (Option<usize>, Option<usize>) {
    // SAFETY: winsize has only integer fields, which may all be zero.
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: TIOCGWINSZ expects a writable winsize, supplied by size.
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) } != 0 {
        return (None, None);
    }
    (
        (size.ws_col != 0).then_some(usize::from(size.ws_col)),
        (size.ws_row != 0).then_some(usize::from(size.ws_row)),
    )
}
