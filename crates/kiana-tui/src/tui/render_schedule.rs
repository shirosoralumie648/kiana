//! Render requests and frame pacing for the shared TUI base.

use super::TuiBase;

/// 定时器抽象（`docs/wiki/reference/spec/tui-core.md` §8.2 第 5 条）：生产实现可用 tokio，测试用可手动触发的替身。
pub trait Timer {
    /// 在 `delay_ms` 毫秒后调用一次 `callback`。
    fn set(&mut self, delay_ms: u64, callback: Box<dyn FnOnce()>);
    /// 取消未触发的回调。
    fn cancel(&mut self);
}

/// 默认定时器：不调度（由宿主事件循环按 [`RenderDecision`] 驱动）。
#[derive(Debug, Default)]
pub struct NoopTimer;

impl Timer for NoopTimer {
    fn set(&mut self, _delay_ms: u64, _callback: Box<dyn FnOnce()>) {}
    fn cancel(&mut self) {}
}

/// 渲染调度决策（[`TuiBase::render_decision`]）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RenderDecision {
    /// 不需要渲染。
    Idle,
    /// 立刻渲染。
    Now,
    /// 等待 `remaining_ms` 毫秒后重新轮询终端和渲染器。
    Wait(f64),
}

/// 默认时钟：相对进程启动的单调毫秒（`performance.now()` 的等价物，`docs/wiki/reference/spec/tui-core.md` §8.2）。
pub fn monotonic_clock() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    start.elapsed().as_secs_f64() * 1000.0
}

/// `MIN_RENDER_INTERVAL_MS`（TuiBase 的渲染节流窗口）。
pub const MIN_RENDER_INTERVAL_MS: f64 = 16.0;

impl TuiBase {
    /// 注入时钟（`performance.now()` 的等价物）。
    pub fn set_clock(&mut self, clock: Box<dyn Fn() -> f64>) {
        self.clock = clock;
    }

    /// 注入定时器。
    pub fn set_timer(&mut self, timer: Box<dyn Timer>) {
        self.timer = timer;
    }

    /// `renderNow(force = false)` 的前半段：重置状态并记录渲染时刻。
    pub fn begin_render_now(&mut self, force: bool) {
        if force {
            self.reset_render_state();
        }
        self.render_requested.set(false);
        self.cancel_render_timer();
        self.last_render_at = (self.clock)();
        self.tick_motion();
    }

    /// `resetRenderState()`（默认空；具体渲染器覆盖）。
    pub fn reset_render_state(&mut self) {}

    /// `requestRender(force = false)`。
    pub fn request_render(&mut self, force: bool) {
        if force {
            self.reset_render_state();
            self.request_immediate_render();
            return;
        }
        if self.render_requested.get() {
            return;
        }
        self.render_requested.set(true);
    }

    /// overlay 栈发生变化（handle 内部触发）后，外部是否需要重绘。
    pub fn take_redraw_request(&mut self) -> bool {
        let requested = self.render_requested.get();
        if requested {
            self.redraw_requested = self.redraw_requested.wrapping_add(1);
        }
        requested
    }

    pub(super) fn request_immediate_render(&mut self) {
        self.cancel_render_timer();
        self.render_requested.set(true);
        self.immediate_render_scheduled = true;
    }

    pub(super) fn cancel_render_timer(&mut self) {
        self.timer.cancel();
    }

