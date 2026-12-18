//! Scheduler construction and live changes to the effective motion budget.

use super::*;

impl MotionScheduler {
    /// Construct a scheduler with explicit clock, user intensity preference, and transport.
    pub fn new(
        clock: Rc<dyn MotionClock>,
        intensity: MotionIntensity,
        transport: TransportEnvironment,
    ) -> Self {
        let term_dumb = matches!(transport, TransportEnvironment::DumbOrNoColor);
        let env = MotionEnvironment {
            transport,
            reduce_motion: false,
            term_dumb,
            no_color: term_dumb,
            ascii_only: term_dumb,
            allow_mux: false,
            env_override: None,
        };
        Self::from_environment(clock, intensity, env)
    }

    /// Construct a scheduler from a full [`MotionEnvironment`] snapshot.
    pub fn from_environment(
        clock: Rc<dyn MotionClock>,
        user_intensity: MotionIntensity,
        env: MotionEnvironment,
    ) -> Self {
        let explicit_override = env.env_override;
        Self {
            inner: Rc::new(RefCell::new(MotionSchedulerInner {
                clock,
                user_intensity,
                explicit_override,
                env,
                visible: true,
                entries: IndexMap::new(),
                next_id: 1,
                backpressure: BackpressureState::default(),
                dirty_regions: Vec::new(),
                dropped_frames: 0,
            })),
        }
    }

    /// Construct a scheduler detecting transport, accessibility, and `KIANA_MOTION` from the
    /// current process environment.
    pub fn from_env(clock: Rc<dyn MotionClock>, user_intensity: MotionIntensity) -> Self {
        Self::from_environment(clock, user_intensity, MotionEnvironment::detect())
    }

    /// Construct a production scheduler backed by [`SystemMotionClock`] and environment detection.
    pub fn with_real_clock(user_intensity: MotionIntensity) -> Self {
        Self::from_env(Rc::new(SystemMotionClock::new()), user_intensity)
    }

    /// Clone of the shared [`MotionClock`] driving this scheduler.
    pub fn clock(&self) -> Rc<dyn MotionClock> {
        Rc::clone(&self.inner.borrow().clock)
    }

    /// Current resolved [`MotionBudget`] (intensity, FPS ceiling, color/gradient permissions).
    pub fn budget(&self) -> MotionBudget {
        self.inner.borrow().budget()
    }

    /// Active [`TransportEnvironment`] governing auto-degradation ceilings.
    pub fn transport(&self) -> TransportEnvironment {
        self.inner.borrow().env.transport
    }

    /// Effective intensity after applying accessibility, explicit override, and transport ceilings.
    pub fn effective_intensity(&self) -> MotionIntensity {
        self.inner.borrow().effective_intensity()
    }

    /// Update user intensity preference at runtime; immediately adjusts active timers.
    ///
    /// Clears any prior explicit override so live switching always takes effect.
    pub fn set_user_intensity(&self, intensity: MotionIntensity) {
        let mut inner = self.inner.borrow_mut();
        let previous = inner.effective_intensity();
        inner.explicit_override = None;
        inner.env.env_override = None;
        inner.user_intensity = intensity;
        inner.on_intensity_changed(previous);
    }

    /// Live-switch the user motion intensity preference without restarting active animations.
    ///
    /// Equivalent to [`MotionScheduler::set_user_intensity`].
    pub fn set_intensity(&self, intensity: MotionIntensity) {
        self.set_user_intensity(intensity);
    }

    /// Apply or clear an explicit user intensity override that beats SSH/tmux/256-color
    /// auto-degradation (still respecting accessibility `reduce_motion` and `TERM=dumb`).
    pub fn set_explicit_override(&self, override_intensity: Option<MotionIntensity>) {
        let mut inner = self.inner.borrow_mut();
        let previous = inner.effective_intensity();
        inner.explicit_override = override_intensity;
        inner.on_intensity_changed(previous);
    }

    /// Toggle accessibility `reduce_motion` at runtime (forces `Static` when enabled).
    pub fn set_reduce_motion(&self, reduce_motion: bool) {
        let mut inner = self.inner.borrow_mut();
        let previous = inner.effective_intensity();
        inner.env.reduce_motion = reduce_motion;
        inner.on_intensity_changed(previous);
    }

    /// Update the active [`TransportEnvironment`] at runtime (e.g. reconnect / capability update).
    pub fn set_transport(&self, transport: TransportEnvironment) {
        let mut inner = self.inner.borrow_mut();
        let previous = inner.effective_intensity();
        inner.env.transport = transport;
        inner.env.term_dumb = matches!(transport, TransportEnvironment::DumbOrNoColor);
        inner.on_intensity_changed(previous);
    }
}
