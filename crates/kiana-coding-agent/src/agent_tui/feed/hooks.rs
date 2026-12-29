//! 钩子警告在对话流里的合并显示：同一钩子连续失败只占一行，原地更新次数。
use super::*;

pub(super) enum HookNoticeMerge {
    Updated,
    Inserted(usize),
}

impl Feed {
    /// 备用模型接替时在对话流里写一行提示，说明是谁在回答以及原因。
    pub(in crate::agent_tui) fn fallback_switched(&mut self, packet: &Value) -> bool {
        if packet["type"] != "fallback_model_switched" {
            return false;
        }
        let warning = text(&packet["warning"]).trim();
        if warning.is_empty() {
            return false;
        }
        let clean = |value: &str| {
            crate::terminal_ui::clean(&kiana_tui::text::strip_terminal_sequences(value))
                .replace(['\n', '\r', '\t'], " ")
        };
        let warning = clean(warning);
        let from = clean(text(&packet["from"]).trim());
        let to = clean(text(&packet["to"]).trim());
        let message = match (from.is_empty(), to.is_empty()) {
            (false, false) => format!("{warning}（{from} → {to}）"),
            (true, false) => format!("{warning}（备用模型：{to}）"),
            _ => warning,
        };
        self.groups.current = None;
        self.note(false, message);
        true
    }
    /// 收到 `hook_notification` 时合并或插入一行警告提示，返回插入/更新所在行号。
    pub(in crate::agent_tui) fn hook_notification(&mut self, packet: &Value) -> Option<usize> {
        // Work started from here and finished on its own is news, not a hook.
        if packet["type"] == "hook_notification" && packet["hookEvent"] == "work_batch" {
            self.note(
                packet["level"] == "warning",
                text(&packet["message"]).trim().to_owned(),
            );
            return Some(self.rows.len() - 1);
        }
        if packet["type"] == "hook_notification"
            && matches!(
                packet["hookEvent"].as_str(),
                Some("background_model" | "background_recap" | "background_closeout")
            )
        {
            self.note(
                packet["level"] == "warning",
                text(&packet["message"]).trim().to_owned(),
            );
            return Some(self.rows.len() - 1);
        }
        // The model sends progress notes to the user while working; they are
        // plain notices, not hook warnings.
        if packet["type"] == "hook_notification"
            && matches!(
                packet["hookEvent"].as_str(),
                Some("agent_message" | "plan_reminder")
            )
        {
            let message = text(&packet["message"]).trim();
            if message.is_empty() {
                return None;
            }
            self.note(packet["level"] == "warning", message.to_owned());
            return Some(self.rows.len() - 1);
        }
        if packet["type"] != "hook_notification"
            || packet["level"].as_str().unwrap_or_default() != "warning"
        {
            return None;
        }
        let event = text(&packet["hookEvent"]).to_string();
        // 备用模型切换已经有专门的 `fallback_model_switched` 提示，
        // 不再把同一件事显示成“钩子 fallback_models：…”。
        if event == "fallback_models" {
            return None;
        }
        let message = text(&packet["message"]).trim();
        if message.is_empty() {
            return None;
        }
        let key = format!("{event}\u{0}{}", notice_key(message));
        let body = if event == "Skill" {
            format!("技能：{message}")
        } else {
            format!("钩子 {event}：{message}")
        };
        self.mark_changed();
        self.groups.current = None;
        Some(match self.merge_hook_notice(&key, &body) {
            HookNoticeMerge::Updated => self
                .rows
                .iter()
                .rposition(|row| matches!(row, Entry::HookNotice { key: k, .. } if k == &key))
                .unwrap_or(self.rows.len() - 1),
            HookNoticeMerge::Inserted(index) => index,
        })
    }

    fn merge_hook_notice(&mut self, key: &str, body: &str) -> HookNoticeMerge {
        // 只找同一个钩子自己的行；中间出现其它钩子的行或新步骤就不再并回去，
        // 避免“隔空改行”，也绝不覆盖普通的 Notice/Group/Thinking 行。
        let target = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Entry::HookNotice { key: k, .. } if k == key));
        if let Some(index) = target
            && self.has_gapless_hook_slot(index)
            && let Some(&Entry::HookNotice { count, .. }) = self.rows.get(index)
        {
            let count = count + 1;
            self.rows[index] = Entry::HookNotice {
                key: key.to_owned(),
                body: notice_with_count(body, count),
                count,
            };
            return HookNoticeMerge::Updated;
        }
        self.rows.push(Entry::HookNotice {
            key: key.to_owned(),
            body: notice_with_count(body, 1),
            count: 1,
        });
        HookNoticeMerge::Inserted(self.rows.len() - 1)
    }

    fn has_gapless_hook_slot(&self, index: usize) -> bool {
        self.rows[index + 1..].iter().all(|row| {
            matches!(
                row,
                Entry::Notice(..) | Entry::Group(_) | Entry::Thinking(_)
            )
        })
    }
}

fn notice_with_count(body: &str, count: usize) -> String {
    if count > 1 {
        format!("{body}（同一钩子已连续失败 {count} 次）")
    } else {
        body.to_string()
    }
}

