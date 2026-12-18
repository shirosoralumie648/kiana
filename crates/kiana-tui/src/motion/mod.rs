//! Kiana Radiance unified motion system (`TUI_MOTION_SPEC`).
//!
//! Provides a single-threaded (`!Send`, `Rc`/`RefCell`) event-driven animation engine shared by
//! TUI components:
//! - [`MotionIntensity`] (`Static | Minimal | Dynamic | Cinematic`) + SSH/tmux/`TERM=dumb`/reduced
//!   motion environment detection and explicit user override support.
//! - [`MotionClock`], [`SystemMotionClock`] ([`RealClock`]), and deterministic [`FakeClock`].
//! - All 6 event-driven Radiance animations ([`AnimationKind`] / [`MotionKind`]):
//!   `RadiantPulse`, `AuroraProgress`, `AgentFlow`, `CodeSpark`, `ContextBloom`, `StateMorph`.
//! - [`MotionScheduler`] with RAII [`AnimationHandle`], dirty region coalescing
//!   ([`MotionRegion`] / [`DirtyArea`]), global & per-animation visibility gating, automatic
//!   finite-animation retirement (zero idle wakeups), and backpressure frame dropping.
//! - Pure rendering helpers honoring `ascii_only` and [`MotionColorMode::NoColor`].

pub mod clock;
pub mod degrade;
pub mod presets;
pub mod render;
pub mod scheduler;

pub use crate::motion::clock::{FakeClock, IntoMillis, MotionClock, RealClock, SystemMotionClock};
pub use crate::motion::degrade::{
    MotionBudget, MotionEnvironment, MotionIntensity, ParseMotionIntensityError,
    TransportEnvironment, detect_motion_intensity, motion_environment_from_accessibility,
    resolve_motion_budget,
};
pub use crate::motion::presets::{
    AGENT_FLOW_DURATION_MS, AURORA_PROGRESS_PERIOD_MS, AnimationKind, AnimationRepeat,
    AnimationSpec, CODE_SPARK_DURATION_MS, CODE_SPARK_MAX_DURATION_MS, CODE_SPARK_MIN_DURATION_MS,
    CONTEXT_BLOOM_DURATION_MS, MotionKind, RADIANT_PULSE_PERIOD_MS, STATE_MORPH_DURATION_MS,
};
pub use crate::motion::render::{
    MotionColorMode, MotionRenderContext, RADIANCE_PRISM_STOPS, ease_out_cubic, ease_pulse_sine,
    interpolate_context_bloom, interpolate_rgb, render_agent_flow, render_aurora_progress,
    render_code_spark, render_radiant_pulse_glyph, render_radiant_spinner, render_state_morph,
    sample_prism_gradient,
};
pub use crate::motion::scheduler::{
    AnimationHandle, AnimationId, DirtyArea, MotionRegion, MotionSample, MotionScheduler,
};
