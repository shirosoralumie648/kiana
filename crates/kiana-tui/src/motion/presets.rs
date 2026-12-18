//! The 6 canonical event-driven Radiance animations and their preset [`AnimationSpec`]s.
//!
//! Every animation is bound to a real runtime event—never decorative ambient looping while idle:
//! 1. [`AnimationKind::RadiantPulse`] — active turn / pending approval spinner + localized breathe.
//! 2. [`AnimationKind::AuroraProgress`] — determinate 4-stop prism bar or clean indeterminate sweep.
//! 3. [`AnimationKind::AgentFlow`] — event-triggered particle flow `PM ───✦─────› Worker`.
//! 4. [`AnimationKind::CodeSpark`] — 300–800ms transient highlight on real file mutation.
//! 5. [`AnimationKind::ContextBloom`] — 500ms transition pulse on real context compaction/mutation.
//! 6. [`AnimationKind::StateMorph`] — 300ms accent morph on real state transitions.

use serde::{Deserialize, Serialize};

use crate::motion::degrade::MotionIntensity;
use crate::motion::scheduler::MotionRegion;

/// Canonical cycle period for [`AnimationKind::RadiantPulse`] (matches `--radiance-dur-pulse`).
pub const RADIANT_PULSE_PERIOD_MS: u64 = 1600;
/// Canonical cycle period for [`AnimationKind::AuroraProgress`] (matches `--radiance-dur-progress`).
pub const AURORA_PROGRESS_PERIOD_MS: u64 = 1800;
/// Canonical duration / period for [`AnimationKind::AgentFlow`] (matches `--radiance-dur-flow`).
pub const AGENT_FLOW_DURATION_MS: u64 = 1200;
/// Default duration for [`AnimationKind::CodeSpark`] (matches `--radiance-dur-spark`).
pub const CODE_SPARK_DURATION_MS: u64 = 450;
/// Minimum clamped duration for [`AnimationKind::CodeSpark`].
pub const CODE_SPARK_MIN_DURATION_MS: u64 = 300;
/// Maximum clamped duration for [`AnimationKind::CodeSpark`].
pub const CODE_SPARK_MAX_DURATION_MS: u64 = 800;
/// Canonical duration for [`AnimationKind::ContextBloom`] (matches `--radiance-dur-bloom`).
pub const CONTEXT_BLOOM_DURATION_MS: u64 = 500;
/// Canonical duration for [`AnimationKind::StateMorph`] (matches `--radiance-dur-morph`).
pub const STATE_MORPH_DURATION_MS: u64 = 300;

/// Identifies one of the 6 canonical Radiance event-driven animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnimationKind {
    /// Active spinner + localized luminance breathe (8–12 FPS target; never whole-screen blink).
    RadiantPulse,
    /// Determinate 4-stop prism gradient bar when total is known; indeterminate bar when unknown.
    AuroraProgress,
    /// Event-triggered particle flow (`PM ───✦─────› Worker`) on delegation / tool dispatch.
    AgentFlow,
    /// Brief 300–800ms transient highlight on real file mutation; auto-unregisters on completion.
    CodeSpark,
    /// Transition pulse on real context compaction, pin/unpin, or work switch.
    ContextBloom,
    /// Brief accent highlight/morph on real Pulse or Acceptance state transition.
    StateMorph,
}

/// Alias for [`AnimationKind`].
pub type MotionKind = AnimationKind;

impl AnimationKind {
    /// All 6 canonical Radiance animation kinds.
    pub const ALL: [AnimationKind; 6] = [
        AnimationKind::RadiantPulse,
        AnimationKind::AuroraProgress,
        AnimationKind::AgentFlow,
        AnimationKind::CodeSpark,
        AnimationKind::ContextBloom,
        AnimationKind::StateMorph,
    ];

    /// Canonical preset [`AnimationSpec`] for this kind.
    pub const fn default_spec(self) -> AnimationSpec {
        match self {
            AnimationKind::RadiantPulse => AnimationSpec::radiant_pulse(),
            AnimationKind::AuroraProgress => AnimationSpec::aurora_progress(),
            AnimationKind::AgentFlow => AnimationSpec::agent_flow(),
            AnimationKind::CodeSpark => AnimationSpec::code_spark(),
            AnimationKind::ContextBloom => AnimationSpec::context_bloom(),
            AnimationKind::StateMorph => AnimationSpec::state_morph(),
        }
    }

    /// Returns `true` when the canonical preset auto-completes as a finite `Once` effect.
    pub const fn is_finite_by_default(self) -> bool {
        matches!(
            self,
            AnimationKind::AgentFlow
                | AnimationKind::CodeSpark
                | AnimationKind::ContextBloom
                | AnimationKind::StateMorph
        )
    }

