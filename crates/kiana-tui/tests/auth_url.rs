//! `AuthUrlComponent` 的组件级测试（对应 TS `auth-url-copy.test.ts` 的相关断言）。

use crate::ui_kit_common;

use std::cell::RefCell;
use std::rc::Rc;

use kiana_tui::Component;
use kiana_tui::theme::ThemeColor;
use kiana_tui::ui_kit::AuthUrlComponent;

const URL: &str = "https://auth.example.invalid/authorize?xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";

fn click_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd+click to open"
    } else {
        "Ctrl+click to open"
    }
}

#[test]
fn renders_url_hyperlink_and_key_hint() {
    ui_kit_common::setup();
    let (request_render, renders) = ui_kit_common::request_render();
    let mut component = AuthUrlComponent::new(Some(request_render), URL);

    assert_eq!(component.url, URL);

    // 构造时会调用 setHint → requestRender。
    assert_eq!(renders.get(), 1);

    let plain = ui_kit_common::render_plain(&mut component, 80);
    assert!(plain.contains("ctrl+x to copy"), "plain: {plain:?}");
    assert!(plain.contains(click_hint()), "plain: {plain:?}");
    assert!(plain.contains("•"), "plain: {plain:?}");
    // 长 URL 在 80 列会换行；在足够宽的渲染里应完整出现。
    let wide = kiana_tui::strip_terminal_sequences(&component.render(URL.len() + 10).join(""));
    assert!(wide.contains(URL), "wide: {wide:?}");

    // OSC 8 超链接：ST（ESC + 反斜杠）结尾，text 在前。
    let url_line = component.render(URL.len() + 10)[0].clone();
    let expected_link = format!("\x1b]8;;{URL}\x1b\\{URL}\x1b]8;;\x1b\\");
    assert!(url_line.contains(&expected_link), "url line: {url_line:?}");
    let hint = component.hint_text();
    let expected_click_link = format!("\x1b]8;;{URL}\x1b\\{}\x1b]8;;\x1b\\", click_hint());
    assert!(hint.contains(&expected_click_link), "hint: {hint:?}");

    // URL 用 accent 色（左留白 1 列，所以不在行首）。
    assert!(
        url_line.contains(&ui_kit_common::fg_ansi(ThemeColor::Accent)),
        "url line should carry accent ansi: {url_line:?}"
    );
}

#[test]
fn copy_success_shows_copied_hint() {
    ui_kit_common::setup();
    let (request_render, renders) = ui_kit_common::request_render();
    let mut component = AuthUrlComponent::new(Some(request_render), URL);
    let renders_before = renders.get();

    let received: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&received);
    ui_kit_common::block_on(component.copy_with(|url: String| async move {
        sink.borrow_mut().push(url);
        Ok::<(), String>(())
    }));

    assert_eq!(*received.borrow(), vec![URL.to_string()]);
    assert_eq!(
        component.hint_text(),
        {
            // 点击提示 + 分隔符保持 dim，suffix 由调用方着色（success）。
            let mut expected = ui_kit_common::fg(
                ThemeColor::Dim,
                &format!("\x1b]8;;{URL}\x1b\\{}\x1b]8;;\x1b\\", click_hint()),
            );
            expected.push(' ');
            expected.push_str(&ui_kit_common::fg(ThemeColor::Dim, "•"));
            expected.push(' ');
            expected.push_str(&ui_kit_common::fg(
                ThemeColor::Success,
                "Copied URL to clipboard",
            ));
            expected
        },
        "suffix must not be re-colored, only wrapped in success"
    );
    assert_eq!(renders.get(), renders_before + 1);

    let plain = ui_kit_common::render_plain(&mut component, 80);
    assert!(plain.contains("Copied URL to clipboard"));
}

#[test]
fn copy_failure_shows_error_message_verbatim() {
    ui_kit_common::setup();
    let (request_render, renders) = ui_kit_common::request_render();
    let mut component = AuthUrlComponent::new(Some(request_render), URL);
    let renders_before = renders.get();

    ui_kit_common::block_on(component.copy_with(|_url: String| async move {
        Err::<(), String>("Clipboard unavailable: no clipboard tool".to_string())
    }));

    assert!(component.hint_text().contains(&ui_kit_common::fg(
        ThemeColor::Error,
        "Clipboard unavailable: no clipboard tool"
    )));
    assert_eq!(renders.get(), renders_before + 1);
    let plain = ui_kit_common::render_plain(&mut component, 80);
    assert!(plain.contains("Clipboard unavailable: no clipboard tool"));
}

#[test]
fn renders_within_every_width() {
    ui_kit_common::setup();
    let (request_render, _renders) = ui_kit_common::request_render();
    let mut component = AuthUrlComponent::new(Some(request_render), URL);
    ui_kit_common::assert_width_invariant(&mut component, &ui_kit_common::WIDTHS);

    let mut empty = AuthUrlComponent::new(None, "");
    ui_kit_common::assert_width_invariant(&mut empty, &ui_kit_common::WIDTHS);
}

