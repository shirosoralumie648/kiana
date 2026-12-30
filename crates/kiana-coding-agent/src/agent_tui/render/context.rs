//! 上下文占比说明与空闲提醒动作行。

use super::super::*;
use crate::terminal_ui::style::*;
use kiana_tui::text::visible_width;

impl Ui {
    pub(super) fn context_caption(&self) -> Option<&(String, bool)> {
        self.context_percent
            .get_or_init(|| {
                let model = self.session.model()?;
                readonly_commands::selected_model_id(&self.session)?;
                let origins = self.session.model_runtime().model_profile(&model).origins;
                if origins.context_window == kiana_config::models::runtime::FieldSource::Unknown
                    || model.context_window.is_none_or(|n| n == 0)
                {
                    return Some((self.locale.text("native.agent.context_unknown"), false));
                }
                self.session
                    .get_context_usage()
                    .and_then(|u| u.percent)
                    .map(|p| {
                        (
                            self.locale.format(
                                "native.agent.context_use",
                                &[("percent", &format!("{p:.0}"))],
                            ),
                            p > 80.0,
                        )
                    })
            })
            .as_ref()
    }

    pub(super) fn idle_actions(&self, w: usize, before: &mut Vec<String>, hits: &mut Hits<Target>) {
        let Some(reminder) = self.idle_reminder() else {
            return;
        };
        let t = self.theme;
        let actions = [
            ("继续等", Target::IdleWait),
            ("重试", Target::IdleRetry),
            ("换模型", Target::IdleModel),
        ];
        let full = format!(
            "{}   {}   {}   {}",
            reminder, actions[0].0, actions[1].0, actions[2].0
        );
        if w >= visible_width(&full) {
            let y = before.len();
            let mut x = visible_width(reminder) + 3;
            for (label, target) in actions {
                let n = visible_width(label);
                hits.row(x, y, n, target);
                x += n + 3;
            }
            before.push(t.ink(Peach, &clip(&full, w)));
            return;
        }
        before.push(t.ink(Peach, &clip(reminder, w)));
        let y = before.len();
        let mut line = String::new();
        for (label, target) in actions {
            let x = visible_width(&line);
            let n = visible_width(label);
            if x + n > w {
                break;
            }
            hits.row(x, y, n, target);
            line.push_str(label);
            line.push_str("   ");
        }
        before.push(t.ink(Blue, &clip(line.trim_end(), w)));
    }

    /// `showCacheMissNotices` 打开时，把最近一次缓存未命中原因作为主动提示。
    pub(crate) fn cache_miss_notice(&self) -> Option<String> {
        if !self
            .session
            .settings_manager()
            .get_show_cache_miss_notices()
        {
            return None;
        }
        readonly_commands::cache_miss_summary(&self.session)
    }
}
