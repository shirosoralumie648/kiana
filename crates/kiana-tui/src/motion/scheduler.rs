//! Single-threaded unified [`MotionScheduler`] with RAII [`AnimationHandle`], dirty region
//! coalescing, visibility pause, and backpressure frame dropping.
//!
//! All state lives in `Rc<RefCell<...>>` on the UI thread (`!Send`, matching `kiana-tui`'s
//! `LocalSet` architecture). When zero visible/eligible animations are active,
//! [`MotionScheduler::next_deadline_ms`] and [`MotionScheduler::next_deadline`] return `None`,
//! guaranteeing **0 idle wakeups/sec**.

#[path = "scheduler/environment.rs"]
mod environment;
#[path = "scheduler/frames.rs"]
mod frames;
#[path = "scheduler/registration.rs"]
mod registration;

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use indexmap::IndexMap;

use crate::motion::clock::{MotionClock, SystemMotionClock};
use crate::motion::degrade::{
    MotionBudget, MotionEnvironment, MotionIntensity, TransportEnvironment,
};
use crate::motion::presets::{AnimationKind, AnimationRepeat, AnimationSpec};

/// Unique monotonic identifier assigned to each registered animation.
pub type AnimationId = u64;

/// Maximum age (in ms) before a paused `Once` animation settles immediately on visibility resume
/// (SPEC §2.4).
const PAUSED_ONCE_SETTLE_AGE_MS: f64 = 2000.0;

/// EWMA write-latency threshold above which consecutive slow frames trigger cadence backoff.
const BACKPRESSURE_SLOW_THRESHOLD_MS: f64 = 12.0;

/// Write-latency threshold below which 3 consecutive fast frames clear cadence backoff.
const BACKPRESSURE_FAST_THRESHOLD_MS: f64 = 8.0;

/// Minimum frame rate floor under backpressure backoff (4 FPS = 250ms).
const BACKPRESSURE_MAX_BACKOFF_INTERVAL_MS: f64 = 250.0;

/// Rectangular terminal cell dirty area (0-based coordinates).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DirtyArea {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl DirtyArea {
    /// Construct a new rectangular cell dirty area.
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Returns `true` if either dimension is zero.
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Compute the minimal bounding box covering both areas.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let min_x = self.x.min(other.x);
        let min_y = self.y.min(other.y);
        let max_x = self
            .x
            .saturating_add(self.width)
            .max(other.x.saturating_add(other.width));
        let max_y = self
            .y
            .saturating_add(self.height)
            .max(other.y.saturating_add(other.height));
        Self {
            x: min_x,
            y: min_y,
            width: max_x.saturating_sub(min_x),
            height: max_y.saturating_sub(min_y),
        }
    }
}

/// Logical surface or cell rectangle dirtied by an animation tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionRegion {
    /// Compact Pulse Bar strip (`RadiantPulse`, `AuroraProgress`).
    PulseBar,
    /// Inline execution cell or Fleet worker pill (`AgentFlow`).
    ExecCell,
    /// Entity card or L2 Changes row (`CodeSpark`).
    EntityRow,
    /// Context X-Ray bucket bar / border glow (`ContextBloom`).
    ContextXRay,
    /// Status badge / acceptance state indicator (`StateMorph`).
    StatusBadge,
    /// Inline loader spinner row.
    Loader,
    /// Alt-screen flash notification banner.
    FlashBanner,
    /// Explicit rectangular terminal cell bounding box.
    Rect(DirtyArea),
}

impl MotionRegion {
    /// Default logical region associated with a canonical [`AnimationKind`].
    pub const fn default_for(kind: AnimationKind) -> Self {
        match kind {
            AnimationKind::RadiantPulse => MotionRegion::PulseBar,
            AnimationKind::AuroraProgress => MotionRegion::PulseBar,
            AnimationKind::AgentFlow => MotionRegion::ExecCell,
            AnimationKind::CodeSpark => MotionRegion::EntityRow,
            AnimationKind::ContextBloom => MotionRegion::ContextXRay,
            AnimationKind::StateMorph => MotionRegion::StatusBadge,
        }
    }
}

/// Sampled animation state at render time (pure function of `clock.now_ms()`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSample {
    /// Normalized phase in `[0.0, 1.0]`. Always `0.0` in `Static` mode.
    pub progress: f32,
    /// Monotonic cycle index (`0` for `Once`).
    pub cycle: u64,
    /// `true` once a `Once` animation has reached completion (or handle is cancelled).
    pub completed: bool,
    /// Effective intensity currently governing this sample.
    pub effective_intensity: MotionIntensity,
}

