//! Result handling for the terminal PM screen's background requests.
use super::*;

pub(super) fn apply_result(
    ui: &mut Ui,
    result: Result<Value, String>,
    busy: bool,
    submitted_notice: &mut Option<String>,
) -> (bool, bool) {
    let mut refresh_now = false;
    let mut redraw = false;
    match result {
        Ok(next) => {
            let was_busy = busy;
            if busy && ui.page == 0 {
                ui.draft = Editor::default();
                ui.scroll = 0;
                ui.pending_criteria_for = None;
                ui.pending_rework_for = None;
            }
            let changed = ui.view != next;
            redraw |= busy || changed || !ui.notice.is_empty();
            if changed {
                ui.confirm = None;
            }
            if let Some(id) = ui.review_for.clone()
                && !still_open(&next, &id)
            {
                ui.review_for = None;
                ui.selected = 0;
                if !busy {
                    ui.notice = "该工单已处理或状态已变化。".into();
                    redraw = true;
                }
            }
            ui.view = next;
            if busy || ui.notice.starts_with("连接") {
                ui.notice.clear();
            }
            if was_busy && let Some(message) = submitted_notice.take() {
                ui.notice = message;
                redraw = true;
            }
        }
        Err(e) => {
            *submitted_notice = None;
            if e.contains("409") {
                ui.review_for = None;
                ui.selected = 0;
                ui.notice = "该工单已处理或状态已变化，请刷新核对。".into();
                refresh_now = true;
            } else {
                ui.notice = clean(&format!("连接提示 · {e}"));
            }
            redraw = true;
        }
    }
    (refresh_now, redraw)
}

fn still_open(view: &Value, id: &str) -> bool {
    view["tickets"].as_array().is_some_and(|list| {
        list.iter().any(|ticket| {
            ticket["taskId"].as_str() == Some(id)
                && ticket["state"] == "needs_review"
                && ticket["manualReview"].is_null()
        })
    })
}
