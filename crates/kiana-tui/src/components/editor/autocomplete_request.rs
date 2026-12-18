//! 调度自动补全请求的防抖、排队、轮询与取消。
//! 在应用结果前检查取消状态和发起请求时的编辑器快照。

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use tokio_util::sync::CancellationToken;

use crate::autocomplete::{AutocompleteProvider, AutocompleteSuggestions, GetSuggestionsOptions};
use crate::tui::Timer;
pub(super) use crate::tui::{NoopTimer, monotonic_clock};

use super::utf16::utf16_prefix;
use super::{AutocompleteState, Editor};

/// 附件补全防抖毫秒数（TS `ATTACHMENT_AUTOCOMPLETE_DEBOUNCE_MS`）。
const ATTACHMENT_AUTOCOMPLETE_DEBOUNCE_MS: u64 = 20;

/// 一次补全请求的选项。
#[derive(Debug, Clone, Copy)]
struct RequestOptions {
    force: bool,
    explicit_tab: bool,
}

/// 防抖中的请求。
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingDebounce {
    start_token: u64,
    /// 绝对截止时间（毫秒，来自 [`Editor::clock`]）。
    deadline_ms: f64,
    options: RequestOptions,
}

/// 在飞的补全请求。
pub(super) struct InFlightRequest {
    future: Pin<Box<dyn Future<Output = Option<AutocompleteSuggestions>>>>,
    request_id: u64,
    /// 发起时的 start token（TS 的 `startToken` 校验；被更新的请求淘汰时结果直接丢弃）。
    #[allow(dead_code)]
    start_token: u64,
    controller: CancellationToken,
    snapshot_text: String,
    snapshot_line: usize,
    snapshot_col: usize,
    force: bool,
    explicit_tab: bool,
}

/// 排队等待在飞请求结束后启动的补全请求（TS `autocompleteRequestTask` 链里最新的一项）。
///
/// TS 的 `startAutocompleteRequest` 把任务挂在 `previousTask` 之后，并在任务真正运行时才
/// 检查 `startToken`/取快照/调用 provider；同一同步批次里的旧任务会因 token 过期而空转，
/// 因此只保留最新一项即可。
#[derive(Debug, Clone, Copy)]
pub(super) struct QueuedRequest {
    start_token: u64,
    options: RequestOptions,
}

/// provider 被在飞请求占用时推迟判定的 force 请求。
///
/// TS 的 `requestAutocomplete` 在请求时就调用 `shouldTriggerFileCompletion`（provider 永远
/// 可用）；Rust 的 provider 在请求在飞期间被 future 独占，无法调用。这里记下请求时的快照，
/// 等 provider 归位后按同一快照补做判定，效果与请求时判定一致：
/// - 返回 false → 在飞请求不受影响，其结果照常应用（TS 此时直接 return，也未取消它）；
/// - 返回 true → 丢弃在飞请求的结果并启动本次 force 请求（TS 此时 abort 了它）。
pub(super) struct DeferredForceRequest {
    options: RequestOptions,
    lines: Vec<String>,
    cursor_line: usize,
    cursor_col: usize,
}

/// provider 的共享槽位：请求 future 暂存 provider，完成或丢弃时放回。
pub(super) type ProviderCell = Rc<RefCell<Option<Box<dyn AutocompleteProvider>>>>;

/// 请求 future 结束（包括被丢弃）时把 provider 放回槽位。
struct ProviderReturnGuard {
    cell: ProviderCell,
    provider: Option<Box<dyn AutocompleteProvider>>,
}

impl Drop for ProviderReturnGuard {
    fn drop(&mut self) {
        if let Some(provider) = self.provider.take() {
            *self.cell.borrow_mut() = Some(provider);
        }
    }
}

impl Editor {
    /// 安装时间源（毫秒，单调）。默认 [`monotonic_clock`]。
    ///
    /// 防抖截止时间在请求时算成“当前时钟 + 防抖时长”的绝对值，之后直接与时钟比较，因此
    /// 时钟应保持单调（或至少与安装时同一基准）；测试可用假时钟推进。
    pub fn set_clock(&mut self, clock: Rc<dyn Fn() -> f64>) {
        self.clock = clock;
    }