#[derive(Debug, Clone, Copy, Default)]
struct BackpressureState {
    ewma_write_ms: f64,
    initialized: bool,
    consecutive_slow: u32,
    consecutive_fast: u32,
    backed_off: bool,
}

impl BackpressureState {
    fn record_flush(&mut self, write_ms: f64) {
        let clamped = if write_ms.is_finite() && write_ms > 0.0 {
            write_ms
        } else {
            0.0
        };
        if !self.initialized {
            self.ewma_write_ms = clamped;
            self.initialized = true;
        } else {
            self.ewma_write_ms = 0.75 * clamped + 0.25 * self.ewma_write_ms;
        }

        if self.ewma_write_ms > BACKPRESSURE_SLOW_THRESHOLD_MS {
            self.consecutive_slow = self.consecutive_slow.saturating_add(1);
            self.consecutive_fast = 0;
            if self.consecutive_slow >= 2 {
                self.backed_off = true;
            }
        } else if clamped < BACKPRESSURE_FAST_THRESHOLD_MS {
            self.consecutive_slow = 0;
            if self.backed_off {
                self.consecutive_fast = self.consecutive_fast.saturating_add(1);
                if self.consecutive_fast >= 3 {
                    self.backed_off = false;
                    self.consecutive_fast = 0;
                }
            }
        } else {
            self.consecutive_slow = 0;
            self.consecutive_fast = 0;
        }
    }

    fn force_backpressure(&mut self) {
        self.backed_off = true;
        self.consecutive_slow = self.consecutive_slow.max(2);
        self.consecutive_fast = 0;
    }

    fn clear(&mut self) {
        self.backed_off = false;
        self.consecutive_slow = 0;
        self.consecutive_fast = 0;
    }
}

struct AnimationEntry {
    id: AnimationId,
    spec: AnimationSpec,
    region: MotionRegion,
    started_at_ms: f64,
    /// Timestamp of the last frame emitted for this entry (`None` means due immediately).
    last_tick_ms: Option<f64>,
    /// Per-animation visibility flag (`false` pauses this animation without affecting siblings).
    visible: bool,
    /// Captured timestamp when this entry became effectively paused.
    paused_at_ms: Option<f64>,
}

impl AnimationEntry {
    fn effective_now(&self, now_ms: f64) -> f64 {
        self.paused_at_ms.unwrap_or(now_ms)
    }

    fn sample_at(&self, now_ms: f64, effective_intensity: MotionIntensity) -> MotionSample {
        let eval_now = self.effective_now(now_ms);
        let elapsed = (eval_now - self.started_at_ms).max(0.0);

        // Static mode or intensity below `min_intensity`: deterministic phase 0.0.
        if !effective_intensity.is_animated() || effective_intensity < self.spec.min_intensity {
            let completed = match self.spec.repeat {
                AnimationRepeat::Once { duration_ms } => elapsed >= duration_ms as f64,
                AnimationRepeat::WhileAlive { .. } => false,
            };
            return MotionSample {
                progress: 0.0,
                cycle: 0,
                completed,
                effective_intensity,
            };
        }

        match self.spec.repeat {
            AnimationRepeat::Once { duration_ms } => {
                let dur = duration_ms as f64;
                if dur <= 0.0 || elapsed >= dur {
                    MotionSample {
                        progress: 1.0,
                        cycle: 0,
                        completed: true,
                        effective_intensity,
                    }
                } else {
                    MotionSample {
                        progress: (elapsed / dur).clamp(0.0, 1.0) as f32,
                        cycle: 0,
                        completed: false,
                        effective_intensity,
                    }
                }
            }
            AnimationRepeat::WhileAlive { period_ms } => {
                let period = period_ms as f64;
                if period <= 0.0 {
                    MotionSample {
                        progress: 0.0,
                        cycle: 0,
                        completed: false,
                        effective_intensity,
                    }
                } else {
                    let cycles = (elapsed / period).floor();
                    let cycle = if cycles.is_finite() && cycles > 0.0 {
                        cycles as u64
                    } else {
                        0
                    };
                    let phase = ((elapsed % period) / period).clamp(0.0, 1.0) as f32;
                    MotionSample {
                        progress: phase,
                        cycle,
                        completed: false,
                        effective_intensity,
                    }
                }
            }
        }
    }