#[test]
fn invalidate_and_mouse_delegate_without_panicking() {
    ui_kit_common::setup();
    let mut component = AuthUrlComponent::new(None, URL);
    component.invalidate();
    let before = component.render(40);
    component.invalidate();
    assert_eq!(component.render(40), before);
    assert!(!kiana_tui::Component::handles_input(&component));
    assert_eq!(
        component
            .container_children()
            .map(|children| children.len()),
        Some(2)
    );
}

#[test]
fn hint_with_unbound_copy_key_keeps_the_leading_space() {
    ui_kit_common::setup();
    // 只保留 tui 默认定义（没有 app.message.copy）→ keyText 为空串，但提示仍输出描述前的空格。
    kiana_tui::set_keybindings(kiana_tui::keybindings::KeybindingsManager::with_defaults());
    let component = AuthUrlComponent::new(None, URL);
    let hint = component.hint_text();
    assert!(
        hint.contains(&ui_kit_common::fg(ThemeColor::Muted, " to copy")),
        "hint: {hint:?}"
    );
    // 还原本线程的测试键位表。
    ui_kit_common::install_keybindings();
}

#[test]
fn raw_controls_and_bidi_characters_disable_links_and_are_removed_from_display() {
    ui_kit_common::setup();
    let prefix = "https://auth.example.invalid/authorize";
    let controls = (0x00..=0x1f)
        .chain(0x7f..=0x9f)
        .chain([0x061c, 0x200e, 0x200f])
        .chain(0x202a..=0x202e)
        .chain(0x2066..=0x2069);

    for codepoint in controls {
        let character = char::from_u32(codepoint).unwrap();
        let mut component = AuthUrlComponent::new(None, format!("{prefix}{character}"));
        let rendered = component.render(100);
        assert_eq!(rendered[0].trim(), prefix, "U+{codepoint:04X}");
        assert!(
            rendered.iter().all(|line| !line.contains("\x1b]8;")),
            "U+{codepoint:04X}"
        );
        assert!(!component.hint_text().contains(click_hint()));
    }
}

#[test]
fn only_well_formed_http_and_https_targets_receive_links() {
    ui_kit_common::setup();
    for url in [
        "mailto:auth@example.invalid",
        "file:///tmp/auth",
        "ftp://auth.example.invalid/authorize",
        "https:auth.example.invalid/authorize",
        "https:///authorize",
        "https://",
        "https://[not-an-address]/authorize",
        "https://auth.example.invalid:99999/authorize",
        "https://auth.example.invalid/not a valid URL",
        "https://auth.example.invalid/not\u{00a0}valid",
    ] {
        let mut component = AuthUrlComponent::new(None, url);
        let rendered = component.render(100);
        assert_eq!(rendered[0].trim(), url);
        assert!(!rendered.join("").contains("\x1b]8;"), "{url:?}");
    }

    for url in [
        "http://localhost:32245/authorize",
        "HTTPS://auth.example.invalid/authorize",
        "https://auth.example.invalid/授权",
    ] {
        let mut component = AuthUrlComponent::new(None, url);
        let expected_open = format!("\x1b]8;;{url}\x1b\\");
        assert!(component.render(100)[0].contains(&expected_open));
        assert!(component.hint_text().contains(&expected_open));
    }
}

#[test]
fn url_length_is_bounded_in_bytes_and_preview_keeps_utf8_intact() {
    ui_kit_common::setup();
    let prefix = "https://auth.example.invalid/";
    let url_at_limit = format!("{prefix}{}", "x".repeat(8 * 1024 - prefix.len()));
    let at_limit = AuthUrlComponent::new(None, &url_at_limit);
    assert!(at_limit.hint_text().contains("\x1b]8;"));

    let over_limit = format!("{}界", &url_at_limit[..url_at_limit.len() - 1]);
    let mut component = AuthUrlComponent::new(None, &over_limit);
    let rendered = component.render(8 * 1024 + 30);
    assert!(rendered[0].starts_with(&format!(" {prefix}")));
    assert!(rendered[0].trim_end().ends_with("… [truncated]"));
    assert!(!rendered.join("").contains("\x1b]8;"));
    assert_eq!(component.url, over_limit);
}

#[test]
fn copy_feedback_revalidates_mutated_url_and_sanitizes_error_text() {
    ui_kit_common::setup();
    let mut component = AuthUrlComponent::new(None, URL);
    let updated_url = "https://auth.example.invalid/\x07";
    component.url = updated_url.into();
    ui_kit_common::block_on(component.copy_with(|received| async move {
        assert_eq!(received, updated_url);
        Err::<(), _>("Clipboard\x07\u{202e} unavailable")
    }));

    let rendered = component.render(120);
    assert_eq!(rendered[0].trim(), "https://auth.example.invalid/");
    assert!(!rendered.join("").contains("\x1b]8;"));
    let hint = component.hint_text();
    assert!(hint.contains("Clipboard unavailable"));
    assert!(!hint.contains(['\x07', '\u{202e}']));
}