/// 取稳定的合并 key：去掉尾部易变的退出码/stderr 细节前缀保留命令与状态，或整条消息。
fn notice_key(message: &str) -> String {
    // 若消息形如 "... exited with status 127: ..."，去掉 ": stderr" 里每次变化的尾部，
    // 但保留状态码和钩子命令；超时/启动失败文本本身已稳定。
    if let Some((head, _)) = message.split_once(": ")
        && (head.contains("exited with status") || head.contains("timed out"))
    {
        return head.to_owned();
    }
    message.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_warning_does_not_overwrite_a_trailing_notice_row() {
        let mut feed = Feed::default();
        feed.note(false, "本地提示");
        let index = feed.hook_notification(&json!({
            "type": "hook_notification",
            "hookEvent": "PreToolUse",
            "level": "warning",
            "message": "project command hook `sh missing.sh` exited with status 127: No such file"
        }));
        assert_eq!(index, Some(1));
        assert_eq!(feed.rows.len(), 2);
        assert!(matches!(&feed.rows[0], Entry::Notice(false, body) if body == "本地提示"));
        assert!(
            matches!(&feed.rows[1], Entry::HookNotice { count: 1, body, .. } if body.contains("钩子 PreToolUse"))
        );
        let screen = feed
            .viewport(Theme::Plain, 120, 20, &mut 0)
            .lines
            .join("\n");
        assert!(screen.contains("本地提示"), "{screen}");
        assert!(screen.contains("钩子 PreToolUse"), "{screen}");
    }

    #[test]
    fn hook_warnings_do_not_merge_across_another_hook_row() {
        let mut feed = Feed::default();
        let warning = |event: &str, script: &str| {
            json!({
                "type": "hook_notification",
                "hookEvent": event,
                "level": "warning",
                "message": format!("project command hook `sh {script}` exited with status 127: No such file")
            })
        };
        assert_eq!(
            feed.hook_notification(&warning("PreToolUse", "first.sh")),
            Some(0)
        );
        assert_eq!(
            feed.hook_notification(&warning("PostToolUse", "second.sh")),
            Some(1)
        );
        assert_eq!(
            feed.hook_notification(&warning("PreToolUse", "first.sh")),
            Some(2)
        );
        assert_eq!(feed.rows.len(), 3);
        for row in &feed.rows {
            assert!(matches!(row, Entry::HookNotice { count: 1, .. }));
        }

        // 同一钩子再失败一次，只更新它自己最后那一行，不隔空改前面那一行。
        assert_eq!(
            feed.hook_notification(&warning("PreToolUse", "first.sh")),
            Some(2)
        );
        assert_eq!(feed.rows.len(), 3);
        assert!(matches!(&feed.rows[0], Entry::HookNotice { count: 1, .. }));
        assert!(matches!(&feed.rows[1], Entry::HookNotice { count: 1, .. }));
        assert!(
            matches!(&feed.rows[2], Entry::HookNotice { count: 2, body, .. } if body.contains("2 次"))
        );
    }

    #[test]
    fn hook_warning_keeps_a_notice_between_two_hook_rows() {
        let mut feed = Feed::default();
        let warning = |event: &str, script: &str| {
            json!({
                "type": "hook_notification",
                "hookEvent": event,
                "level": "warning",
                "message": format!("project command hook `sh {script}` exited with status 127: No such file")
            })
        };
        assert_eq!(
            feed.hook_notification(&warning("PreToolUse", "first.sh")),
            Some(0)
        );
        feed.note(false, "本地提示");
        assert_eq!(
            feed.hook_notification(&warning("PostToolUse", "second.sh")),
            Some(2)
        );
        assert_eq!(
            feed.hook_notification(&warning("PreToolUse", "first.sh")),
            Some(3)
        );
        assert_eq!(feed.rows.len(), 4);
        assert!(matches!(&feed.rows[0], Entry::HookNotice { count: 1, .. }));
        assert!(matches!(&feed.rows[1], Entry::Notice(false, body) if body == "本地提示"));
        assert!(matches!(&feed.rows[2], Entry::HookNotice { count: 1, .. }));
        assert!(matches!(&feed.rows[3], Entry::HookNotice { count: 1, .. }));
        let screen = feed
            .viewport(Theme::Plain, 120, 20, &mut 0)
            .lines
            .join("\n");
        assert!(screen.contains("本地提示"), "{screen}");
        assert!(screen.contains("钩子 PostToolUse"), "{screen}");
    }

    #[test]
    fn agent_message_notifications_show_as_plain_notices() {
        let mut feed = Feed::default();
        let index = feed.hook_notification(&json!({
            "type": "hook_notification",
            "hookEvent": "agent_message",
            "level": "info",
            "message": "正在检查测试结果"
        }));
        assert_eq!(index, Some(0));
        assert!(matches!(&feed.rows[0], Entry::Notice(false, body) if body == "正在检查测试结果"));
        let viewport = feed.viewport(Theme::Plain, 120, 20, &mut 0);
        let screen = viewport.lines.join("\n");
        assert!(screen.contains("正在检查测试结果"), "{screen}");
        assert!(!screen.contains("钩子"), "{screen}");
        let index = feed.hook_notification(&json!({
            "type": "hook_notification",
            "hookEvent": "agent_message",
            "level": "warning",
            "message": "这一步可能失败"
        }));
        assert_eq!(index, Some(1));
        assert!(matches!(&feed.rows[1], Entry::Notice(true, body) if body == "这一步可能失败"));
    }

    #[test]
    fn skill_notifications_are_labelled_as_skill_messages() {
        let mut feed = Feed::default();
        let index = feed.hook_notification(&json!({
            "type": "hook_notification",
            "hookEvent": "Skill",
            "level": "warning",
            "message": "技能 fork-bad-effort 的 context: fork 不支持 effort `minimal`"
        }));
        assert_eq!(index, Some(0));
        let screen = feed
            .viewport(Theme::Plain, 120, 20, &mut 0)
            .lines
            .join("\n");
        assert!(screen.contains("技能：技能 fork-bad-effort"), "{screen}");
        assert!(!screen.contains("钩子 Skill"), "{screen}");
    }
}
