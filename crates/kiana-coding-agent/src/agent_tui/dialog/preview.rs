//! 审批卡正文：目录、问题和改动预览，按可见高度选择完整或按块概览。
use super::Dialog;
use crate::terminal_ui::{diff_preview, menu::Choice, style::Theme};

/// 返回审批卡正文和预览是否超过可见高度。
pub(super) fn body(
    dialog: &Dialog,
    t: Theme,
    w: usize,
    choices: &[Choice],
    height: usize,
) -> (Vec<String>, bool) {
    let base = dialog.body(t, w, choices, &[]);
    let Some(changes) = dialog.preview.as_deref() else {
        return (base, false);
    };
    let budget = height.saturating_sub(base.len());
    let full = diff_preview::render_full(t, changes, w);
    if dialog.preview_full || full.len() <= budget {
        let overflow = full.len() > budget;
        (dialog.body(t, w, choices, &full), overflow)
    } else {
        let lines = diff_preview::render_card_overview(t, changes, w, budget);
        (dialog.body(t, w, choices, &lines), true)
    }
}
