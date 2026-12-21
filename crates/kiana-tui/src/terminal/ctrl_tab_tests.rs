use super::ProcessTerminal;
use std::{cell::RefCell, rc::Rc, time::Instant};

#[test]
fn ctrl_tab_hint_respects_ordinary_keys_kitty_and_bracketed_paste() {
    let mut terminal = ProcessTerminal::with_output(Box::new(std::io::sink()));
    terminal.setup_stdin_buffer();
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    terminal.set_input_handler(Box::new(move |key| sink.borrow_mut().push(key.to_owned())));
    let now = Instant::now();
    terminal.feed_input_str_at(now, "\t", false);
    terminal.feed_input_str_at(now, "\t", true);
    terminal.feed_input_str_at(now, "\x1b[200~", false);
    terminal.feed_input_str_at(now, "\t", true);
    terminal.feed_input_str_at(now, "\x1b[201~", false);
    terminal.kitty_protocol_active = true;
    terminal.feed_input_str_at(now, "\t", true);
    assert_eq!(
        &*events.borrow(),
        &["\t", "\x1b[9;5u", "\x1b[200~\t\x1b[201~", "\t"]
    );
}

#[test]
fn coalesced_enter_submits_and_only_framed_newlines_are_pasted() {
    let mut terminal = ProcessTerminal::with_output(Box::new(std::io::sink()));
    terminal.setup_stdin_buffer();
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    terminal.set_input_handler(Box::new(move |s| sink.borrow_mut().push(s.to_owned())));
    let now = Instant::now();
    for input in ["输完\r", "fast", "\r", "\x1b[200~甲\r", "乙\x1b[201~\r"] {
        terminal.feed_input_str_at(now, input, false);
    }
    assert_eq!(
        &*events.borrow(),
        &[
            "输",
            "完",
            "\r",
            "f",
            "a",
            "s",
            "t",
            "\r",
            "\x1b[200~甲\r乙\x1b[201~",
            "\r"
        ]
    );
    events.borrow_mut().clear();
    terminal.set_unframed_paste_delay(Some(16));
    terminal.feed_input_str_at(now, "abc", false);
    terminal.feed_input_str_at(now + std::time::Duration::from_millis(12), "\r", false);
    terminal.poll(now + std::time::Duration::from_millis(200));
    assert_eq!(&*events.borrow(), &["a", "b", "c", "\x1b[200~\r\x1b[201~"]);
    events.borrow_mut().clear();
    terminal.feed_input_str_at(now, "\x1b[200~ok\x1b[201~a\r", false);
    assert_eq!(&*events.borrow(), &["\x1b[200~ok\x1b[201~", "a", "\r"]);
}