    fn expiry_ms(&self) -> Option<f64> {
        match self.spec.repeat {
            AnimationRepeat::Once { duration_ms } => Some(self.started_at_ms + duration_ms as f64),
            AnimationRepeat::WhileAlive { .. } => None,
        }
    }
}

pub(crate) struct MotionSchedulerInner {
    clock: Rc<dyn MotionClock>,
    user_intensity: MotionIntensity,
    explicit_override: Option<MotionIntensity>,
    env: MotionEnvironment,
    visible: bool,
    entries: IndexMap<AnimationId, AnimationEntry>,
    next_id: AnimationId,
    backpressure: BackpressureState,
    dirty_regions: Vec<MotionRegion>,
    dropped_frames: u64,
}

impl MotionSchedulerInner {
    fn budget(&self) -> MotionBudget {
        self.env
            .resolve_with_override(self.user_intensity, self.explicit_override)
    }

    fn effective_intensity(&self) -> MotionIntensity {
        self.budget().effective_intensity
    }

    fn mark_dirty(&mut self, region: MotionRegion) {
        if !self.dirty_regions.contains(&region) {
            self.dirty_regions.push(region);
        }
    }

    fn entry_interval_ms(&self, spec: &AnimationSpec, budget: &MotionBudget) -> Option<f64> {
        let base_min = budget.min_interval_ms?;
        if !budget.effective_intensity.is_animated()
            || budget.effective_intensity < spec.min_intensity
        {
            return None;
        }
        let base = spec
            .preferred_interval_ms
            .map(|pref| (pref.max(1) as f64).max(base_min))
            .unwrap_or(base_min);
        if self.backpressure.backed_off {
            let cap = BACKPRESSURE_MAX_BACKOFF_INTERVAL_MS.max(base);
            Some((base * 2.0).min(cap))
        } else {
            Some(base)
        }
    }

    fn entry_is_effectively_visible(&self, entry: &AnimationEntry) -> bool {
        self.visible && entry.visible
    }

    fn entry_deadline_ms(
        &self,
        entry: &AnimationEntry,
        now_ms: f64,
        budget: &MotionBudget,
    ) -> Option<f64> {
        if !self.entry_is_effectively_visible(entry) {
            return None;
        }
        let interval = self.entry_interval_ms(&entry.spec, budget)?;
        let next_frame = match entry.last_tick_ms {
            Some(last) => last + interval,
            None => now_ms,
        };
        let deadline = match entry.expiry_ms() {
            Some(expiry) => next_frame.min(expiry),
            None => next_frame,
        };
        Some(deadline)
    }

    fn cancel(&mut self, id: AnimationId) -> bool {
        if let Some(entry) = self.entries.shift_remove(&id) {
            self.mark_dirty(entry.region);
            true
        } else {
            false
        }
    }

    fn sync_entry_visibility(&mut self, id: AnimationId, now_ms: f64) {
        let global_visible = self.visible;
        let mut settle_and_remove = false;
        let mut region_to_dirty = None;

        if let Some(entry) = self.entries.get_mut(&id) {
            let eff_visible = global_visible && entry.visible;
            if !eff_visible {
                if entry.paused_at_ms.is_none() {
                    entry.paused_at_ms = Some(now_ms);
                }
            } else if let Some(paused_at) = entry.paused_at_ms.take() {
                let total_age = (now_ms - entry.started_at_ms).max(0.0);
                if matches!(entry.spec.repeat, AnimationRepeat::Once { .. })
                    && total_age > PAUSED_ONCE_SETTLE_AGE_MS
                {
                    // SPEC §2.4: `Once` effects older than 2s settle immediately on resume.
                    settle_and_remove = true;
                    region_to_dirty = Some(entry.region);
                } else {
                    let pause_delta = (now_ms - paused_at).max(0.0);
                    entry.started_at_ms += pause_delta;
                    if let Some(last) = &mut entry.last_tick_ms {
                        *last += pause_delta;
                    }
                    region_to_dirty = Some(entry.region);
                }
            }
        }

        if settle_and_remove {
            self.entries.shift_remove(&id);
        }
        if let Some(region) = region_to_dirty {
            self.mark_dirty(region);
        }
    }

    fn on_intensity_changed(&mut self, previous: MotionIntensity) {
        let current = self.effective_intensity();
        if previous == current {
            return;
        }
        let regions: Vec<MotionRegion> = self.entries.values().map(|e| e.region).collect();
        if !previous.is_animated() && current.is_animated() {
            // Resuming from Static: reset `last_tick_ms` so active entries tick immediately
            // without falsely attributing dropped frames to the Static period.
            for entry in self.entries.values_mut() {
                entry.last_tick_ms = None;
            }
        }
        for region in regions {
            self.mark_dirty(region);
        }
    }
}

