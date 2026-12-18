//! Resolve color support from explicit overrides, terminal capabilities and CI signals.

use super::*;

/// Canonical environment-derived color policy shared across CLI, config, extensions, and TUI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ColorPolicy {
    /// No explicit environment override; defer to terminal / TTY capability detection.
    #[default]
    Auto,
    /// Color explicitly enabled by a non-empty `FORCE_COLOR` other than `"0"` / `"false"`.
    Enabled,
    /// Color explicitly disabled by `FORCE_COLOR=0`/`false`, non-empty `NO_COLOR`, or `TERM=dumb`.
    Disabled,
}

impl ColorPolicy {
    /// Returns `true` when the environment policy permits emitting color (`Auto` or `Enabled`).
    pub const fn allows_color(self) -> bool {
        !matches!(self, Self::Disabled)
    }

    /// Returns `true` when color should be emitted given whether the target stream is a TTY.
    ///
    /// - [`Self::Enabled`] => `true` (forces color even on non-TTY streams).
    /// - [`Self::Disabled`] => `false`.
    /// - [`Self::Auto`] => `is_tty`.
    pub const fn allows_color_for_tty(self, is_tty: bool) -> bool {
        match self {
            Self::Enabled => true,
            Self::Disabled => false,
            Self::Auto => is_tty,
        }
    }
}

fn is_force_color_disabled(value: &OsStr) -> bool {
    value == OsStr::new("0") || value.eq_ignore_ascii_case(OsStr::new("false"))
}

/// Canonical color policy resolver matching `kiana-tui::theme::color_mode`.
///
/// Precedence:
/// 1. `FORCE_COLOR`: unset or empty falls through; `"0"` or `"false"` (ASCII case-insensitive)
///    yields [`ColorPolicy::Disabled`]; any other non-empty value (including `"1"`, `"2"`, `"3"`,
///    `"true"`, etc.) yields [`ColorPolicy::Enabled`] and overrides `NO_COLOR` / `TERM=dumb`.
/// 2. `NO_COLOR`: any non-empty value (per no-color.org) yields [`ColorPolicy::Disabled`].
///    An empty `NO_COLOR=""` is ignored.
/// 3. `TERM=dumb` (ASCII case-insensitive) yields [`ColorPolicy::Disabled`].
/// 4. Otherwise [`ColorPolicy::Auto`].
pub fn resolve_color_policy_from_env(
    mut read: impl FnMut(&str) -> Option<OsString>,
) -> ColorPolicy {
    if let Some(value) = read("FORCE_COLOR")
        && !value.is_empty()
    {
        return if is_force_color_disabled(&value) {
            ColorPolicy::Disabled
        } else {
            ColorPolicy::Enabled
        };
    }
    if read("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return ColorPolicy::Disabled;
    }
    if read("TERM").is_some_and(|term| term.to_string_lossy().eq_ignore_ascii_case("dumb")) {
        return ColorPolicy::Disabled;
    }
    ColorPolicy::Auto
}

/// Resolves the canonical [`ColorPolicy`] from the current process environment.
pub fn env_color_policy() -> ColorPolicy {
    resolve_color_policy_from_env(|name| std::env::var_os(name))
}

/// Returns `true` when the current process environment permits emitting color
/// (i.e. [`env_color_policy`] is not [`ColorPolicy::Disabled`]).
pub fn env_allows_color() -> bool {
    env_color_policy().allows_color()
}

/// Canonical CLI stdout color detection shared by CLI diagnostics and model resolver output.
///
/// Precedence:
/// 1. Non-empty `FORCE_COLOR` (`"0"` / `"false"` ASCII case-insensitive => disabled; any other
///    non-empty value => enabled, overriding `NO_COLOR`, `TERM=dumb`, argv flags, and TTY state).
/// 2. Explicit CLI flags before `--` (`--no-color` / `--no-colors` / `--color=false` /
///    `--color=never` => disabled; `--color` / `--colors` / `--color=true` / `--color=always` /
///    `--color=16m` / `--color=full` / `--color=truecolor` / `--color=256` => enabled).
/// 3. Canonical [`resolve_color_policy_from_env`] (`NO_COLOR` non-empty or `TERM=dumb` => disabled).
/// 4. Terminal / CI capability detection (Azure DevOps, stdout TTY, Windows, CI services,
///    `TEAMCITY_VERSION`, `COLORTERM`, `TERM`, `TERM_PROGRAM`).
pub fn cli_stdout_color_enabled() -> bool {
    cli_color_enabled_from(
        std::env::args_os(),
        |name| std::env::var_os(name),
        std::io::stdout().is_terminal(),
    )
}

