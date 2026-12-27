//! Protect unframed multiline input on terminals without working bracketed paste.

use std::time::{Duration, Instant};

use crate::stdin::{MAX_PASTE_BYTES, StdinEvent};

const PASTE_IDLE: Duration = Duration::from_millis(120);
const FAST_RUN_CHARS: usize = 3;

#[derive(Default)]
pub(super) struct PasteBurst {
    gap: Option<Duration>,
    last_text: Option<Instant>,
    fast_ascii_count: usize,
    buffered: Option<Buffered>,
}

struct Buffered {
    last_input: Instant,
    text: String,
    confirmed: bool,
    truncated: bool,
}

impl super::ProcessTerminal {
    /// Use the legacy timing heuristic only when the host lacks bracketed
    /// paste. The normal path never guesses from how stdin split a read.
    pub fn set_unframed_paste_delay(&mut self, millis: Option<u64>) {
        self.paste_burst = PasteBurst {
            gap: millis
                .filter(|n| *n != 0)
                .map(|n| Duration::from_millis(n.min(100))),
            ..PasteBurst::default()
        };
    }
}

impl PasteBurst {
    pub(super) fn feed(&mut self, now: Instant, events: Vec<StdinEvent>) -> Vec<StdinEvent> {
        if self.gap.is_none() {
            return events;
        }
        let mut output: Vec<_> = self.poll(now).into_iter().collect();
        let mut events = events.into_iter().peekable();
        while let Some(event) = events.next() {
            let first = match event {
                StdinEvent::Data(text) if is_literal_text(&text) => text,
                event => {
                    output.extend(self.flush());
                    self.last_text = None;
                    self.fast_ascii_count = 0;
                    // A real frame proves that timing inference is unnecessary.
                    if matches!(event, StdinEvent::Paste(_)) {
                        self.gap = None;
                        output.push(event);
                        output.extend(events);
                        break;
                    }
                    output.push(event);
                    continue;
                }
            };
            let mut run = vec![first];
            while let Some(StdinEvent::Data(text)) = events
                .next_if(|event| matches!(event, StdinEvent::Data(text) if is_literal_text(text)))
            {
                run.push(text);
            }
            self.push_run(now, run, &mut output);
        }
        output
    }

    fn push_run(&mut self, now: Instant, run: Vec<String>, output: &mut Vec<StdinEvent>) {
        let has_enter = run.iter().any(|text| is_enter(text));
        let has_char = run
            .iter()
            .any(|text| !matches!(text.as_str(), "\r" | "\n" | "\t"));
        let fast = self
            .last_text
            .is_some_and(|last| now.saturating_duration_since(last) < self.gap.unwrap_or_default());
        if self.buffered.is_some() || has_enter && run.len() > 1 {
            let buffer = self.buffered.get_or_insert_with(|| Buffered {
                last_input: now,
                text: String::new(),
                confirmed: true,
                truncated: false,
            });
            if has_enter || has_char || buffer.confirmed {
                buffer.confirmed = true;
                buffer.last_input = now;
                for text in run {
                    if buffer.truncated || buffer.text.len() + text.len() > MAX_PASTE_BYTES {
                        buffer.truncated = true;
                        break;
                    }
                    buffer.text.push_str(&text);
                }
                self.last_text = None;
                self.fast_ascii_count = 0;
                return;
            }
            output.extend(self.flush());
        }

        // A rapidly delivered ASCII run is sufficient evidence. In the weaker case, keep a
        // nearby Enter for one character interval and wait for the next bytes to confirm it.
        // Ordinary text and IME commits are echoed immediately.
        if run.len() == 1 && has_enter && fast {
            self.buffered = Some(Buffered {
                last_input: now,
                text: run.into_iter().next().expect("one Enter"),
                confirmed: self.fast_ascii_count >= FAST_RUN_CHARS,
                truncated: false,
            });
            self.last_text = None;
            self.fast_ascii_count = 0;
            return;
        }
        self.last_text = has_char.then_some(now);
        let carried = if fast { self.fast_ascii_count } else { 0 };
        self.fast_ascii_count = if has_char && run.iter().all(|text| text.is_ascii()) {
            (carried + run.len()).min(FAST_RUN_CHARS)
        } else {
            0
        };
        output.extend(run.into_iter().map(StdinEvent::Data));
    }

