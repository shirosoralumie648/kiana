//! 保存文本选择坐标，并实现取文、剪贴板复制和选区高亮。
//! 选择手势更新坐标，渲染应用高亮，宿主可通过公开方法读取选区状态或发起复制。

use super::*;
use crate::clipboard::{ClipboardOutcome, PreparedClipboardCopy, copy_text, prepare_text_copy};
use crate::selection_metadata::{SelectionMetadata, capture, decode_screen};
use tokio::sync::oneshot;

/// 等待复制最终 `bool` 的完成槽（TS `Promise<boolean>` 的 resolve；同步路径返回前取出调用）。
type CopyCompletionSlot = Rc<RefCell<Option<Box<dyn FnOnce(bool)>>>>;

struct QueuedClipboardCopy {
    text: String,
    completion: CopyCompletionSlot,
}

struct PendingClipboardCopy {
    result: oneshot::Receiver<PreparedClipboardCopy>,
    completion: CopyCompletionSlot,
}

#[derive(Default)]
pub(super) struct ClipboardCopies {
    pending: Option<PendingClipboardCopy>,
    queue: std::collections::VecDeque<QueuedClipboardCopy>,
}

impl ClipboardCopies {
    pub(super) fn cancel(&mut self) {
        let pending = self.pending.take().map(|copy| copy.completion);
        let queued = self.queue.drain(..).map(|copy| copy.completion);
        for completion in pending.into_iter().chain(queued) {
            if let Some(callback) = completion.borrow_mut().take() {
                callback(false);
            }
        }
    }
}

/// 把复制结果映射成 flash 消息与时长（TS `copyTextToClipboard` 的三元表达式）。
///
/// 成功不指定时长（使用 flash 容器的默认 1000 ms）；两种失败都用
/// `COPY_ERROR_FLASH_DURATION_MS`（5000 ms），`Error` 的原因字符串原样显示。
fn copy_selection_flash(result: &CopySelectionResult) -> (String, Option<f64>) {
    match result {
        CopySelectionResult::Ok | CopySelectionResult::Outcome(ClipboardOutcome::Copied) => {
            ("Copied!".to_string(), None)
        }
        CopySelectionResult::Outcome(ClipboardOutcome::SentOsc52Unconfirmed) => (
            "Sent to terminal clipboard (OSC 52). Try pasting to verify.".into(),
            Some(COPY_ERROR_FLASH_DURATION_MS),
        ),
        CopySelectionResult::Outcome(ClipboardOutcome::Unavailable { reason }) => {
            (reason.clone(), Some(COPY_ERROR_FLASH_DURATION_MS))
        }
        CopySelectionResult::Error(message) => {
            (message.clone(), Some(COPY_ERROR_FLASH_DURATION_MS))
        }
        CopySelectionResult::Failed => (
            "Copy failed".to_string(),
            Some(COPY_ERROR_FLASH_DURATION_MS),
        ),
    }
}

fn copy_confirmed(result: &CopySelectionResult) -> bool {
    matches!(
        result,
        CopySelectionResult::Ok | CopySelectionResult::Outcome(ClipboardOutcome::Copied)
    )
}

/// 选择点（TS `SelectionPoint`）。
#[derive(Clone)]
pub(super) struct SelectionPoint {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) scroll_view: Option<Rc<dyn ScrollLayoutState>>,
    /// 该点落在终端单元格之间（而不是某个单元格上）。
    pub(super) boundary: bool,
}

impl SelectionPoint {
    pub(super) fn plain(row: usize, col: usize) -> Self {
        SelectionPoint {
            row,
            col,
            scroll_view: None,
            boundary: false,
        }
    }
}

