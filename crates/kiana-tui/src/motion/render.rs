//! Pure deterministic rendering helpers for the 6 Radiance animations.
//!
//! All helpers are pure functions of `(sample, context)` with zero I/O or wall-clock access,
//! honoring `ascii_only` and [`MotionColorMode::NoColor`] strictly:
//! - [`interpolate_rgb`] & [`sample_prism_gradient`]
//! - [`render_radiant_spinner`] & [`render_radiant_pulse_glyph`]
//! - [`render_aurora_progress`] (determinate 4-stop prism bar when total is known; clean
//!   indeterminate indicator when unknown — NEVER fabricates `%`)
//! - [`render_agent_flow`] (`PM ───✦─────› Worker` or ASCII `PM ---*-----> Worker`)
//! - [`render_code_spark`], [`interpolate_context_bloom`], [`render_state_morph`]

use std::f32::consts::TAU;
use std::fmt::Write as _;

use crate::colors::{BASIC_COLORS, color_distance, rgb_to_ansi256};
use crate::motion::degrade::{MotionBudget, MotionIntensity};
use crate::motion::scheduler::MotionSample;
use crate::terminal_colors::RgbColor;
use crate::theme::color_mode::TerminalColorMode as ThemeColorMode;

/// The 4 canonical Radiance Prism gradient stops from `TUI_DESIGN_TOKENS.json`:
/// `#B4A0F4 → #829DF9 → #73C9F8 → #65D7C0`.
pub const RADIANCE_PRISM_STOPS: [(f32, RgbColor); 4] = [
    (
        0.0,
        RgbColor {
            r: 0xB4,
            g: 0xA0,
            b: 0xF4,
        },
    ), // prismViolet (#B4A0F4)
    (
        0.33,
        RgbColor {
            r: 0x82,
            g: 0x9D,
            b: 0xF9,
        },
    ), // prismIndigo (#829DF9)
    (
        0.67,
        RgbColor {
            r: 0x73,
            g: 0xC9,
            b: 0xF8,
        },
    ), // prismSky    (#73C9F8)
    (
        1.0,
        RgbColor {
            r: 0x65,
            g: 0xD7,
            b: 0xC0,
        },
    ), // prismMint   (#65D7C0)
];

/// Muted neutral track color (`#5B6B84`, WCAG AA secondary slate).
const TRACK_MUTED_RGB: RgbColor = RgbColor {
    r: 0x5B,
    g: 0x6B,
    b: 0x84,
};

const UNICODE_SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const UNICODE_MINIMAL_SPINNER_FRAMES: [&str; 2] = ["◉", "◎"];
const UNICODE_PULSE_FRAMES: [&str; 4] = ["◉", "◎", "○", "◎"];
const ASCII_SPINNER_FRAMES: [&str; 4] = ["-", "\\", "|", "/"];
const ASCII_MINIMAL_SPINNER_FRAMES: [&str; 2] = ["*", "+"];
const ASCII_PULSE_FRAMES: [&str; 4] = ["*", "o", ".", "o"];

/// Terminal color depth capability for motion render helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MotionColorMode {
    /// Emit zero ANSI color SGR sequences (`NO_COLOR` / `TERM=dumb`).
    NoColor,
    /// Quantize to standard/bright ANSI 16 colors.
    Ansi16,
    /// Quantize to 256-color indexed palette.
    Palette256,
    /// Full 24-bit TrueColor RGB sequences.
    #[default]
    Truecolor,
}

impl MotionColorMode {
    /// Detect color depth from the current process environment.
    pub fn from_environment() -> Self {
        ThemeColorMode::from_environment().into()
    }

    /// Returns `true` when foreground/background ANSI color sequences are permitted.
    pub const fn allows_color(self) -> bool {
        !matches!(self, Self::NoColor)
    }

    /// Format a foreground ANSI SGR escape sequence for `rgb` (empty string in `NoColor`).
    pub fn fg_ansi(self, rgb: RgbColor) -> String {
        match self {
            Self::NoColor => String::new(),
            Self::Truecolor => format!("\x1b[38;2;{};{};{}m", rgb.r, rgb.g, rgb.b),
            Self::Palette256 => {
                let idx = rgb_to_ansi256([f64::from(rgb.r), f64::from(rgb.g), f64::from(rgb.b)]);
                format!("\x1b[38;5;{idx}m")
            }
            Self::Ansi16 => {
                let idx = nearest_ansi16(rgb);
                let code = if idx < 8 { 30 + idx } else { 90 + (idx - 8) };
                format!("\x1b[{code}m")
            }
        }
    }

