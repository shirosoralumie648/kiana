//! Agent 与个人工作台各持有自己的草稿和后续消息队列。队列只存在于本次终端进程。
//!
//! 入口先排除命令、附件和审批，然后在第一条消息入队时记录目的地。发送前再次比对，
//! 防止切换模型、会话、Work 或计划模式后把旧要求交给另一个执行者。切回后仍需手动恢复。
//! 发送分两步。先通过 `next` 借出队首文本的副本，调用方确认请求已被接收才调用 `sent`。
//! 传输失败会保留队首。任务开始后的失败由各自的会话管理，不能自动重发同一条请求。
//!
//! 取回排队消息改为原位编辑：原文留在队列占位，编辑期间旧原文和后面的消息都不会自动发出。
//! 保存并继续会用新文本替换原位；取消编辑恢复原文；明确删除才移除占位并继续后面的消息。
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
    // 被取回到输入框原位编辑的消息编号。它仍留在原位置占位，直到发送、取消或删除。
    editing: Option<usize>,
}

impl Queue {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn contains_reference(&self, token: &str) -> bool {
        self.items.iter().any(|(_, body)| body.contains(token))
    }

    pub(crate) fn last(&self) -> Option<Action> {
        self.items
            .iter()
            .rev()
            .find(|(id, _)| Some(*id) != self.editing)
            .map(|&(id, _)| Action::Take(id))
    }

    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    fn visible_count(&self) -> usize {
        self.items
            .iter()
            .filter(|(id, _)| Some(*id) != self.editing)
            .count()
    }

    pub(crate) fn pause(&mut self) {
        self.paused = !self.is_empty();
    }

    /// 只切换暂停状态。即使用快捷键恢复发送，下一次取队首仍要核对原目的地。
    pub(crate) fn toggle(&mut self) -> Result<(), String> {
        if self.visible_count() == 0 {
            return Err("没有排队的消息。".into());
        }
        self.paused = !self.paused;
        Ok(())
    }

    fn check_at(&mut self, destination: &Destination) -> Result<(), String> {
        if self.target.as_ref() != Some(destination) {
            self.pause();
            return Err("对话、模型或计划模式已改变。请取回消息，核对后再发送。".into());
        }
        Ok(())
    }

    fn push_inner(&mut self, destination: Destination, body: &str) -> Result<(), String> {
        if let Some(id) = self.editing {
            self.check_at(&destination)?;
            let Some(i) = self.items.iter().position(|&(key, _)| key == id) else {
                self.editing = None;
                return Err("队列已更新，请重新选择。".into());
            };
            if let Some((_, text)) = self.items.get_mut(i) {
                *text = body.to_owned();
            }
            self.editing = None;
            return Ok(());
        }
        if self.items.len() >= 16 {
            return Err("已有 16 条消息排队，草稿已保留。".into());
        }
        if self.is_empty() {
            self.target = Some(destination);
            self.paused = false;
        } else {
            self.check_at(&destination)?;
        }
        self.next_id = self.next_id.wrapping_add(1);
        self.items.push_back((self.next_id, body.to_owned()));
        Ok(())
    }

    pub(crate) fn push(&mut self, session: &AgentSession, body: &str) -> Result<(), String> {
        self.push_inner(Destination::current(session), body)
    }

    pub(crate) fn take(&mut self, id: usize) -> Result<Editor, String> {
        if self.editing.is_some() {
            return Err("正在编辑已取回的消息，请先发送、取消或删除。".into());
        }
        let i = self
            .items
            .iter()
            .position(|&(key, _)| key == id)
            .ok_or("队列已更新，请重新选择。")?;
        let text = self
            .items
            .get(i)
            .map(|(_, text)| text.clone())
            .ok_or("队列已更新，请重新选择。")?;
        self.editing = Some(id);
        Ok(Editor::new(text))
    }

    /// 取消编辑：原文仍留在队列原位置。
    pub(crate) fn cancel_edit(&mut self) {
        self.editing = None;
    }

