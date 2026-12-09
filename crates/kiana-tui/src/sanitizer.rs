//! Sanitize untrusted terminal text before adding trusted UI control sequences.

use std::io::{self, Write};

use crate::terminal_colors::Terminal;

pub const TRUNCATION_MARKER: &str = "… [truncated]";
const RESET_SGR: &str = "\x1b[0m";
const CLOSE_LINK: &str = "\x1b]8;;\x1b\\";
pub(crate) const RESTORE_SCREEN: &str =
    "\x1b[?2026l\x1b[?7h\x1b[?1049l\x1b[?25h\x1b[?2004l\x1b[?1004l\x1b[?2031l\x1b[0m\x1b]8;;\x1b\\";
pub(crate) const RESTORE_MOUSE: &str =
    "\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SanitizeOptions {
    pub allow_sgr: bool,
    pub allow_hyperlinks: bool,
    pub preserve_newlines: bool,
    pub preserve_tabs: bool,
    /// Byte limit for each line's content, including any retained escape sequences.
    /// The truncation marker and any closing resets are appended outside this budget.
    pub max_line_bytes: usize,
}

impl Default for SanitizeOptions {
    fn default() -> Self {
        Self {
            allow_sgr: false,
            allow_hyperlinks: false,
            preserve_newlines: true,
            preserve_tabs: true,
            max_line_bytes: usize::MAX,
        }
    }
}

/// Sanitize individual titles and notification fields for embedding in program-generated OSC.
pub fn sanitize_single_line(input: &str) -> String {
    sanitize(
        input,
        SanitizeOptions {
            preserve_newlines: false,
            preserve_tabs: false,
            ..SanitizeOptions::default()
        },
    )
}

/// Remove controls and, if requested, preserve validated styling and hyperlinks.
/// Open styles and hyperlinks are closed before returning or truncating.
pub fn sanitize(input: &str, options: SanitizeOptions) -> String {
    let mut output = String::with_capacity(input.len().min(4096));
    let mut remaining = input;
    let mut line_bytes = 0;
    let mut truncated = false;
    let mut styled = SgrState::default();
    let mut link_open = false;
    while let Some(ch) = remaining.chars().next() {
        let start = remaining;
        remaining = &remaining[ch.len_utf8()..];
        let mut new_style = styled;
        let mut new_link = link_open;
        let token = match ch {
            '\x1b' if remaining.starts_with('[') => {
                let (body, final_byte, rest) = csi(&remaining[1..]);
                remaining = rest;
                if !options.allow_sgr || final_byte != Some(b'm') || !new_style.apply(body) {
                    continue;
                }
                &start[..start.len() - remaining.len()]
            }
            '\x1b' if remaining.starts_with(']') => {
                let (body, rest) = control_string(&remaining[1..], true);
                remaining = rest;
                let sequence = &start[..start.len() - remaining.len()];
                if !options.allow_hyperlinks || sequence.ends_with('\u{009c}') {
                    continue;
                }
                let Some(is_open) = body.and_then(osc8) else {
                    continue;
                };
                new_link = is_open;
                sequence
            }
            '\x1b' if remaining.starts_with(['P', 'X', '^', '_']) => {
                (_, remaining) = control_string(&remaining[1..], false);
                continue;
            }
            '\u{0090}' | '\u{0098}' | '\u{009d}' | '\u{009e}' | '\u{009f}' => {
                (_, remaining) = control_string(remaining, ch == '\u{009d}');
                continue;
            }
            '\u{009b}' => {
                (_, _, remaining) = csi(remaining);
                continue;
            }
            '\x1b' => {
                let intermediates = remaining
                    .bytes()
                    .take_while(|b| (0x20..=0x2f).contains(b))
                    .count();
                remaining = &remaining[intermediates..];
                if remaining.starts_with('\\')
                    || (intermediates > 0
                        && remaining.starts_with(|c: char| ('0'..='~').contains(&c)))
                {
                    remaining = &remaining[1..];
                }
                continue;
            }
            '\n' if options.preserve_newlines => {
                output.push('\n');
                line_bytes = 0;
                truncated = false;
                continue;
            }
            '\t' if options.preserve_tabs => &start[..1],
            ch if ch.is_control() || is_bidi_control(ch) => continue,
            _ => &start[..ch.len_utf8()],
        };
        if truncated {
            continue;
        }
        if token.len() > options.max_line_bytes - line_bytes {
            close_formatting(&mut output, &mut styled, &mut link_open);
            output.push_str(TRUNCATION_MARKER);
            truncated = true;
            continue;
        }
        line_bytes += token.len();
        output.push_str(token);
        styled = new_style;
        link_open = new_link;
    }
    close_formatting(&mut output, &mut styled, &mut link_open);
    output
}

fn close_formatting(output: &mut String, styled: &mut SgrState, link_open: &mut bool) {
    if *link_open {
        output.push_str(CLOSE_LINK);
        *link_open = false;
    }
    if styled.0 != 0 {
        output.push_str(RESET_SGR);
        *styled = SgrState::default();
    }
}

