//! Keep the original platform mode available even when unwinding a borrowed terminal.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Once;

use super::write_stdout_sync;
use crate::sanitizer::{RESTORE_MOUSE, RESTORE_SCREEN};

thread_local! {
    static ACTIVE_MODE: RefCell<Weak<SessionMode>> = const { RefCell::new(Weak::new()) };
}

pub(super) struct SessionMode {
    pub(super) kitty_pushed: Cell<bool>,
    pub(super) modify_other_keys: Cell<bool>,
    pub(super) panic_restored: Cell<bool>,
    #[cfg(unix)]
    stdin: Cell<Option<libc::termios>>,
    #[cfg(windows)]
    stdin: Cell<Option<super::win32_console::SavedMode>>,
    #[cfg(windows)]
    stdout: Cell<Option<super::win32_console::SavedMode>>,
}

impl SessionMode {
    pub(super) fn enter(owns_stdout: bool) -> Rc<Self> {
        let mode = Rc::new(Self {
            kitty_pushed: Cell::new(false),
            modify_other_keys: Cell::new(false),
            panic_restored: Cell::new(false),
            #[cfg(windows)]
            stdout: if owns_stdout {
                super::win32_console::SavedMode::enable_vt_output()
            } else {
                None
            }
            .into(),
            #[cfg(windows)]
            stdin: super::win32_console::SavedMode::enable_raw_input().into(),
            #[cfg(unix)]
            stdin: enter_raw_input().into(),
        });
        if owns_stdout {
            let _ = ACTIVE_MODE.try_with(|active| *active.borrow_mut() = Rc::downgrade(&mode));
            install_panic_hook();
        }
        mode
    }

    fn restore(&self) {
        #[cfg(unix)]
        if let Some(original) = self.stdin.take() {
            // SAFETY: `original` was obtained from process stdin via tcgetattr.
            unsafe { libc::tcsetattr(0, libc::TCSANOW, &original) };
        }
        #[cfg(windows)]
        {
            drop(self.stdin.take());
            drop(self.stdout.take());
        }
    }

    fn restore_before_diagnostic(&self) {
        if self.panic_restored.replace(true) {
            return;
        }
        if self.kitty_pushed.get() {
            write_stdout_sync(b"\x1b[<u");
        }
        if self.modify_other_keys.get() {
            write_stdout_sync(b"\x1b[>4;0m");
        }
        write_stdout_sync(RESTORE_MOUSE.as_bytes());
        write_stdout_sync(RESTORE_SCREEN.as_bytes());
        self.restore();
    }
}

impl Drop for SessionMode {
    fn drop(&mut self) {
        self.restore();
    }
}

fn install_panic_hook() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // The host also invokes this hook for its own guarded callbacks. Restrict this
            // fallback to faults originating in TUI code on the terminal owner thread.
            if info.location().is_some_and(|location| {
                let file = location.file();
                ["kiana-tui/src/", "kiana-tui\\src\\"].iter().any(|prefix| {
                    file.split_once(prefix).is_some_and(|(_, module)| {
                        !module.starts_with("native/") && !module.starts_with("native\\")
                    })
                })
            }) && let Ok(Some(mode)) = ACTIVE_MODE.try_with(|active| active.borrow().upgrade())
            {
                mode.restore_before_diagnostic();
            }
            previous(info);
        }));
    });
}

#[cfg(unix)]
fn enter_raw_input() -> Option<libc::termios> {
    // SAFETY: the termios buffers are writable and descriptor 0 is process stdin.
    unsafe {
        let mut original = std::mem::zeroed();
        if libc::tcgetattr(0, &mut original) != 0 {
            return None;
        }
        let mut raw = original;
        libc::cfmakeraw(&mut raw);
        (libc::tcsetattr(0, libc::TCSANOW, &raw) == 0).then_some(original)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs::File;
    use std::os::fd::FromRawFd;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn restores_pty_before_calling_previous_panic_hook() {
        const CHILD: &str = "KIANA_TEST_SESSION_MODE_PANIC";
        const COOKED: libc::tcflag_t = libc::ICANON | libc::ECHO;
        if std::env::var_os(CHILD).is_some() {
            let before = stdin_flags().unwrap();
            assert_eq!(before & COOKED, COOKED);
            let restored = Arc::new(AtomicBool::new(false));
            let in_hook = Arc::clone(&restored);
            std::panic::set_hook(Box::new(move |_| {
                in_hook.store(stdin_flags() == Some(before), Ordering::SeqCst);
                write_stdout_sync(b"diagnostic\n");
            }));
            let mode = SessionMode::enter(true);
            mode.kitty_pushed.set(true);
            assert_eq!(stdin_flags().unwrap() & COOKED, 0);
            assert!(std::panic::catch_unwind(|| panic!("render failed")).is_err());
            assert!(restored.load(Ordering::SeqCst));
            return;
        }
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty writes both descriptors. The optional buffers are null.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        // SAFETY: a successful openpty leaves both descriptors owned by the caller.
        let (_master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "terminal::session_mode::tests::restores_pty_before_calling_previous_panic_hook",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .stdin(Stdio::from(slave))
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        let output = String::from_utf8(child.stdout).unwrap();
        let diagnostic = output.find("diagnostic").unwrap();
        for sequence in ["\x1b[<u", "\x1b[?2026l", "\x1b[?1049l", "\x1b[?25h"] {
            assert!(output[..diagnostic].contains(sequence), "{output:?}");
        }
    }

    fn stdin_flags() -> Option<libc::tcflag_t> {
        // SAFETY: tcgetattr writes the termios for the child process's standard input.
        unsafe {
            let mut mode: libc::termios = std::mem::zeroed();
            (libc::tcgetattr(0, &mut mode) == 0).then_some(mode.c_lflag)
        }
    }
}