    /// 安装防抖定时器（TS 里 `setTimeout` 由 JS 事件循环提供）。
    ///
    /// 安装后，防抖请求到点会主动调用一次 `requestRender`，宿主随即渲染并由
    /// [`Editor::pump_autocomplete`] 启动请求——复刻 TS"20ms 后无需再按键就出现菜单"。
    /// 默认 [`NoopTimer`] 不调度，此时由宿主按 [`Editor::autocomplete_deadline_ms`] 安排
    /// [`Editor::tick`]。
    pub fn set_timer(&mut self, timer: Box<dyn Timer>) {
        self.timer.cancel();
        self.timer = timer;
        if let Some(pending) = self.autocomplete_pending_debounce {
            let delay_ms = (pending.deadline_ms - (self.clock)()).max(0.0).ceil() as u64;
            self.arm_debounce_timer(delay_ms);
        }
    }

    /// 安排防抖定时器：到点只请求一次重绘（真正的请求由 `render`/`tick` 的 pump 发起）。
    fn arm_debounce_timer(&mut self, delay_ms: u64) {
        let request_render = Rc::clone(&self.tui.request_render);
        self.timer.set(delay_ms, Box::new(move || request_render()));
    }

    /// 当前时间（毫秒）。
    pub fn now_ms(&self) -> f64 {
        (self.clock)()
    }

    // ------------------------------------------------------------------
    // 自动补全
    // ------------------------------------------------------------------
    //
    // 请求侧的状态由几个 Option 字段组合表示（菜单 UI 的 `autocomplete_state` 是另一回事，
    // 请求在飞时旧菜单仍可显示）：
    //
    //   idle           : 所有请求字段为 None
    //   debouncing     : `autocomplete_pending_debounce = Some`（等待 20ms 截止）
    //   queued         : `autocomplete_queued = Some`（等待 pump 启动）
    //   in_flight      : `autocomplete_in_flight = Some`（provider 暂存在 future 里）
    //   deferred_force : `autocomplete_deferred_force = Some`（等 provider 归位后补判谓词）
    //
    // 正常转换：debouncing --到期--> queued --pump--> in_flight --Ready--> 应用或丢弃。
    // `cancel_autocomplete_request` 清掉防抖/排队/推迟项并递增 token；在飞 future 本身留在
    // 原地继续被轮询，直到它自己就绪后被快照校验丢弃。

    fn has_provider(&self) -> bool {
        self.autocomplete_provider.borrow().is_some()
    }

    /// provider 可用：要么在槽位里，要么被请求 future 临时持有（TS 里 provider 始终存在）。
    pub(super) fn provider_available(&self) -> bool {
        self.has_provider() || self.autocomplete_in_flight.is_some()
    }

    fn provider_should_trigger_file_completion(&self) -> bool {
        self.provider_should_trigger_file_completion_at(
            &self.state.lines,
            self.state.cursor_line,
            self.state.cursor_col,
        )
    }

    /// 用指定快照调用 `shouldTriggerFileCompletion`（deferred force 用请求时的快照）。
    fn provider_should_trigger_file_completion_at(
        &self,
        lines: &[String],
        cursor_line: usize,
        cursor_col: usize,
    ) -> bool {
        let cell = self.autocomplete_provider.borrow();
        let Some(provider) = cell.as_ref() else {
            return false;
        };
        provider.should_trigger_file_completion(lines, cursor_line, cursor_col)
    }

    /// 取回被在飞请求独占的 provider（丢弃该请求）。
    ///
    /// TS 的 `applyCompletion` 是同步调用，请求在飞期间也能执行；Rust 只能用丢弃 future 的
    /// 方式取回 provider。被丢弃请求的结果本来也会被随后的 `cancelAutocomplete()` 作废，
    /// 因此可观察行为一致。
    pub(super) fn reclaim_provider(&mut self) {
        if self.has_provider() {
            return;
        }
        if let Some(controller) = self.autocomplete_controller.take() {
            controller.cancel();
        }
        // Drop future → `ProviderReturnGuard` 把 provider 放回槽位。
        self.autocomplete_in_flight = None;
    }

