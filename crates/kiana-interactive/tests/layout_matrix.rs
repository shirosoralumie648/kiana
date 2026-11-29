use kiana_interactive::workbench::operations;

use operations::{
    capability::{LayoutMode, TerminalCapabilityMatrix, TerminalProbe, TerminalSize},
    i18n::Locale,
};
use unicode_width::UnicodeWidthStr;

fn render(columns: u16, rows: u16, mode: LayoutMode) -> String {
    let terminal = TerminalCapabilityMatrix::detect(
        TerminalProbe {
            term: "xterm-256color",
            colorterm: "truecolor",
            tty: true,
            alternate_screen: true,
            ..Default::default()
        },
        TerminalSize::new(columns, rows),
    );
    assert_eq!(terminal.layout(), mode);
    let output = terminal.render_text(
        Locale::En,
        &[
            "Work w-37 · running",
            "Receipt Partial · Acceptance Unverified",
            "Long title 结算迁移结算迁移结算迁移结算迁移结算迁移结算迁移结算迁移结算迁移",
        ],
        &["Inbox", "Approval 1", "ReturnView"],
        &["Budget", "15000 μUSD", "Evidence"],
        &[
            "Review approval a-1",
            "Issue a decision only after checking the binding.",
        ],
    );
    assert!(output.lines().count() <= usize::from(rows));
    assert!(
        output
            .lines()
            .all(|line| line.width() <= usize::from(columns))
    );
    output
}

#[test]
fn layout_40x15() {
    insta::assert_snapshot!("40x15", render(40, 15, LayoutMode::Minimal));
}

#[test]
fn layout_60x20() {
    insta::assert_snapshot!("60x20", render(60, 20, LayoutMode::SingleColumn));
}

#[test]
fn layout_80x24() {
    insta::assert_snapshot!("80x24", render(80, 24, LayoutMode::TwoColumn));
}

#[test]
fn layout_120x40() {
    insta::assert_snapshot!("120x40", render(120, 40, LayoutMode::ThreeColumn));
}

#[test]
fn layout_200x50() {
    insta::assert_snapshot!("200x50", render(200, 50, LayoutMode::ThreeColumn));
}
