//! Readiness and timer deadlines for the interactive process terminal.

use std::cell::Cell;
#[cfg(any(unix, windows))]
use std::{
    io::{self, Write},
    pin::Pin,
    rc::Rc,
    time::Duration,
};

#[cfg(any(unix, windows))]
use kiana_tui::stdin::{DEFAULT_ESCAPE_TIMEOUT_MS, DEFAULT_SEQUENCE_TIMEOUT_MS};
#[cfg(any(unix, windows))]
use kiana_tui::terminal::{
    KEYBOARD_PROTOCOL_RESPONSE_FRAGMENT_TIMEOUT_MS, ProcessTerminal, TERMINAL_PROGRESS_KEEPALIVE_MS,
};
#[cfg(any(unix, windows))]
use kiana_tui::terminal_colors::{ProgramStatus, Terminal};
use tokio::time::Instant;

#[cfg(any(unix, windows))]
use crate::interactive_mode::lifecycle::TerminalRecovery;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(unix)]
pub(crate) use unix::TerminalReadiness;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[derive(Default)]
pub(crate) struct TerminalEvents {
    #[cfg(any(unix, windows))]
    active: Cell<bool>,
    #[cfg(unix)]
    eof: Cell<bool>,
    #[cfg(unix)]
    input_pending: Cell<bool>,
    #[cfg(windows)]
    reader: std::cell::RefCell<Option<std::sync::mpsc::Receiver<Vec<u8>>>>,
    #[cfg(windows)]
    input_ready: std::sync::Arc<tokio::sync::Notify>,
    #[cfg(windows)]
    resize_ready: std::sync::Arc<tokio::sync::Notify>,
    #[cfg(any(unix, windows))]
    draining: Cell<bool>,
    input_timers: Cell<[Option<Instant>; 3]>,
    progress: Cell<Option<Instant>>,
}

impl TerminalEvents {
    #[cfg(unix)]
    pub(crate) fn can_read(&self) -> bool {
        self.active.get() && !self.eof.get() && !self.draining.get()
    }

    #[cfg(unix)]
    pub(crate) fn input_pending(&self) -> bool {
        self.input_pending.get()
    }

    #[cfg(windows)]
    pub(crate) async fn input_ready(&self) {
        self.input_ready.notified().await;
    }

    #[cfg(windows)]
    pub(crate) async fn resize_ready(&self) {
        self.resize_ready.notified().await;
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.input_timers
            .get()
            .into_iter()
            .flatten()
            .chain(self.progress.get())
            .min()
    }

    #[cfg(any(unix, windows))]
    fn input_arrived(&self) {
        let now = Instant::now();
        self.input_timers.set(
            [
                DEFAULT_ESCAPE_TIMEOUT_MS,
                DEFAULT_SEQUENCE_TIMEOUT_MS,
                KEYBOARD_PROTOCOL_RESPONSE_FRAGMENT_TIMEOUT_MS,
            ]
            .map(|ms| Some(now + Duration::from_millis(ms))),
        );
    }

    #[cfg(any(unix, windows))]
    fn reset_timers(&self) {
        #[cfg(unix)]
        self.input_pending.set(false);
        self.input_timers.set([None; 3]);
        self.progress.set(None);
    }
}

#[cfg(any(unix, windows))]
pub(crate) fn process_terminal() -> (Box<dyn Terminal>, Rc<TerminalEvents>) {
    let events = Rc::new(TerminalEvents::default());
    let terminal = EventTerminal {
        terminal: ProcessTerminal::with_output(Box::new(GuardedOutput)),
        events: Rc::clone(&events),
        decoder: Utf8Input::default(),
        on_resize: None,
        size: (None, None),
        recovery: None,
        alternate_screen: false,
        #[cfg(windows)]
        worker: None,
        #[cfg(windows)]
        output_mode: None,
    };
    (Box::new(terminal), events)
}

#[cfg(any(unix, windows))]
struct GuardedOutput;

#[cfg(any(unix, windows))]
impl Write for GuardedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        #[cfg(windows)]
        let _mode = windows::OutputMode::enable();
        kiana_core::output_guard::write_tui_stdout_bytes(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(any(unix, windows))]
struct EventTerminal {
    terminal: ProcessTerminal,
    events: Rc<TerminalEvents>,
    decoder: Utf8Input,
    on_resize: Option<Box<dyn FnMut()>>,
    size: (Option<usize>, Option<usize>),
    recovery: Option<TerminalRecovery>,
    alternate_screen: bool,
    #[cfg(windows)]
    worker: Option<windows::InputWorker>,
    #[cfg(windows)]
    output_mode: Option<windows::OutputMode>,
}