    /// `tryTriggerAutocomplete(explicitTab)`。
    pub(super) fn try_trigger_autocomplete(&mut self, explicit_tab: bool) {
        self.request_autocomplete(RequestOptions {
            force: false,
            explicit_tab,
        });
    }

    /// `handleSlashCommandCompletion()`。
    ///
    /// 与文件补全不同，这里 `force: false`：不经过 `should_trigger_file_completion`，直接
    /// 排队（`explicit_tab` 让 `get_autocomplete_debounce_ms` 返回 0，不防抖）。
    pub(super) fn handle_slash_command_completion(&mut self) {
        self.request_autocomplete(RequestOptions {
            force: false,
            explicit_tab: true,
        });
    }

    /// `forceFileAutocomplete(explicitTab)`。
    pub(super) fn force_file_autocomplete(&mut self, explicit_tab: bool) {
        self.request_autocomplete(RequestOptions {
            force: true,
            explicit_tab,
        });
    }

    /// 普通补全只在斜杠命令或触发词仍位于光标处时有效。
    fn has_autocomplete_context(&self) -> bool {
        let Some(line) = self.state.lines.get(self.state.cursor_line) else {
            return false;
        };
        let before = utf16_prefix(line, self.state.cursor_col);
        self.is_in_slash_command_context(&before) || self.matches_trigger_pattern(&before)
    }

    /// `requestAutocomplete(options)`。
    ///
    /// 执行顺序如下，顺序本身影响结果：
    /// 1. 没有可用 provider 直接返回（在飞请求独占 provider 时仍算“可用”）。
    /// 2. `force` 时先问 `should_trigger_file_completion`。谓词在取消旧请求**之前**执行，
    ///    返回 false 时连在飞请求都不取消；provider 此刻被独占则把快照记进
    ///    `autocomplete_deferred_force`，等结果落地后补判。
    /// 3. `cancel_autocomplete_request`（内部已经递增一次 token）+ 再 `start_token += 1`
    ///    （让旧排队项过期）。
    /// 4. `explicit_tab`/`force` 不防抖；其余情况若 debounce 正则命中当前文本，记一个
    ///    绝对截止时间并安排定时器，否则直接放入 `autocomplete_queued`。
    ///
    /// 排队项不会立即调用 provider：真正启动在 [`Editor::pump_autocomplete`]。
    fn request_autocomplete(&mut self, options: RequestOptions) {
        // TS：`if (!this.autocompleteProvider) return;`（provider 在请求在飞期间仍然存在）。
        if !self.provider_available() {
            return;
        }

        if options.force {
            if self.has_provider() {
                // 谓词检查在 cancelAutocompleteRequest **之前**（TS 顺序）：返回 false 时
                // 连在飞请求都不取消。
                if !self.provider_should_trigger_file_completion() {
                    return;
                }
            } else {
                // provider 被在飞请求独占，无法此刻调用谓词；记下请求时的快照，
                // 等该请求结束、provider 归位后由 `finish_autocomplete_request` 补做判定。
                self.autocomplete_deferred_force = Some(DeferredForceRequest {
                    options,
                    lines: self.state.lines.clone(),
                    cursor_line: self.state.cursor_line,
                    cursor_col: self.state.cursor_col,
                });
                return;
            }
        }

        self.cancel_autocomplete_request();
        self.autocomplete_start_token += 1;
        let start_token = self.autocomplete_start_token;

        let debounce_ms = self.get_autocomplete_debounce_ms(options);
        if debounce_ms > 0 {
            let deadline_ms = (self.clock)() + debounce_ms as f64;
            self.autocomplete_pending_debounce = Some(PendingDebounce {
                start_token,
                deadline_ms,
                options,
            });
            // TS：`setTimeout(() => { timer = undefined; startAutocompleteRequest(...) }, ms)`。
            // 到点请求一次重绘；宿主渲染时 pump 会把到期的防抖请求排进队列并启动。
            self.arm_debounce_timer(debounce_ms);
            return;
        }

        // TS 的 `startAutocompleteRequest` 在 `await previousTask` 处至少让出一个微任务，
        // 因此请求只排队，真正调用 provider 留到 pump（宿主处理完这一批输入之后）。
        self.autocomplete_queued = Some(QueuedRequest {
            start_token,
            options,
        });
    }