    /// Default UI [`MotionRegion`] associated with this animation kind.
    pub const fn default_region(self) -> MotionRegion {
        MotionRegion::default_for(self)
    }
}

/// Lifetime/repetition policy for a scheduled animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationRepeat {
    /// Plays once for `duration_ms` then auto-completes and unregisters.
    Once { duration_ms: u64 },
    /// Repeats with `period_ms` while the caller holds the `AnimationHandle` (e.g. active turn).
    WhileAlive { period_ms: u64 },
}

/// Registration specification for a motion animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationSpec {
    pub kind: AnimationKind,
    pub repeat: AnimationRepeat,
    /// Minimum intensity required to tick; below this, renders deterministic static phase `0.0`.
    pub min_intensity: MotionIntensity,
    /// Optional target frame cadence override (clamped by scheduler intensity/transport ceiling).
    pub preferred_interval_ms: Option<u64>,
}

impl AnimationSpec {
    /// `RadiantPulse`: 8–12 FPS active spinner + localized brightness interpolation while active.
    pub const fn radiant_pulse() -> Self {
        Self {
            kind: AnimationKind::RadiantPulse,
            repeat: AnimationRepeat::WhileAlive {
                period_ms: RADIANT_PULSE_PERIOD_MS,
            },
            min_intensity: MotionIntensity::Minimal,
            // 100ms = 10 FPS (squarely inside the 8–12 FPS target cadence).
            preferred_interval_ms: Some(100),
        }
    }

    /// `AuroraProgress`: prism gradient progress sweep while a long-running operation is active.
    pub const fn aurora_progress() -> Self {
        Self {
            kind: AnimationKind::AuroraProgress,
            repeat: AnimationRepeat::WhileAlive {
                period_ms: AURORA_PROGRESS_PERIOD_MS,
            },
            min_intensity: MotionIntensity::Minimal,
            preferred_interval_ms: Some(50),
        }
    }

    /// `AgentFlow`: finite event-triggered particle flow (`PM ───✦─────› Worker`) that
    /// auto-completes and unregisters upon expiry (never loops infinitely).
    pub const fn agent_flow() -> Self {
        Self {
            kind: AnimationKind::AgentFlow,
            repeat: AnimationRepeat::Once {
                duration_ms: AGENT_FLOW_DURATION_MS,
            },
            min_intensity: MotionIntensity::Minimal,
            preferred_interval_ms: Some(50),
        }
    }

    /// `AgentFlow` variant tied to an RAII handle while an `ExecCell` or Fleet worker is running.
    pub const fn agent_flow_while_active() -> Self {
        Self {
            kind: AnimationKind::AgentFlow,
            repeat: AnimationRepeat::WhileAlive {
                period_ms: AGENT_FLOW_DURATION_MS,
            },
            min_intensity: MotionIntensity::Minimal,
            preferred_interval_ms: Some(80),
        }
    }

    /// `CodeSpark`: 450ms transient highlight on real file mutation; auto-unregisters on completion.
    pub const fn code_spark() -> Self {
        Self {
            kind: AnimationKind::CodeSpark,
            repeat: AnimationRepeat::Once {
                duration_ms: CODE_SPARK_DURATION_MS,
            },
            min_intensity: MotionIntensity::Minimal,
            preferred_interval_ms: Some(50),
        }
    }

    /// `CodeSpark` with an explicit duration clamped to the SPEC `[300, 800]` ms envelope.
    pub const fn code_spark_with_duration(duration_ms: u64) -> Self {
        let clamped = if duration_ms < CODE_SPARK_MIN_DURATION_MS {
            CODE_SPARK_MIN_DURATION_MS
        } else if duration_ms > CODE_SPARK_MAX_DURATION_MS {
            CODE_SPARK_MAX_DURATION_MS
        } else {
            duration_ms
        };
        Self {
            kind: AnimationKind::CodeSpark,
            repeat: AnimationRepeat::Once {
                duration_ms: clamped,
            },
            min_intensity: MotionIntensity::Minimal,
            preferred_interval_ms: Some(50),
        }
    }

    /// `ContextBloom`: 500ms transition pulse on real context compaction / pin / work switch.
    pub const fn context_bloom() -> Self {
        Self {
            kind: AnimationKind::ContextBloom,
            repeat: AnimationRepeat::Once {
                duration_ms: CONTEXT_BLOOM_DURATION_MS,
            },
            min_intensity: MotionIntensity::Dynamic,
            preferred_interval_ms: Some(50),
        }
    }

    /// `StateMorph`: 300ms accent highlight/morph on real state transitions.
    pub const fn state_morph() -> Self {
        Self {
            kind: AnimationKind::StateMorph,
            repeat: AnimationRepeat::Once {
                duration_ms: STATE_MORPH_DURATION_MS,
            },
            min_intensity: MotionIntensity::Minimal,
            preferred_interval_ms: Some(50),
        }
    }
}
