use std::cell::RefCell;
use std::rc::Rc;

use crate::terminal_colors::{RgbColor, TerminalColorScheme, TerminalColors};

use super::TuiBase;

/// 终端颜色查询的目标键（TS `String(target)`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TerminalColorTargetKey {
    Foreground,
    Background,
    Palette(u16),
}

pub(super) struct PendingTerminalColorQuery {
    /// 查询 id（并发查询按 id 精确定位，超时不会误伤别的查询）。
    id: usize,
    foreground: Option<RgbColor>,
    background: Option<RgbColor>,
    palette: Vec<Option<RgbColor>>,
    replied: std::collections::HashSet<TerminalColorTargetKey>,
    /// 结果投递端：`queryTerminalColors` 的 promise resolve（超时后置空）。
    deliver: Option<tokio::sync::oneshot::Sender<TerminalColors>>,
    /// 超时后的迟到回复接收者（TS `query.deliver = onLateReply`）。
    ///
    /// **调用时**就存进来（TS 在超时回调里才赋值，但语义等价：正常完成时丢弃它，
    /// 见 [`complete_terminal_color_query`]）。`deliver` 与 `late` 都为 `None` 时，后续颜色
    /// 回复被**消费但忽略**（TS `if (!query.deliver …) return true`）。
    late: Option<Box<dyn FnMut(TerminalColors)>>,
    /// 截止时刻：TS 的 `setTimeout` 在 `queryTerminalColors` 调用时创建，计时从**调用**开始
    /// （`tui.ts:1520-1542`），而不是从 promise 第一次被 await 开始。
    deadline: tokio::time::Instant,
    /// 截止时刻已过时 `resolve` 用的部分结果快照：在第一条迟到回复到达前记录，之后到达的
    /// 回复只进 `late`（TS 在 `setTimeout` 触发时 `resolve(terminalColorQueryResult(query))`）。
    ///
    /// 与返回的 future **共享**：TS 的 promise 在 `setTimeout` 触发时就已经 resolve，哪怕
    /// 查询项此后被 DA1 移出队列，结果也不会变；future 因此必须在查询项消失后仍能拿到快照。
    snapshot: Rc<RefCell<Option<TerminalColors>>>,
}

/// `completeTerminalColorQuery(query)`：把结果交给 `deliver`（promise resolve），超时后交给
/// `late`（`onLateReply`），并清空两者——与 TS 先 `query.deliver = undefined` 再调用的语义一致。
fn complete_terminal_color_query(query: &mut PendingTerminalColorQuery) {
    let result = query.result();
    if let Some(deliver) = query.deliver.take() {
        // 正常完成（截止前收到 DA1/收齐 16 色）：TS 从未安装 `onLateReply`（它只在超时回调里
        // `query.deliver = onLateReply`），之后到达的回复必须被消费但忽略。
        query.late = None;
        let _ = deliver.send(result);
    } else if let Some(mut late) = query.late.take() {
        late(result);
    }
}

impl PendingTerminalColorQuery {
    /// 截止时刻是否已过（TS 的 `setTimeout` 是否已经触发）。
    fn deadline_passed(&self) -> bool {
        tokio::time::Instant::now() >= self.deadline
    }

    /// 若截止时刻已过而 promise 尚未 resolve，补做 TS `setTimeout` 回调的状态切换：
    /// 记录此刻的部分结果快照，并丢弃投递端（让 future 走超时分支返回快照）。
    fn timeout_if_due(&mut self) {
        if self.deliver.is_none() || !self.deadline_passed() {
            return;
        }
        let snapshot = self.result();
        *self.snapshot.borrow_mut() = Some(snapshot);
        self.deliver = None;
    }

    /// 组装当前结果：只有 16 个调色板槽位**全部**收到时才给出 `palette`，否则为 `None`
    /// （TS 的 `palette.every(...)` 判定）。
    fn result(&self) -> TerminalColors {
        let palette = if self.palette.iter().all(Option::is_some) {
            Some(self.palette.iter().filter_map(|color| *color).collect())
        } else {
            None
        };
        TerminalColors {
            foreground: self.foreground,
            background: self.background,
            palette,
        }
    }
}

/// 终端明暗方案变化监听器（TS `onTerminalColorSchemeChange` 的回调）。
pub type TerminalColorSchemeListener = (usize, Box<dyn FnMut(TerminalColorScheme)>);

