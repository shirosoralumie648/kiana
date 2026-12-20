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