pub(super) fn same_scroll_view(
    left: &Option<Rc<dyn ScrollLayoutState>>,
    right: &Option<Rc<dyn ScrollLayoutState>>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

/// 选择区间（TS `SelectionRange`）。
#[derive(Clone)]
pub(super) struct SelectionRange {
    pub(super) start: SelectionPoint,
    pub(super) end: SelectionPoint,
}

impl TuiAltScreen {
    /// `hasActiveSelection()`：选区是否会产生非空文本。
    ///
    /// 等价于 `get_active_selection_text().is_some()`，不触发复制。
    pub fn has_active_selection(&self) -> bool {
        self.get_active_selection_text().is_some()
    }

    /// `copyActiveSelectionToClipboard()`（TS `async`：见 [`CopySelectionStatus`]）。
    pub fn copy_active_selection_to_clipboard(&mut self) -> CopySelectionStatus {
        self.copy_active_selection_to_clipboard_with(None)
    }

    /// `copyActiveSelectionToClipboard()` 的等待版本：复制真正完成时以 `done(ok)` 交付结果
    /// （TS `await copyActiveSelectionToClipboard()` 的返回值）。
    ///
    /// 返回 [`CopySelectionStatus::Pending`] 时 `done` 会在 [`CopySelectionDone`] 到达时调用；
    /// 返回 `Complete` 时 `done` 已在返回前同步调用。
    pub fn copy_active_selection_to_clipboard_with(
        &mut self,
        done: Option<Box<dyn FnOnce(bool)>>,
    ) -> CopySelectionStatus {
        let Some(text) = self.get_active_selection_text() else {
            // TS：`if (!text) return false`（不 flash）。
            if let Some(done) = done {
                done(false);
            }
            return CopySelectionStatus::Complete(false);
        };
        self.copy_text_to_clipboard(&text, done)
    }

    /// `resetTextSelection()`：清空锚点、焦点、粒度、初始区间、按下 URL、拖动/按下状态与
    /// 多击记录。
    ///
    /// 只修改状态，不请求重绘；需要立刻刷新屏幕的调用方要自行调用
    /// [`Tui::request_render`]。
    pub fn reset_text_selection(&mut self) {
        self.state.borrow_mut().clear_text_selection();
        self.state.borrow_mut().last_click = None;
    }

    /// `getSelectionBounds()`：返回按阅读顺序排列的 `(起点, 终点)`。
    ///
    /// 以下情况返回 `None`：没有锚点或焦点、两点属于不同的滚动视图、两点完全相同。
    pub(super) fn get_selection_bounds(&self) -> Option<(SelectionPoint, SelectionPoint)> {
        let state = self.state.borrow();
        let anchor = state.selection_anchor.as_ref()?;
        let focus = state.selection_focus.as_ref()?;
        if !same_scroll_view(&anchor.scroll_view, &focus.scroll_view) {
            return None;
        }
        let anchor_before_focus =
            anchor.row < focus.row || (anchor.row == focus.row && anchor.col < focus.col);
        if anchor.row == focus.row && anchor.col == focus.col {
            return None;
        }
        Some(if anchor_before_focus {
            (anchor.clone(), focus.clone())
        } else {
            (focus.clone(), anchor.clone())
        })
    }

    /// `getSelectionColumns(line, row, selection, minColumn = 0, maxColumn = width)`。
    ///
    /// 行号/列号保持 TS `number` 的语义（选择整体滚出视口上方时行号可以是负数），调用方按需
    /// 转回 `usize`。`start_*`/`end_*` 是已经加上滚动视图原点的屏幕坐标。
    #[allow(
        clippy::too_many_arguments,
        reason = "逐句对应 TS 的 getSelectionColumns"
    )]
    fn get_selection_columns(
        &self,
        line: &str,
        row: isize,
        start_row: isize,
        start_col: isize,
        end_row: isize,
        end_col: isize,
        end_boundary: bool,
        min_column: isize,
        max_column: isize,
    ) -> (isize, isize) {
        let line_width = visible_width(line) as isize;
        let mut start = min_column;
        let mut end = line_width.min(max_column);
        if row == start_row {
            start = grapheme_start_at(line, start_col).unwrap_or_else(|| start_col.min(line_width));
        }
        if row == end_row {
            end = if end_boundary {
                end_col.min(line_width)
            } else {
                grapheme_end_at(line, end_col).unwrap_or_else(|| (end_col + 1).min(line_width))
            };
        }
        (start.max(min_column), end.min(max_column))
    }

    /// Copy selectable display columns, recovering whitespace consumed by soft wraps.
    pub(super) fn get_active_selection_text(&self) -> Option<String> {
        let selection = self.get_selection_bounds()?;
        let state = self.state.borrow();
        let (source_lines, screen_selection) =
            if let Some(scroll_view) = selection.0.scroll_view.as_ref() {
                let layout = state.current_layout.as_ref()?;
                let box_ = get_scroll_view_box(layout, scroll_view)?;
                (box_.scroll_content_lines.as_deref()?, None)
            } else {
                (
                    &state.previous_screen,
                    Some(state.screen_selection.as_slice()),
                )
            };
        let mut text = String::new();
        let mut has_previous_row = false;
        for row in selection.0.row..=selection.1.row {
            let Some(source) = source_lines.get(row) else {
                break;
            };
            if is_image_line(source) {
                continue;
            }
            let (line, decoded) = SelectionMetadata::decode(source);
            let meta = screen_selection
                .and_then(|rows| rows.get(row))
                .unwrap_or(&decoded);
            let (start, end) = self.get_selection_columns(
                &line,
                row as isize,
                selection.0.row as isize,
                selection.0.col as isize,
                selection.1.row as isize,
                selection.1.col as isize,
                selection.1.boundary,
                0,
                visible_width(&line) as isize,
            );
            let start = start.max(0) as usize;
            let end = end.max(0) as usize;
            let mut fragment = String::new();
            for range in meta.selectable_ranges(start..end) {
                let slice = slice_by_column(&line, range.start, range.len(), true);
                fragment.push_str(&strip_terminal_sequences(&slice));
            }
            if meta.decoration_only && trim_js(&fragment).is_empty() {
                continue;
            }
            if has_previous_row {
                text.push_str(meta.soft_wrap(start..end).unwrap_or("\n"));
            }
            text.push_str(trim_end_js(&fragment));
            has_previous_row = true;
        }
        (!trim_js(&text).is_empty()).then_some(text)
    }

    /// `copyTextToClipboard(text)`（`docs/wiki/reference/spec/tui-core.md` §2.13.9；异步语义见模块文档第 3 条）。
    ///
    /// `done` 是等待最终结果的调用方回调（TS `await` 的返回值）；同步路径返回前调用，
    /// 异步路径在 [`CopySelectionDone`] 到达时调用。
    ///
    /// 结果处理：
    /// - 注入了 `copy_selection` 且返回 `Ready(result)`：立刻 flash 并返回 `Complete(ok)`；
    /// - 返回 `Pending`：不 flash，等 `done(result)` 到达时 flash 并交付 `ok`（只交付一次）；
    /// - 宿主同时调用了 `done` 又返回 `Ready`：`done` 已交付结果，这里不再 flash，按 `Pending`
    ///   返回（避免重复提示）；
    /// - 没有注入回调：优先使用系统剪贴板，并明确提示未确认的 OSC 52。
    pub(super) fn copy_text_to_clipboard(
        &mut self,
        text: &str,
        done: Option<Box<dyn FnOnce(bool)>>,
    ) -> CopySelectionStatus {
        let completion: CopyCompletionSlot = Rc::new(RefCell::new(done));
        if let Some(copy_selection) = self.input_controls.copy_selection.clone() {
            let flashes = Rc::clone(&self.state.borrow().flashes);
            let delivered = Rc::new(Cell::new(false));
            let done_callback: CopySelectionDone = {
                let delivered = Rc::clone(&delivered);
                let completion = Rc::clone(&completion);
                Rc::new(move |result| {
                    // TS 的 Promise 只 resolve 一次。
                    if delivered.replace(true) {
                        return;
                    }
                    let ok = copy_confirmed(&result);
                    // `await copySelection(text)` 之后的 flash + requestRender。
                    let (message, duration) = copy_selection_flash(&result);
                    flashes.borrow_mut().flash(&message, duration);
                    let callback = completion.borrow_mut().take();
                    if let Some(callback) = callback {
                        callback(ok);
                    }
                })
            };
            match copy_selection(text, done_callback) {
                CopySelectionDispatch::Ready(result) => {
                    if delivered.replace(true) {
                        // 宿主既调用了 done 又返回 Ready：done 已交付结果，不重复 flash，
                        // 状态按 Pending 报（最终 bool 已经通过回调给出）。
                        return CopySelectionStatus::Pending;
                    }
                    let ok = copy_confirmed(&result);
                    let (message, duration) = copy_selection_flash(&result);
                    self.flash(&message, duration);
                    let callback = completion.borrow_mut().take();
                    if let Some(callback) = callback {
                        callback(ok);
                    }
                    CopySelectionStatus::Complete(ok)
                }
                CopySelectionDispatch::Pending => CopySelectionStatus::Pending,
            }
        } else if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            self.input_controls
                .clipboard_copies
                .queue
                .push_back(QueuedClipboardCopy {
                    text: text.to_owned(),
                    completion,
                });
            self.start_clipboard_copy(&runtime);
            CopySelectionStatus::Pending
        } else {
            let result = CopySelectionResult::Outcome(copy_text(text, |sequence| {
                self.base
                    .terminal
                    .borrow_mut()
                    .write_clipboard_sequence(sequence)
            }));
            let ok = copy_confirmed(&result);
            let (message, duration) = copy_selection_flash(&result);
            self.flash(&message, duration);
            if let Some(callback) = completion.borrow_mut().take() {
                callback(ok);
            }
            CopySelectionStatus::Complete(ok)
        }
    }

    fn start_clipboard_copy(&mut self, runtime: &tokio::runtime::Handle) {
        if self.input_controls.clipboard_copies.pending.is_some() {
            return;
        }
        let Some(QueuedClipboardCopy { text, completion }) =
            self.input_controls.clipboard_copies.queue.pop_front()
        else {
            return;
        };
        let result = prepare_text_copy(runtime, text);
        self.input_controls.clipboard_copies.pending =
            Some(PendingClipboardCopy { result, completion });
    }

    pub(super) fn poll_clipboard_copy(&mut self) {
        let Some(pending) = &mut self.input_controls.clipboard_copies.pending else {
            return;
        };
        let result = match pending.result.try_recv() {
            Ok(copy) => CopySelectionResult::Outcome(copy.deliver(|sequence| {
                self.base
                    .terminal
                    .borrow_mut()
                    .write_clipboard_sequence(sequence)
            })),
            Err(oneshot::error::TryRecvError::Empty) => return,
            Err(oneshot::error::TryRecvError::Closed) => CopySelectionResult::Failed,
        };
        let completion = self
            .input_controls
            .clipboard_copies
            .pending
            .take()
            .expect("polled clipboard copy")
            .completion;
        let (message, duration) = copy_selection_flash(&result);
        self.flash(&message, duration);
        if let Some(callback) = completion.borrow_mut().take() {
            callback(copy_confirmed(&result));
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            self.start_clipboard_copy(&runtime);
        }
    }

    pub(super) fn clipboard_poll_deadline(&self, now: Instant) -> Option<Instant> {
        self.input_controls
            .clipboard_copies
            .pending
            .as_ref()
            .map(|_| now + Duration::from_millis(25))
    }

    /// 选择自动滚动的下一个 tick 时刻（TS `setInterval(() => this.autoScrollSelection(), 50)`）。
    pub(super) fn selection_auto_scroll_deadline(&self) -> Option<Instant> {
        let state = self.state.borrow();
        if state.selection_auto_scroll_direction == 0 {
            return None;
        }
        state
            .selection_auto_scroll_last_tick
            .map(|last| last + Duration::from_millis(AUTO_SCROLL_INTERVAL_MS))
    }

    fn apply_selection_highlight(&self, text: &str) -> String {
        let inverse = self.base.selection_uses_reverse_video();
        let style = if inverse {
            "\x1b[7m"
        } else {
            "\x1b[27;48;5;60m"
        };
        let end_style = if inverse { "\x1b[27m" } else { "\x1b[49m" };
        let mut result = String::from(style);
        let mut index = 0usize;
        while index < text.len() {
            let Some(AnsiCode { code, length }) = extract_ansi_code(text, index) else {
                let ch = text[index..].chars().next().expect("index < len");
                result.push(ch);
                index += ch.len_utf8();
                continue;
            };
            result.push_str(&code);
            if code.starts_with("\x1b[") && code.ends_with('m') {
                result.push_str(style);
            }
            index += length;
        }
        result.push_str(end_style);
        result
    }

    pub(super) fn composite_selection(
        &mut self,
        screen: Vec<String>,
        layout: &LayoutFrame,
    ) -> (Vec<String>, Vec<SelectionMetadata>) {
        let mut screen = capture(|| {
            self.base
                .composite_overlays(screen, layout.width, layout.height)
        });
        drop(screen.drain(..screen.len().saturating_sub(layout.height)));
        let (screen, metadata) = decode_screen(screen);
        (self.apply_selection(screen, layout, &metadata), metadata)
    }

    /// `applySelection(screen, layout)`。
    ///
    /// 与 TS 一样，映射后的选择行号**保留负值**（选择整体滚到视口上方时 `start.row < 0`），
    /// 可见行只按 `row < start.row || row > end.row` 判定是否高亮；负的起点行不会把高亮
    /// 错误地贴到视口首行上。
    fn apply_selection(
        &self,
        screen: Vec<String>,
        layout: &LayoutFrame,
        metadata: &[SelectionMetadata],
    ) -> Vec<String> {
        let Some(selection) = self.get_selection_bounds() else {
            return screen;
        };
        let mut start_row = selection.0.row as isize;
        let mut start_col = selection.0.col as isize;
        let mut end_row = selection.1.row as isize;
        let mut end_col = selection.1.col as isize;
        let mut min_row: isize = 0;
        let mut max_row = screen.len() as isize - 1;
        let mut min_column: isize = 0;
        let mut max_column = self.terminal_columns() as isize;
        if let Some(scroll_view) = selection.0.scroll_view.as_ref() {
            let Some(box_) = get_scroll_view_box(layout, scroll_view) else {
                return screen;
            };
            min_row = 0isize.max(box_.rect.y).max(box_.clip.y);
            max_row = (screen.len() as isize - 1)
                .min(box_.rect.y + box_.rect.height as isize - 1)
                .min(box_.clip.y + box_.clip.height as isize - 1);
            min_column = 0isize.max(box_.rect.x).max(box_.clip.x);
            max_column = (self.terminal_columns() as isize)
                .min(box_.rect.x + box_.rect.width as isize)
                .min(box_.clip.x + box_.clip.width as isize);
            let scroll_top = scroll_view.scroll_top() as isize;
            start_row = box_.rect.y + selection.0.row as isize - scroll_top;
            start_col = box_.rect.x + selection.0.col as isize;
            end_row = box_.rect.y + selection.1.row as isize - scroll_top;
            end_col = box_.rect.x + selection.1.col as isize;
        }
        screen
            .into_iter()
            .enumerate()
            .map(|(row_index, line)| {
                let row = row_index as isize;
                if row < min_row
                    || row > max_row
                    || row < start_row
                    || row > end_row
                    || is_image_line(&line)
                {
                    return line;
                }
                let line_width = visible_width(&line) as isize;
                let (start, end) = self.get_selection_columns(
                    &line,
                    row,
                    start_row,
                    start_col,
                    end_row,
                    end_col,
                    selection.1.boundary,
                    min_column,
                    max_column,
                );
                if end <= start || start < 0 {
                    return line;
                }
                let start = start as usize;
                let end = end as usize;
                let mut result = String::new();
                let mut position = 0;
                for range in metadata[row_index].selectable_ranges(start..end) {
                    result.push_str(&slice_by_column(
                        &line,
                        position,
                        range.start.saturating_sub(position),
                        true,
                    ));
                    let selected = slice_by_column(&line, range.start, range.len(), true);
                    result.push_str(&self.apply_selection_highlight(&selected));
                    position = range.end;
                }
                if position == 0 {
                    return line;
                }
                result.push_str(&slice_by_column(
                    &line,
                    position,
                    (line_width as usize).saturating_sub(position),
                    true,
                ));
                result
            })
            .collect()
    }
}
