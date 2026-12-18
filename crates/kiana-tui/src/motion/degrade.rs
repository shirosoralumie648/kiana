//! Motion intensity tiers, terminal transport detection, and automatic degradation policy.
//!
//! Resolution precedence (highest to lowest):
//! 1. **Accessibility Override**: `KIANA_ACCESSIBLE` / `KIANA_REDUCED_MOTION` /
//!    `PREFERS_REDUCED_MOTION` / `REDUCED_MOTION` / `REDUCE_MOTION` -> forced [`MotionIntensity::Static`].
//! 2. **Transport Hard Floor**: `TERM=dumb` -> forced [`MotionIntensity::Static`].
//! 3. **Explicit User Override**: `KIANA_MOTION=<level>` or explicit API override -> honors the
//!    user's requested intensity directly, beating SSH / tmux / 256-color auto-degradation.
//! 4. **Auto-Degraded User Preference**: default `Dynamic` (or configured `ui.motionIntensity`)
//!    clamped by transport capability ceiling:
//!    - `SshRemote`: `min(requested, Minimal)`, cap 8 FPS (125ms), no multi-stop RGB gradient sweeps.
//!    - `Multiplexer` (`tmux` / `screen`): `min(requested, Minimal)`, cap 10 FPS (100ms), or
//!      `min(requested, Dynamic)` (16 FPS) when `KIANA_MOTION_ALLOW_MUX=1`.
//!    - `Local256Or16`: `min(requested, Dynamic)`, cap 16 FPS (62.5ms).
//!    - `LocalTrueColor`: allows up to `Cinematic` (30 FPS, 33.3ms); `Dynamic` caps at 20 FPS (50ms).
//!    - `NO_COLOR` on TTY: `min(requested, Minimal)`, cap 8 FPS, monochrome glyphs only.

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::accessibility::{AccessibilityCapabilities, ColorPolicy};
use crate::theme::color_mode::TerminalColorMode as ThemeColorMode;

/// User-configurable and environment-clamped motion intensity level.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum MotionIntensity {
    /// Zero frame timers; static semantic glyphs only.
    Static = 0,
    /// Low-frequency state transitions and pulse beats (<= 8 FPS, <= 2-color flips).
    Minimal = 1,
    /// Default Shining Minimalism experience (<= 20 FPS, smooth luminance & prism sweeps).
    #[default]
    Dynamic = 2,
    /// Full fluid sweeps and extended transition easing (<= 30 FPS; local TrueColor terminals only).
    Cinematic = 3,
}

impl MotionIntensity {
    /// All four intensity tiers in ascending order.
    pub const ALL: [MotionIntensity; 4] = [
        MotionIntensity::Static,
        MotionIntensity::Minimal,
        MotionIntensity::Dynamic,
        MotionIntensity::Cinematic,
    ];

    /// Lowercase canonical identifier used in config, env vars, and Desktop `data-kiana-motion`.
    pub const fn as_str(self) -> &'static str {
        match self {
            MotionIntensity::Static => "static",
            MotionIntensity::Minimal => "minimal",
            MotionIntensity::Dynamic => "dynamic",
            MotionIntensity::Cinematic => "cinematic",
        }
    }

    /// Human-readable display label for pickers and status chrome.
    pub const fn label(self) -> &'static str {
        match self {
            MotionIntensity::Static => "Static",
            MotionIntensity::Minimal => "Minimal",
            MotionIntensity::Dynamic => "Dynamic",
            MotionIntensity::Cinematic => "Cinematic",
        }
    }

    /// Returns `true` when this intensity allows scheduled animation ticks.
    pub const fn is_animated(self) -> bool {
        !matches!(self, MotionIntensity::Static)
    }

    /// Natural maximum frame rate for this tier before transport ceilings.
    pub const fn max_fps(self) -> u32 {
        match self {
            MotionIntensity::Static => 0,
            MotionIntensity::Minimal => 8,
            MotionIntensity::Dynamic => 20,
            MotionIntensity::Cinematic => 30,
        }
    }

    /// Natural minimum frame interval in milliseconds for this tier (`None` for `Static`).
    pub const fn min_interval_ms(self) -> Option<f64> {
        match self {
            MotionIntensity::Static => None,
            MotionIntensity::Minimal => Some(125.0),
            MotionIntensity::Dynamic => Some(50.0),
            MotionIntensity::Cinematic => Some(1000.0 / 30.0),
        }
    }
}

