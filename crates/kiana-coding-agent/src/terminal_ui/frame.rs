//! One owner for raw input, resize polling and terminal restoration.
use super::{
    locale::Locale,
    mouse::{self, Capture, Input},
    session_status::{SessionStatus, ViewStatus},
};
use kiana_tui::{keys::is_key_release, terminal::ProcessTerminal, terminal_colors::Terminal};
use std::{cell::RefCell, rc::Rc, time::Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Multiplexer {
    None,
    Tmux,
    Screen,
}

impl Multiplexer {
    fn detect() -> Self {
        let present = |key: &str| std::env::var_os(key).is_some_and(|value| !value.is_empty());
        if present("TMUX") {
            Self::Tmux
        } else if present("STY") {
            Self::Screen
        } else {
            Self::None
        }
    }

    fn title(self, title: &str) -> String {
        let title = kiana_tui::sanitizer::sanitize_single_line(title);
        let payload = format!("0;{title}");
        match self {
            Self::None => format!("\x1b]{payload}\x1b\\"),
            Self::Tmux => format!("\x1bPtmux;\x1b\x1b]{payload}\x1b\x1b\\\x1b\\"),
            // Screen ends its DCS at the first ST, so terminate the inner OSC with BEL.
            Self::Screen => format!("\x1bP\x1b]{payload}\x07\x1b\\"),
        }
    }

    fn title_stack(self, save: bool) -> String {
        let csi = if save { "\x1b[22;0t" } else { "\x1b[23;0t" };
        match self {
            Self::None => csi.into(),
            Self::Tmux => format!("\x1bPtmux;{}\x1b\\", csi.replace('\x1b', "\x1b\x1b")),
            Self::Screen => format!("\x1bP{csi}\x1b\\"),
        }
    }
}

struct Device {
    term: ProcessTerminal,
    pending: Rc<RefCell<Vec<String>>>,
    last: String,
    on_exit: String,
    inline: bool,
    in_scrollback: bool,
    focused: bool,
    mouse: Capture,
    locale: Option<Locale>,
    title: Option<String>,
    title_mux: Multiplexer,
    title_saved: bool,
    session_status: Option<SessionStatus>,
}

impl Device {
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
        term.write("\x1b[?1004h");
        let mouse = Capture::new();
        if mouse.enabled {
            term.write(mouse::ON);
        }
        Self {
            term,
            mouse,
            locale: None,
            focused: true,
            pending,
            last: String::new(),
            on_exit: String::new(),
            inline,
            in_scrollback: false,
            title: None,
            title_mux: Multiplexer::detect(),
            title_saved: false,
            session_status: SessionStatus::from_env(),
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
            if matches!(data.as_str(), "\x1b[I" | "\x1b[O") {
                self.focused = data == "\x1b[I";
                continue;
            }
            if self.in_scrollback {
                // Stray mouse packets must not restore capture or click the
                // hidden page. A return key consumes the entire input batch.
                if data.starts_with("\x1b[<") || data.starts_with("\x1b[M") {
                    continue;
                }
                inputs.push(Input::Key(data));
                break;
            }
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
    /// Temporarily expose cleaned text on the terminal's main screen.
    pub(crate) fn scrollback(&mut self, text: &str) -> bool {
        if self.inline || self.in_scrollback {
            return false;
        }
        self.mouse.cancel();
        self.in_scrollback = true;
        self.term.write("\x1b[?1049l");
        if self.mouse.enabled {
            self.term.write(mouse::OFF);
        }
        let body = super::clean(text).replace('\n', "\r\n");
        self.term.write(&body);
        if !body.ends_with("\r\n") {
            self.term.write("\r\n");
        }
        self.last.clear();
        true
    }
    pub(crate) fn resume_scrollback(&mut self) {
        if !self.in_scrollback {
            return;
        }
        self.in_scrollback = false;
        self.term.write("\x1b[0m\x1b[?1049h\x1b[2J\x1b[H");
        if self.mouse.enabled {
            self.term.write(mouse::ON);
        }
        self.last.clear();
    }
    pub(crate) fn eof(&self) -> bool {
        self.term.stdin_eof()
    }
    pub(crate) fn subscribe_wake(&self) -> tokio::sync::watch::Receiver<u64> {
        self.term.subscribe_wake()
    }
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.term.next_deadline()
    }
    pub(crate) fn set_title(&mut self, title: Option<&str>) {
        let next = title.map(kiana_tui::sanitizer::sanitize_single_line);
        if next == self.title {
            return;
        }
        if let Some(title) = next.as_deref() {
            if !self.title_saved {
                let save = self.title_mux.title_stack(true);
                self.term.write(&save);
                self.title_saved = true;
            }
            let seq = self.title_mux.title(title);
            self.term.write(&seq);
        } else if self.title.is_some() {
            // Clear first for terminals without a title stack, then let
            // terminals that support one restore the title we replaced.
            let clear = self.title_mux.title("");
            self.term.write(&clear);
            if self.title_saved {
                let restore = self.title_mux.title_stack(false);
                self.term.write(&restore);
            }
            self.title_saved = false;
        }
        self.title = next;
    }
    pub(crate) fn show(&mut self, frame: String) -> bool {
        if self.in_scrollback {
            self.resume_scrollback();
        }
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

impl Drop for Device {
    fn drop(&mut self) {
        self.set_title(None);
        self.term.write("\x1b[?1004l");
        if self.mouse.enabled {
            self.term.write(mouse::OFF);
        }
        if self.inline {
            self.term.write("\x1b[0m\x1b[?25h\x1b[2J\x1b[H");
        } else {
            self.term.write("\x1b[0m\x1b[?25h\x1b[?1049l");
        }
        self.term.stop();
        if !self.on_exit.is_empty() {
            self.term.write(&self.on_exit);
        }
    }
}

/// A standalone session owns its device. In a shared shell each view borrows
/// that device only for a synchronous poll or paint. The outer owner alone
/// drains and restores the terminal.
pub(crate) struct Screen {
    device: Rc<RefCell<Device>>,
    link: Option<super::shell::Link>,
    revision: u64,
}
impl Screen {
    pub(crate) fn open(inline: bool) -> Self {
        Self {
            device: Rc::new(RefCell::new(Device::open(inline))),
            link: None,
            revision: 0,
        }
    }
    pub(super) fn child(&self, link: super::shell::Link) -> Self {
        if let Some(status) = &mut self.device.borrow_mut().session_status {
            status.update(link.tab() as usize, ViewStatus::Starting, 0, None);
        }
        Self {
            device: self.device.clone(),
            link: Some(link),
            revision: 0,
        }
    }
    pub(super) fn clear_session_view(&self, tab: super::shell::Tab) {
        if let Some(status) = &mut self.device.borrow_mut().session_status {
            status.clear(tab as usize);
        }
    }
    /// The focused Work conversation can yield to its desk without opening
    /// a second stdin reader or changing the selected tab.
    pub(crate) fn for_handoff(&self) -> Self {
        Self {
            device: self.device.clone(),
            link: self.link.clone(),
            revision: 0,
        }
    }
    /// Only the foreground tab may leave text on the caller’s screen. The
    /// shared device writes it once after it has restored the normal buffer.
    pub(crate) fn leave(&self, output: String) {
        if self.active() {
            self.device.borrow_mut().on_exit = output;
        }
    }

    pub(crate) fn configure_input(
        &self,
        session: &kiana_session::AgentSession,
    ) -> Option<super::shell::Link> {
        if self.active() {
            self.device
                .borrow_mut()
                .locale
                .get_or_insert_with(|| Locale::from_session(session));
            let term = std::env::var("TERM").unwrap_or_default();
            let settings = session.settings_manager();
            let delay = settings.unframed_paste_delay(&term);
            if settings.get_settings().ui.and_then(|ui| ui.mouse)
                == Some(kiana_config::settings::schema::MouseMode::Off)
                && std::env::var_os("KIANA_TUI_MOUSE").is_none()
            {
                self.device.borrow_mut().select_text();
            }
            self.device
                .borrow_mut()
                .term
                .set_unframed_paste_delay(delay);
        }
        self.link()
    }
    pub(crate) fn locale(&self) -> Locale {
        self.device.borrow().locale.unwrap_or_default()
    }
    pub(crate) fn link(&self) -> Option<super::shell::Link> {
        self.link.clone()
    }
    pub(crate) fn focused(&self) -> bool {
        self.active() && self.device.borrow().focused
    }

    pub(crate) fn subscribe_wake(&self) -> tokio::sync::watch::Receiver<u64> {
        self.device.borrow().subscribe_wake()
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.device.borrow().next_deadline()
    }

    pub(crate) fn link_wake(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.link.as_ref().map(super::shell::Link::subscribe_wake)
    }

    pub(crate) fn active(&self) -> bool {
        self.link.as_ref().is_none_or(|l| l.active())
    }
    /// Submitting a command may await work before its view can paint again.
    pub(crate) fn protect_submission(&self, inputs: &[Input]) -> bool {
        inputs.iter().any(|input| match input {
            Input::Key(key) => super::matches_key(key, "enter"),
            Input::Pointer(pointer) => pointer.gesture == mouse::Gesture::Click,
            Input::Capture(_) => false,
        }) && self.begin_submission()
    }

    pub(crate) fn begin_submission(&self) -> bool {
        self.device
            .borrow_mut()
            .session_status
            .as_mut()
            .is_some_and(|status| status.begin_submission(self.session_view()))
    }

    fn session_view(&self) -> usize {
        self.link.as_ref().map_or(0, |link| link.tab() as usize)
    }

    pub(crate) fn sync_session_status(
        &self,
        waiting: bool,
        working: bool,
        draft: bool,
        history: bool,
        minutes: u64,
        title: Option<&str>,
    ) {
        if let Some(status) = &mut self.device.borrow_mut().session_status {
            status.update(
                self.session_view(),
                ViewStatus::new(waiting, working, draft, history),
                minutes,
                title,
            );
        }
    }

    pub(crate) fn size(&self) -> (usize, usize) {
        let size = self.device.borrow().size();
        if self.link.is_some() && super::shell::chrome::enabled(size) {
            (size.0, size.1 - 1)
        } else {
            size
        }
    }
    pub(crate) fn poll(&mut self) -> (bool, Vec<Input>) {
        if !self.active() {
            return (false, Vec::new());
        }
        let mut device = self.device.borrow_mut();
        let (resized, events) = device.poll();
        if device.in_scrollback {
            if let Some(event) = events.first() {
                device.resume_scrollback();
                if let Some(link) = &self.link {
                    link.handle(event);
                }
                return (true, Vec::new());
            }
            return (false, Vec::new());
        }
        let Some(link) = &self.link else {
            return (resized, events);
        };
        let size = device.size();
        let mut keys = Vec::new();
        for input in events {
            if !link.active() || link.handle(&input) {
                break;
            }
            match input {
                Input::Pointer(p) => {
                    if let Some(p) =
                        link.pointer(p, size, device.locale.unwrap_or_default(), !resized)
                    {
                        keys.push(Input::Pointer(p))
                    }
                }
                other => keys.push(other),
            }
        }
        if !link.active() {
            device.cancel_press()
        }
        (resized, keys)
    }

    // A new badge in either tab doesn't invalidate the other controls on
    // the screen. Only real resize or a changed surface invalidates a click.
    pub(crate) fn repaint_requested(&self) -> bool {
        self.link
            .as_ref()
            .is_some_and(|link| link.active() && link.revision() != self.revision)
    }
    pub(crate) fn mouse_enabled(&self) -> bool {
        self.device.borrow().mouse_enabled()
    }
    pub(crate) fn cancel_if_moved(&mut self, same: impl FnOnce(mouse::Pointer) -> bool) {
        if self.active() {
            let size = self.device.borrow().size();
            let locale = self.locale();
            self.device.borrow_mut().cancel_if_moved(|p| {
                let translated = if let Some(link) = &self.link {
                    link.pointer(p, size, locale, false)
                } else {
                    Some(p)
                };
                translated.is_none_or(same)
            });
        }
    }
    pub(crate) fn cancel_press(&mut self) {
        if self.active() {
            self.device.borrow_mut().cancel_press()
        }
    }
    pub(crate) fn select_text(&mut self) -> String {
        self.device.borrow_mut().select_text()
    }
    pub(crate) fn fullscreen(&self) -> bool {
        !self.device.borrow().inline
    }
    pub(crate) fn scrollback(&mut self, text: &str) {
        if self.active() {
            self.device.borrow_mut().scrollback(text);
        }
    }
    /// Hidden views have no surface to present one-shot notifications.
    pub(crate) fn visible_size(&self) -> Option<(usize, usize)> {
        (self.active() && !self.in_scrollback()).then(|| self.size())
    }
    pub(crate) fn in_scrollback(&self) -> bool {
        self.active() && self.device.borrow().in_scrollback
    }
    pub(crate) fn eof(&self) -> bool {
        super::signals::requested()
            || self.link.as_ref().is_some_and(|l| l.closed())
            || self.device.borrow().eof()
    }
    pub(crate) fn set_title(&mut self, title: Option<&str>) {
        if self.active() {
            self.device.borrow_mut().set_title(title);
        }
    }
    pub(crate) fn show(&mut self, frame: String) -> bool {
        if !self.active() {
            return false;
        }
        let mut device = self.device.borrow_mut();
        let frame = if let Some(link) = &self.link {
            self.revision = link.revision();
            link.decorate(frame, device.size(), device.locale.unwrap_or_default())
        } else {
            frame
        };
        device.show(frame)
    }
    pub(crate) async fn drain(&mut self) {
        if self.link.is_none()
            && let Some(cell) = Rc::get_mut(&mut self.device)
        {
            cell.get_mut().drain().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn native_scrollback_restores_screen_and_cleans_text() {
        let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut device = Device {
            term: ProcessTerminal::with_output(Box::new(Sink(out.clone()))),
            pending: Rc::new(RefCell::new(Vec::new())),
            last: String::new(),
            on_exit: String::new(),
            inline: false,
            in_scrollback: false,
            focused: true,
            mouse: Capture::new(),
            locale: None,
            title: None,
            title_mux: Multiplexer::None,
            title_saved: false,
            session_status: None,
        };
        device.mouse.enabled = true;
        assert!(device.show("原页面".into()));
        assert!(device.scrollback("第一行\n恶意\x1b[31m文字"));
        let pending = device.pending.clone();
        let mut screen = Screen {
            device: Rc::new(RefCell::new(device)),
            link: None,
            revision: 0,
        };
        pending
            .borrow_mut()
            .extend(["\x1b[O".into(), "\x1b[<0;1;1m".into()]);
        assert!(screen.poll().1.is_empty());
        assert!(screen.in_scrollback());
        assert!(screen.visible_size().is_none());
        pending
            .borrow_mut()
            .extend(["\x1c".into(), "\r".into(), "y".into()]);
        let (redraw, events) = screen.poll();
        assert!(redraw && events.is_empty());
        assert!(screen.poll().1.is_empty());
        assert!(!screen.in_scrollback());
        assert_eq!(screen.visible_size(), Some(screen.size()));
        assert!(screen.mouse_enabled());
        assert!(screen.show("原页面".into()));
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        assert!(text.contains("\x1b[?1049l"));
        assert!(text.contains("第一行\r\n恶意[31m文字"));
        assert!(!text.contains("\x1b[31m"));
        assert!(text.contains("\x1b[?1049h"));
        assert_eq!(text.matches("原页面").count(), 2);
        assert!(text.contains(mouse::OFF));
        assert!(text.contains(mouse::ON));
        let mut device = screen.device.borrow_mut();
        // A sibling tab can become active while scrollback is open. Its first
        // paint must restore the alternate screen before writing its frame.
        assert!(device.scrollback("另一段"));
        assert!(device.show("另一标签".into()));
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let last_restore = text.rfind("\x1b[?1049h").unwrap();
        assert!(last_restore < text.rfind("另一标签").unwrap());
        device.inline = true;
        assert!(!device.scrollback("不输出"));
    }

    #[test]
    fn title_sequences_wrap_for_tmux_and_screen_and_strip_controls() {
        assert_eq!(
            Multiplexer::None.title("Kiana · 做完了"),
            "\x1b]0;Kiana · 做完了\x1b\\"
        );
        assert_eq!(Multiplexer::None.title("ki\x1bana\n"), "\x1b]0;kiana\x1b\\");
        assert_eq!(
            Multiplexer::Tmux.title("做完了"),
            "\x1bPtmux;\x1b\x1b]0;做完了\x1b\x1b\\\x1b\\"
        );
        assert_eq!(
            Multiplexer::Screen.title("做完了"),
            "\x1bP\x1b]0;做完了\x07\x1b\\"
        );
        assert_eq!(Multiplexer::None.title_stack(true), "\x1b[22;0t");
        assert_eq!(Multiplexer::None.title_stack(false), "\x1b[23;0t");
        assert_eq!(
            Multiplexer::Tmux.title_stack(true),
            "\x1bPtmux;\x1b\x1b[22;0t\x1b\\"
        );
        assert_eq!(
            Multiplexer::Screen.title_stack(false),
            "\x1bP\x1b[23;0t\x1b\\"
        );
    }
}