/// RAII animation handle; dropping it immediately cancels and unregisters the animation.
///
/// Generation-tagged by monotonic [`AnimationId`] so stale drops/queries after retirement or
/// cancellation are always safe no-ops.
pub struct AnimationHandle {
    id: AnimationId,
    repeat: AnimationRepeat,
    detached: bool,
    scheduler: Weak<RefCell<MotionSchedulerInner>>,
}

impl AnimationHandle {
    /// Monotonic identifier of this animation registration.
    pub fn id(&self) -> AnimationId {
        self.id
    }

    /// Sample this animation's current phase at `clock.now_ms()`.
    pub fn sample(&self) -> MotionSample {
        let Some(rc) = self.scheduler.upgrade() else {
            return MotionSample {
                progress: 0.0,
                cycle: 0,
                completed: true,
                effective_intensity: MotionIntensity::Static,
            };
        };
        let inner = rc.borrow();
        let intensity = inner.effective_intensity();
        if let Some(entry) = inner.entries.get(&self.id) {
            entry.sample_at(inner.clock.now_ms(), intensity)
        } else {
            let progress = match (self.repeat, intensity.is_animated()) {
                (AnimationRepeat::Once { .. }, true) => 1.0,
                _ => 0.0,
            };
            MotionSample {
                progress,
                cycle: 0,
                completed: true,
                effective_intensity: intensity,
            }
        }
    }

    /// Returns `true` if this animation is still registered and live in the scheduler.
    pub fn is_active(&self) -> bool {
        self.scheduler
            .upgrade()
            .is_some_and(|rc| rc.borrow().entries.contains_key(&self.id))
    }

    /// Pause or resume just this animation (e.g., when its pane/cell scrolls out of view).
    pub fn set_visible(&self, visible: bool) {
        if let Some(rc) = self.scheduler.upgrade() {
            let mut inner = rc.borrow_mut();
            let now_ms = inner.clock.now_ms();
            if let Some(entry) = inner.entries.get_mut(&self.id) {
                if entry.visible == visible {
                    return;
                }
                entry.visible = visible;
            } else {
                return;
            }
            inner.sync_entry_visibility(self.id, now_ms);
        }
    }

    /// Returns whether this animation's own visibility flag is enabled.
    pub fn is_visible(&self) -> bool {
        self.scheduler
            .upgrade()
            .and_then(|rc| rc.borrow().entries.get(&self.id).map(|e| e.visible))
            .unwrap_or(false)
    }

    /// Update the dirty [`MotionRegion`] associated with this animation.
    pub fn set_region(&self, region: MotionRegion) {
        if let Some(rc) = self.scheduler.upgrade()
            && let Some(entry) = rc.borrow_mut().entries.get_mut(&self.id)
        {
            entry.region = region;
        }
    }

    /// Detach a finite [`AnimationRepeat::Once`] animation so it plays to completion and
    /// auto-unregisters without needing the caller to store the handle.
    ///
    /// Returns `None` (and cancels the handle) if invoked on a [`AnimationRepeat::WhileAlive`]
    /// animation so repeating animations can never leak without an owner.
    pub fn detach(mut self) -> Option<AnimationId> {
        match self.repeat {
            AnimationRepeat::Once { .. } => {
                self.detached = true;
                Some(self.id)
            }
            AnimationRepeat::WhileAlive { .. } => {
                self.cancel();
                None
            }
        }
    }

    /// Explicitly stop and unregister this animation before drop.
    pub fn cancel(mut self) {
        self.detached = true;
        if let Some(rc) = self.scheduler.upgrade() {
            rc.borrow_mut().cancel(self.id);
        }
    }
}

impl Drop for AnimationHandle {
    fn drop(&mut self) {
        if self.detached {
            return;
        }
        if let Some(rc) = self.scheduler.upgrade() {
            rc.borrow_mut().cancel(self.id);
        }
    }
}

/// Unified single-clock motion scheduler shared across TUI components.
///
/// Cloning `MotionScheduler` is an inexpensive `Rc::clone` pointing to the same underlying
/// scheduler state on the UI thread.
#[derive(Clone)]
pub struct MotionScheduler {
    inner: Rc<RefCell<MotionSchedulerInner>>,
}