impl fmt::Display for MotionIntensity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an invalid [`MotionIntensity`] string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseMotionIntensityError {
    input: String,
}

impl fmt::Display for ParseMotionIntensityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid motion intensity {:?}; expected one of: static, minimal, dynamic, cinematic",
            self.input
        )
    }
}

impl Error for ParseMotionIntensityError {}

impl FromStr for MotionIntensity {
    type Err = ParseMotionIntensityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "static" => Ok(MotionIntensity::Static),
            "minimal" => Ok(MotionIntensity::Minimal),
            "dynamic" => Ok(MotionIntensity::Dynamic),
            "cinematic" => Ok(MotionIntensity::Cinematic),
            _ => Err(ParseMotionIntensityError {
                input: s.to_string(),
            }),
        }
    }
}

/// Detected terminal transport environment used to apply bandwidth/color motion ceilings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TransportEnvironment {
    /// Local 24-bit TrueColor terminal.
    #[default]
    LocalTrueColor,
    /// Local 256-color or 16-color terminal.
    Local256Or16,
    /// Terminal multiplexer (`TMUX`, `STY`, `TERM=tmux*`, `TERM=screen*`).
    Multiplexer,
    /// Remote SSH session (`SSH_CONNECTION`, `SSH_TTY`, `SSH_CLIENT`).
    SshRemote,
    /// Dumb terminal (`TERM=dumb`) or disabled color output (`ColorPolicy::Disabled`).
    DumbOrNoColor,
}

impl TransportEnvironment {
    /// Detect the active transport environment from process environment variables.
    pub fn detect() -> Self {
        Self::from_env(|name| std::env::var_os(name))
    }

    /// Detect transport environment from an injectable environment reader.
    pub fn from_env(mut read: impl FnMut(&str) -> Option<OsString>) -> Self {
        let term = read("TERM")
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if term == "dumb" {
            return Self::DumbOrNoColor;
        }
        if is_ssh_env(&mut read) {
            return Self::SshRemote;
        }
        if is_multiplexer_env(&term, &mut read) {
            return Self::Multiplexer;
        }
        match ThemeColorMode::from_env_reader(&mut read) {
            ThemeColorMode::NoColor => Self::DumbOrNoColor,
            ThemeColorMode::Truecolor => Self::LocalTrueColor,
            ThemeColorMode::Palette256 | ThemeColorMode::Ansi16 => Self::Local256Or16,
        }
    }

    /// Maximum auto-degraded intensity allowed for this transport.
    pub const fn max_intensity(self, allow_mux: bool) -> MotionIntensity {
        match self {
            Self::DumbOrNoColor => MotionIntensity::Static,
            Self::SshRemote => MotionIntensity::Minimal,
            Self::Multiplexer => {
                if allow_mux {
                    MotionIntensity::Dynamic
                } else {
                    MotionIntensity::Minimal
                }
            }
            Self::Local256Or16 => MotionIntensity::Dynamic,
            Self::LocalTrueColor => MotionIntensity::Cinematic,
        }
    }

    /// Maximum auto-degraded frame rate allowed for this transport.
    pub const fn max_fps(self, allow_mux: bool) -> u32 {
        match self {
            Self::DumbOrNoColor => 0,
            Self::SshRemote => 8,
            Self::Multiplexer => {
                if allow_mux {
                    16
                } else {
                    10
                }
            }
            Self::Local256Or16 => 16,
            Self::LocalTrueColor => 30,
        }
    }

    /// Whether multi-stop RGB gradient sweeps are appropriate on this transport.
    pub const fn allows_gradient(self) -> bool {
        matches!(self, Self::LocalTrueColor | Self::Local256Or16)
    }
}