pub fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

// Return an unterminated sequence at the first byte that cannot belong to CSI.
pub(crate) fn csi(input: &str) -> (&str, Option<u8>, &str) {
    let len = input
        .bytes()
        .take_while(|b| (0x20..=0x3f).contains(b))
        .count();
    let rest = &input[len..];
    match rest.as_bytes().first().copied() {
        Some(byte @ 0x40..=0x7e) => (&input[..len], Some(byte), &rest[1..]),
        _ => (&input[..len], None, rest),
    }
}

pub(crate) fn control_string(input: &str, allow_bell: bool) -> (Option<&str>, &str) {
    for (index, ch) in input.char_indices() {
        let terminator_len = match ch {
            '\x07' if allow_bell => 1,
            '\u{009c}' => 2,
            '\x1b' if input.as_bytes().get(index + 1) == Some(&b'\\') => 2,
            _ => continue,
        };
        return (Some(&input[..index]), &input[index + terminator_len..]);
    }
    (None, "")
}

#[derive(Clone, Copy, Default)]
struct SgrState(u16);

impl SgrState {
    fn apply(&mut self, body: &str) -> bool {
        let mut params = body.split(';');
        while let Some(param) = params.next() {
            let code = if param.is_empty() {
                0
            } else if param.bytes().all(|byte| byte.is_ascii_digit()) {
                let Ok(code) = param.parse::<u8>() else {
                    return false;
                };
                code
            } else {
                return false;
            };
            let (flag, enabled) = match code {
                0 => {
                    self.0 = 0;
                    continue;
                }
                1 | 2 => (1 << 0, true),
                3 => (1 << 1, true),
                4 | 21 => (1 << 2, true),
                5 | 6 => (1 << 3, true),
                7..=9 => (1 << (code - 3), true),
                22..=25 => (1 << (code - 22), false),
                27..=29 => (1 << (code - 23), false),
                30..=37 | 90..=97 => (1 << 7, true),
                40..=47 | 100..=107 => (1 << 8, true),
                39 => (1 << 7, false),
                49 => (1 << 8, false),
                59 => (1 << 9, false),
                38 | 48 | 58 => {
                    let count = match params.next() {
                        Some("2") => 3,
                        Some("5") => 1,
                        _ => return false,
                    };
                    if !(0..count).all(|_| {
                        params.next().is_some_and(|value| {
                            value.bytes().all(|b| b.is_ascii_digit()) && value.parse::<u8>().is_ok()
                        })
                    }) {
                        return false;
                    }
                    (1 << (7 + (code - 38) / 10), true)
                }
                _ => return false,
            };
            if enabled {
                self.0 |= flag;
            } else {
                self.0 &= !flag;
            }
        }
        true
    }
}

/// Return whether the valid OSC 8 sequence opens or closes a hyperlink.
fn osc8(body: &str) -> Option<bool> {
    let (params, target) = body.strip_prefix("8;")?.split_once(';')?;
    if !params.is_empty() {
        let id = params.strip_prefix("id=")?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return None;
        }
    }
    if target.is_empty() {
        return Some(false);
    }
    is_safe_hyperlink(target).then_some(true)
}

fn is_safe_hyperlink(target: &str) -> bool {
    validated_url(target).is_some_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// Markdown constructs its own links from parsed syntax, including email links.
pub(crate) fn is_safe_markdown_hyperlink(target: &str) -> bool {
    validated_url(target).is_some_and(|url| matches!(url.scheme(), "http" | "https" | "mailto"))
}

fn validated_url(target: &str) -> Option<url::Url> {
    if target
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || is_bidi_control(ch))
    {
        return None;
    }
    url::Url::parse(target).ok()
}

/// Restore terminal display and input-reporting modes. Broken pipes are returned to the caller.
pub fn restore_terminal(output: &mut impl Write) -> io::Result<()> {
    output.write_all(RESTORE_SCREEN.as_bytes())?;
    output.write_all(RESTORE_MOUSE.as_bytes())?;
    output.flush()
}

/// Restore a running terminal when its owner exits or unwinds, including its original input mode.
#[must_use]
pub struct TerminalRestoreGuard<'a, T: Terminal + ?Sized> {
    terminal: &'a mut T,
}

impl<'a, T: Terminal + ?Sized> TerminalRestoreGuard<'a, T> {
    pub fn new(terminal: &'a mut T) -> Self {
        Self { terminal }
    }

    pub fn terminal(&mut self) -> &mut T {
        self.terminal
    }
}

impl<T: Terminal + ?Sized> Drop for TerminalRestoreGuard<'_, T> {
    fn drop(&mut self) {
        self.terminal.stop();
        self.terminal.write(RESTORE_SCREEN);
        self.terminal.write(RESTORE_MOUSE);
    }
}
