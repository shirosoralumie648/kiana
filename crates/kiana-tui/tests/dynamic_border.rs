//! `DynamicBorder` 的测试。

use crate::ui_kit_common;

use kiana_tui::Component;
use kiana_tui::theme::ThemeColor;
use kiana_tui::ui_kit::DynamicBorder;

/// 所有断言放在一个测试里：主题是进程级全局状态，同二进制内的测试并行执行，避免与
/// `init_theme` 切换互相干扰。
#[test]
fn dynamic_border_renders_and_follows_theme() {
    ui_kit_common::setup();

    // 默认颜色 = 全局主题的 border token（每次 render 时惰性读取）。
    let mut border = DynamicBorder::default();
    let dark_line = border.render(10).remove(0);
    assert_eq!(
        dark_line,
        ui_kit_common::fg(ThemeColor::Border, "──────────")
    );
    assert_eq!(dark_line.chars().filter(|c| *c == '─').count(), 10);

    // 宽度 0 → 恰好 1 列（TS `Math.max(1, width)`）。
    let lines = border.render(0);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        kiana_tui::strip_terminal_sequences(&lines[0]),
        "─".to_string(),
        "width 0 clamps to one column"
    );

    // 主题切换后无需重建（默认闭包读全局主题）。
    kiana_tui::theme::init_theme(Some("light"), false);
    let light_line = border.render(10).remove(0);
    assert_eq!(
        light_line,
        ui_kit_common::fg(ThemeColor::Border, "──────────")
    );
    kiana_tui::theme::init_theme(Some("dark"), false);

    // 显式颜色函数。
    let mut custom = DynamicBorder::from_fn(|text| format!("<{text}>"));
    assert_eq!(custom.render(4), vec!["<────>".to_string()]);
    assert_eq!(custom.render(0), vec!["<─>".to_string()]);

    // invalidate 是空实现（状态不变）。
    border.invalidate();
    assert_eq!(border.render(10).remove(0), dark_line);

    // TS `DynamicBorder` 没有 handleInput。
    assert!(!border.handles_input());

    // 宽度不变式（width 0 是唯一允许溢出的情况，见组件文档）。
    for width in ui_kit_common::WIDTHS {
        let mut border = DynamicBorder::default();
        let line = border.render(width).remove(0);
        assert_eq!(kiana_tui::visible_width(&line), width);
    }
}