pub(super) fn cli_color_enabled_from(
    arguments: impl IntoIterator<Item = OsString>,
    mut read: impl FnMut(&str) -> Option<OsString>,
    stdout_is_tty: bool,
) -> bool {
    if let Some(value) = read("FORCE_COLOR")
        && !value.is_empty()
    {
        return !is_force_color_disabled(&value);
    }

    let args: Vec<String> = arguments
        .into_iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let before_terminator = args
        .iter()
        .position(|argument| argument == "--")
        .map_or(args.as_slice(), |index| &args[..index]);
    let has_flag = |flag: &str| before_terminator.iter().any(|argument| argument == flag);

    if has_flag("--no-color")
        || has_flag("--no-colors")
        || has_flag("--color=false")
        || has_flag("--color=never")
    {
        return false;
    }
    if has_flag("--color")
        || has_flag("--colors")
        || has_flag("--color=true")
        || has_flag("--color=always")
        || has_flag("--color=16m")
        || has_flag("--color=full")
        || has_flag("--color=truecolor")
        || has_flag("--color=256")
    {
        return true;
    }

    match resolve_color_policy_from_env(&mut read) {
        ColorPolicy::Disabled => return false,
        ColorPolicy::Enabled => return true,
        ColorPolicy::Auto => {}
    }

    if env_key_present(&mut read, "TF_BUILD") && env_key_present(&mut read, "AGENT_NAME") {
        return true;
    }
    if !stdout_is_tty {
        return false;
    }
    if cfg!(windows) {
        return true;
    }
    if env_key_present(&mut read, "CI") {
        if ["GITHUB_ACTIONS", "GITEA_ACTIONS", "CIRCLECI"]
            .iter()
            .any(|name| env_key_present(&mut read, name))
        {
            return true;
        }
        if ["TRAVIS", "APPVEYOR", "GITLAB_CI", "BUILDKITE", "DRONE"]
            .iter()
            .any(|name| env_key_present(&mut read, name))
            || env_key_equals(&mut read, "CI_NAME", "codeship")
        {
            return true;
        }
        return false;
    }
    if let Some(version) = read("TEAMCITY_VERSION") {
        let version = version.to_string_lossy();
        return teamcity_supports_color(&version);
    }
    if env_key_equals(&mut read, "COLORTERM", "truecolor") {
        return true;
    }
    let term = read("TERM").map(|value| value.to_string_lossy().into_owned());
    if let Some(term) = term.as_deref()
        && matches!(term, "xterm-kitty" | "xterm-ghostty" | "wezterm")
    {
        return true;
    }
    if let Some(term_program) = read("TERM_PROGRAM") {
        let term_program = term_program.to_string_lossy();
        if term_program == "iTerm.app" || term_program == "Apple_Terminal" {
            return true;
        }
    }
    if let Some(term) = term.as_deref()
        && (term_has_256_color(term) || term_has_basic_color(term))
    {
        return true;
    }
    env_key_present(&mut read, "COLORTERM")
}

fn env_key_present(read: &mut impl FnMut(&str) -> Option<OsString>, name: &str) -> bool {
    read(name).is_some()
}

fn env_key_equals(
    read: &mut impl FnMut(&str) -> Option<OsString>,
    name: &str,
    expected: &str,
) -> bool {
    read(name).is_some_and(|value| value == expected)
}

/// `/^(?:9\.0*[1-9]\d*\.|\d{2,}\.)/`: TeamCity 9.1+ supports ANSI color.
fn teamcity_supports_color(version: &str) -> bool {
    if let Some(rest) = version.strip_prefix("9.") {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let number: String = rest.chars().take(digits).collect();
            let significant = number.trim_start_matches('0');
            return !significant.is_empty() && rest.as_bytes().get(digits) == Some(&b'.');
        }
        return false;
    }
    let leading_digits = version.bytes().take_while(u8::is_ascii_digit).count();
    leading_digits >= 2 && version.as_bytes().get(leading_digits) == Some(&b'.')
}

/// `/-256(?:color)?$/i`.
fn term_has_256_color(term: &str) -> bool {
    let lower = term.to_lowercase();
    lower.ends_with("-256") || lower.ends_with("-256color")
}

/// `/^screen|^xterm|^vt100|^vt220|^rxvt|color|ansi|cygwin|linux/i`.
fn term_has_basic_color(term: &str) -> bool {
    let lower = term.to_lowercase();
    lower.starts_with("screen")
        || lower.starts_with("xterm")
        || lower.starts_with("vt100")
        || lower.starts_with("vt220")
        || lower.starts_with("rxvt")
        || lower.contains("color")
        || lower.contains("ansi")
        || lower.contains("cygwin")
        || lower.contains("linux")
}
