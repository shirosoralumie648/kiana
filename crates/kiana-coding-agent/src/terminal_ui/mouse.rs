//! Mouse tracking for the Agent and Work screens. The renderer supplies the
//! bounds and action of each control in terminal cells, never transcript text.
use kiana_tui::alt_screen::parse_sgr_mouse_event;

pub(crate) const ON: &str = "\x1b[?1000h\x1b[?1006h";
pub(crate) const OFF: &str = "\x1b[?1006l\x1b[?1000l";

pub(crate) enum Input {
    Key(String),
    Pointer(Pointer),
    Capture(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gesture {
    Click,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Pointer {
    pub(crate) gesture: Gesture,
    pub(super) x: usize,
    pub(super) y: usize,
}

#[derive(Default)]
pub(super) struct Capture {
    pub(super) enabled: bool,
    pressed: Option<(usize, usize)>,
}

impl Capture {
    pub(super) fn new() -> Self {
        let disabled = std::env::var("KIANA_TUI_MOUSE").is_ok_and(|s| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "no" | "false"
            )
        });
        Self {
            enabled: !disabled && std::env::var("TERM").as_deref() != Ok("dumb"),
            pressed: None,
        }
    }
    pub(super) fn pressed(&self) -> Option<Pointer> {
        self.pressed.map(|(x, y)| Pointer {
            x,
            y,
            gesture: Gesture::Click,
        })
    }
    pub(super) fn cancel(&mut self) {
        self.pressed = None;
    }
    pub(super) fn decode(&mut self, data: String) -> Option<Input> {
        let pressed = self.pressed.take();
        if data.starts_with("\x1b[<") || data.starts_with("\x1b[M") {
            if !self.enabled {
                return None;
            }
            let event = parse_sgr_mouse_event(&data)?;
            let x = usize::try_from(event.x).ok()?;
            let y = usize::try_from(event.y).ok()?;
            let gesture = match (event.button, event.release) {
                (0, false) => {
                    self.pressed = Some((x, y));
                    return None;
                }
                (0, true) if pressed == Some((x, y)) => Gesture::Click,
                (64, false) => Gesture::Up,
                (65, false) => Gesture::Down,
                _ => return None,
            };
            return Some(Input::Pointer(Pointer { gesture, x, y }));
        }
        if super::matches_key(&data, "ctrl+\\") {
            if kiana_tui::keys::is_key_repeat(&data) {
                return None;
            }
            self.enabled = !self.enabled;
            return Some(Input::Capture(self.enabled));
        }
        Some(Input::Key(data))
    }
}

/// The two native views share these keyboard equivalents. Only labels
/// authored by the UI can get here.
pub(crate) fn key(label: &str) -> Option<&'static str> {
    Some(match label {
        "Enter" => "\r",
        "Esc" => "\x1b",
        "Ctrl+P" | "/" => "\x10",
        "Ctrl+R" => "\x12",
        "Ctrl+Q" => "\x11",
        "Ctrl+O" => "\x0f",
        "Ctrl+T" => "\x14",
        "Ctrl+F" => "\x06",
        "Ctrl+J" => "\n",
        "Ctrl+S" => "\x13",
        "Ctrl+G" => "\x07",
        "Ctrl+\\" => "\x1c",
        "Tab" => "\t",
        "Backspace" | "退格" => "\x7f",
        "空格" => " ",
        "↑" => "\x1b[A",
        "↑↓" => "\x1b[B",
        "←" => "\x1b[D",
        "←→" => "\x1b[C",
        "PgUp" => "\x1b[5~",
        "PgUp/PgDn" => "\x1b[6~",
        _ => return None,
    })
}

pub(crate) fn notice(enabled: bool) -> &'static str {
    if enabled {
        "鼠标已开启   Ctrl+\\ 切换为终端选字"
    } else {
        "可用终端选字复制   Ctrl+\\ 恢复点击"
    }
}

#[derive(PartialEq, Eq)]
struct Region<A> {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    wheel: bool,
    action: A,
}