    /// `startAutocompleteRequest(startToken, options)`：发起一次（可轮询的）请求。
    ///
    /// 由 [`Editor::pump_autocomplete`] 在轮到队列项时调用（对应 TS 里 `await previousTask`
    /// 之后执行的任务体）；返回是否真的启动。token 过期或没有 provider 时返回 false。
    ///
    /// 启动时记录文本/行/列快照，并把 provider 从共享槽位移入 future；`ProviderReturnGuard`
    /// 保证 future 完成**或被丢弃**时把 provider 放回槽位。取消信号通过
    /// [`CancellationToken`] 传给 provider 的 `get_suggestions`。
    fn start_autocomplete_request(&mut self, start_token: u64, options: RequestOptions) -> bool {
        if start_token != self.autocomplete_start_token || !self.has_provider() {
            return false;
        }

        // 防抖期间可能已经输入了整句（例如“工作 #1，完成。”）。不能让旧请求
        // 把末尾分隔符当作空路径前缀，否则 Enter 会插入当前目录的首个候选。
        if !options.force && !options.explicit_tab && !self.has_autocomplete_context() {
            self.cancel_autocomplete();
            return false;
        }

        let controller = CancellationToken::new();
        self.autocomplete_controller = Some(controller.clone());
        self.autocomplete_request_id += 1;
        let request_id = self.autocomplete_request_id;
        let snapshot_text = self.get_text();
        let snapshot_line = self.state.cursor_line;
        let snapshot_col = self.state.cursor_col;

        let lines = self.state.lines.clone();
        let cell = Rc::clone(&self.autocomplete_provider);
        let signal = controller.clone();
        let get_options = GetSuggestionsOptions::new(signal, options.force);
        let future: Pin<Box<dyn Future<Output = Option<AutocompleteSuggestions>>>> =
            Box::pin(async move {
                let taken = cell.borrow_mut().take();
                let mut guard = ProviderReturnGuard {
                    cell,
                    provider: taken,
                };
                let provider = guard.provider.as_mut()?;
                provider
                    .get_suggestions(&lines, snapshot_line, snapshot_col, &get_options)
                    .await
            });

        self.autocomplete_in_flight = Some(InFlightRequest {
            future,
            request_id,
            start_token,
            controller,
            snapshot_text,
            snapshot_line,
            snapshot_col,
            force: options.force,
            explicit_tab: options.explicit_tab,
        });
        true
    }

    /// pump：推进防抖计时、轮询在飞请求、按 TS 的串行化链启动排队请求。
    ///
    /// TS 把每个请求排在 `autocompleteRequestTask` 之后，任务真正运行时才检查 startToken
    /// 并调用 provider；因此同一同步批次里的多次 `handleInput` 只有最后一个请求会到达
    /// provider。Rust 没有微任务：宿主在**一批输入处理完之后**调用本方法（`render` 开头与
    /// [`Editor::tick`]）即可得到同样的合并效果。
    ///
    /// 每次 poll 使用 `Waker::noop()`：future 无法通过 waker 唤醒宿主，“继续推进”的责任
    /// 完全在宿主——重复调用本方法直到 [`Editor::has_pending_autocomplete_work`] 为 false。
    /// 循环的每一轮要么消费一个排队项、要么完成一个在飞请求，要么直接返回，不会空转。
    pub fn pump_autocomplete(&mut self) {
        loop {
            // 1. 防抖到期：定时器回调 → startAutocompleteRequest（排队）。
            if let Some(pending) = self.autocomplete_pending_debounce
                && (self.clock)() >= pending.deadline_ms
            {
                self.autocomplete_pending_debounce = None;
                // 已由 tick 抢先处理：取消定时器，避免它到点再请求一次多余的重绘。
                self.timer.cancel();
                self.autocomplete_queued = Some(QueuedRequest {
                    start_token: pending.start_token,
                    options: pending.options,
                });
            }

            // 2. 在飞请求：轮询直到就绪。未就绪时队列只能等（TS 的链同样 await 前一个
            //    promise）。
            if let Some(inflight) = self.autocomplete_in_flight.as_mut() {
                let waker = Waker::noop();
                let mut context = Context::from_waker(waker);
                match inflight.future.as_mut().poll(&mut context) {
                    Poll::Pending => return,
                    Poll::Ready(result) => {
                        let inflight = self
                            .autocomplete_in_flight
                            .take()
                            .expect("in-flight request checked above");
                        self.handle_autocomplete_result(inflight, result);
                        continue;
                    }
                }
            }

            // 3. 启动队列里的下一项；已被更新的请求淘汰（token 过期）时直接丢弃。
            let Some(queued) = self.autocomplete_queued.take() else {
                return;
            };
            if !self.start_autocomplete_request(queued.start_token, queued.options) {
                continue;
            }
        }
    }