    /// 宿主渲染循环：是否需要（以及何时）渲染。
    ///
    /// TS 的 `scheduleRender`（`tui.ts:1053-1075`）用 `performance.now()`：`lastRenderAt`
    /// 初值 0，所以**第一次**调度必然 `delay = max(0, 16 - now) = 0`，下一拍就渲染；此后每次
    /// 渲染都会把 `lastRenderAt` 推到当前时刻，节流窗口才真正生效。默认时钟
    /// （[`monotonic_clock`]）与之一致：返回值随真实时间前进，因此本方法不会永远返回 `Wait`。
    ///
    /// 当普通重绘标志空闲时，也会查询挂载的 [`crate::motion::MotionScheduler`]：有活跃可见动效时
    /// 返回对应 `Wait` / `Now`，完全空闲或隐藏时返回 `Idle`（零虚假唤醒）。
    pub fn render_decision(&mut self) -> RenderDecision {
        let decision = self.frame_decision();
        let decision = if matches!(decision, RenderDecision::Idle) {
            self.motion_render_decision()
        } else {
            decision
        };
        self.with_paste_wakeup(decision)
    }

    pub(crate) fn motion_clock_now_ms(&self) -> f64 {
        self.motion_scheduler.clock().now_ms()
    }

    pub(crate) fn tick_motion(&self) -> bool {
        self.motion_scheduler.tick()
    }

    pub(crate) fn record_motion_frame_flush(&self, elapsed_ms: f64) {
        self.motion_scheduler.record_frame_flush(elapsed_ms);
    }

    pub(crate) fn motion_render_decision(&self) -> RenderDecision {
        if self.stopped.get() {
            return RenderDecision::Idle;
        }
        let Some(deadline_ms) = self.motion_scheduler.next_deadline_ms() else {
            return RenderDecision::Idle;
        };
        let now_ms = self.motion_scheduler.clock().now_ms();
        let remaining_ms = deadline_ms - now_ms;
        if !remaining_ms.is_finite() {
            return RenderDecision::Idle;
        }
        if remaining_ms <= 0.0 {
            RenderDecision::Now
        } else {
            RenderDecision::Wait(remaining_ms)
        }
    }

    pub(crate) fn merge_render_decisions(a: RenderDecision, b: RenderDecision) -> RenderDecision {
        match (a, b) {
            (RenderDecision::Now, _) | (_, RenderDecision::Now) => RenderDecision::Now,
            (RenderDecision::Wait(ms_a), RenderDecision::Wait(ms_b)) => {
                RenderDecision::Wait(ms_a.min(ms_b))
            }
            (RenderDecision::Wait(ms), RenderDecision::Idle)
            | (RenderDecision::Idle, RenderDecision::Wait(ms)) => RenderDecision::Wait(ms),
            (RenderDecision::Idle, RenderDecision::Idle) => RenderDecision::Idle,
        }
    }

    pub(crate) fn with_paste_wakeup(&self, decision: RenderDecision) -> RenderDecision {
        if self.stopped.get() || decision == RenderDecision::Now {
            return decision;
        }
        match (self.paste_wakeup.delay_ms(), decision) {
            (Some(paste), RenderDecision::Wait(frame)) => RenderDecision::Wait(paste.min(frame)),
            (Some(paste), RenderDecision::Idle) => RenderDecision::Wait(paste),
            _ => decision,
        }
    }

    pub(crate) fn frame_decision(&mut self) -> RenderDecision {
        if self.stopped.get() || !self.render_requested.get() {
            return RenderDecision::Idle;
        }
        if self.immediate_render_scheduled {
            self.immediate_render_scheduled = false;
            return RenderDecision::Now;
        }
        let elapsed = (self.clock)() - self.last_render_at;
        let delay = (MIN_RENDER_INTERVAL_MS - elapsed).max(0.0);
        if delay > 0.0 {
            RenderDecision::Wait(delay)
        } else {
            RenderDecision::Now
        }
    }

    /// 宿主决定渲染后调用：消费渲染请求并记录渲染时刻（TS `renderNow` 的头部，
    /// `tui.ts:1024-1030`），返回是否真的需要渲染。
    pub fn take_render_decision_now(&mut self) -> bool {
        if !matches!(self.render_decision(), RenderDecision::Now) {
            return false;
        }
        self.render_requested.set(false);
        self.last_render_at = (self.clock)();
        self.tick_motion();
        true
    }
}
