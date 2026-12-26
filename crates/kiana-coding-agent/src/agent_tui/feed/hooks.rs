//! 钩子警告在对话流里的合并显示：同一钩子连续失败只占一行，原地更新次数。
use super::*;

pub(super) enum HookNoticeMerge {
    Updated,
    Inserted(usize),
}

impl Feed {
    /// 收到 `hook_notification` 时合并或插入一行警告提示，返回插入/更新所在行号。
    pub(in crate::agent_tui) fn hook_notification(&mut self, packet: &Value) -> Option<usize> {
        if packet["type"] != "hook_notification"
            || packet["level"].as_str().unwrap_or_default() != "warning"
        {
            return None;
        }
        let message = text(&packet["message"]).trim();
        if message.is_empty() {
            return None;
        }
        let event = text(&packet["hookEvent"]).to_string();
        let key = format!("{event}\u{0}{}", notice_key(message));
        let body = format!("钩子 {event}：{message}");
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
        let target = self.rows.iter().rposition(|row| match row {
            Entry::HookNotice { key: k, .. } if k == key => true,
            // 一旦后面出现其它钩子的行或新步骤，就不再并回更早的位置，避免“隔空改行”。
            Entry::HookNotice { .. } | Entry::Message(..) | Entry::Tool(_) => false,
            Entry::User(_) => false,
            _ => true,
        });
        if let Some(index) = target.filter(|i| self.has_gapless_hook_slot(*i)) {
            let count = match &mut self.rows[index] {
                Entry::HookNotice { count, .. } => {
                    *count += 1;
                    *count
                }
                _ => 1,
            };
            self.rows[index] = Entry::HookNotice {
                key: key.to_owned(),
                body: notice_with_count(body, count),
                count,
            };
            return HookNoticeMerge::Updated;
        }
        // 若当前最后一行就是 HookNotice 但没匹配 key，直接 push 在其后（只增一行）。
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
                Entry::HookNotice { .. } | Entry::Notice(..) | Entry::Group(_) | Entry::Thinking(_)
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
    if let Some((head, _)) = message.split_once(": ") {
        if head.contains("exited with status") || head.contains("timed out") {
            return head.to_owned();
        }
    }
    message.to_owned()
}