/// Snapshot of environment signals influencing motion scheduling and rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MotionEnvironment {
    pub transport: TransportEnvironment,
    pub reduce_motion: bool,
    pub term_dumb: bool,
    pub no_color: bool,
    pub ascii_only: bool,
    pub allow_mux: bool,
    /// Explicit intensity parsed from `KIANA_MOTION`, if set and valid.
    pub env_override: Option<MotionIntensity>,
}

impl MotionEnvironment {
    /// Detect all motion environment signals from the current process environment.
    pub fn detect() -> Self {
        let mut env = Self::from_env(|name| std::env::var_os(name));
        // Honor thread-local ASCII override used by tests and accessibility toggles.
        env.ascii_only = crate::accessibility::is_ascii_only();
        env
    }

    /// Detect motion environment signals from an injectable environment reader.
    pub fn from_env(mut read: impl FnMut(&str) -> Option<OsString>) -> Self {
        let term = read("TERM")
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let term_dumb = term == "dumb";

        let prefer_hardware_cursor = read("KIANA_ACCESSIBLE").as_deref().is_some_and(env_enabled);
        let reduce_motion = prefer_hardware_cursor
            || read("KIANA_REDUCED_MOTION").as_deref().map_or_else(
                || {
                    ["REDUCED_MOTION", "PREFERS_REDUCED_MOTION", "REDUCE_MOTION"]
                        .into_iter()
                        .any(|name| read(name).as_deref().is_some_and(env_enabled))
                },
                env_enabled,
            );

        let color_policy = resolve_color_policy(&mut read);
        let no_color = matches!(color_policy, ColorPolicy::Disabled);

        let ascii_only = if let Some(value) = read("KIANA_ASCII")
            && !value.is_empty()
        {
            env_enabled(&value)
        } else {
            term_dumb
        };

        let allow_mux = read("KIANA_MOTION_ALLOW_MUX")
            .as_deref()
            .is_some_and(env_enabled);

        let env_override = read("KIANA_MOTION")
            .and_then(|value| value.to_string_lossy().parse::<MotionIntensity>().ok());

        let transport = if term_dumb {
            TransportEnvironment::DumbOrNoColor
        } else if is_ssh_env(&mut read) {
            TransportEnvironment::SshRemote
        } else if is_multiplexer_env(&term, &mut read) {
            TransportEnvironment::Multiplexer
        } else {
            match ThemeColorMode::from_env_reader(&mut read) {
                ThemeColorMode::NoColor => TransportEnvironment::DumbOrNoColor,
                ThemeColorMode::Truecolor => TransportEnvironment::LocalTrueColor,
                ThemeColorMode::Palette256 | ThemeColorMode::Ansi16 => {
                    TransportEnvironment::Local256Or16
                }
            }
        };

        Self {
            transport,
            reduce_motion,
            term_dumb,
            no_color,
            ascii_only,
            allow_mux,
            env_override,
        }
    }

    /// Resolve the effective [`MotionBudget`] for a user preference (`ui.motionIntensity`).
    pub const fn resolve(&self, user_preference: MotionIntensity) -> MotionBudget {
        self.resolve_with_override(user_preference, None)
    }

