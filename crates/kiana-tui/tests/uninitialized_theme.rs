use std::process::Command;

use kiana_tui::Component;
use kiana_tui::theme::{ThemeColor, current_theme, get_theme_by_name, set_theme_instance};
use kiana_tui::ui_kit::{
    AuthUrlComponent, BorderedLoader, ConfigurableDiffOptions, DynamicBorder, key_hint,
    kiana_logo_lines, kiana_wordmark, raw_key_hint, render_diff, render_diff_page,
};

fn assert_plain_components() {
    assert_eq!(DynamicBorder::default().render(3), ["───"]);
    assert_eq!(raw_key_hint("enter", "open"), "enter open");
    assert!(key_hint("tui.select.cancel", "cancel").ends_with(" cancel"));
    assert_eq!(kiana_wordmark(), "Kiana");
    assert_eq!(kiana_logo_lines(), ["▀▀█ ", "█▀ █"]);

    let input = "-1 old name\n+1 new name";
    let opts = ConfigurableDiffOptions::default();
    for text in [
        render_diff(input, None),
        render_diff_page(input, &opts, 0).text,
    ] {
        assert!(
            text.contains("old name") && text.contains("new name"),
            "{text:?}"
        );
        assert!(!text.contains('\x1b'), "{text:?}");
    }

    let mut auth = AuthUrlComponent::new(None, "invalid target");
    let auth = auth.render(80).join("\n");
    assert!(auth.contains("invalid target"));
    assert!(!auth.contains('\x1b'));
}

#[test]
fn components_render_before_global_theme_initialization() {
    assert!(current_theme().is_none());
    assert_plain_components();

    let explicit = get_theme_by_name("dark").expect("built-in dark theme");
    let expected_hint = explicit.fg(ThemeColor::Muted, " cancel");
    let mut loader = BorderedLoader::new(None, explicit, "Working", None);
    assert!(loader.render(80)[4].contains(&expected_hint));
    assert!(current_theme().is_none());
}

#[test]
fn initialized_theme_respects_no_color() {
    const CHILD: &str = "KIANA_UI_KIT_NO_COLOR_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "initialized_theme_respects_no_color",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("NO_COLOR", "1")
            .env("TERM", "xterm-256color")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    set_theme_instance(get_theme_by_name("dark").expect("built-in dark theme"));
    assert!(current_theme().is_some());
    assert_plain_components();
}