    /// 明确删除或已经由新草稿替代：移除占位，后面的消息才能继续。
    pub(crate) fn delete_edit(&mut self) {
        if let Some(id) = self.editing.take()
            && let Some(i) = self.items.iter().position(|&(key, _)| key == id)
        {
            self.items.remove(i);
        }
    }

    /// 原位编辑的草稿已经直接发送、入队或被命令/暂存消费，移除旧占位。
    pub(crate) fn finish_edit(&mut self) {
        self.delete_edit();
    }

    /// 输入框被整体清空（Ctrl+C）或已不存在时，视为取消编辑并恢复原文。
    /// 手动删空不会置位这个标记，由入口在发送时按明确删除处理。
    pub(crate) fn sync_edit(&mut self, draft_cleared: bool) {
        if draft_cleared && self.editing.is_some() {
            self.cancel_edit();
        }
    }

    fn next_inner(&mut self, destination: &Destination) -> Result<Option<String>, String> {
        if self.paused || self.is_empty() {
            return Ok(None);
        }
        self.check_at(destination)?;
        let Some((id, text)) = self.items.front() else {
            return Ok(None);
        };
        if Some(*id) == self.editing {
            return Ok(None);
        }
        Ok(Some(text.clone()))
    }

    /// 空队列或暂停时返回 `Ok(None)`。目的地不符会暂停并返回一次可显示的错误。
    /// 队首正在原位编辑时也返回 `Ok(None)`，旧原文和后面的消息都不会自动发出。
    pub(crate) fn next(&mut self, session: &AgentSession) -> Result<Option<String>, String> {
        self.next_inner(&Destination::current(session))
    }

    pub(crate) fn sent(&mut self) {
        if let Some((id, _)) = self.items.pop_front()
            && Some(id) == self.editing
        {
            self.editing = None;
        }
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
        let count = self.visible_count();
        if let Some(saved) = stash
            && (count == 0 || before.len() + 1 < limit)
        {
            let label = "Ctrl+S 取回暂存";
            let preview = saved.text.lines().next().unwrap_or_default();
            hits.row(0, before.len(), w, action(Action::Swap));
            before.push(theme.ink(Hint, &clip(&format!("{label}   {preview}"), w)));
        }
        if count == 0 {
            return;
        }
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
        let mut shown = 0;
        for (id, text) in &self.items {
            if Some(*id) == self.editing {
                continue;
            }
            shown += 1;
            if before.len() >= limit {
                break;
            }
            if shown != 1 && shown != count {
                continue;
            }
            let text = clean(text).replace('\n', " ↵ ");
            let label = format!("  {shown}. {text}");
            hits.row(0, before.len(), w, action(Action::Take(*id)));
            before.push(theme.ink(Text, &clip(&label, w)));
        }
    }
}

/// 发送前处理原位编辑。整体清空视为取消并恢复原文；手动删空且没有附件时返回 true，
/// 由入口调用 `delete_edit` 并提示已删除。返回 true 时编辑占位仍待删除。
pub(crate) fn enter_edit(queue: &mut Queue, draft: Option<&Editor>, has_attachment: bool) -> bool {
    queue.sync_edit(draft.is_none_or(|e| e.was_cleared()));
    queue.is_editing() && !has_attachment && draft.is_some_and(|e| e.text.trim().is_empty())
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

#[cfg(test)]
impl Queue {
    pub(crate) fn push_for_test(&mut self, destination: &str, body: &str) -> Result<(), String> {
        self.push_inner(
            Destination {
                session: destination.to_owned(),
                work: None,
                model: None,
                planning: false,
            },
            body,
        )
    }

    pub(crate) fn next_for_test(&mut self, destination: &str) -> Result<Option<String>, String> {
        self.next_inner(&Destination {
            session: destination.to_owned(),
            work: None,
            model: None,
            planning: false,
        })
    }
}

#[cfg(test)]
mod tests;