    /// Resolve the effective [`MotionBudget`], applying an optional programmatic explicit override
    /// (which takes precedence over `KIANA_MOTION` and transport auto-degradation, while still
    /// honoring accessibility `reduce_motion` and `TERM=dumb`).
    pub const fn resolve_with_override(
        &self,
        user_preference: MotionIntensity,
        explicit_override: Option<MotionIntensity>,
    ) -> MotionBudget {
        let allow_color = !self.no_color && !self.term_dumb;

        // 1. Accessibility override (highest precedence)
        if self.reduce_motion {
            return MotionBudget {
                requested_intensity: user_preference,
                effective_intensity: MotionIntensity::Static,
                transport: self.transport,
                max_fps: 0,
                min_interval_ms: None,
                allow_gradient: false,
                allow_color,
                ascii_only: self.ascii_only,
                overridden: false,
            };
        }

        // 2. Hard terminal floor (`TERM=dumb`)
        if self.term_dumb {
            return MotionBudget {
                requested_intensity: user_preference,
                effective_intensity: MotionIntensity::Static,
                transport: TransportEnvironment::DumbOrNoColor,
                max_fps: 0,
                min_interval_ms: None,
                allow_gradient: false,
                allow_color: false,
                ascii_only: self.ascii_only,
                overridden: false,
            };
        }

        // 3. Explicit user override (programmatic override or `KIANA_MOTION=<level>`)
        let override_level = match explicit_override {
            Some(level) => Some(level),
            None => self.env_override,
        };
        if let Some(level) = override_level {
            let max_fps = level.max_fps();
            let min_interval_ms = level.min_interval_ms();
            let allow_gradient = allow_color
                && matches!(level, MotionIntensity::Dynamic | MotionIntensity::Cinematic);
            return MotionBudget {
                requested_intensity: level,
                effective_intensity: level,
                transport: self.transport,
                max_fps,
                min_interval_ms,
                allow_gradient,
                allow_color,
                ascii_only: self.ascii_only,
                overridden: true,
            };
        }

        // 4. User preference clamped by transport & NO_COLOR ceilings
        let (ceiling_intensity, ceiling_fps) = self.transport_ceiling();

        let effective_intensity = min_intensity(user_preference, ceiling_intensity);
        let max_fps = match effective_intensity {
            MotionIntensity::Static => 0,
            MotionIntensity::Minimal => {
                if matches!(self.transport, TransportEnvironment::Multiplexer) && !self.allow_mux {
                    // TUI_MOTION_SPEC §2.1: Multiplexer clamps to Minimal with 10 FPS (100ms).
                    10
                } else {
                    min_u32(MotionIntensity::Minimal.max_fps(), ceiling_fps)
                }
            }
            MotionIntensity::Dynamic => min_u32(MotionIntensity::Dynamic.max_fps(), ceiling_fps),
            MotionIntensity::Cinematic => {
                min_u32(MotionIntensity::Cinematic.max_fps(), ceiling_fps)
            }
        };

        let min_interval_ms = if max_fps == 0 {
            None
        } else {
            Some(1000.0 / (max_fps as f64))
        };

        let allow_gradient = allow_color
            && self.transport.allows_gradient()
            && matches!(
                effective_intensity,
                MotionIntensity::Dynamic | MotionIntensity::Cinematic
            );

        MotionBudget {
            requested_intensity: user_preference,
            effective_intensity,
            transport: self.transport,
            max_fps,
            min_interval_ms,
            allow_gradient,
            allow_color,
            ascii_only: self.ascii_only,
            overridden: false,
        }
    }

    /// Maximum intensity and FPS for automatic motion on the current transport.
    const fn transport_ceiling(&self) -> (MotionIntensity, u32) {
        match self.transport {
            TransportEnvironment::DumbOrNoColor => {
                if self.no_color {
                    // NO_COLOR with TTY: monochrome glyph cadence capped at Minimal (8 FPS).
                    (MotionIntensity::Minimal, 8)
                } else {
                    (MotionIntensity::Static, 0)
                }
            }
            TransportEnvironment::SshRemote => (MotionIntensity::Minimal, 8),
            TransportEnvironment::Multiplexer => {
                if self.allow_mux {
                    (MotionIntensity::Dynamic, 16)
                } else {
                    (MotionIntensity::Minimal, 10)
                }
            }
            TransportEnvironment::Local256Or16 => (MotionIntensity::Dynamic, 16),
            TransportEnvironment::LocalTrueColor => {
                if self.no_color {
                    (MotionIntensity::Minimal, 8)
                } else {
                    (MotionIntensity::Cinematic, 30)
                }
            }
        }
    }
}

