//! Environment preferences for terminal color, motion, ASCII fallback, and cursor display.

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;

use crate::colors::{BASIC_COLORS, color_distance, indexed_to_rgb, rgb_to_ansi256};
use crate::sanitizer::{control_string, csi};
use crate::terminal_colors::RgbColor;
use crate::theme::color_mode::{
    ForceColorDirective, TerminalColorMode, detect_depth_from_env, parse_force_color,
    resolve_color_policy_from_env,
};

thread_local! {
    static ASCII_ONLY_OVERRIDE: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Explicitly override ASCII-only fallback rendering on the current thread.
///
/// Passing `Some(true)` forces ASCII fallback glyphs regardless of environment variables;
/// `Some(false)` forces Unicode glyphs; `None` restores environment detection
/// (`KIANA_ASCII` / `TERM=dumb`).
pub fn set_ascii_only_override(enabled: Option<bool>) {
    ASCII_ONLY_OVERRIDE.with(|cell| cell.set(enabled));
}

/// Returns whether ASCII-only fallback rendering is active on the current thread.
pub fn is_ascii_only() -> bool {
    if let Some(overridden) = ASCII_ONLY_OVERRIDE.with(Cell::get) {
        return overridden;
    }
    ascii_only_from_env(|name| std::env::var_os(name))
}

fn ascii_only_from_env(mut read: impl FnMut(&str) -> Option<OsString>) -> bool {
    if let Some(value) = read("KIANA_ASCII")
        && !value.is_empty()
    {
        return enabled(&value);
    }
    read("TERM").is_some_and(|term| term.to_string_lossy().eq_ignore_ascii_case("dumb"))
}

/// Color preference applied by both screen renderers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ColorPolicy {
    #[default]
    Auto,
    Enabled,
    Disabled,
}

/// User-selected accessibility preferences. Read once when creating a screen or loader.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AccessibilityCapabilities {
    pub color_policy: ColorPolicy,
    pub reduce_motion: bool,
    pub prefer_hardware_cursor: bool,
    pub ascii_only: bool,
}

impl AccessibilityCapabilities {
    /// `FORCE_COLOR` takes precedence over `NO_COLOR` and `TERM=dumb`.
    /// `KIANA_REDUCED_MOTION` overrides the generic motion preferences.
    /// `KIANA_ACCESSIBLE` also reduces motion.
    /// `KIANA_ASCII` (or `TERM=dumb`, or [`set_ascii_only_override`]) enables ASCII fallback glyphs.
    pub fn detect() -> Self {
        let mut caps = Self::from_env(|name| std::env::var_os(name));
        if let Some(overridden) = ASCII_ONLY_OVERRIDE.with(Cell::get) {
            caps.ascii_only = overridden;
        }
        caps
    }

    /// Returns whether color output is permitted by the resolved policy.
    pub const fn allows_color(self) -> bool {
        !matches!(self.color_policy, ColorPolicy::Disabled)
    }

    fn from_env(mut read: impl FnMut(&str) -> Option<OsString>) -> Self {
        let color_policy = resolve_color_policy_from_env(&mut read);
        let prefer_hardware_cursor = read("KIANA_ACCESSIBLE").as_deref().is_some_and(enabled);
        let reduce_motion = prefer_hardware_cursor
            || read("KIANA_REDUCED_MOTION").as_deref().map_or_else(
                || {
                    ["REDUCED_MOTION", "PREFERS_REDUCED_MOTION", "REDUCE_MOTION"]
                        .into_iter()
                        .any(|name| read(name).as_deref().is_some_and(enabled))
                },
                enabled,
            );
        let ascii_only = ascii_only_from_env(&mut read);
        Self {
            color_policy,
            reduce_motion,
            prefer_hardware_cursor,
            ascii_only,
        }
    }
}

fn enabled(value: &OsStr) -> bool {
    !value.is_empty()
        && value != OsStr::new("0")
        && !value.eq_ignore_ascii_case(OsStr::new("false"))
        && !value.eq_ignore_ascii_case(OsStr::new("off"))
}

/// An output cap for already styled component text. Theme styles may have been generated
/// elsewhere, so enforce the cap on both screens before emitting a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RenderColorMode {
    Monochrome,
    Ansi16,
    Palette256,
    Unchanged,
}

impl From<TerminalColorMode> for RenderColorMode {
    fn from(mode: TerminalColorMode) -> Self {
        match mode {
            TerminalColorMode::NoColor => Self::Monochrome,
            TerminalColorMode::Ansi16 => Self::Ansi16,
            TerminalColorMode::Palette256 => Self::Palette256,
            TerminalColorMode::Truecolor => Self::Unchanged,
        }
    }
}

impl RenderColorMode {
    pub(crate) fn detect(policy: ColorPolicy) -> Self {
        Self::from_env(policy, |name| std::env::var_os(name))
    }