    /// Foreground color reset sequence (empty string in `NoColor`).
    pub const fn reset_fg(self) -> &'static str {
        match self {
            Self::NoColor => "",
            _ => "\x1b[39m",
        }
    }
}

impl From<ThemeColorMode> for MotionColorMode {
    fn from(mode: ThemeColorMode) -> Self {
        match mode {
            ThemeColorMode::NoColor => Self::NoColor,
            ThemeColorMode::Ansi16 => Self::Ansi16,
            ThemeColorMode::Palette256 => Self::Palette256,
            ThemeColorMode::Truecolor => Self::Truecolor,
        }
    }
}

impl From<crate::terminal_colors::TerminalColorMode> for MotionColorMode {
    fn from(mode: crate::terminal_colors::TerminalColorMode) -> Self {
        match mode {
            crate::terminal_colors::TerminalColorMode::Truecolor => Self::Truecolor,
            crate::terminal_colors::TerminalColorMode::Palette256 => Self::Palette256,
        }
    }
}

/// Capabilities passed to pure motion render helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionRenderContext {
    pub intensity: MotionIntensity,
    pub color_mode: MotionColorMode,
    pub ascii_only: bool,
}

impl Default for MotionRenderContext {
    fn default() -> Self {
        Self {
            intensity: MotionIntensity::Dynamic,
            color_mode: MotionColorMode::Truecolor,
            ascii_only: false,
        }
    }
}

impl MotionRenderContext {
    /// Build a render context from a resolved [`MotionBudget`] and color capability.
    pub fn from_budget(budget: MotionBudget, color_mode: MotionColorMode) -> Self {
        Self {
            intensity: budget.effective_intensity,
            color_mode: if budget.allow_color {
                color_mode
            } else {
                MotionColorMode::NoColor
            },
            ascii_only: budget.ascii_only,
        }
    }

    /// Build a render context from the current process environment.
    pub fn from_environment(intensity: MotionIntensity) -> Self {
        Self {
            intensity,
            color_mode: MotionColorMode::from_environment(),
            ascii_only: crate::accessibility::is_ascii_only(),
        }
    }
}

/// Linearly interpolate between two sRGB colors for `t` in `[0.0, 1.0]`.
///
/// Out-of-range `t` values are clamped to `[0.0, 1.0]`; `NaN` maps to `0.0`.
pub fn interpolate_rgb(from: RgbColor, to: RgbColor, t: f32) -> RgbColor {
    let u = clamp_unit(t);
    let lerp = |a: u8, b: u8| -> u8 {
        let af = f32::from(a);
        let bf = f32::from(b);
        (af + (bf - af) * u).round().clamp(0.0, 255.0) as u8
    };
    RgbColor {
        r: lerp(from.r, to.r),
        g: lerp(from.g, to.g),
        b: lerp(from.b, to.b),
    }
}

/// Sample the 4-stop Radiance Prism gradient (`#B4A0F4 → #829DF9 → #73C9F8 → #65D7C0`) at `t ∈ [0, 1]`.
pub fn sample_prism_gradient(t: f32) -> RgbColor {
    let u = clamp_unit(t);
    for window in RADIANCE_PRISM_STOPS.windows(2) {
        let (p0, c0) = window[0];
        let (p1, c1) = window[1];
        if u <= p1 {
            let span = (p1 - p0).max(f32::EPSILON);
            return interpolate_rgb(c0, c1, (u - p0) / span);
        }
    }
    RADIANCE_PRISM_STOPS[RADIANCE_PRISM_STOPS.len() - 1].1
}

/// Smooth cubic ease-out curve matching `--radiance-ease-out`.
pub fn ease_out_cubic(t: f32) -> f32 {
    let u = clamp_unit(t);
    let inv = 1.0 - u;
    1.0 - inv * inv * inv
}

/// Sinusoidal breathing luminance curve in `[0.0, 1.0]` peaking cleanly at `t = 0.5`.
pub fn ease_pulse_sine(t: f32) -> f32 {
    let u = clamp_unit(t);
    0.5 - 0.5 * (TAU * u).cos()
}