    /// 显式推进粘贴恢复与自动补全。
    ///
    /// 宿主应重复调用直到 [`Editor::has_pending_autocomplete_work`] 返回 false；在飞 future
    /// 未就绪时调用会立即返回，就绪时则继续处理结果并可能启动下一项。
    pub fn tick(&mut self) {
        self.poll_paste_timeout(Instant::now());
        self.pump_autocomplete();
    }

    /// 是否还有待推进的补全工作（防抖中/在飞/排队中/待补判的 force 请求）。
    ///
    /// 宿主事件循环可据此决定是否调用 [`Editor::tick`] 继续轮询（TS 的 Promise 与
    /// setTimeout 由 JS 事件循环自动推进，Rust 由宿主驱动）。注意它**不**表示菜单是否
    /// 可见——`is_showing_autocomplete` 才是 UI 状态。
    pub fn has_pending_autocomplete_work(&self) -> bool {
        self.autocomplete_pending_debounce.is_some()
            || self.autocomplete_in_flight.is_some()
            || self.autocomplete_queued.is_some()
            || self.autocomplete_deferred_force.is_some()
    }

    /// 未到期的防抖截止时间（绝对毫秒）；宿主据此安排下一次唤醒。没有待触发的防抖时返回
    /// `None`（排队/在飞请求只能靠 [`Editor::tick`] 轮询，没有可计算的唤醒时刻）。
    pub fn autocomplete_deadline_ms(&self) -> Option<f64> {
        self.autocomplete_pending_debounce
            .map(|pending| pending.deadline_ms)
    }

    /// `getAutocompleteDebounceMs(options)`。
    ///
    /// `explicit_tab` 或 `force` 恒为 0（立即排队）；否则仅当光标前文本命中 debounce 正则
    /// 时返回 20ms，其余触发路径也为 0。
    fn get_autocomplete_debounce_ms(&self, options: RequestOptions) -> u64 {
        if options.explicit_tab || options.force {
            return 0;
        }

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();
        let text_before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
        if self.matches_debounce_pattern(&text_before_cursor) {
            ATTACHMENT_AUTOCOMPLETE_DEBOUNCE_MS
        } else {
            0
        }
    }

