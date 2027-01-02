//! `test/truncate-to-width.test.ts`：`truncateToWidth` 与 `visibleWidth`。
//!
//! TS 源：`packages/tui/test/truncate-to-width.test.ts`（`truncateToWidth` 9 个 `it`，
//! 嵌套的 `visibleWidth` 7 个用例，标题保留在测试函数文档中以便对照）。

use kiana_tui::text::{normalize_terminal_output, truncate_to_width_default, visible_width};

/// TS 的 `truncateToWidth(text, width, ellipsis?, pad?)`；省略 ellipsis 时默认 `"..."`。
fn truncate_to_width(text: &str, width: usize, ellipsis: Option<&str>, pad: bool) -> String {
    kiana_tui::text::truncate_to_width(text, width, ellipsis.unwrap_or("..."), pad)
}

// ---------------------------------------------------------------------------
// describe("truncateToWidth")
// ---------------------------------------------------------------------------

#[test]
fn repaint_remeasures_narrow_lines_and_keeps_padding_out_of_cached_widths() {
    let text = "\x1b[31m字\tA\x1b[0m";
    let narrow = truncate_to_width(text, 4, Some("…"), false);
    assert_eq!(narrow, "\x1b[31m字\x1b[0m…\x1b[0m");
    assert_eq!(
        truncate_to_width(text, 9, Some("…"), true),
        format!("{text}   ")
    );
    assert_eq!(truncate_to_width(text, 6, Some("…"), false), text);
    assert_eq!(
        truncate_to_width(text, 8, Some("…"), true),
        format!("{text}  ")
    );
    assert_eq!(truncate_to_width(text, 4, Some("…"), false), narrow);
}

#[test]
fn ansi_between_emoji_components_does_not_reuse_the_stripped_grapheme_width() {
    let text = "👩\x1b[31m\u{200d}💻\x1b[0m";
    let stripped = visible_width(text);
    assert_eq!(stripped, 2);
    let small = truncate_to_width(text, 3, Some("…"), false);
    assert_ne!(small, text);
    assert_eq!(truncate_to_width(text, 12, Some("…"), false), text);
    assert_eq!(visible_width(text), stripped);
    assert_eq!(truncate_to_width(text, 3, Some("…"), false), small);
}

#[test]
fn keeps_output_within_width_for_very_large_unicode_input() {
    let text = "🙂界".repeat(100_000);
    let truncated = truncate_to_width(&text, 40, Some("…"), false);

    assert!(visible_width(&truncated) <= 40);
    assert!(
        truncated.ends_with("…\x1b[0m"),
        "tail = {:?}",
        &truncated[truncated.len() - 16..]
    );
}

#[test]
fn preserves_ansi_styling_for_kept_text_and_resets_before_and_after_ellipsis() {
    let text = format!("\x1b[31m{}\x1b[0m", "hello ".repeat(1000));
    let truncated = truncate_to_width(&text, 20, Some("…"), false);

    assert!(visible_width(&truncated) <= 20);
    assert!(truncated.contains("\x1b[31m"));
    assert!(
        truncated.ends_with("\x1b[0m…\x1b[0m"),
        "out = {truncated:?}"
    );
}

#[test]
fn closes_a_bel_terminated_osc_8_link_when_truncating_its_label() {
    let open = "\x1b]8;;https://example.com\x07";
    let close = "\x1b]8;;\x07";
    let text = format!("{open}some-longer-label-here{close}");

    assert_eq!(
        truncate_to_width_default(&text, 15),
        format!("{open}some-longer-{close}\x1b[0m...\x1b[0m")
    );
}

#[test]
fn handles_malformed_ansi_escape_prefixes_without_hanging() {
    let text = format!("abc\x1bnot-ansi {}", "🙂".repeat(1000));
    let truncated = truncate_to_width(&text, 20, Some("…"), false);

    assert!(visible_width(&truncated) <= 20);
}

#[test]
fn clips_wide_ellipsis_safely_and_brackets_it_with_resets() {
    assert_eq!(truncate_to_width("abcdef", 1, Some("🙂"), false), "");
    assert_eq!(
        truncate_to_width("abcdef", 2, Some("🙂"), false),
        "\x1b[0m🙂\x1b[0m"
    );
    assert!(visible_width(&truncate_to_width("abcdef", 2, Some("🙂"), false)) <= 2);
}

