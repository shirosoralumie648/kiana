//! Terminal restoration usable from a panic hook, independent of the renderer and stdio locks.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};

const IDLE: usize = 0;
const WRITING: usize = 1;
const ARMED: usize = 2;
const RESTORING: usize = 3;
const PHASE_MASK: usize = 3;

const RESET_TERMINAL: &[u8] = b"\x1b[<u\x1b[>4;0m\x1b[?2026l\x1b[?2004l\
    \x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l\
    \x1b[?2031l\x1b[?7h\x1b[?1049l\x1b[?25h\x1b[0m\x1b]8;;\x1b\\";

struct RecoverySlot {
    state: AtomicUsize,
    snapshot: UnsafeCell<MaybeUninit<platform::Snapshot>>,
}

// SAFETY: only the owner of WRITING or RESTORING accesses the snapshot. ARMED publishes an
// initialized snapshot, and a failed transition immediately returns without touching it.
unsafe impl Sync for RecoverySlot {}

impl RecoverySlot {
    const fn new() -> Self {
        Self {
            state: AtomicUsize::new(IDLE),
            snapshot: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    fn arm(&self, snapshot: platform::Snapshot) -> Option<usize> {
        let state = self.state.load(Ordering::Relaxed);
        if state & PHASE_MASK != IDLE {
            return None;
        }
        let generation = state.wrapping_add(PHASE_MASK + 1);
        self.state
            .compare_exchange(
                state,
                generation | WRITING,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .ok()?;
        // SAFETY: the successful transition reserves the sole writer of the slot.
        unsafe { (*self.snapshot.get()).write(snapshot) };
        self.state.store(generation | ARMED, Ordering::Release);
        Some(generation)
    }

    fn restore(&self, generation: Option<usize>, write: impl FnOnce(&[u8])) {
        let state = self.state.load(Ordering::Relaxed);
        let current_generation = state & !PHASE_MASK;
        if state & PHASE_MASK != ARMED || generation.is_some_and(|id| id != current_generation) {
            return;
        }
        if self
            .state
            .compare_exchange(
                state,
                current_generation | RESTORING,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_err()
        {
            return;
        }
        // SAFETY: ARMED publishes initialized data and RESTORING prevents overwriting it.
        let snapshot = unsafe { (*self.snapshot.get()).assume_init_ref() };
        snapshot.restore_input();
        if snapshot.has_terminal_output() {
            write(RESET_TERMINAL);
        }
        snapshot.restore_output();
        self.state
            .store(current_generation | IDLE, Ordering::Release);
    }

    fn disarm(&self, generation: usize) {
        let _ = self.state.compare_exchange(
            generation | ARMED,
            generation | IDLE,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
    }
}

static RECOVERY: RecoverySlot = RecoverySlot::new();

/// Owns the snapshot from immediately before entering raw mode until normal terminal shutdown.
pub(crate) struct TerminalRecovery {
    generation: Option<usize>,
}

impl TerminalRecovery {
    pub(crate) fn arm() -> Option<Self> {
        let generation = RECOVERY.arm(platform::Snapshot::capture()?)?;
        Some(Self {
            generation: Some(generation),
        })
    }

    pub(crate) fn disarm(mut self) {
        if let Some(generation) = self.generation.take() {
            RECOVERY.disarm(generation);
        }
    }
}

impl Drop for TerminalRecovery {
    fn drop(&mut self) {
        if let Some(generation) = self.generation {
            RECOVERY.restore(Some(generation), platform::write_stdout);
        }
    }
}

pub(crate) fn restore() {
    RECOVERY.restore(None, platform::write_stdout);
}

pub(super) fn restore_modes_only() {
    RECOVERY.restore(None, |_| {});
}

#[cfg(unix)]
mod platform {
    use std::io::ErrorKind;

    #[derive(Clone, Copy)]
    pub(super) struct Snapshot {
        stdin: Option<libc::termios>,
        stdout: bool,
    }

    impl Snapshot {
        pub(super) fn capture() -> Option<Self> {
            // SAFETY: tcgetattr writes to a valid termios buffer and isatty accepts stdout's fd.
            unsafe {
                let mut mode = std::mem::zeroed();
                let stdin = (libc::tcgetattr(libc::STDIN_FILENO, &mut mode) == 0).then_some(mode);
                let stdout = libc::isatty(libc::STDOUT_FILENO) == 1;
                (stdin.is_some() || stdout).then_some(Self { stdin, stdout })
            }
        }

        pub(super) fn restore_input(&self) {
            if let Some(stdin) = &self.stdin {
                // SAFETY: stdin mode was obtained from the same fd via tcgetattr.
                unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, stdin) };
            }
        }

        pub(super) fn has_terminal_output(&self) -> bool {
            self.stdout
        }

        pub(super) fn restore_output(&self) {}

        #[cfg(test)]
        pub(super) const fn test_snapshot() -> Self {
            Self {
                stdin: None,
                stdout: true,
            }
        }
    }

    pub(super) fn write_stdout(mut bytes: &[u8]) {
        while !bytes.is_empty() {
            // SAFETY: bytes is readable for the duration of write.
            let written =
                unsafe { libc::write(libc::STDOUT_FILENO, bytes.as_ptr().cast(), bytes.len()) };
            if written > 0 {
                bytes = &bytes[written as usize..];
            } else if written == 0
                || std::io::Error::last_os_error().kind() != ErrorKind::Interrupted
            {
                break;
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::ptr;

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const ENABLE_PROCESSED_OUTPUT: u32 = 0x0001;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
        fn WriteFile(
            handle: *mut c_void,
            buffer: *const c_void,
            len: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }

    #[derive(Clone, Copy)]
    struct ConsoleMode {
        handle: *mut c_void,
        mode: u32,
    }

    impl ConsoleMode {
        fn capture(which: u32) -> Option<Self> {
            let mut mode = 0;
            // SAFETY: which names a process standard handle and mode is a writable DWORD.
            unsafe {
                let handle = GetStdHandle(which);
                (GetConsoleMode(handle, &mut mode) != 0).then_some(Self { handle, mode })
            }
        }

        fn restore(self) {
            self.set(self.mode);
        }

        fn set(self, mode: u32) {
            // SAFETY: GetConsoleMode succeeded with this handle and mode.
            unsafe { SetConsoleMode(self.handle, mode) };
        }
    }

    #[derive(Clone, Copy)]
    pub(super) struct Snapshot {
        stdin: Option<ConsoleMode>,
        stdout: Option<ConsoleMode>,
    }

    impl Snapshot {
        pub(super) fn capture() -> Option<Self> {
            let stdin = ConsoleMode::capture(STD_INPUT_HANDLE);
            let stdout = ConsoleMode::capture(STD_OUTPUT_HANDLE);
            (stdin.is_some() || stdout.is_some()).then_some(Self { stdin, stdout })
        }

        pub(super) fn restore_input(&self) {
            if let Some(stdin) = self.stdin {
                stdin.restore();
            }
        }

        pub(super) fn has_terminal_output(&self) -> bool {
            self.stdout.is_some()
        }

        pub(super) fn restore_output(&self) {
            if let Some(stdout) = self.stdout {
                stdout.restore();
            }
        }

        #[cfg(test)]
        pub(super) const fn test_snapshot() -> Self {
            Self {
                stdin: None,
                stdout: Some(ConsoleMode {
                    handle: ptr::null_mut(),
                    mode: 0,
                }),
            }
        }
    }

    pub(super) fn write_stdout(mut bytes: &[u8]) {
        let Some(console) = ConsoleMode::capture(STD_OUTPUT_HANDLE) else {
            return;
        };
        let vt_mode = console.mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        if vt_mode != console.mode {
            // The snapshot restores the original output mode after writing the escape sequences.
            console.set(vt_mode);
        }
        while !bytes.is_empty() {
            let mut written = 0;
            // SAFETY: the requested length is bounded by RESET_TERMINAL and written is a DWORD.
            let result = unsafe {
                WriteFile(
                    console.handle,
                    bytes.as_ptr().cast(),
                    bytes.len() as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if result == 0 || written == 0 {
                break;
            }
            bytes = &bytes[written as usize..];
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    pub(super) struct Snapshot;

    impl Snapshot {
        pub(super) fn capture() -> Option<Self> {
            None
        }
        pub(super) fn restore_input(&self) {}
        pub(super) fn has_terminal_output(&self) -> bool {
            false
        }
        pub(super) fn restore_output(&self) {}
    }

    pub(super) fn write_stdout(_: &[u8]) {}
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn restores_all_terminal_modes_while_ui_is_mutably_borrowed() {
        let ui = RefCell::new(());
        let _borrow = ui.borrow_mut();
        let recovery = RecoverySlot::new();
        let generation = recovery.arm(platform::Snapshot::test_snapshot()).unwrap();
        let mut output = Vec::new();
        recovery.restore(None, |bytes| output.extend_from_slice(bytes));
        recovery.restore(None, |_| unreachable!("emergency recovery is one-shot"));
        let next = recovery.arm(platform::Snapshot::test_snapshot()).unwrap();
        recovery.restore(Some(generation), |_| unreachable!("stale terminal owner"));
        assert_eq!(recovery.state.load(Ordering::Relaxed), next | ARMED);

        let output = String::from_utf8(output).unwrap();
        for sequence in [
            "\x1b[<u",
            "\x1b[>4;0m",
            "\x1b[?2026l",
            "\x1b[?2004l",
            "\x1b[?1000l",
            "\x1b[?1006l",
            "\x1b[?1049l",
            "\x1b[?25h",
        ] {
            assert!(
                output.contains(sequence),
                "missing {sequence:?} in {output:?}"
            );
        }
    }
}