    /// `runAutocompleteRequest` 的结果处理。
    ///
    /// 顺序即语义：
    /// 1. 清掉 controller（请求已结束）；
    /// 2. 若存在被推迟的 force 请求，用请求时的快照补做谓词判定——true 则丢弃本次结果并
    ///    重新排队，false 则继续处理本次结果；
    /// 3. 快照校验（取消信号/request id/文本/光标），不匹配直接丢弃；
    /// 4. 无建议或空列表 → 关闭菜单并请求重绘；
    /// 5. `force && explicit_tab` 且只有一个候选 → 直接应用，不显示菜单；
    /// 6. 其余情况创建列表并显示。
    fn handle_autocomplete_result(
        &mut self,
        inflight: InFlightRequest,
        suggestions: Option<AutocompleteSuggestions>,
    ) {
        // 1. 结果已落地：当前 controller 引用失效。
        self.autocomplete_controller = None;

        // 2. 补做被推迟的 force 谓词判定（provider 已被 guard 放回槽位）。
        if let Some(deferred) = self.autocomplete_deferred_force.take() {
            let should_trigger = self.provider_should_trigger_file_completion_at(
                &deferred.lines,
                deferred.cursor_line,
                deferred.cursor_col,
            );
            if should_trigger {
                // TS：谓词为 true → 请求时 cancelAutocompleteRequest()（abort + token++），
                // 在飞请求的结果因 abort 被丢弃，随后 ++token 并排队新请求。
                self.cancel_autocomplete_request();
                self.autocomplete_start_token += 1;
                let start_token = self.autocomplete_start_token;
                self.autocomplete_queued = Some(QueuedRequest {
                    start_token,
                    options: deferred.options,
                });
                return;
            }
            // 谓词为 false：在飞请求不受影响，继续按常规处理其结果。
        }

        // 3. 快照校验：请求期间文本/光标变过或请求已被取消，结果作废。
        if !self.is_autocomplete_request_current(&inflight) {
            return;
        }

        // 4. 没有候选：关菜单并重绘（用户可能正看着旧列表）。
        let Some(suggestions) = suggestions else {
            self.cancel_autocomplete();
            self.tui.request_render();
            return;
        };
        if suggestions.items.is_empty() {
            self.cancel_autocomplete();
            self.tui.request_render();
            return;
        }

        // 5. Tab 强制文件补全且只有唯一候选：直接替换，不弹菜单（TS 的快捷路径）。
        if inflight.force && inflight.explicit_tab && suggestions.items.len() == 1 {
            let item = suggestions.items[0].clone();
            self.push_undo_snapshot();
            self.last_action = None;
            if self.apply_completion(&item, &suggestions.prefix) {
                self.emit_change();
            }
            self.tui.request_render();
            return;
        }

        let state = if inflight.force {
            AutocompleteState::Force
        } else {
            AutocompleteState::Regular
        };
        self.apply_autocomplete_suggestions(suggestions, state);
        self.tui.request_render();
    }

    /// `isAutocompleteRequestCurrent(...)`。
    ///
    /// 同时校验四项，任一不满足都视为过期：取消信号未触发、`request_id` 仍是当前请求、
    /// 文本与发起时完全一致、光标行列与发起时一致。
    fn is_autocomplete_request_current(&self, inflight: &InFlightRequest) -> bool {
        !inflight.controller.is_cancelled()
            && inflight.request_id == self.autocomplete_request_id
            && self.get_text() == inflight.snapshot_text
            && self.state.cursor_line == inflight.snapshot_line
            && self.state.cursor_col == inflight.snapshot_col
    }

    /// `cancelAutocompleteRequest()`。
    ///
    /// TS 只 abort 信号、递增 token、清防抖定时器；在飞 promise 不会被丢弃，它自己 settle
    /// 后因 abort/快照校验被丢弃。Rust 保持同一语义：future 留在 `autocomplete_in_flight`
    /// 里继续由 pump 轮询，新请求排在它之后（[`QueuedRequest`]）。需要同步取回 provider 的
    /// 路径（应用候选、谓词判定）走 [`Editor::reclaim_provider`]。
    fn cancel_autocomplete_request(&mut self) {
        self.autocomplete_start_token += 1;
        self.autocomplete_pending_debounce = None;
        self.autocomplete_queued = None;
        self.autocomplete_deferred_force = None;
        // TS 的 `clearTimeout(this.autocompleteDebounceTimer)`。
        self.timer.cancel();
        if let Some(controller) = self.autocomplete_controller.take() {
            controller.cancel();
        }
    }

    /// `cancelAutocomplete()`。
    ///
    /// 取消请求（含防抖/排队/推迟项、abort 在飞请求）并清空菜单 UI；不修改文本。
    pub(super) fn cancel_autocomplete(&mut self) {
        self.cancel_autocomplete_request();
        self.clear_autocomplete_ui();
    }

    /// `updateAutocomplete()`。
    ///
    /// 菜单未显示或 provider 不可用时 no-op；离开触发词时立即关闭普通菜单。
    /// 其余情况用当前文本重新 `requestAutocomplete`，
    /// `force` 沿用当前菜单状态（`Force` 菜单在继续输入时仍走强制文件补全语义）。
    pub(super) fn update_autocomplete(&mut self) {
        let Some(state) = self.autocomplete_state else {
            return;
        };
        if !self.provider_available() {
            return;
        }
        if state == AutocompleteState::Regular && !self.has_autocomplete_context() {
            self.cancel_autocomplete();
            return;
        }
        self.request_autocomplete(RequestOptions {
            force: state == AutocompleteState::Force,
            explicit_tab: false,
        });
    }
}