/// Render a localized [`crate::motion::AnimationKind::RadiantPulse`] spinner glyph with smooth luminance
/// interpolation between `from` and `to`. Never emits whole-screen blink attributes (`\x1b[5m`).
pub fn render_radiant_spinner(
    sample: MotionSample,
    from: RgbColor,
    to: RgbColor,
    ctx: MotionRenderContext,
) -> String {
    let intensity = min_intensity(ctx.intensity, sample.effective_intensity);
    let glyph = match (intensity, ctx.ascii_only) {
        (MotionIntensity::Static, true) => "*",
        (MotionIntensity::Static, false) => "◌",
        (MotionIntensity::Minimal, true) => {
            frame_for_phase(&ASCII_MINIMAL_SPINNER_FRAMES, sample.progress)
        }
        (MotionIntensity::Minimal, false) => {
            frame_for_phase(&UNICODE_MINIMAL_SPINNER_FRAMES, sample.progress)
        }
        (MotionIntensity::Dynamic | MotionIntensity::Cinematic, true) => {
            frame_for_phase(&ASCII_SPINNER_FRAMES, sample.progress)
        }
        (MotionIntensity::Dynamic | MotionIntensity::Cinematic, false) => {
            frame_for_phase(&UNICODE_SPINNER_FRAMES, sample.progress)
        }
    };

    if !ctx.color_mode.allows_color() {
        return glyph.to_string();
    }

    let color = match intensity {
        MotionIntensity::Static | MotionIntensity::Minimal => from,
        MotionIntensity::Dynamic | MotionIntensity::Cinematic => {
            interpolate_rgb(from, to, ease_pulse_sine(sample.progress))
        }
    };
    format!(
        "{}{}{}",
        ctx.color_mode.fg_ansi(color),
        glyph,
        ctx.color_mode.reset_fg()
    )
}

/// Render a Pulse Bar breathing status orb (`◉` ↔ `◎` ↔ `○`, or ASCII `*` ↔ `o` ↔ `.`).
pub fn render_radiant_pulse_glyph(
    sample: MotionSample,
    from: RgbColor,
    to: RgbColor,
    ctx: MotionRenderContext,
) -> String {
    let intensity = min_intensity(ctx.intensity, sample.effective_intensity);
    let glyph = match (intensity, ctx.ascii_only) {
        (MotionIntensity::Static, true) => "*",
        (MotionIntensity::Static, false) => "◌",
        (MotionIntensity::Minimal, true) => {
            frame_for_phase(&ASCII_MINIMAL_SPINNER_FRAMES, sample.progress)
        }
        (MotionIntensity::Minimal, false) => {
            frame_for_phase(&UNICODE_MINIMAL_SPINNER_FRAMES, sample.progress)
        }
        (MotionIntensity::Dynamic | MotionIntensity::Cinematic, true) => {
            frame_for_phase(&ASCII_PULSE_FRAMES, sample.progress)
        }
        (MotionIntensity::Dynamic | MotionIntensity::Cinematic, false) => {
            frame_for_phase(&UNICODE_PULSE_FRAMES, sample.progress)
        }
    };

    if !ctx.color_mode.allows_color() {
        return glyph.to_string();
    }

    let color = match intensity {
        MotionIntensity::Static | MotionIntensity::Minimal => from,
        MotionIntensity::Dynamic | MotionIntensity::Cinematic => {
            interpolate_rgb(from, to, ease_pulse_sine(sample.progress))
        }
    };
    format!(
        "{}{}{}",
        ctx.color_mode.fg_ansi(color),
        glyph,
        ctx.color_mode.reset_fg()
    )
}

#[path = "render/progress.rs"]
mod progress;
pub use progress::render_aurora_progress;

/// Render [`crate::motion::AnimationKind::AgentFlow`] event-triggered particle flow (`PM ───✦─────› Worker`).
///
/// - Active (`!sample.completed && intensity != Static`): places a traveling particle along the
///   track proportional to `sample.progress`.
/// - Completed or `Static`: renders the clean settled connector without an in-flight particle.
/// - Respects `ascii_only` (`---*----->`) and [`MotionColorMode::NoColor`].
pub fn render_agent_flow(
    from_label: &str,
    to_label: &str,
    sample: MotionSample,
    track_width: usize,
    ctx: MotionRenderContext,
) -> String {
    if track_width == 0 {
        return format!("{from_label} {to_label}");
    }

    let intensity = min_intensity(ctx.intensity, sample.effective_intensity);
    let track_ch = if ctx.ascii_only { '-' } else { '─' };
    let arrow_ch = if ctx.ascii_only { '>' } else { '›' };
    let particle_ch = match (intensity, ctx.ascii_only) {
        (_, true) => '*',
        (MotionIntensity::Minimal, false) => '●',
        _ => '✦',
    };

    let body_len = track_width.saturating_sub(1);
    let active_particle = if !sample.completed && intensity.is_animated() && body_len > 0 {
        let p = clamp_unit(sample.progress);
        let max_idx = body_len.saturating_sub(1);
        Some(((p * max_idx as f32).round() as usize).min(max_idx))
    } else {
        None
    };

    let mut track = String::with_capacity(track_width * 12);
    if !ctx.color_mode.allows_color() {
        for i in 0..body_len {
            track.push(if active_particle == Some(i) {
                particle_ch
            } else {
                track_ch
            });
        }
        track.push(arrow_ch);
    } else {
        let particle_rgb = match intensity {
            MotionIntensity::Dynamic | MotionIntensity::Cinematic => {
                sample_prism_gradient(sample.progress)
            }
            _ => RADIANCE_PRISM_STOPS[1].1,
        };
        let mut last_color: Option<RgbColor> = None;
        for i in 0..body_len {
            let (ch, color) = if active_particle == Some(i) {
                (particle_ch, particle_rgb)
            } else {
                (track_ch, TRACK_MUTED_RGB)
            };
            if last_color != Some(color) {
                track.push_str(&ctx.color_mode.fg_ansi(color));
                last_color = Some(color);
            }
            track.push(ch);
        }
        if last_color != Some(TRACK_MUTED_RGB) {
            track.push_str(&ctx.color_mode.fg_ansi(TRACK_MUTED_RGB));
        }
        track.push(arrow_ch);
        track.push_str(ctx.color_mode.reset_fg());
    }

    let mut out = String::with_capacity(from_label.len() + to_label.len() + track.len() + 2);
    let _ = write!(out, "{from_label} {track} {to_label}");
    out
}

