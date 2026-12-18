//! Monotonic clock abstractions (`MotionClock`, `SystemMotionClock` / `RealClock`, `FakeClock`).
//!
//! Every timestamp inside the Kiana Radiance motion engine flows through [`MotionClock`] so
//! production builds run on a monotonic `Instant`-anchored clock while unit and `insta` snapshot
//! tests inject [`FakeClock`] for zero-flake deterministic advancement.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Value convertible into non-negative millisecond deltas for [`FakeClock::advance`].
///
/// Implemented for [`Duration`], [`f64`], and [`u64`] so callers can pass either
/// `clock.advance(Duration::from_millis(50))` or `clock.advance(50.0)` unambiguously.
pub trait IntoMillis {
    fn into_millis(self) -> f64;
}

impl IntoMillis for Duration {
    fn into_millis(self) -> f64 {
        self.as_secs_f64() * 1000.0
    }
}

impl IntoMillis for f64 {
    fn into_millis(self) -> f64 {
        self
    }
}

impl IntoMillis for u64 {
    fn into_millis(self) -> f64 {
        self as f64
    }
}

/// Monotonic millisecond clock abstraction shared by `MotionScheduler`, `Loader`,
/// `CountdownTimer`, and `AltScreenFlashContainer`.
pub trait MotionClock: 'static {
    /// Current monotonic timestamp in milliseconds.
    fn now_ms(&self) -> f64;

    /// Current monotonic timestamp as a [`Duration`].
    fn now_duration(&self) -> Duration {
        let ms = self.now_ms();
        if ms.is_finite() && ms > 0.0 {
            Duration::from_secs_f64(ms / 1000.0)
        } else {
            Duration::ZERO
        }
    }
}

/// Production monotonic clock backed by a process-anchored [`std::time::Instant`].
#[derive(Debug, Clone)]
pub struct SystemMotionClock {
    origin: Instant,
}

/// Alias for [`SystemMotionClock`].
pub type RealClock = SystemMotionClock;

impl SystemMotionClock {
    /// Create a new production clock anchored at `Instant::now()`.
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }

    /// Create a clock anchored at an explicit `Instant`.
    pub fn with_origin(origin: Instant) -> Self {
        Self { origin }
    }

    /// Return the anchor `Instant`.
    pub fn origin(&self) -> Instant {
        self.origin
    }
}

impl Default for SystemMotionClock {
    fn default() -> Self {
        Self::new()
    }
}

impl MotionClock for SystemMotionClock {
    fn now_ms(&self) -> f64 {
        self.origin.elapsed().as_secs_f64() * 1000.0
    }
}

/// Deterministic test clock for unit and `insta` visual snapshot tests.
///
/// Cloning a `FakeClock` shares the same underlying `Rc<Cell<f64>>` time cell, so a test can
/// pass `Rc::new(clock.clone())` into [`crate::motion::MotionScheduler`] while continuing to call
/// [`FakeClock::advance`] on its own handle.
#[derive(Debug, Clone, Default)]
pub struct FakeClock {
    now_ms: Rc<Cell<f64>>,
}

impl FakeClock {
    /// Create a deterministic clock starting at `initial_ms`.
    ///
    /// # Panics
    /// Panics if `initial_ms` is negative or non-finite.
    pub fn new(initial_ms: f64) -> Self {
        assert!(
            initial_ms.is_finite() && initial_ms >= 0.0,
            "FakeClock initial_ms must be finite and non-negative, got {initial_ms}"
        );
        Self {
            now_ms: Rc::new(Cell::new(initial_ms)),
        }
    }

    /// Create a deterministic clock starting at `0.0` ms.
    pub fn at_zero() -> Self {
        Self::new(0.0)
    }

    /// Advance the clock forward by `delta` (`Duration`, `f64` ms, or `u64` ms).
    ///
    /// # Panics
    /// Panics if `delta` is negative or non-finite (clocks must be monotonic).
    pub fn advance(&self, delta: impl IntoMillis) {
        self.advance_ms(delta.into_millis());
    }

    /// Advance the clock forward by `delta_ms` milliseconds.
    ///
    /// # Panics
    /// Panics if `delta_ms` is negative or non-finite.
    pub fn advance_ms(&self, delta_ms: f64) {
        assert!(
            delta_ms.is_finite() && delta_ms >= 0.0,
            "FakeClock advance delta must be finite and non-negative, got {delta_ms}"
        );
        let next = self.now_ms.get() + delta_ms;
        assert!(
            next.is_finite(),
            "FakeClock overflowed finite millisecond range"
        );
        self.now_ms.set(next);
    }

    /// Advance the clock forward by a [`Duration`].
    pub fn advance_duration(&self, delta: Duration) {
        self.advance_ms(delta.as_secs_f64() * 1000.0);
    }

    /// Set the clock to an explicit timestamp in milliseconds.
    ///
    /// # Panics
    /// Panics if `now_ms` is negative or non-finite.
    pub fn set(&self, now_ms: f64) {
        assert!(
            now_ms.is_finite() && now_ms >= 0.0,
            "FakeClock timestamp must be finite and non-negative, got {now_ms}"
        );
        self.now_ms.set(now_ms);
    }

    /// Wrap a shared handle to this clock as `Rc<dyn MotionClock>`.
    pub fn as_motion_clock(&self) -> Rc<dyn MotionClock> {
        Rc::new(self.clone())
    }
}

impl MotionClock for FakeClock {
    fn now_ms(&self) -> f64 {
        self.now_ms.get()
    }
}
