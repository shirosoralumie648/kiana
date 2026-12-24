use crate::common;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use common::TestTerminal;
use kiana_tui::components::editor::{
    Editor, EditorImageAttachment, EditorOptions, EditorTheme, EditorTui, PasteCollapseConfig,
    PasteStore,
};
use kiana_tui::terminal::ProcessTerminal;
use kiana_tui::terminal_colors::Terminal;
use kiana_tui::text::visible_width;
use kiana_tui::tui::Focusable;

fn editor() -> Editor {
    let terminal: Rc<RefCell<Box<dyn Terminal>>> =
        Rc::new(RefCell::new(Box::new(TestTerminal::with_size(80, 24))));
    Editor::new(
        EditorTui::new(terminal, Rc::new(|| {})),
        EditorTheme::plain(),
        EditorOptions::default(),
    )
}

fn paste(editor: &mut Editor, content: &str) {
    editor.handle_input_data(&format!("\x1b[200~{content}\x1b[201~"));
}

#[test]
fn folded_paste_shows_first_line_expands_and_undoes() {
    let mut editor = editor();
    editor.set_focused(true);
    let text = format!(
        "数据库连接失败 {}\n{}",
        "a".repeat(40),
        "details\n".repeat(11)
    );
    paste(&mut editor, &text);
    let marker = editor.get_text();
    let wide = editor.render_editor(52);
    assert!(wide.iter().any(|line| line.contains("数据库连接失败")));
    assert!(wide.iter().any(|line| line.contains("expand")));
    assert!(wide.iter().all(|line| visible_width(line) <= 52));
    let narrow = editor.render_editor(18);
    assert!(narrow.iter().all(|line| visible_width(line) <= 18));
    assert!(!narrow.iter().any(|line| line.contains("expand")));

    editor.handle_input_data("\x1be");
    assert_eq!(editor.get_text(), text);
    assert_eq!(editor.get_cursor(), (0, 0));
    editor.handle_input_data("\x1f");
    assert_eq!(editor.get_text(), marker);
    assert_eq!(editor.get_expanded_text(), text);
}

#[test]
fn every_delete_route_renumbers_and_restores_markers_on_undo() {
    let first = "one\n".repeat(11);
    let second = "two\n".repeat(11);
    for (placement, delete) in [
        ("\x05", "\x7f"),
        ("\x01", "\x1b[3~"),
        ("\x05", "\x17"),
        ("\x01", "\x1bd"),
        ("\x05", "\x15"),
        ("\x01", "\x0b"),
    ] {
        let mut editor = editor();
        paste(&mut editor, &first);
        editor.handle_input_data("\n");
        paste(&mut editor, &second);
        editor.render_editor(80);
        editor.handle_input_data("\x1b[A");
        editor.handle_input_data(placement);
        editor.handle_input_data(delete);
        assert_eq!(editor.get_text(), "\n[paste #1 +12 lines]", "{delete:?}");
        assert_eq!(editor.get_expanded_text(), format!("\n{second}"));
        editor.handle_input_data("\x1f");
        assert_eq!(editor.get_expanded_text(), format!("{first}\n{second}"));
    }
}

#[test]
fn yanking_removed_marker_keeps_its_payload_after_renumbering() {
    let mut editor = editor();
    let first = "from first\n".repeat(11);
    let second = "from second\n".repeat(11);
    paste(&mut editor, &first);
    editor.handle_input_data("\n");
    paste(&mut editor, &second);
    editor.render_editor(80);
    editor.handle_input_data("\x1b[A");
    editor.handle_input_data("\x01");
    editor.handle_input_data("\x0b");
    editor.handle_input_data("\x19");
    assert_eq!(editor.get_expanded_text(), format!("{first}\n{second}"));
}

#[test]
fn legacy_terminal_multiline_reads_do_not_submit_editor_input() {
    let editor = Rc::new(RefCell::new(editor()));
    let submitted = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&submitted);
    editor.borrow_mut().on_submit = Some(Box::new(move |text| {
        observed.borrow_mut().push(text.to_owned());
    }));
    let mut terminal = ProcessTerminal::with_output(Box::new(std::io::sink()));
    let input_editor = Rc::clone(&editor);
    terminal.set_input_handler(Box::new(move |input| {
        input_editor.borrow_mut().handle_input_data(input);
    }));
    terminal.query_and_enable_kitty_protocol();
    terminal.set_unframed_paste_delay(Some(16));
    terminal.feed_input_str("one\r\n\t中文\rtwo\r");
    assert!(submitted.borrow().is_empty());
    terminal.poll(Instant::now() + Duration::from_millis(120));
    assert_eq!(editor.borrow().get_text(), "one\n    中文\ntwo\n");
    terminal.feed_input_str("\r");
    assert_eq!(submitted.borrow().as_slice(), &["one\n    中文\ntwo"]);
}