/// Relative to the view that paints these cells. A child view can only add
/// targets inside its visible bounds, including when placed in a split pane.
#[derive(PartialEq, Eq)]
pub(crate) struct Hits<A> {
    width: usize,
    height: usize,
    regions: Vec<Region<A>>,
}

impl<A> Hits<A> {
    pub(crate) fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            regions: vec![],
        }
    }
    pub(crate) fn width(&self) -> usize {
        self.width
    }
    fn push(&mut self, mut r: Region<A>) {
        r.width = r.width.min(self.width.saturating_sub(r.x));
        r.height = r.height.min(self.height.saturating_sub(r.y));
        if r.width > 0 && r.height > 0 {
            self.regions.push(r)
        }
    }
    pub(crate) fn row(&mut self, x: usize, y: usize, width: usize, action: A) {
        self.area(x, y, width, 1, action)
    }
    pub(crate) fn area(&mut self, x: usize, y: usize, width: usize, height: usize, action: A) {
        self.push(Region {
            x,
            y,
            width,
            height,
            wheel: false,
            action,
        })
    }
    pub(crate) fn wheel(&mut self, x: usize, y: usize, width: usize, height: usize, action: A) {
        self.push(Region {
            x,
            y,
            width,
            height,
            wheel: true,
            action,
        })
    }
    pub(crate) fn place(&mut self, x: usize, y: usize, child: Self) {
        for mut r in child.regions {
            r.x += x;
            r.y += y;
            self.push(r);
        }
    }
    pub(crate) fn target(&self, p: Pointer) -> Option<(&A, usize)> {
        self.regions
            .iter()
            .rev()
            .find(|r| {
                r.wheel == (p.gesture != Gesture::Click)
                    && (r.x..r.x + r.width).contains(&p.x)
                    && (r.y..r.y + r.height).contains(&p.y)
            })
            .map(|r| (&r.action, p.x - r.x))
    }
}

impl<A> Hits<A> {
    /// Only pass the UI's own shortcut labels here. Align the hit area with
    /// the key *and* its description, leaving the spaces between them inert.
    pub(crate) fn shortcuts(
        &mut self,
        mut x: usize,
        y: usize,
        labels: &str,
        bind: fn(&str) -> Option<A>,
    ) {
        use kiana_tui::text::visible_width;
        let mut rest = labels;
        while !rest.is_empty() {
            let text = rest.trim_start_matches(' ');
            x += rest.len() - text.len();
            let label = text.split("  ").next().unwrap_or_default();
            if label.is_empty() {
                break;
            }
            let width = visible_width(label);
            let key = label.split_whitespace().next().unwrap_or_default();
            if x + width <= self.width
                && let Some(action) = bind(key)
            {
                self.row(x, y, width, action);
                // Both halves of a paired key hint have their own action.
                let first = match key {
                    "↑↓" => Some("↑"),
                    "←→" => Some("←"),
                    "PgUp/PgDn" => Some("PgUp"),
                    "Y/N" => Some("Y"),
                    _ => None,
                };
                if let Some(first) = first
                    && let Some(action) = bind(first)
                {
                    self.row(x, y, visible_width(first), action);
                }
            }
            x += width;
            rest = &text[label.len()..];
        }
    }

    /// Use exactly the same window as menu::choices, including at both ends.
    pub(crate) fn choices(
        &mut self,
        y: usize,
        index: usize,
        count: usize,
        cap: usize,
        bind: fn(usize) -> A,
    ) {
        let start = super::style::window(index.min(count.saturating_sub(1)), count, cap);
        for (r, i) in (start..count).take(cap).enumerate() {
            self.row(0, y + r, self.width, bind(i));
        }
    }
}

/// Wheel scrolling stops at an edge. Arrow-key cycling is still available.
pub(crate) fn step(index: usize, len: usize, up: bool) -> usize {
    if up {
        index.saturating_sub(1)
    } else {
        index.saturating_add(1)
    }
    .min(len.saturating_sub(1))
}