/// Resolved frame-rate and visual capability budget computed by [`MotionEnvironment::resolve`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionBudget {
    pub requested_intensity: MotionIntensity,
    pub effective_intensity: MotionIntensity,
    pub transport: TransportEnvironment,
    pub max_fps: u32,
    pub min_interval_ms: Option<f64>,
    pub allow_gradient: bool,
    pub allow_color: bool,
    pub ascii_only: bool,
    /// `true` when an explicit override (`KIANA_MOTION` or API override) bypassed auto-degradation.
    pub overridden: bool,
}

/// Resolve the effective [`MotionIntensity`] from the current process environment.
pub fn detect_motion_intensity(user_preference: MotionIntensity) -> MotionIntensity {
    MotionEnvironment::detect()
        .resolve(user_preference)
        .effective_intensity
}

/// Build a [`MotionBudget`] directly from explicit transport/accessibility parameters.
pub const fn resolve_motion_budget(
    user_preference: MotionIntensity,
    transport: TransportEnvironment,
    reduce_motion: bool,
    explicit_override: Option<MotionIntensity>,
) -> MotionBudget {
    let term_dumb = matches!(transport, TransportEnvironment::DumbOrNoColor);
    let env = MotionEnvironment {
        transport,
        reduce_motion,
        term_dumb,
        no_color: term_dumb,
        ascii_only: term_dumb,
        allow_mux: false,
        env_override: None,
    };
    env.resolve_with_override(user_preference, explicit_override)
}

/// Derive a [`MotionEnvironment`] starting from already-detected [`AccessibilityCapabilities`].
pub fn motion_environment_from_accessibility(
    capabilities: AccessibilityCapabilities,
    transport: TransportEnvironment,
) -> MotionEnvironment {
    MotionEnvironment {
        transport,
        reduce_motion: capabilities.reduce_motion,
        term_dumb: matches!(transport, TransportEnvironment::DumbOrNoColor)
            && !capabilities.allows_color()
            && capabilities.ascii_only,
        no_color: !capabilities.allows_color(),
        ascii_only: capabilities.ascii_only,
        allow_mux: false,
        env_override: None,
    }
}

const fn min_intensity(a: MotionIntensity, b: MotionIntensity) -> MotionIntensity {
    if (a as u8) <= (b as u8) { a } else { b }
}

const fn min_u32(a: u32, b: u32) -> u32 {
    if a <= b { a } else { b }
}

fn is_non_empty_env(read: &mut impl FnMut(&str) -> Option<OsString>, key: &str) -> bool {
    read(key).is_some_and(|value| !value.is_empty())
}

fn is_ssh_env(read: &mut impl FnMut(&str) -> Option<OsString>) -> bool {
    is_non_empty_env(read, "SSH_CONNECTION")
        || is_non_empty_env(read, "SSH_TTY")
        || is_non_empty_env(read, "SSH_CLIENT")
}

fn is_multiplexer_env(term_lower: &str, read: &mut impl FnMut(&str) -> Option<OsString>) -> bool {
    is_non_empty_env(read, "TMUX")
        || is_non_empty_env(read, "STY")
        || term_lower.starts_with("tmux")
        || term_lower.starts_with("screen")
}

fn env_enabled(value: &OsStr) -> bool {
    !value.is_empty()
        && value != OsStr::new("0")
        && !value.eq_ignore_ascii_case(OsStr::new("false"))
        && !value.eq_ignore_ascii_case(OsStr::new("off"))
}

fn resolve_color_policy(read: &mut impl FnMut(&str) -> Option<OsString>) -> ColorPolicy {
    if let Some(value) = read("FORCE_COLOR")
        && !value.is_empty()
    {
        if value == OsStr::new("0") || value.eq_ignore_ascii_case(OsStr::new("false")) {
            return ColorPolicy::Disabled;
        }
        return ColorPolicy::Enabled;
    }
    if is_non_empty_env(read, "NO_COLOR") {
        return ColorPolicy::Disabled;
    }
    if read("TERM").is_some_and(|term| term.to_string_lossy().eq_ignore_ascii_case("dumb")) {
        return ColorPolicy::Disabled;
    }
    ColorPolicy::Auto
}