#[test]
fn paste_collapse_thresholds() {
    let mut editor = editor();
    assert_eq!(
        PasteCollapseConfig::default(),
        PasteCollapseConfig {
            enabled: true,
            max_lines: 10,
            max_chars: 1000,
        }
    );
    let ten_lines = "a\n".repeat(9) + "last";
    paste(&mut editor, &ten_lines);
    assert_eq!(editor.get_text(), ten_lines);
    editor.set_text("");
    let eleven_lines = ten_lines + "\n";
    paste(&mut editor, &eleven_lines);
    assert_eq!(editor.get_text(), "[paste #1 +11 lines]");
    assert_eq!(editor.get_expanded_text(), eleven_lines);

    editor.set_text("");
    let thousand_units = "😀".repeat(500);
    paste(&mut editor, &thousand_units);
    assert_eq!(editor.get_text(), thousand_units);
    editor.set_text("");
    paste(&mut editor, &(thousand_units + "X"));
    assert_eq!(editor.get_text(), "[paste #1 1001 chars]");

    editor.set_text("");
    assert_eq!(
        editor.set_paste_collapse_config(PasteCollapseConfig {
            max_lines: 3,
            ..PasteCollapseConfig::default()
        }),
        None
    );
    paste(&mut editor, "a\nb\nc\nd");
    assert_eq!(editor.get_text(), "[paste #1 +4 lines]");
}

#[test]
fn collapse_disabled() {
    let mut editor = editor();
    editor.set_paste_collapse_config(PasteCollapseConfig {
        enabled: false,
        max_lines: 1,
        max_chars: 1,
    });
    paste(&mut editor, "several\nlines\n");
    assert_eq!(editor.get_text(), "several\nlines\n");
}

#[test]
fn invalid_threshold_clamped() {
    let mut editor = editor();
    for max_lines in [0, -5] {
        editor.set_text("");
        let diagnostic = editor
            .set_paste_collapse_config(PasteCollapseConfig {
                max_lines,
                max_chars: u64::MAX,
                ..PasteCollapseConfig::default()
            })
            .unwrap();
        assert!(diagnostic.contains("ui.paste.maxLines"));
        let long_line = "x".repeat(2000);
        paste(&mut editor, &long_line);
        assert_eq!(editor.get_text(), long_line);
        editor.set_text("");
        paste(&mut editor, "a\nb");
        assert_eq!(editor.get_text(), "[paste #1 +2 lines]");
    }
}

#[test]
fn stored_paste_survives_a_new_editor_and_retains_missing_marker() {
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).unwrap();
    let root =
        std::env::temp_dir().join(format!("kiana-editor-{:016x}", u64::from_ne_bytes(random)));
    let store = Rc::new(PasteStore::new(&root));
    let text = "one\n".repeat(12);
    let mut first = editor();
    first.set_paste_store(Some(store.clone()));
    paste(&mut first, &text);
    let marker = first.get_text();
    let key = first.stored_paste_key(1).unwrap().to_owned();
    drop(first);

    let mut restored = editor();
    let reopened = Rc::new(PasteStore::new(&root));
    restored.set_paste_store(Some(reopened.clone()));
    restored.set_text(&marker);
    assert!(restored.register_stored_paste(1, key));
    assert_eq!(restored.get_expanded_text(), text);
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(restored.get_expanded_text(), marker);
    assert_eq!(reopened.warning_count(), 1);
}

#[test]
fn attachment_markers_support_deletion_undo_and_submission() {
    let mut editor = editor();
    let image = EditorImageAttachment {
        mime_type: "image/png".to_owned(),
        data: "aGVsbG8=".to_owned(),
    };
    assert_eq!(editor.insert_image_attachment(image.clone()), 1);
    assert_eq!(editor.get_text(), "[Image #1]");
    assert_eq!(
        editor.get_image_attachments().as_slice(),
        std::slice::from_ref(&image)
    );
    editor.handle_input_data("\x7f");
    assert!(editor.get_image_attachments().is_empty());
    assert!(editor.get_text().starts_with("[Image #1"));
    editor.handle_input_data("\x1b[45;5u");
    assert_eq!(
        editor.get_image_attachments().as_slice(),
        std::slice::from_ref(&image)
    );
    let submitted = Rc::new(RefCell::new(None));
    let observed = Rc::clone(&submitted);
    editor.set_on_submit_with_images(Some(Box::new(move |text, images| {
        *observed.borrow_mut() = Some((text.to_string(), images.to_vec()));
    })));
    editor.handle_input_data("\r");
    assert_eq!(
        *submitted.borrow(),
        Some(("[Image #1]".into(), vec![image]))
    );
    assert!(editor.get_text().is_empty());
    assert!(editor.get_image_attachments().is_empty());
}