#[cfg(test)]
pub(crate) fn click(x: usize, y: usize) -> Pointer {
    Pointer {
        gesture: Gesture::Click,
        x,
        y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse() -> Capture {
        Capture {
            enabled: true,
            pressed: None,
        }
    }

    #[test]
    fn a_click_requires_one_matching_press_and_release() {
        let mut c = mouse();
        for report in [
            "\x1b[<0;7;4m",
            "\x1b[<0;7;4M",
            "\x1b[<0;9;4m", // drag
            "\x1b[<2;7;4M",
            "\x1b[<2;7;4m", // right
            "\x1b[<32;7;4M",
            "\x1b[<4;7;4M",
            "\x1b[<4;7;4m", // motion, shift
            "\x1b[<0;0;4M",
            "\x1b[<0;0;4m",
            "\x1b[<invalid",
            "\x1b[M   ",
        ] {
            assert!(c.decode(report.into()).is_none(), "{report:?}");
        }
        assert!(c.decode("\x1b[<0;7;4M".into()).is_none());
        assert!(matches!(
            c.decode("\x1b[<0;7;4m".into()),
            Some(Input::Pointer(Pointer {
                gesture: Gesture::Click,
                x: 6,
                y: 3
            }))
        ));
        assert!(c.decode("\x1b[<0;7;4m".into()).is_none());
        c.decode("\x1b[<0;7;4M".into());
        c.cancel();
        assert!(c.decode("\x1b[<0;7;4m".into()).is_none());
    }

    #[test]
    fn paste_is_inert_and_switching_capture_consumes_stale_reports() {
        let mut c = mouse();
        let paste = "\x1b[200~\x1b[<0;7;4M\x1b[<0;7;4m\x1b[201~";
        assert!(matches!(c.decode(paste.into()),Some(Input::Key(k)) if k==paste));
        assert!(matches!(
            c.decode("\x1c".into()),
            Some(Input::Capture(false))
        ));
        assert!(c.decode("\x1b[<65;8;3M".into()).is_none());
        assert!(matches!(
            c.decode("\x1c".into()),
            Some(Input::Capture(true))
        ));
        assert!(matches!(
            c.decode("\x1b[<64;8;3M".into()),
            Some(Input::Pointer(Pointer {
                gesture: Gesture::Up,
                x: 7,
                y: 2
            }))
        ));
    }

    #[test]
    fn clip_nested_panes_and_keep_wheel_actions_separate() {
        let mut frame = Hits::new(18, 7);
        frame.wheel(0, 0, 18, 7, 100);
        let mut pane = Hits::new(10, 4);
        pane.choices(1, 8, 10, 4, |i| i);
        pane.wheel(4, 0, 6, 4, 200);
        frame.place(2, 3, pane);
        let action = |x, y, gesture| {
            frame
                .target(Pointer { x, y, gesture })
                .map(|(a, col)| (*a, col))
        };
        assert_eq!(action(5, 4, Gesture::Click), Some((6, 3)));
        assert_eq!(action(8, 6, Gesture::Click), Some((8, 6)));
        assert_eq!(action(12, 4, Gesture::Click), None);
        assert_eq!(action(3, 7, Gesture::Click), None);
        assert_eq!(action(5, 5, Gesture::Down), Some((100, 5)));
        assert_eq!(action(6, 5, Gesture::Up), Some((200, 0)));
        assert_eq!(action(usize::MAX, usize::MAX, Gesture::Click), None);
    }

    #[test]
    fn shortcuts_require_the_full_visible_label() {
        let mut hits = Hits::new(25, 3);
        hits.shortcuts(1, 1, "↑↓ 选择   Enter 确认   Esc 取消", |key| {
            Some(key.to_owned())
        });
        let at = |x| {
            hits.target(Pointer {
                x,
                y: 1,
                gesture: Gesture::Click,
            })
            .map(|(a, _)| a.as_str())
        };
        assert_eq!(at(3), Some("↑↓"));
        assert_eq!(at(9), None);
        assert_eq!(at(19), Some("Enter"));
        assert_eq!(at(24), None);
    }
}

#[cfg(test)]
impl Pointer {
    pub(crate) fn click_at(x: usize, y: usize) -> Self {
        Self {
            gesture: Gesture::Click,
            x,
            y,
        }
    }
}