    fn from_env(policy: ColorPolicy, mut read: impl FnMut(&str) -> Option<OsString>) -> Self {
        match policy {
            ColorPolicy::Disabled => Self::Monochrome,
            ColorPolicy::Enabled => match parse_force_color(read("FORCE_COLOR").as_deref()) {
                Some(ForceColorDirective::Depth(mode)) => mode.into(),
                _ => detect_depth_from_env(read).into(),
            },
            ColorPolicy::Auto => TerminalColorMode::from_env_reader(read).into(),
        }
    }

    pub(crate) fn filter_line(self, line: &str) -> Cow<'_, str> {
        if self == Self::Unchanged || !line.contains("\x1b[") {
            return Cow::Borrowed(line);
        }
        let mut result = String::with_capacity(line.len());
        let mut remaining = line;
        while let Some(start) = remaining.find('\x1b') {
            result.push_str(&remaining[..start]);
            let escape = &remaining[start..];
            let body = &escape[1..];
            if let Some(csi_body) = body.strip_prefix('[') {
                let (parameters, final_byte, rest) = csi(csi_body);
                if final_byte == Some(b'm') {
                    self.append_sgr(&mut result, parameters);
                } else {
                    result.push_str(&escape[..escape.len() - rest.len()]);
                }
                remaining = rest;
            } else if let Some(kind @ (']' | 'P' | 'X' | '^' | '_')) = body.chars().next() {
                let (_, rest) = control_string(&body[1..], matches!(kind, ']' | '_'));
                result.push_str(&escape[..escape.len() - rest.len()]);
                remaining = rest;
            } else {
                result.push('\x1b');
                remaining = body;
            }
        }
        result.push_str(remaining);
        Cow::Owned(result)
    }

    fn append_sgr(self, output: &mut String, parameters: &str) {
        let sgr_start = output.len();
        let mut fields = parameters.split(';');
        while let Some(field) = fields.next() {
            let (name, arguments) = field
                .split_once(':')
                .map_or((field, None), |(name, arguments)| (name, Some(arguments)));
            let code = name.parse::<u8>();
            if let Ok(code @ (38 | 48 | 58)) = code {
                let color = if let Some(arguments) = arguments {
                    ExtendedColor::parse(&mut arguments.split(':'), true)
                } else {
                    ExtendedColor::parse(&mut fields, false)
                };
                self.append_extended(output, sgr_start, code, color);
            } else if !(self == Self::Monochrome
                && matches!(code, Ok(30..=37 | 39..=47 | 49 | 59 | 90..=97 | 100..=107)))
            {
                sgr_separator(output, sgr_start);
                output.push_str(field);
            }
        }
        if output.len() != sgr_start {
            output.push('m');
        }
    }

    fn append_extended(
        self,
        output: &mut String,
        sgr_start: usize,
        channel: u8,
        color: Option<ExtendedColor>,
    ) {
        let Some(color) = color else { return };
        match self {
            Self::Ansi16 if channel != 58 => {
                let index = match color {
                    ExtendedColor::Indexed(index @ 0..=15) => index,
                    ExtendedColor::Indexed(index) => nearest_ansi16(indexed_to_rgb(index)),
                    ExtendedColor::Rgb(rgb) => nearest_ansi16(rgb),
                };
                let base = match (channel == 48, index >= 8) {
                    (false, false) => 30,
                    (false, true) => 90,
                    (true, false) => 40,
                    (true, true) => 100,
                };
                sgr_separator(output, sgr_start);
                let _ = write!(output, "{}", base + index % 8);
            }
            Self::Palette256 => {
                let index = match color {
                    ExtendedColor::Indexed(index) => u16::from(index),
                    ExtendedColor::Rgb(RgbColor { r, g, b }) => {
                        rgb_to_ansi256([f64::from(r), f64::from(g), f64::from(b)])
                    }
                };
                sgr_separator(output, sgr_start);
                let _ = write!(output, "{channel};5;{index}");
            }
            _ => {}
        }
    }
}

fn sgr_separator(output: &mut String, sgr_start: usize) {
    if sgr_start == output.len() {
        output.push_str("\x1b[");
    } else {
        output.push(';');
    }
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

enum ExtendedColor {
    Rgb(RgbColor),
    Indexed(u8),
}

impl ExtendedColor {
    fn parse<'a>(values: &mut impl Iterator<Item = &'a str>, colon_form: bool) -> Option<Self> {
        match values.next()? {
            "5" => Some(Self::Indexed(values.next()?.parse().ok()?)),
            "2" => {
                let first = values.next()?;
                let second = values.next()?;
                let third = values.next()?;
                // A colon-form direct color can include a leading color-space field.
                let (r, g, b) = if let Some(fourth) = colon_form.then(|| values.next()).flatten() {
                    (second, third, fourth)
                } else {
                    (first, second, third)
                };
                Some(Self::Rgb(RgbColor {
                    r: r.parse().ok()?,
                    g: g.parse().ok()?,
                    b: b.parse().ok()?,
                }))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "accessibility/tests.rs"]
mod tests;