#[cfg(any(unix, windows))]
impl EventTerminal {
    fn stop_reading(&mut self) {
        self.events.active.set(false);
        #[cfg(windows)]
        {
            self.events.reader.borrow_mut().take();
            self.worker.take();
        }
    }

    fn arm_recovery(&mut self) {
        if self.recovery.is_none() {
            self.recovery = TerminalRecovery::arm();
        }
    }

    fn disarm_after_stop(&mut self) {
        if !self.alternate_screen
            && !self.events.active.get()
            && let Some(recovery) = self.recovery.take()
        {
            recovery.disarm();
        }
    }
}

#[cfg(any(unix, windows))]
impl Drop for EventTerminal {
    fn drop(&mut self) {
        self.stop_reading();
    }
}

#[cfg(any(unix, windows))]
impl TerminalEvents {
    fn read_ready(&self, bytes: &mut [u8]) -> Option<usize> {
        #[cfg(unix)]
        {
            if self.eof.get() {
                return None;
            }
            unix::read_ready(bytes, &self.eof)
        }
        #[cfg(windows)]
        {
            let chunk = self.reader.borrow().as_ref()?.try_recv().ok()?;
            bytes[..chunk.len()].copy_from_slice(&chunk);
            Some(chunk.len())
        }
    }
}

#[cfg(any(unix, windows))]
impl Terminal for EventTerminal {
    fn start(&mut self, on_input: Box<dyn FnMut(&str)>, on_resize: Box<dyn FnMut()>) {
        self.decoder = Utf8Input::default();
        self.size = platform::terminal_size();
        self.on_resize = Some(on_resize);
        self.arm_recovery();
        #[cfg(windows)]
        if !self.events.active.get() {
            self.output_mode = windows::OutputMode::enable();
        }
        self.terminal.start(on_input, Box::new(|| {}));
        #[cfg(windows)]
        if self.worker.is_none()
            && let Some((worker, receiver)) = windows::InputWorker::start(
                self.events.input_ready.clone(),
                self.events.resize_ready.clone(),
                self.size,
            )
        {
            self.worker = Some(worker);
            *self.events.reader.borrow_mut() = Some(receiver);
        }
        self.events.active.set(true);
    }

    fn stop(&mut self) {
        self.stop_reading();
        self.events.reset_timers();
        self.on_resize = None;
        self.terminal.stop();
        #[cfg(windows)]
        self.output_mode.take();
        self.disarm_after_stop();
    }

    fn restore_on_exit(&mut self, before: &str, after: &str) {
        self.stop_reading();
        self.events.reset_timers();
        self.on_resize = None;
        self.terminal.restore_on_exit(before, after);
        self.alternate_screen = false;
        #[cfg(windows)]
        self.output_mode.take();
        self.disarm_after_stop();
    }

    fn poll_input(&mut self) -> bool {
        if !self.events.active.get() || self.events.draining.get() {
            return false;
        }
        let mut any = false;
        #[cfg(unix)]
        self.events.input_pending.set(false);
        let mut bytes = [0; 8192];
        // Bound each delivery so a continuous paste cannot starve other work. If data might
        // remain, explicitly schedule the next batch; the FD may still be level-readable.
        for _ in 0..16 {
            let Some(n) = self.events.read_ready(&mut bytes) else {
                return any;
            };
            self.decoder.feed(&bytes[..n], |text| {
                any |= self.terminal.feed_input_str(text);
            });
            self.events.input_arrived();
        }
        #[cfg(unix)]
        self.events.input_pending.set(true);
        #[cfg(windows)]
        self.events.input_ready.notify_one();
        any
    }

    fn poll_timers(&mut self, now: std::time::Instant) {
        self.terminal.poll(now);
        let now = Instant::now();
        let mut deadlines = self.events.input_timers.get();
        for deadline in &mut deadlines {
            if deadline.is_some_and(|deadline| deadline <= now) {
                *deadline = None;
            }
        }
        self.events.input_timers.set(deadlines);
        if self
            .events
            .progress
            .get()
            .is_some_and(|deadline| deadline <= now)
        {
            self.events.progress.set(Some(
                now + Duration::from_millis(TERMINAL_PROGRESS_KEEPALIVE_MS),
            ));
        }
    }

    fn poll_resize(&mut self) {
        if let Some(on_resize) = &mut self.on_resize {
            let next = platform::terminal_size();
            if self.size != next {
                self.size = next;
                on_resize();
            }
        }
    }