/// 终端调色板大小（`TERMINAL_PALETTE_SIZE`）。
pub const TERMINAL_PALETTE_SIZE: u16 = 16;
/// `TERMINAL_COLOR_REPLY_COUNT = 2 + 16`。
const TERMINAL_COLOR_REPLY_COUNT: usize = 2 + TERMINAL_PALETTE_SIZE as usize;
/// `TERMINAL_COLOR_QUERY`：OSC 10 + OSC 11 + 16 条 OSC 4 + DA1。
pub const TERMINAL_COLOR_QUERY: &str = concat!(
    "\x1b]10;?\x07\x1b]11;?\x07",
    "\x1b]4;0;?\x07\x1b]4;1;?\x07\x1b]4;2;?\x07\x1b]4;3;?\x07\x1b]4;4;?\x07\x1b]4;5;?\x07\x1b]4;6;?\x07\x1b]4;7;?\x07",
    "\x1b]4;8;?\x07\x1b]4;9;?\x07\x1b]4;10;?\x07\x1b]4;11;?\x07\x1b]4;12;?\x07\x1b]4;13;?\x07\x1b]4;14;?\x07\x1b]4;15;?\x07",
    "\x1b[c",
);

impl TuiBase {
    /// `setTerminalColorSchemeNotifications(enabled)`。
    pub fn set_terminal_color_scheme_notifications(&mut self, enabled: bool) {
        if self.terminal_color_scheme_notifications_enabled == enabled {
            return;
        }
        self.terminal_color_scheme_notifications_enabled = enabled;
        if !self.stopped.get() {
            self.terminal.borrow_mut().write(if enabled {
                "\x1b[?2031h"
            } else {
                "\x1b[?2031l"
            });
        }
    }

    /// `onTerminalColorSchemeChange(listener)`：返回监听器 id（用
    /// [`TuiBase::remove_terminal_color_scheme_listener`] 取消）。
    pub fn on_terminal_color_scheme_change(
        &mut self,
        listener: Box<dyn FnMut(TerminalColorScheme)>,
    ) -> usize {
        self.next_scheme_listener_id += 1;
        let id = self.next_scheme_listener_id;
        self.terminal_color_scheme_listeners.push((id, listener));
        id
    }

    /// 移除明暗方案监听器。
    pub fn remove_terminal_color_scheme_listener(&mut self, id: usize) {
        self.terminal_color_scheme_listeners
            .retain(|(listener_id, _)| *listener_id != id);
    }

    /// 消费一条终端颜色回复（OSC 10/11/4）或 DA1，返回这段输入是否已被消费。
    ///
    /// 回复本身不携带查询 id，因此一律归给**队首**查询：颜色回复累积到队首条目，DA1
    /// 表示这一轮查询结束，把队首移出队列（后续查询要等它移出后才接收颜色回复）。
    /// 超时后到达的回复仍被消费但不再记录（除非该查询提供了 `onLateReply`）。
    pub(super) fn consume_terminal_color_response(&mut self, data: &str) -> bool {
        use crate::terminal_colors::{OscColorTarget, parse_osc_color_response};
        {
            let mut pending = self.pending_terminal_color_queries.borrow_mut();
            if pending.is_empty() {
                return false;
            }
            if is_device_attributes_response(data) {
                let mut query = pending.remove(0);
                drop(pending);
                // 截止时刻已过（TS 的 `setTimeout` 已经 resolve 过 promise）：promise 用部分
                // 结果快照 resolve，DA1 带来的完整结果只交给 `onLateReply`。
                if query.deliver.is_some() && query.deadline_passed() {
                    let snapshot = query.result();
                    *query.snapshot.borrow_mut() = Some(snapshot.clone());
                    if let Some(deliver) = query.deliver.take() {
                        let _ = deliver.send(snapshot);
                    }
                }
                complete_terminal_color_query(&mut query);
                return true;
            }
            let Some((target, rgb)) = parse_osc_color_response(data) else {
                return false;
            };
            let key = match target {
                OscColorTarget::Foreground => TerminalColorTargetKey::Foreground,
                OscColorTarget::Background => TerminalColorTargetKey::Background,
                OscColorTarget::Palette(index) => TerminalColorTargetKey::Palette(index),
            };
            // 颜色回复不带查询 id：只归给队首查询（FIFO）。
            let query = &mut pending[0];
            // 截止时刻已过：补做 TS `setTimeout` 回调的状态切换（记录部分结果快照、丢弃 promise
            // 投递端），本条回复从此只进 `onLateReply`。
            query.timeout_if_due();
            // TS `if (!query.deliver || query.replied.has(key)) return true`：超时且没有
            // onLateReply 时，迟到回复仍被消费（不会变成用户输入），但不再记录。
            if (query.deliver.is_none() && query.late.is_none()) || query.replied.contains(&key) {
                return true;
            }
            query.replied.insert(key);
            match (target, rgb) {
                (OscColorTarget::Foreground, Some(rgb)) => query.foreground = Some(rgb),
                (OscColorTarget::Background, Some(rgb)) => query.background = Some(rgb),
                (OscColorTarget::Palette(index), Some(rgb)) if index < TERMINAL_PALETTE_SIZE => {
                    query.palette[index as usize] = Some(rgb);
                }
                _ => {}
            }
            if query.replied.len() != TERMINAL_COLOR_REPLY_COUNT {
                return true;
            }
            // TS `if (query.replied.size === TERMINAL_COLOR_REPLY_COUNT) completeTerminalColorQuery(query)`
            // ——**不移出队列**：队列项留到 DA1 到达时才 `shift()`。完成时 `deliver`/`late` 被取走，
            // 因此其后的颜色回复被"消费但忽略"，DA1 到达时的第二次完成是空操作。
            complete_terminal_color_query(query);
        }
        true
    }