/// Render [`crate::motion::AnimationKind::CodeSpark`] transient highlight settling cleanly from `spark` back to
/// `base`. Returns plain `text` when `NoColor` is active.
pub fn render_code_spark(
    text: &str,
    sample: MotionSample,
    base: RgbColor,
    spark: RgbColor,
    ctx: MotionRenderContext,
) -> String {
    if !ctx.color_mode.allows_color() {
        return text.to_string();
    }
    let intensity = min_intensity(ctx.intensity, sample.effective_intensity);
    let color = if sample.completed || !intensity.is_animated() {
        base
    } else if intensity == MotionIntensity::Minimal {
        spark
    } else {
        // Starts bright at `spark` and settles smoothly to `base` via cubic ease-out.
        interpolate_rgb(spark, base, ease_out_cubic(sample.progress))
    };
    format!(
        "{}{}{}",
        ctx.color_mode.fg_ansi(color),
        text,
        ctx.color_mode.reset_fg()
    )
}

/// Interpolate a Context X-Ray bucket ratio during [`crate::motion::AnimationKind::ContextBloom`].
///
/// Returns `to_ratio` immediately in `Static`/`Minimal` modes or once completed.
pub fn interpolate_context_bloom(from_ratio: f32, to_ratio: f32, sample: MotionSample) -> f32 {
    if sample.completed || sample.effective_intensity < MotionIntensity::Dynamic {
        return to_ratio;
    }
    let u = ease_out_cubic(sample.progress);
    from_ratio + (to_ratio - from_ratio) * u
}

/// Render [`crate::motion::AnimationKind::StateMorph`] transition between old and new status glyphs/colors.
pub fn render_state_morph(
    from_glyph: &str,
    to_glyph: &str,
    from_color: RgbColor,
    to_color: RgbColor,
    sample: MotionSample,
    ctx: MotionRenderContext,
) -> String {
    let intensity = min_intensity(ctx.intensity, sample.effective_intensity);
    let settled = sample.completed || !intensity.is_animated();
    let glyph = if settled || sample.progress >= 0.5 || intensity == MotionIntensity::Minimal {
        to_glyph
    } else {
        from_glyph
    };
    if !ctx.color_mode.allows_color() {
        return glyph.to_string();
    }
    let color = if settled || intensity == MotionIntensity::Minimal {
        to_color
    } else {
        interpolate_rgb(from_color, to_color, ease_out_cubic(sample.progress))
    };
    format!(
        "{}{}{}",
        ctx.color_mode.fg_ansi(color),
        glyph,
        ctx.color_mode.reset_fg()
    )
}

fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

const fn min_intensity(a: MotionIntensity, b: MotionIntensity) -> MotionIntensity {
    if (a as u8) <= (b as u8) { a } else { b }
}

fn frame_for_phase<'a>(frames: &'a [&'a str], progress: f32) -> &'a str {
    if frames.is_empty() {
        return "";
    }
    let p = clamp_unit(progress);
    let idx = ((p * frames.len() as f32).floor() as usize).min(frames.len() - 1);
    frames[idx]
}

fn nearest_ansi16(color: RgbColor) -> u8 {
    let channels = |RgbColor { r, g, b }| [f64::from(r), f64::from(g), f64::from(b)];
    let rgb = channels(color);
    BASIC_COLORS
        .iter()
        .enumerate()
        .min_by(|(_, first), (_, second)| {
            color_distance(rgb, channels(**first))
                .total_cmp(&color_distance(rgb, channels(**second)))
        })
        .map_or(0, |(index, _)| index as u8)
}
