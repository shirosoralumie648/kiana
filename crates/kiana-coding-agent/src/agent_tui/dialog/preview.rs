//! 审批卡正文：目录、问题和改动预览，按可见高度选择完整或按块概览。
use super::Dialog;
use crate::terminal_ui::{
    diff_preview,
    menu::Choice,
    style::{Text, Theme, clip},
};

/// 返回审批卡正文和预览是否超过可见高度。
pub(super) fn body(
    dialog: &Dialog,
    t: Theme,
    w: usize,
    choices: &[Choice],
    height: usize,
) -> (Vec<String>, bool) {
    let mut base = dialog.body(t, w, choices, &[]);
    let Some(changes) = dialog.preview.as_deref() else {
        if dialog.action.is_some()
            && let Some(note) = dialog.q()["purpose"].as_str()
        {
            // Do not push the actual command or the policy warning off a short card.
            let row = if base.len() < height { 0 } else { base.len() };
            base.insert(row, t.ink(Text, &clip(note, w)));
        }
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
