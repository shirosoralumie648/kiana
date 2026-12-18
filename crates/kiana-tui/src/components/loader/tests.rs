use std::cell::Cell;
use std::sync::Arc;

use super::*;
use crate::text::visible_width;

fn identity() -> StyleFn {
    Arc::new(|text: &str| text.to_string())
}

#[test]
fn prepends_a_blank_line_and_renders_the_default_message() {
    let mut loader = Loader::new(None, identity(), identity(), DEFAULT_MESSAGE, None);
    let lines = loader.render(20);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "");
    assert!(lines[1].trim_start().starts_with("⠋ Loading..."));
    assert_eq!(visible_width(&lines[1]), 20);
    assert!(!loader.handles_input());
}

#[test]
fn hides_the_indicator_when_frames_are_empty() {
    let mut loader = Loader::new(
        None,
        identity(),
        identity(),
        "Working...",
        Some(LoaderIndicatorOptions {
            frames: Some(Vec::new()),
            interval_ms: None,
        }),
    );
    let lines = loader.render(20);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "");
    assert!(lines[1].trim_start().starts_with("Working..."));
}

#[test]
fn renders_custom_frames_verbatim_without_colorizing() {
    let spinner: StyleFn = Arc::new(|text: &str| format!("<{text}>"));
    let mut loader = Loader::new(
        None,
        spinner,
        identity(),
        "msg",
        Some(LoaderIndicatorOptions {
            frames: Some(vec!["*".to_string()]),
            interval_ms: None,
        }),
    );
    assert_eq!(loader.get_rendered_indicator(), "*");
    let lines = loader.render(20);
    assert!(lines[1].trim_start().starts_with("* msg"));
}

#[test]
fn updates_the_message_and_notifies_request_render() {
    let calls = Rc::new(Cell::new(0));
    let sink = Rc::clone(&calls);
    let request_render: RequestRenderCallback = Rc::new(move || sink.set(sink.get() + 1));
    let mut loader = Loader::new(
        Some(request_render),
        identity(),
        identity(),
        DEFAULT_MESSAGE,
        None,
    );
    let initial = calls.get();
    loader.set_message("Working...");
    assert!(calls.get() > initial);
    assert_eq!(loader.message(), "Working...");
    assert!(
        loader.render(20)[1]
            .trim_start()
            .starts_with("⠋ Working...")
    );
}

fn frames(frames: &[&str], interval_ms: f64) -> Option<LoaderIndicatorOptions> {
    Some(LoaderIndicatorOptions {
        frames: Some(frames.iter().map(|frame| (*frame).to_string()).collect()),
        interval_ms: Some(interval_ms),
    })
}

/// TS 的 `setInterval` 在两次渲染之间改写 `Text`；Rust 的惰性实现必须在 `render`
/// 时把文本同步到"此刻"的帧，否则 spinner 会冻结在构造时的帧（reviewer finding 1）。
#[test]
fn render_shows_the_frame_for_the_current_time() {
    let mut loader = Loader::new(
        None,
        identity(),
        identity(),
        "msg",
        frames(&["A", "B", "C", "D", "E"], 200.0),
    );
    assert_eq!(loader.render(20)[1].trim_end(), " A msg");
    std::thread::sleep(std::time::Duration::from_millis(250));
    assert_eq!(loader.render(20)[1].trim_end(), " B msg");
}

/// `setIndicator` 必须从第 0 帧重新开始，而不是沿用上一段动画的相位
/// （reviewer finding 3）。
#[test]
fn set_indicator_restarts_the_animation_at_frame_zero() {
    let mut loader = Loader::new(
        None,
        identity(),
        identity(),
        "msg",
        frames(&["A", "B"], 200.0),
    );
    std::thread::sleep(std::time::Duration::from_millis(250));
    loader.set_indicator(frames(&["A", "B"], 200.0));
    assert_eq!(loader.get_rendered_indicator(), "A");
    std::thread::sleep(std::time::Duration::from_millis(250));
    assert_eq!(loader.get_rendered_indicator(), "B");
}