    pub(super) fn poll(&mut self, now: Instant) -> Option<StdinEvent> {
        let buffer = self.buffered.as_ref()?;
        let idle = if buffer.confirmed {
            PASTE_IDLE
        } else {
            self.gap.unwrap_or_default()
        };
        if now.saturating_duration_since(buffer.last_input) >= idle {
            self.flush()
        } else {
            None
        }
    }

    /// 当前挂起的粘贴结算时刻；没有挂起内容时返回 `None`。
    pub(super) fn deadline(&self) -> Option<Instant> {
        let buffer = self.buffered.as_ref()?;
        let idle = if buffer.confirmed {
            PASTE_IDLE
        } else {
            self.gap.unwrap_or_default()
        };
        buffer.last_input.checked_add(idle)
    }

    fn flush(&mut self) -> Option<StdinEvent> {
        let buffer = self.buffered.take()?;
        Some(if buffer.confirmed {
            StdinEvent::Paste(buffer.text)
        } else {
            StdinEvent::Data(buffer.text)
        })
    }
}

fn is_enter(text: &str) -> bool {
    matches!(text, "\r" | "\n")
}

fn is_literal_text(text: &str) -> bool {
    matches!(text, "\r" | "\n" | "\t") || (!text.is_empty() && !text.chars().any(char::is_control))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(text: &str) -> StdinEvent {
        StdinEvent::Data(text.to_owned())
    }

    #[test]
    fn split_paste_buffers_newlines_and_later_text_until_quiet() {
        let now = Instant::now();
        let mut burst = PasteBurst {
            gap: Some(Duration::from_millis(8)),
            ..Default::default()
        };
        assert_eq!(burst.feed(now, vec![data("字")]), [data("字")]);
        assert!(
            burst
                .feed(now + Duration::from_millis(1), vec![data("\r")])
                .is_empty()
        );
        assert!(
            burst
                .feed(now + Duration::from_millis(3), vec![data("二"), data("\r")])
                .is_empty()
        );
        assert!(
            burst
                .feed(
                    now + Duration::from_millis(90),
                    vec![data("\r"), data("末")]
                )
                .is_empty()
        );
        assert_eq!(
            burst.poll(now + Duration::from_millis(210)),
            Some(StdinEvent::Paste("\r二\r\r末".to_owned()))
        );
        assert_eq!(
            burst.feed(now + Duration::from_millis(220), vec![data("\r")]),
            [data("\r")]
        );
    }

    #[test]
    fn immediate_ime_input_and_a_single_enter_remain_normal_keys() {
        let now = Instant::now();
        let mut burst = PasteBurst {
            gap: Some(Duration::from_millis(8)),
            ..Default::default()
        };
        assert_eq!(
            burst.feed(now, vec![data("汉"), data("字")]),
            [data("汉"), data("字")]
        );
        assert!(
            burst
                .feed(now + Duration::from_millis(1), vec![data("\r")])
                .is_empty()
        );
        assert_eq!(burst.poll(now + Duration::from_millis(9)), Some(data("\r")));
        assert!(burst.poll(now + Duration::from_secs(1)).is_none());
    }

    #[test]
    fn rapid_ascii_protects_enter_without_waiting_for_the_following_line() {
        let now = Instant::now();
        let mut burst = PasteBurst {
            gap: Some(Duration::from_millis(8)),
            ..Default::default()
        };
        assert_eq!(
            burst.feed(now, vec![data("a"), data("b"), data("c")]),
            [data("a"), data("b"), data("c")]
        );
        assert!(
            burst
                .feed(now + Duration::from_millis(1), vec![data("\r")])
                .is_empty()
        );
        assert!(burst.poll(now + Duration::from_millis(20)).is_none());
        assert_eq!(
            burst.poll(now + Duration::from_millis(121)),
            Some(StdinEvent::Paste("\r".to_owned()))
        );
    }

    #[test]
    fn escape_and_framed_paste_keep_their_order_and_identity() {
        let now = Instant::now();
        let mut burst = PasteBurst {
            gap: Some(Duration::from_millis(8)),
            ..Default::default()
        };
        let framed = StdinEvent::Paste("actual framed paste".to_owned());
        assert_eq!(
            burst.feed(
                now,
                vec![
                    data("a"),
                    data("\r"),
                    data("b"),
                    data("\x1b[D"),
                    framed.clone()
                ]
            ),
            [StdinEvent::Paste("a\rb".to_owned()), data("\x1b[D"), framed,]
        );
    }
}