    /// 解析终端明暗方案上报（`CSI ?997;1n` 为暗、`?997;2n` 为亮，整段可含多个片段），
    /// 同步通知所有监听器；命中格式即消费这段输入。
    pub(super) fn consume_terminal_color_scheme_report(&mut self, data: &str) -> bool {
        let Some(scheme) = crate::terminal_colors::parse_terminal_color_scheme_report(data) else {
            return false;
        };
        for (_, listener) in &mut self.terminal_color_scheme_listeners {
            listener(scheme);
        }
        true
    }

    /// `queryTerminalColors({timeoutMs, onLateReply})`。
    ///
    /// **发起**查询（写入 `TERMINAL_COLOR_QUERY`）并返回一个**不借用 `self`** 的 future：
    /// TS 的 promise 同样不阻塞事件循环，宿主可以先继续喂输入（`handleTerminalInput` 会用共享
    /// 队列消费回复），再 `await` 这个 future。截止时刻在**调用时**确定（TS 的 `setTimeout`
    /// 就在 `queryTerminalColors` 里创建）；超时时 future 以**截止时刻的部分结果** resolve，
    /// 之后到达的颜色回复继续被记录，DA1（或收齐 16 色）时以累积结果调用 `onLateReply`
    /// （`tui.ts:1520-1542`、`1159-1203`）。并发查询按 id 精确超时，互不串数据。
    ///
    /// 但颜色/DA1 **回复不带查询 id**，只能按 FIFO 归给队首查询（见
    /// `TuiBase::consume_terminal_color_response`）：并发查询时，后一个要等前一个被 DA1
    /// 移出队列后才开始累积自己的颜色；超时不会把队首移出队列。
    pub fn query_terminal_colors_with_late_reply(
        &mut self,
        timeout_ms: u64,
        late: Option<Box<dyn FnMut(TerminalColors)>>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = TerminalColors> + 'static>> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        // 计时从**调用**开始（TS `query.timer = setTimeout(..., timeoutMs)` 与查询同一个同步块）。
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        self.next_color_query_id += 1;
        let id = self.next_color_query_id;
        let pending = Rc::clone(&self.pending_terminal_color_queries);
        let snapshot: Rc<RefCell<Option<TerminalColors>>> = Rc::new(RefCell::new(None));
        pending.borrow_mut().push(PendingTerminalColorQuery {
            id,
            foreground: None,
            background: None,
            palette: vec![None; TERMINAL_PALETTE_SIZE as usize],
            replied: std::collections::HashSet::new(),
            deliver: Some(sender),
            late,
            deadline,
            snapshot: Rc::clone(&snapshot),
        });
        self.terminal.borrow_mut().write(TERMINAL_COLOR_QUERY);
        Box::pin(async move {
            match tokio::time::timeout_at(deadline, receiver).await {
                Ok(Ok(colors)) => colors,
                _ => {
                    // 超时（或在截止时刻之后才完成的投递端被丢弃）：promise 在截止时刻就已
                    // resolve（TS `setTimeout`），优先返回共享快照。
                    let early = snapshot.borrow().clone();
                    if let Some(colors) = early {
                        return colors;
                    }
                    // 只改**这个**查询（按 id），返回截止时刻的部分结果快照。
                    let mut pending = pending.borrow_mut();
                    match pending.iter_mut().find(|query| query.id == id) {
                        Some(query) => {
                            query.deliver = None;
                            let result = query.result();
                            *query.snapshot.borrow_mut() = Some(result.clone());
                            result
                        }
                        // 理论上不可达：查询项被移出队列前一定已写入快照（DA1 超时分支或
                        // `timeout_if_due`）。
                        None => TerminalColors::default(),
                    }
                }
            }
        })
    }

    /// 单参数版本（[`Tui::query_terminal_colors`](super::Tui::query_terminal_colors) 的冻结签名）：没有 onLateReply。
    pub fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = TerminalColors> + '_>> {
        self.query_terminal_colors_with_late_reply(timeout_ms, None)
    }

    /// 当前未完成的颜色查询数（测试/调试用）。
    pub fn pending_terminal_color_query_count(&self) -> usize {
        self.pending_terminal_color_queries.borrow().len()
    }
}

/// `DEVICE_ATTRIBUTES_RESPONSE_PATTERN = /^\x1b\[\?[\d;]*c$/`。
fn is_device_attributes_response(data: &str) -> bool {
    let Some(body) = data.strip_prefix("\x1b[?") else {
        return false;
    };
    let Some(body) = body.strip_suffix('c') else {
        return false;
    };
    body.bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b';')
}
