//! Environment preferences for terminal color, motion, and cursor display.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fmt::Write as _;

use crate::colors::{BASIC_COLORS, color_distance, indexed_to_rgb, rgb_to_ansi256};
use crate::sanitizer::{control_string, csi};
use crate::terminal_colors::RgbColor;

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
}

impl AccessibilityCapabilities {
    /// `FORCE_COLOR` takes precedence over `NO_COLOR`. `KIANA_REDUCED_MOTION` overrides
    /// the generic motion preferences. `KIANA_ACCESSIBLE` also reduces motion.
    pub fn detect() -> Self {
        Self::from_env(|name| std::env::var_os(name))
    }

    fn from_env(mut read: impl FnMut(&str) -> Option<std::ffi::OsString>) -> Self {
        let color_policy = match read("FORCE_COLOR").as_deref() {
            Some(value) if value == OsStr::new("0") || value == OsStr::new("false") => {
                ColorPolicy::Disabled
            }
            Some(_) => ColorPolicy::Enabled,
            None if read("NO_COLOR").is_some_and(|value| !value.is_empty()) => {
                ColorPolicy::Disabled
            }
            None => ColorPolicy::Auto,
        };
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
        Self {
            color_policy,
            reduce_motion,
            prefer_hardware_cursor,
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

impl RenderColorMode {
    pub(crate) fn detect(policy: ColorPolicy) -> Self {
        Self::from_env(policy, |name| std::env::var_os(name))
    }

    fn from_env(
        policy: ColorPolicy,
        mut read: impl FnMut(&str) -> Option<std::ffi::OsString>,
    ) -> Self {
        let term = read("TERM").unwrap_or_default();
        let term = term.to_string_lossy().to_ascii_lowercase();
        if policy == ColorPolicy::Disabled || (term == "dumb" && policy == ColorPolicy::Auto) {
            return Self::Monochrome;
        }

        // A multiplexer can advertise fewer colors than the outer terminal.
        if read("TMUX").is_some_and(|value| !value.is_empty())
            || term.starts_with("tmux")
            || term.starts_with("screen")
        {
            return if term.contains("256color") || term.ends_with("-direct") {
                Self::Palette256
            } else {
                Self::Ansi16
            };
        }
        // Terminal.app supports 256 colors, but direct colors may still be advertised
        // by inherited environment variables.
        let term_program = read("TERM_PROGRAM").unwrap_or_default();
        if term_program.eq_ignore_ascii_case(OsStr::new("Apple_Terminal")) {
            return Self::Palette256;
        }

        let color_term = read("COLORTERM").unwrap_or_default();
        let direct = color_term.eq_ignore_ascii_case(OsStr::new("truecolor"))
            || color_term.eq_ignore_ascii_case(OsStr::new("24bit"))
            || term.ends_with("-direct");
        if term.ends_with("-16color")
            || (!direct
                && (term.starts_with("vt")
                    || matches!(
                        term.as_str(),
                        "ansi"
                            | "console"
                            | "cygwin"
                            | "dumb"
                            | "linux"
                            | "pcansi"
                            | "rxvt"
                            | "xterm"
                    )))
        {
            Self::Ansi16
        } else if !direct && term.ends_with("-256color") {
            Self::Palette256
        } else {
            Self::Unchanged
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
mod tests {
    use super::*;

    fn detect(vars: &[(&str, &str)]) -> AccessibilityCapabilities {
        AccessibilityCapabilities::from_env(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.into())
        })
    }

    #[test]
    fn environment_preferences_resolve_color_precedence_and_accessibility() {
        assert_eq!(
            detect(&[("NO_COLOR", "")]),
            AccessibilityCapabilities::default()
        );
        assert_eq!(
            detect(&[("NO_COLOR", "0")]).color_policy,
            ColorPolicy::Disabled
        );
        assert_eq!(
            detect(&[("NO_COLOR", "1"), ("FORCE_COLOR", "1")]).color_policy,
            ColorPolicy::Enabled
        );
        assert_eq!(
            detect(&[("FORCE_COLOR", "0")]).color_policy,
            ColorPolicy::Disabled
        );
        assert!(detect(&[("KIANA_REDUCED_MOTION", "true")]).reduce_motion);
        assert!(detect(&[("PREFERS_REDUCED_MOTION", "1")]).reduce_motion);
        assert!(detect(&[("REDUCE_MOTION", "1")]).reduce_motion);
        assert!(!detect(&[("REDUCE_MOTION", "0")]).reduce_motion);
        assert!(!detect(&[("KIANA_REDUCED_MOTION", "off"), ("REDUCED_MOTION", "1")]).reduce_motion);
        let accessible = detect(&[("KIANA_ACCESSIBLE", "1")]);
        assert!(accessible.prefer_hardware_cursor && accessible.reduce_motion);
    }

    #[test]
    fn color_filter_preserves_attributes_and_links() {
        let colored =
            "\x1b[1;38;2;0;1;2;4m中\x1b[48:5:42;91m\x1b]8;;https://example.com\x07文\x1b[0m";
        assert_eq!(
            RenderColorMode::Monochrome.filter_line(colored),
            "\x1b[1;4m中\x1b]8;;https://example.com\x07文\x1b[0m"
        );
        assert!(matches!(
            RenderColorMode::Unchanged.filter_line(colored),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn classic_terminal_profiles_cap_colors_even_with_a_truecolor_host() {
        use RenderColorMode::*;

        let cases = [
            ("xterm-kitty", "kitty", "", "truecolor", Unchanged),
            (
                "xterm-256color",
                "Apple_Terminal",
                "",
                "truecolor",
                Palette256,
            ),
            ("tmux-256color", "WezTerm", "/tmux", "truecolor", Palette256),
            ("screen", "WezTerm", "/tmux", "truecolor", Ansi16),
            ("screen", "Apple_Terminal", "/tmux", "truecolor", Ansi16),
            ("xterm-256color", "", "", "", Palette256),
            ("linux-16color", "", "", "truecolor", Ansi16),
            ("vt220", "", "", "", Ansi16),
            ("dumb", "", "", "truecolor", Monochrome),
        ];
        for (term, program, tmux, colorterm, expected) in cases {
            let mode = RenderColorMode::from_env(ColorPolicy::Auto, |name| {
                match name {
                    "TERM" => Some(term),
                    "TERM_PROGRAM" => Some(program),
                    "TMUX" => Some(tmux),
                    "COLORTERM" => Some(colorterm),
                    _ => None,
                }
                .map(Into::into)
            });
            assert_eq!(mode, expected, "{term} {program}");
        }
    }

    #[test]
    fn classic_color_output_quantizes_foreground_and_background_and_preserves_controls() {
        let line = concat!(
            "\x1b[?25l\x1b[1;38;2;255;0;0;48:2::0:0:255m中",
            "\x1b[4;38;5;46m文\x1b[7m字\x1b[27m\x1b[39;49m"
        );
        assert_eq!(
            RenderColorMode::Palette256.filter_line(line),
            "\x1b[?25l\x1b[1;38;5;196;48;5;21m中\x1b[4;38;5;46m文\x1b[7m字\x1b[27m\x1b[39;49m"
        );
        assert_eq!(
            RenderColorMode::Ansi16.filter_line(line),
            "\x1b[?25l\x1b[1;91;104m中\x1b[4;92m文\x1b[7m字\x1b[27m\x1b[39;49m"
        );
        assert_eq!(
            RenderColorMode::Monochrome.filter_line(line),
            "\x1b[?25l\x1b[1m中\x1b[4m文\x1b[7m字\x1b[27m"
        );
    }
}
