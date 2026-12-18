//! One owner for raw input, resize polling and terminal restoration.
use super::mouse::{self, Capture, Input};
use kiana_tui::{keys::is_key_release, terminal::ProcessTerminal, terminal_colors::Terminal};
use std::{cell::RefCell, rc::Rc, time::Instant};

pub(crate) struct Screen {
    term: ProcessTerminal,
    pending: Rc<RefCell<Vec<String>>>,
    last: String,
    inline: bool,
    mouse: Capture,
}

impl Screen {
    pub(crate) fn open(inline: bool) -> Self {
        let mut term = ProcessTerminal::new();
        let pending = Rc::new(RefCell::new(Vec::new()));
        let input = pending.clone();
        term.start(
            Box::new(move |s| {
                if !is_key_release(s) {
                    input.borrow_mut().push(s.to_owned())
                }
            }),
            Box::new(|| {}),
        );
        if inline {
            // Move the caller's output into scrollback before using the viewport.
            term.write(&"\r\n".repeat(term.rows().min(512)));
        } else {
            term.write("\x1b[?1049h\x1b[2J\x1b[H");
        }
        let mouse = Capture::new();
        if mouse.enabled {
            term.write(mouse::ON);
        }
        Self {
            term,
            mouse,
            pending,
            last: String::new(),
            inline,
        }
    }
    pub(crate) fn size(&self) -> (usize, usize) {
        (
            self.term.columns().clamp(1, 1024),
            self.term.rows().clamp(1, 512),
        )
    }
    pub(crate) fn poll(&mut self) -> (bool, Vec<Input>) {
        self.term.poll_input();
        self.term.poll(Instant::now());
        let changed = self.term.poll_resize();
        if changed {
            self.last.clear();
            self.mouse.cancel();
        }
        let mut inputs = Vec::new();
        for data in std::mem::take(&mut *self.pending.borrow_mut()) {
            if let Some(input) = self.mouse.decode(data) {
                if let Input::Capture(on) = input {
                    self.term.write(if on { mouse::ON } else { mouse::OFF });
                }
                inputs.push(input);
            }
        }
        (changed, inputs)
    }
    pub(crate) fn mouse_enabled(&self) -> bool {
        self.mouse.enabled
    }
    pub(crate) fn cancel_if_moved(&mut self, same: impl FnOnce(mouse::Pointer) -> bool) {
        if let Some(press) = self.mouse.pressed()
            && !same(press)
        {
            self.cancel_press();
        }
    }
    pub(crate) fn cancel_press(&mut self) {
        self.mouse.cancel()
    }
    pub(crate) fn select_text(&mut self) -> String {
        self.mouse.cancel();
        self.mouse.enabled = false;
        self.term.write(mouse::OFF);
        mouse::notice(false).into()
    }
    pub(crate) fn eof(&self) -> bool {
        self.term.stdin_eof()
    }
    pub(crate) fn show(&mut self, frame: String) -> bool {
        if frame == self.last {
            return false;
        }
        self.term.write(&frame);
        self.last = frame;
        true
    }
    pub(crate) async fn drain(&mut self) {
        self.term.drain_input(200, 25).await;
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if self.mouse.enabled {
            self.term.write(mouse::OFF);
        }
        if self.inline {
            self.term.write(&format!(
                "\x1b[0m\x1b[?25h\x1b[{};1H\r\n",
                self.term.rows().max(1)
            ));
        } else {
            self.term.write("\x1b[0m\x1b[?25h\x1b[?1049l");
        }
        self.term.stop();
    }
}
