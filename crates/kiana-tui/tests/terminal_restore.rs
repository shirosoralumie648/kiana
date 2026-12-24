use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use kiana_tui::sanitizer::{TerminalRestoreGuard, restore_terminal};
use kiana_tui::terminal::ProcessTerminal;
use kiana_tui::terminal_colors::Terminal;

fn assert_restored(output: &str) {
    for sequence in [
        "\x1b[?1049l",
        "\x1b[?25h",
        "\x1b[?2004l",
        "\x1b[?1000l",
        "\x1b[?1002l",
        "\x1b[?1003l",
        "\x1b[?1006l",
    ] {
        assert!(
            output.contains(sequence),
            "missing {sequence:?} in {output:?}"
        );
    }
}

#[derive(Clone, Default)]
struct CapturedOutput(Arc<Mutex<Vec<u8>>>);

impl Write for CapturedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn guard_restores_terminal_on_panic() {
    let captured = CapturedOutput::default();
    let mut terminal = ProcessTerminal::with_output(Box::new(captured.clone()));
    let error = catch_unwind(AssertUnwindSafe(|| {
        let mut guard = TerminalRestoreGuard::new(&mut terminal);
        guard.terminal().start(Box::new(|_| {}), Box::new(|| {}));
        guard.terminal().write("\x1b[?1049h\x1b[?1006h");
        panic!("render failed");
    }));
    assert!(error.is_err());
    let bytes = captured.0.lock().unwrap();
    assert_restored(std::str::from_utf8(&bytes).unwrap());
}

#[test]
fn restores_display_and_handles_broken_pipe() {
    let mut output = Vec::new();
    restore_terminal(&mut output).unwrap();
    assert_restored(std::str::from_utf8(&output).unwrap());

    struct ClosedPipe;
    impl Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert_eq!(
        restore_terminal(&mut ClosedPipe).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
}

#[cfg(target_os = "linux")]
mod pty {
    use super::*;
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::process::{Command, Stdio};

    const CHILD: &str = "KIANA_TEST_TERMINAL_RESTORE_PTY";

    fn termios(fd: i32) -> libc::termios {
        // SAFETY: tcgetattr fills the initialized storage for the open PTY descriptor.
        unsafe {
            let mut settings = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(fd, &mut settings), 0);
            settings
        }
    }

    #[test]
    fn panic_restores_original_termios_on_a_pty() {
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty initializes both descriptors and the optional inputs are null.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert_eq!(opened, 0);
        // SAFETY: both descriptors are owned by this test after a successful openpty.
        let (_master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        let before = termios(slave.as_raw_fd());
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name!("panic_child"), "--nocapture"])
            .env(CHILD, "1")
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .output()
            .unwrap();
        assert!(child.status.success(), "{:?}", child);
        let after = termios(slave.as_raw_fd());
        assert_eq!(after.c_lflag, before.c_lflag);
        assert_eq!(after.c_iflag, before.c_iflag);
        assert_eq!(after.c_oflag, before.c_oflag);
        assert_eq!(after.c_cflag, before.c_cflag);
        assert_eq!(after.c_cc, before.c_cc);
        assert_restored(&String::from_utf8_lossy(&child.stdout));
    }

    #[test]
    fn panic_child() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let marker = "PTY panic";
        let error = catch_unwind(AssertUnwindSafe(|| {
            let mut terminal = ProcessTerminal::with_output(Box::new(io::stdout()));
            terminal.start(Box::new(|_| {}), Box::new(|| {}));
            assert_eq!(termios(0).c_lflag & (libc::ICANON | libc::ECHO), 0);
            panic!("PTY panic");
        }))
        .unwrap_err();
        assert_eq!(error.downcast_ref::<&str>(), Some(&marker));
    }
}