    fn drain_input(&mut self, max_ms: u64, idle_ms: u64) -> Pin<Box<dyn Future<Output = ()>>> {
        if !self.events.active.get() {
            return Box::pin(std::future::ready(()));
        }
        // Creating the inner future disables Kitty/modifyOtherKeys synchronously. The native
        // input source owns the bytes and drains late releases until the idle deadline.
        drop(self.terminal.drain_input(max_ms, idle_ms));
        self.events.draining.set(true);
        let events = Rc::clone(&self.events);
        Box::pin(async move {
            struct DrainGuard(Rc<TerminalEvents>);
            impl Drop for DrainGuard {
                fn drop(&mut self) {
                    self.0.draining.set(false);
                }
            }
            let _guard = DrainGuard(Rc::clone(&events));
            let end = Instant::now() + Duration::from_millis(max_ms);
            let idle = Duration::from_millis(idle_ms);
            let mut quiet_until = Instant::now() + idle;
            #[cfg(unix)]
            let readiness = TerminalReadiness::new();
            let mut bytes = [0; 8192];
            while events.active.get() && Instant::now() < end.min(quiet_until) {
                if events.read_ready(&mut bytes).is_some() {
                    quiet_until = Instant::now() + idle;
                    tokio::task::yield_now().await;
                    continue;
                }
                #[cfg(unix)]
                let ready = TerminalReadiness::input(&readiness.input);
                #[cfg(windows)]
                let ready = events.input_ready();
                if tokio::time::timeout_at(end.min(quiet_until), ready)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn write(&mut self, data: &str) {
        let controls = data.strip_prefix("\x1b[?2026h").unwrap_or(data);
        if controls.starts_with("\x1b[?1049h") {
            // The fullscreen renderer enters this screen before starting the input terminal.
            self.arm_recovery();
            self.alternate_screen = true;
        }
        self.terminal.write(data);
        if controls.starts_with("\x1b[?1049l") {
            self.alternate_screen = false;
            self.disarm_after_stop();
        }
    }

    fn columns(&self) -> usize {
        self.size.0.unwrap_or_else(|| self.terminal.columns())
    }

    fn rows(&self) -> usize {
        self.size.1.unwrap_or_else(|| self.terminal.rows())
    }

    fn kitty_protocol_active(&self) -> bool {
        self.terminal.kitty_protocol_active()
    }

    fn move_by(&mut self, lines: isize) {
        self.terminal.move_by(lines);
    }

    fn hide_cursor(&mut self) {
        self.terminal.hide_cursor();
    }

    fn show_cursor(&mut self) {
        self.terminal.show_cursor();
    }

    fn clear_line(&mut self) {
        self.terminal.clear_line();
    }

    fn clear_from_cursor(&mut self) {
        self.terminal.clear_from_cursor();
    }

    fn clear_screen(&mut self) {
        self.terminal.clear_screen();
    }

    fn set_title(&mut self, title: &str) {
        self.terminal.set_title(title);
    }

    fn set_progress(&mut self, active: bool) {
        self.terminal.set_progress(active);
        if !active || self.events.progress.get().is_none() {
            self.events.progress.set(
                active.then(|| {
                    Instant::now() + Duration::from_millis(TERMINAL_PROGRESS_KEEPALIVE_MS)
                }),
            );
        }
    }

    fn set_program_status(&mut self, status: &ProgramStatus) {
        self.terminal.set_program_status(status);
    }

    fn notify(&mut self, title: &str, body: &str) {
        self.terminal.notify(title, body);
    }
}

#[cfg(any(unix, windows))]
#[derive(Default)]
struct Utf8Input(Vec<u8>);

#[cfg(any(unix, windows))]
impl Utf8Input {
    fn feed(&mut self, chunk: &[u8], dispatch: impl FnOnce(&str)) {
        let bytes = &mut self.0;
        bytes.extend_from_slice(chunk);
        let mut remaining = bytes.as_slice();
        while let Err(error) = std::str::from_utf8(remaining) {
            let Some(invalid_length) = error.error_len() else {
                remaining = &remaining[error.valid_up_to()..];
                let valid_len = bytes.len() - remaining.len();
                dispatch(&String::from_utf8_lossy(&bytes[..valid_len]));
                bytes.drain(..valid_len);
                return;
            };
            remaining = &remaining[error.valid_up_to() + invalid_length..];
        }
        dispatch(&String::from_utf8_lossy(bytes));
        bytes.clear();
    }
}
