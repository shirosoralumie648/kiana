//! Terminal echo control for the standalone login CLI.

use std::io;

#[cfg(unix)]
pub(super) struct EchoGuard {
    original: libc::termios,
}

#[cfg(unix)]
impl EchoGuard {
    pub(super) fn hide() -> io::Result<Self> {
        let mut original = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: stdin is an open terminal and tcgetattr initializes the value on success.
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, original.as_mut_ptr()) } == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: tcgetattr succeeded.
        let original = unsafe { original.assume_init() };
        let mut hidden = original;
        hidden.c_lflag &= !(libc::ECHO | libc::ECHONL);
        set_mode(&hidden, libc::TCSANOW)?;
        Ok(Self { original })
    }
}

#[cfg(unix)]
impl Drop for EchoGuard {
    fn drop(&mut self) {
        // Discard any unfinished credential from a cancelled prompt before restoring echo.
        let _ = set_mode(&self.original, libc::TCSAFLUSH);
    }
}

#[cfg(unix)]
fn set_mode(mode: &libc::termios, action: libc::c_int) -> io::Result<()> {
    // SAFETY: stdin is process-owned and mode points to initialized terminal attributes.
    if unsafe { libc::tcsetattr(libc::STDIN_FILENO, action, mode) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
const STD_INPUT_HANDLE: u32 = (-10_i32) as u32;
#[cfg(windows)]
const ENABLE_ECHO_INPUT: u32 = 0x0004;
#[cfg(windows)]
type Handle = std::os::windows::io::RawHandle;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetStdHandle(kind: u32) -> Handle;
    fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
    fn SetConsoleMode(handle: Handle, mode: u32) -> i32;
    fn FlushConsoleInputBuffer(handle: Handle) -> i32;
}

#[cfg(windows)]
pub(super) struct EchoGuard {
    original: u32,
}

#[cfg(windows)]
impl EchoGuard {
    pub(super) fn hide() -> io::Result<Self> {
        let mut original = 0;
        // SAFETY: The process owns stdin and original is a valid output pointer.
        let hidden = unsafe {
            let stdin = GetStdHandle(STD_INPUT_HANDLE);
            GetConsoleMode(stdin, &mut original) != 0
                && SetConsoleMode(stdin, original & !ENABLE_ECHO_INPUT) != 0
        };
        if !hidden {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { original })
    }
}

#[cfg(windows)]
impl Drop for EchoGuard {
    fn drop(&mut self) {
        // SAFETY: The CLI never changes or closes the process stdin handle. Avoid the
        // standard-library lock here because the prompt worker may be blocked on it.
        unsafe {
            let stdin = GetStdHandle(STD_INPUT_HANDLE);
            FlushConsoleInputBuffer(stdin);
            SetConsoleMode(stdin, self.original);
        }
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) struct EchoGuard;

#[cfg(not(any(unix, windows)))]
impl EchoGuard {
    pub(super) fn hide() -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Hidden terminal input is unavailable on this platform",
        ))
    }
}
