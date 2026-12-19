//! Agent 与个人工作台各持有自己的草稿和后续消息队列。队列只存在于本次终端进程。
//!
//! 入口先排除命令、附件和审批，然后在第一条消息入队时记录目的地。发送前再次比对，
//! 防止切换模型、会话、Work 或计划模式后把旧要求交给另一个执行者。切回后仍需手动恢复。
//! 发送分两步。先通过 `next` 借出队首文本的副本，调用方确认请求已被接收才调用 `sent`。
//! 传输失败会保留队首。任务开始后的失败由各自的会话管理，不能自动重发同一条请求。
use super::{Editor, clean, mouse::Hits, style::*};
use kiana_session::AgentSession;
use kiana_tui::text::visible_width;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Take(usize),
    Toggle,
    Swap,
}

#[derive(PartialEq)]
struct Destination {
    session: String,
    work: Option<i64>,
    model: Option<(String, String)>,
    planning: bool,
}

impl Destination {
    fn current(session: &AgentSession) -> Self {
        Self {
            session: session.session_id(),
            work: session.active_work().map(|w| w.0),
            model: session.model().map(|m| (m.provider.clone(), m.id.clone())),
            planning: session.plan_state().plan_mode,
        }
    }
}

#[derive(Default)]
pub(crate) struct Queue {
    items: VecDeque<(usize, String)>,
    // 点击事件携带绘制时的编号。队首出队会改变行号，不能拿旧行号取回另一条消息。
    next_id: usize,
    target: Option<Destination>,
    paused: bool,
}

impl Queue {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn contains_reference(&self, token: &str) -> bool {
        self.items.iter().any(|(_, body)| body.contains(token))
    }

    pub(crate) fn last(&self) -> Option<Action> {
        self.items.back().map(|&(id, _)| Action::Take(id))
    }

    pub(crate) fn pause(&mut self) {
        self.paused = !self.is_empty();
    }

    /// 只切换暂停状态。即使用快捷键恢复发送，下一次取队首仍要核对原目的地。
    pub(crate) fn toggle(&mut self) -> Result<(), String> {
        if self.is_empty() {
            return Err("没有排队的消息。".into());
        }
        self.paused = !self.paused;
        Ok(())
    }

    fn check(&mut self, session: &AgentSession) -> Result<(), String> {
        if self.target.as_ref() != Some(&Destination::current(session)) {
            self.pause();
            return Err("对话、模型或计划模式已改变。请取回消息，核对后再发送。".into());
        }
        Ok(())
    }

    pub(crate) fn push(&mut self, session: &AgentSession, body: &str) -> Result<(), String> {
        if self.items.len() >= 16 {
            return Err("已有 16 条消息排队，草稿已保留。".into());
        }
        if self.is_empty() {
            self.target = Some(Destination::current(session));
            self.paused = false;
        } else {
            self.check(session)?;
        }
        self.next_id = self.next_id.wrapping_add(1);
        self.items.push_back((self.next_id, body.to_owned()));
        Ok(())
    }

    pub(crate) fn take(&mut self, id: usize) -> Result<Editor, String> {
        let i = self
            .items
            .iter()
            .position(|&(key, _)| key == id)
            .ok_or("队列已更新，请重新选择。")?;
        let (_, text) = self.items.remove(i).unwrap();
        Ok(Editor::new(text))
    }

    /// 空队列或暂停时返回 `Ok(None)`。目的地不符会暂停并返回一次可显示的错误。
    pub(crate) fn next(&mut self, session: &AgentSession) -> Result<Option<String>, String> {
        if self.paused || self.is_empty() {
            return Ok(None);
        }
        self.check(session)?;
        Ok(self.items.front().map(|(_, s)| s.clone()))
    }

    pub(crate) fn sent(&mut self) {
        self.items.pop_front();
    }

    pub(crate) fn paint<T>(
        &self,
        stash: Option<&Editor>,
        theme: Theme,
        hits: &mut Hits<T>,
        before: &mut Vec<String>,
        limit: usize,
        action: fn(Action) -> T,
    ) {
        if before.len() >= limit {
            return;
        }
        let w = hits.width();
        if let Some(saved) = stash
            && (self.is_empty() || before.len() + 1 < limit)
        {
            let label = "Ctrl+S 取回暂存";
            let preview = saved.text.lines().next().unwrap_or_default();
            hits.row(0, before.len(), w, action(Action::Swap));
            before.push(theme.ink(Hint, &clip(&format!("{label}   {preview}"), w)));
        }
        if self.is_empty() {
            return;
        }
        let count = self.items.len();
        let mode = if self.paused {
            "已暂停"
        } else {
            "排队中"
        };
        let toggle = if self.paused {
            "Ctrl+Q 继续"
        } else {
            "Ctrl+Q 暂停"
        };
        let label = if w >= 37 {
            format!("{mode} {count}   ↑ 取回")
        } else {
            format!("{mode} {count}")
        };
        let left = theme.ink(if self.paused { Peach } else { Blue }, &label);
        let right = theme.ink(Hint, toggle);
        let y = before.len();
        if let Some(x) = right_start(&left, &right, w) {
            hits.row(x, y, visible_width(&right), action(Action::Toggle));
        }
        if let Some(last) = self.last() {
            hits.row(0, y, visible_width(&left), action(last));
        }
        before.push(pair(&left, &right, w));
        // Keep the next and newest visible, even in a long queue.
        for (index, (id, text)) in self.items.iter().enumerate() {
            if before.len() >= limit {
                break;
            }
            if index != 0 && index + 1 != count {
                continue;
            }
            let text = clean(text).replace('\n', " ↵ ");
            let label = format!("  {}. {text}", index + 1);
            hits.row(0, before.len(), w, action(Action::Take(*id)));
            before.push(theme.ink(Text, &clip(&label, w)));
        }
    }
}

pub(crate) fn swap(draft: &mut Editor, saved: &mut Option<Editor>) -> Result<(), String> {
    if draft.rejected {
        return Err(Editor::TOO_LONG.into());
    }
    if draft.text.is_empty() && saved.is_none() {
        return Err("输入内容后，用 Ctrl+S 暂存草稿。".into());
    }
    let current = std::mem::replace(draft, saved.take().unwrap_or_default());
    *saved = (!current.text.is_empty()).then_some(current);
    Ok(())
}

pub(crate) const OCCUPIED: &str = "请先按 Ctrl+S 暂存当前草稿，再取回消息。";