#[test]
fn returns_the_original_text_when_it_already_fits_even_if_ellipsis_is_too_wide() {
    assert_eq!(truncate_to_width("a", 2, Some("🙂"), false), "a");
    assert_eq!(truncate_to_width("界", 2, Some("🙂"), false), "界");
}

#[test]
fn pads_truncated_output_to_requested_width() {
    let truncated = truncate_to_width("🙂界🙂界🙂界", 8, Some("…"), true);
    assert_eq!(visible_width(&truncated), 8);
}

#[test]
fn adds_a_trailing_reset_when_truncating_without_an_ellipsis() {
    let truncated = truncate_to_width(
        &format!("\x1b[31m{}", "hello".repeat(100)),
        10,
        Some(""),
        false,
    );
    assert!(visible_width(&truncated) <= 10);
    assert!(truncated.ends_with("\x1b[0m"), "out = {truncated:?}");
}

#[test]
fn keeps_a_contiguous_prefix_instead_of_skipping_a_wide_grapheme_and_resuming_later() {
    let truncated = truncate_to_width("🙂\t界 \x1b_abc\x07", 7, Some("…"), true);
    assert_eq!(truncated, "🙂\t\x1b[0m…\x1b[0m ");
}

// ---------------------------------------------------------------------------
// describe("visibleWidth")
// ---------------------------------------------------------------------------

#[test]
fn counts_tabs_inline_and_skips_ansi_inline() {
    assert_eq!(visible_width("\t\x1b[31m界\x1b[0m"), 5);
}

#[test]
fn counts_indic_conjunct_spacing_code_points_within_grapheme_clusters() {
    assert_eq!(visible_width("र्क"), 2);
    assert_eq!(visible_width("नेटवर्क"), 5);
    assert_eq!(visible_width("सर्वाधिकार सुरक्षित। ऑर्डर पर क्लिक करें"), 33);
    assert_eq!(visible_width("র্ক"), 2);
    assert_eq!(visible_width("ર્ક"), 2);
    assert_eq!(visible_width("ର୍କ"), 2);
    assert_eq!(visible_width("ర్క"), 2);
    assert_eq!(visible_width("ര്‍ക"), 2);
}

#[test]
fn keeps_ordinary_combining_marks_zero_width() {
    assert_eq!(visible_width("e\u{0301}"), 1);
    assert_eq!(visible_width("čřžůú"), 5);
    assert_eq!(visible_width("שָׁ"), 1);
    assert_eq!(visible_width("بّ"), 1);
    assert_eq!(visible_width("རྐ"), 1);
    assert_eq!(visible_width("ᜠ᜴"), 1);
    assert_eq!(visible_width("가〮"), 2);
    assert_eq!(visible_width("가〯"), 2);
}

#[test]
fn keeps_cjk_and_japanese_width_accounting_unchanged() {
    assert_eq!(visible_width("网络"), 4);
    assert_eq!(visible_width("ネットワーク"), 12);
    assert_eq!(visible_width("が"), 2);
    assert_eq!(visible_width("か\u{3099}"), 2);
}

#[test]
fn counts_myanmar_marks_that_terminals_allocate_cells_for() {
    assert_eq!(visible_width("ကာ"), 2);
    assert_eq!(visible_width("ကေ"), 2);
    assert_eq!(visible_width("က်"), 2);
    assert_eq!(visible_width("ကျ"), 2);
    assert_eq!(visible_width("ကြ"), 2);
    assert_eq!(visible_width("ကဳ"), 2);
    assert_eq!(visible_width("ကဴ"), 2);
    assert_eq!(visible_width("ကဵ"), 2);
    assert_eq!(visible_width("ကး"), 2);
    assert_eq!(visible_width("ကို"), 1);
    assert_eq!(visible_width("က္"), 1);
}

#[test]
fn keeps_thai_and_lao_am_clusters_at_their_normal_cell_width() {
    assert_eq!(visible_width("ำ"), 1);
    assert_eq!(visible_width("ຳ"), 1);
    assert_eq!(visible_width("กำ"), 2);
    assert_eq!(visible_width("ກຳ"), 2);
}

#[test]
fn normalizes_thai_and_lao_am_vowels_only_for_terminal_output() {
    assert_eq!(normalize_terminal_output("ำ"), "ํา");
    assert_eq!(normalize_terminal_output("ຳ"), "ໍາ");
    assert_eq!(
        visible_width(&normalize_terminal_output("ำabc")),
        visible_width("ำabc")
    );
    assert_eq!(
        visible_width(&normalize_terminal_output("ຳabc")),
        visible_width("ຳabc")
    );
}
