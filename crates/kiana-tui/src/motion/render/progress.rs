//! Render measured progress or a sweep when the total is unknown.

use super::*;

/// Render [`crate::motion::AnimationKind::AuroraProgress`] at exact terminal cell width `width`.
///
/// - When `progress` is `Some(ratio)` (total is known): renders a deterministic filled/unfilled
///   bar with the 4-stop Radiance Prism gradient (`#B4A0F4 → #829DF9 → #73C9F8 → #65D7C0`) in
///   `Dynamic`/`Cinematic` modes, single accent in `Minimal`/`Static`, and pure glyphs in
///   `NoColor`.
/// - When `progress` is `None` (total is unknown): renders a clean indeterminate sweep indicator
///   and **never fabricates a percentage or determinate progress ratio**.
pub fn render_aurora_progress(
    progress: Option<f32>,
    sample: MotionSample,
    width: usize,
    ctx: MotionRenderContext,
) -> String {
    if width == 0 {
        return String::new();
    }

    let intensity = min_intensity(ctx.intensity, sample.effective_intensity);

    match progress {
        Some(ratio) => determinate(ratio, sample, width, ctx, intensity),
        None => indeterminate(sample, width, ctx, intensity),
    }
}

fn determinate(
    ratio: f32,
    sample: MotionSample,
    width: usize,
    ctx: MotionRenderContext,
    intensity: MotionIntensity,
) -> String {
    let ratio = clamp_unit(ratio);
    let filled = ((ratio * width as f32).round() as usize).min(width);
    let filled_ch = if ctx.ascii_only { '#' } else { '━' };
    let empty_ch = if ctx.ascii_only { '-' } else { '─' };

    if !ctx.color_mode.allows_color() {
        let mut out = String::with_capacity(width * 3);
        for _ in 0..filled {
            out.push(filled_ch);
        }
        for _ in filled..width {
            out.push(empty_ch);
        }
        return out;
    }

    let mut out = String::with_capacity(width * 20);
    let mut last_color: Option<RgbColor> = None;

    for i in 0..width {
        let is_filled = i < filled;
        let ch = if is_filled { filled_ch } else { empty_ch };
        let color = if !is_filled {
            TRACK_MUTED_RGB
        } else {
            match intensity {
                MotionIntensity::Static | MotionIntensity::Minimal => RADIANCE_PRISM_STOPS[1].1,
                MotionIntensity::Dynamic | MotionIntensity::Cinematic => {
                    let base_pos = if width <= 1 {
                        0.0
                    } else {
                        i as f32 / (width - 1) as f32
                    };
                    // Subtle shimmer shift when animated; exact 0..1 ramp at phase 0.
                    let shimmer = if sample.progress > 0.0 {
                        (base_pos + sample.progress * 0.25) % 1.0
                    } else {
                        base_pos
                    };
                    sample_prism_gradient(shimmer)
                }
            }
        };
        if last_color != Some(color) {
            out.push_str(&ctx.color_mode.fg_ansi(color));
            last_color = Some(color);
        }
        out.push(ch);
    }
    out.push_str(ctx.color_mode.reset_fg());
    out
}

fn indeterminate(
    sample: MotionSample,
    width: usize,
    ctx: MotionRenderContext,
    intensity: MotionIntensity,
) -> String {
    let track_ch = if ctx.ascii_only { '-' } else { '─' };
    let comet_ch = if ctx.ascii_only { '=' } else { '━' };
    let band_len = (width / 4).clamp(1, 4).min(width);
    let max_start = width.saturating_sub(band_len);

    let start = if !intensity.is_animated() || max_start == 0 {
        max_start / 2
    } else {
        // Smooth ping-pong traversal so indeterminate indicator never snaps harshly.
        let p = clamp_unit(sample.progress);
        let ping_pong = 1.0 - (2.0 * p - 1.0).abs();
        ((ping_pong * max_start as f32).round() as usize).min(max_start)
    };
    let end = start + band_len;

    if !ctx.color_mode.allows_color() {
        let mut out = String::with_capacity(width * 3);
        for i in 0..width {
            out.push(if i >= start && i < end {
                comet_ch
            } else {
                track_ch
            });
        }
        return out;
    }

    let mut out = String::with_capacity(width * 20);
    let mut last_color: Option<RgbColor> = None;

    for i in 0..width {
        let in_band = i >= start && i < end;
        let ch = if in_band { comet_ch } else { track_ch };
        let color = if !in_band {
            TRACK_MUTED_RGB
        } else {
            match intensity {
                MotionIntensity::Static | MotionIntensity::Minimal => RADIANCE_PRISM_STOPS[2].1,
                MotionIntensity::Dynamic | MotionIntensity::Cinematic => {
                    let local = if band_len <= 1 {
                        sample.progress
                    } else {
                        (i - start) as f32 / (band_len - 1) as f32
                    };
                    sample_prism_gradient(local)
                }
            }
        };
        if last_color != Some(color) {
            out.push_str(&ctx.color_mode.fg_ansi(color));
            last_color = Some(color);
        }
        out.push(ch);
    }
    out.push_str(ctx.color_mode.reset_fg());
    out
}
