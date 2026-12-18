//! Loader construction, animation controls and scheduler registration.

use super::*;

impl Loader {
    /// `constructor(ui, spinnerColorFn, messageColorFn, message = "Loading...", indicator?)`。
    ///
    /// `set_indicator` 配置帧表与间隔并请求重绘。默认消息可显式传入 [`DEFAULT_MESSAGE`]。
    pub fn new(
        request_render: Option<RequestRenderCallback>,
        spinner_color_fn: StyleFn,
        message_color_fn: StyleFn,
        message: &str,
        indicator: Option<LoaderIndicatorOptions>,
    ) -> Self {
        Self::with_default_frames(
            request_render,
            spinner_color_fn,
            message_color_fn,
            message,
            indicator,
            &DEFAULT_FRAMES,
        )
    }

    /// Use a component-specific animation when no custom frames were supplied.
    /// Clearing an extension's override restores this sequence.
    pub fn with_default_frames(
        request_render: Option<RequestRenderCallback>,
        spinner_color_fn: StyleFn,
        message_color_fn: StyleFn,
        message: &str,
        indicator: Option<LoaderIndicatorOptions>,
        default_frames: &'static [&'static str],
    ) -> Self {
        let capabilities = crate::AccessibilityCapabilities::detect();
        let motion_env = MotionEnvironment::detect();
        let motion_intensity = if capabilities.reduce_motion || motion_env.term_dumb {
            MotionIntensity::Static
        } else if let Some(explicit) = motion_env.env_override {
            explicit
        } else {
            MotionIntensity::Dynamic
        };
        let effective_default_frames =
            if capabilities.ascii_only && default_frames.iter().any(|frame| !frame.is_ascii()) {
                if default_frames.len() <= 1 {
                    &ASCII_STATIC_FRAMES[..]
                } else {
                    &ASCII_FRAMES[..]
                }
            } else {
                default_frames
            };
        let mut loader = Loader {
            text: Text::with_padding("", 1, 0),
            default_frames: effective_default_frames,
            frames: Vec::new(),
            interval_ms: DEFAULT_INTERVAL_MS,
            current_frame: 0,
            started_at: None,
            clock_started_at_ms: None,
            running: false,
            request_render,
            timer: None,
            motion_scheduler: None,
            motion_handle: None,
            motion_clock: None,
            motion_intensity,
            render_indicator_verbatim: false,
            reduce_motion: capabilities.reduce_motion,
            ascii_only: capabilities.ascii_only,
            spinner_color_fn,
            message_color_fn,
            message: message.to_string(),
        };
        loader.set_indicator(indicator);
        loader
    }

    /// 安装/替换重绘回调。
    ///
    /// 若已安装 `AnimationClock`，会同步替换其中的副本，否则定时器到期仍会调用旧回调。
    pub fn set_request_render(&mut self, request_render: Option<RequestRenderCallback>) {
        self.request_render = request_render.clone();
        if let Some(timer) = &self.timer {
            *timer.request_render.borrow_mut() = request_render;
        }
    }

    /// 安装动画节拍器（宿主事件循环的定时器，见模块文档第 1 条）。
    ///
    /// TS 的 `setInterval` 由构造期的 `TUI` 提供；Rust 侧改为显式注入
    /// [`Timer`]（与 `TuiBase::set_timer` 同一抽象）。测试用可手动触发的替身，
    /// 生产用 tokio 定时器。安装时若动画正在运行则立即开始排程。
    ///
    /// 重复调用会替换旧节拍器：旧 `AnimationClock` 被丢弃后，它已排程的回调因只持有
    /// `Weak` 而不会请求重绘；但旧 [`Timer`] 不会被显式 `cancel`（随 `AnimationClock` 一起
    /// 被丢弃），其未触发的回调是否清理取决于 `Timer` 实现。
    pub fn set_timer(&mut self, timer: Box<dyn Timer>) {
        let clock = Rc::new(AnimationClock::new(
            timer,
            timer_interval_ms(self.interval_ms),
            self.request_render.clone(),
        ));
        self.timer = Some(Rc::clone(&clock));
        if self.started_at.is_some() && self.frames.len() > 1 && !self.is_static_motion() {
            clock.start();
        }
    }

    /// Return the effective [`MotionIntensity`] governing this loader.
    pub fn motion_intensity(&self) -> MotionIntensity {
        if self.reduce_motion {
            return MotionIntensity::Static;
        }
        match &self.motion_scheduler {
            Some(scheduler) => self.motion_intensity.min(scheduler.effective_intensity()),
            None => self.motion_intensity,
        }
    }

    /// Live-switch the loader's [`MotionIntensity`] (`Static` disables animated cycling cleanly).
    pub fn set_motion_intensity(&mut self, intensity: MotionIntensity) {
        self.motion_intensity = intensity;
        if self.is_static_motion() {
            self.pause_timers_keeping_running_flag();
            self.update_display();
        } else if self.running && self.started_at.is_none() && self.frames.len() > 1 {
            self.restart_animation();
            self.update_display();
        } else {
            self.update_display();
        }
    }

    /// Attach this loader to a shared [`MotionScheduler`] and synchronize with its [`MotionClock`].
    ///
    /// While running in a non-static intensity, registers a [`AnimationKind::RadiantPulse`] handle
    /// in [`MotionRegion::Loader`] that cancels automatically on [`Loader::stop`] or `Drop`.
    pub fn attach_motion_scheduler(&mut self, scheduler: MotionScheduler) {
        self.motion_handle = None;
        self.motion_clock = Some(scheduler.clock());
        self.motion_scheduler = Some(scheduler);
        if self.running {
            self.restart_animation();
        }
        self.sync_display();
    }

    /// Detach any attached [`MotionScheduler`] and cancel its animation registration.
    pub fn detach_motion_scheduler(&mut self) {
        self.motion_handle = None;
        self.motion_scheduler = None;
        self.motion_clock = None;
        self.clock_started_at_ms = None;
    }

    /// Inject a deterministic [`MotionClock`] (such as [`crate::motion::FakeClock`]) for
    /// standalone testing without wall-clock `Instant::now()` jitter.
    pub fn set_clock(&mut self, clock: Rc<dyn MotionClock>) {
        self.clock_started_at_ms = self.started_at.map(|_| clock.now_ms());
        self.motion_clock = Some(clock);
    }

    /// Returns `true` if this loader currently holds an active [`MotionScheduler`] registration.
    pub fn has_active_motion_handle(&self) -> bool {
        self.motion_handle
            .as_ref()
            .is_some_and(AnimationHandle::is_active)
    }

    /// Check against the attached [`MotionClock`] / [`MotionScheduler`] whether the rendered frame
    /// has advanced since the last render.
    pub fn tick_motion(&mut self) -> bool {
        self.display_text() != self.text.text()
    }

    pub(super) fn is_static_motion(&self) -> bool {
        !self.motion_intensity().is_animated()
    }

    pub(super) fn pause_timers_keeping_running_flag(&mut self) {
        self.current_frame = self.current_frame_value();
        self.started_at = None;
        self.clock_started_at_ms = None;
        self.motion_handle = None;
        if let Some(timer) = &self.timer {
            timer.stop();
        }
    }
    /// `setIndicator(indicator)`。
    ///
    /// 规则（当前稳定契约，改动需同步测试）：
    /// - `None`：使用组件的默认帧，帧经 `spinner_color_fn` 着色；
    /// - `Some(...)`：`render_indicator_verbatim = true`，帧**原样**输出（不着色）；
    ///   `frames` 缺省时仍用组件的默认帧，`Some(vec![])` 则隐藏指示器；
    /// - `interval_ms` 只有在 `> 0` 时采用；0、负数与 `NaN` 回退到 [`DEFAULT_INTERVAL_MS`]。
    ///
    /// 结尾会重置帧相位并 `start()`；若已提供 `request_render`，`start()` 会经由
    /// `update_display()` 请求一次重绘，未提供时不会请求任何重绘。
    pub fn set_indicator(&mut self, indicator: Option<LoaderIndicatorOptions>) {
        // TS 的 `setIndicator` 先 `currentFrame = 0` 再 `start()`（`start()` 里的 `stop()`
        // 只清 interval，不动 `currentFrame`）。惰性实现必须在这里丢掉上一段动画的基准时刻，
        // 否则 `start()` 里的 `updateDisplay()` 会用旧相位覆盖刚重置的 0。
        self.started_at = None;
        self.clock_started_at_ms = None;
        self.motion_handle = None;
        self.render_indicator_verbatim = indicator.is_some();
        let frames = indicator
            .as_ref()
            .and_then(|options| options.frames.clone());
        self.frames = match frames {
            Some(frames) => frames,
            None => self
                .default_frames
                .iter()
                .map(|frame| (*frame).to_string())
                .collect(),
        };
        let interval = indicator
            .as_ref()
            .and_then(|options| options.interval_ms)
            .filter(|interval| *interval > 0.0);
        self.interval_ms = interval.unwrap_or(DEFAULT_INTERVAL_MS);
        self.current_frame = 0;
        if let Some(timer) = &self.timer {
            timer.interval_ms.set(timer_interval_ms(self.interval_ms));
        }
        self.start();
    }

    pub(super) fn restart_animation(&mut self) {
        self.pause_timers_keeping_running_flag();
        if self.reduce_motion || !self.motion_intensity.is_animated() || self.frames.len() <= 1 {
            return;
        }
        if let Some(scheduler) = &self.motion_scheduler {
            let period_ms = ((self.interval_ms * self.frames.len() as f64).round() as u64).max(1);
            let spec = AnimationSpec {
                kind: AnimationKind::RadiantPulse,
                repeat: AnimationRepeat::WhileAlive { period_ms },
                min_intensity: MotionIntensity::Minimal,
                preferred_interval_ms: Some(timer_interval_ms(self.interval_ms)),
            };
            self.motion_handle = Some(scheduler.start_in_region(spec, MotionRegion::Loader));
            if let Some(clock) = &self.motion_clock {
                self.clock_started_at_ms = Some(clock.now_ms());
            }
        }
        if self.is_static_motion() {
            return;
        }
        self.started_at = Some(Instant::now());
        if self.clock_started_at_ms.is_none()
            && let Some(clock) = &self.motion_clock
        {
            self.clock_started_at_ms = Some(clock.now_ms());
        }
        if let Some(timer) = &self.timer {
            timer.start();
        }
    }
}
