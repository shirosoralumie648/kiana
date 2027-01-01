//! Result handling for the terminal PM screen's background requests.
use super::*;
use crate::cloud_error;
use kiana_config::cloud::CloudError;

pub(super) fn apply_result(
    ui: &mut Ui,
    result: Result<Value, CloudError>,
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
            if matches!(&e, CloudError::HttpStatus { status: 409 }) {
                ui.review_for = None;
                ui.selected = 0;
                ui.notice = "该工单已处理或状态已变化，请刷新核对。".into();
                refresh_now = true;
            } else {
                ui.notice = clean(&cloud_error::describe(cloud_error::locale_from_env(), &e));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_ui::locale::Locale;

    fn ui() -> Ui {
        Ui {
            view: Value::Null,
            draft: Editor::default(),
            page: 0,
            selected: 0,
            scroll: 0,
            notice: String::new(),
            confirm: None,
            pending_criteria_for: None,
            pending_rework_for: None,
            review_for: None,
            hits: Hits::new(1, 1),
            theme: Theme::detect(),
        }
    }

    fn notice_for(error: CloudError) -> String {
        let mut ui = ui();
        let mut submitted = None;
        let (refresh, redraw) = apply_result(&mut ui, Err(error), false, &mut submitted);
        assert!(!refresh);
        assert!(redraw);
        ui.notice
    }

    #[test]
    fn cloud_errors_show_the_localized_message_and_next_step() {
        for error in [
            CloudError::Server { status: 500 },
            CloudError::Offline,
            CloudError::SessionExpired,
        ] {
            let zh = clean(&cloud_error::describe(Locale::Chinese, &error));
            let en = clean(&cloud_error::describe(Locale::English, &error));
            let notice = notice_for(error);
            assert!(notice == zh || notice == en, "{notice}");
            assert!(notice.contains('\n'), "{notice}");
        }
    }

    #[test]
    fn an_io_error_shows_the_localized_diagnostic_and_path_not_the_context_token() {
        let notice = notice_for(CloudError::Io {
            context: "read",
            path: "/tmp/x".into(),
            source: std::io::Error::other("boom"),
        });
        let diagnostic = match cloud_error::locale_from_env() {
            Locale::Chinese => "无法读取设备凭据文件",
            Locale::English => "Could not read the device credential file",
        };
        assert!(notice.contains(diagnostic), "{notice}");
        assert!(notice.contains("/tmp/x"), "{notice}");
    }

    #[test]
    fn a_409_keeps_the_refresh_prompt() {
        let mut ui = ui();
        let mut submitted = None;
        let (refresh, redraw) = apply_result(
            &mut ui,
            Err(CloudError::HttpStatus { status: 409 }),
            false,
            &mut submitted,
        );
        assert!(refresh);
        assert!(redraw);
        assert_eq!(ui.notice, "该工单已处理或状态已变化，请刷新核对。");
    }
}