/// `tick(now)` 是 spec 建议的宿主渲染循环节拍接口。
#[test]
fn tick_reports_when_the_frame_has_advanced() {
    let mut loader = Loader::new(
        None,
        identity(),
        identity(),
        "msg",
        frames(&["A", "B", "C"], 100.0),
    );
    let now = Instant::now();
    assert!(!loader.tick(now + std::time::Duration::from_millis(50)));
    assert!(loader.tick(now + std::time::Duration::from_millis(150)));
    loader.stop();
    assert!(!loader.tick(now + std::time::Duration::from_secs(10)));
}

/// 简化的可手动触发定时器：记录 delay 与最后排程的回调。
type PendingCallback = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

struct FakeTimer {
    pending: PendingCallback,
    delays: Rc<RefCell<Vec<u64>>>,
    cancels: Rc<Cell<usize>>,
}

impl Timer for FakeTimer {
    fn set(&mut self, delay_ms: u64, callback: Box<dyn FnOnce()>) {
        self.delays.borrow_mut().push(delay_ms);
        *self.pending.borrow_mut() = Some(callback);
    }

    fn cancel(&mut self) {
        self.cancels.set(self.cancels.get() + 1);
        *self.pending.borrow_mut() = None;
    }
}

/// 注入节拍器后，每个 interval 调用一次 requestRender 并重新排程（reviewer finding 2
/// 的实现路径；默认 [`crate::tui::NoopTimer`] 不调度，由宿主决定是否安装真实定时器）。
#[test]
fn timer_ticks_request_a_render_and_rearm() {
    let calls = Rc::new(Cell::new(0));
    let sink = Rc::clone(&calls);
    let request_render: RequestRenderCallback = Rc::new(move || sink.set(sink.get() + 1));
    let mut loader = Loader::new(
        Some(request_render),
        identity(),
        identity(),
        "msg",
        frames(&["A", "B", "C"], 10.0),
    );
    let pending: PendingCallback = Rc::new(RefCell::new(None));
    let delays = Rc::new(RefCell::new(Vec::new()));
    let cancels = Rc::new(Cell::new(0));
    loader.set_timer(Box::new(FakeTimer {
        pending: Rc::clone(&pending),
        delays: Rc::clone(&delays),
        cancels: Rc::clone(&cancels),
    }));

    assert_eq!(*delays.borrow(), vec![10]);
    let before = calls.get();
    let callback = pending.borrow_mut().take().expect("scheduled");
    callback();
    assert_eq!(calls.get(), before + 1);
    assert_eq!(*delays.borrow(), vec![10, 10], "re-armed after firing");
    let callback = pending.borrow_mut().take().expect("re-armed");
    callback();
    assert_eq!(calls.get(), before + 2);

    loader.stop();
    assert!(pending.borrow().is_none());
    assert!(cancels.get() > 0);
}

#[test]
fn ascii_only_mode_uses_ascii_spinner_frames_and_asterisk_when_reduced_motion() {
    use std::time::Duration;

    crate::accessibility::set_ascii_only_override(Some(true));

    let mut loader = Loader::new(None, identity(), identity(), DEFAULT_MESSAGE, None);
    let started_at = loader.started_at.expect("animation started");
    let observed: Vec<String> = (0..ASCII_FRAMES.len())
        .map(|step| {
            loader.get_rendered_indicator_at(
                started_at + Duration::from_millis((step as u64) * 80 + 1),
            )
        })
        .collect();
    assert_eq!(observed, vec!["-", "\\", "|", "/"]);
    for line in loader.render(20) {
        assert!(
            line.is_ascii(),
            "non-ASCII glyph in loader output: {line:?}"
        );
    }

    // Reduced motion uses `*` instead of `◌` in ASCII-only mode.
    loader.reduce_motion = true;
    loader.set_indicator(None);
    assert_eq!(loader.get_rendered_indicator(), "*");
    assert_eq!(loader.render(20)[1].trim(), "* Loading...");

    // Non-ASCII custom default frames also degrade to ASCII spinner / static `*`.
    const WAVE: [&str; 2] = ["▁▄█", "▂▆▇"];
    let mut wave_loader =
        Loader::with_default_frames(None, identity(), identity(), "Working", None, &WAVE);
    assert!(wave_loader.render(20)[1].trim().starts_with("- Working"));
    let mut single_loader =
        Loader::with_default_frames(None, identity(), identity(), "Idle", None, &WAVE[..1]);
    assert_eq!(single_loader.render(20)[1].trim(), "* Idle");

    crate::accessibility::set_ascii_only_override(None);
}
