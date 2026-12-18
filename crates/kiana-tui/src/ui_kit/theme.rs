use std::sync::Arc;

use crate::theme::{TerminalColorMode, Theme, ThemeColor, current_theme};

/// Resolves styling without initializing or changing the host's global theme.
/// An absent theme means callers render plain text.
pub(crate) fn render_theme() -> Option<Arc<Theme>> {
    current_theme().filter(|theme| allows_color(theme))
}

pub(crate) fn allows_color(theme: &Theme) -> bool {
    allows_color_with_env_mode(theme, TerminalColorMode::from_environment())
}

fn allows_color_with_env_mode(theme: &Theme, env_mode: TerminalColorMode) -> bool {
    theme.terminal_color_mode().allows_color() && env_mode.allows_color()
}

pub(crate) fn theme_fg(color: ThemeColor, text: &str) -> String {
    render_theme().map_or_else(|| text.to_owned(), |theme| theme.fg(color, text))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;
    use crate::theme::list_available_themes;

    fn env_mode(vars: &[(&str, &str)]) -> TerminalColorMode {
        TerminalColorMode::from_env_reader(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    #[test]
    fn allows_color_delegates_to_canonical_terminal_color_mode() {
        let dark = &list_available_themes(&[]).themes[0];
        let theme = dark
            .resolve(Some(crate::TerminalColorMode::Truecolor))
            .expect("built-in theme");

        // Force-color enabled overrides NO_COLOR even when NO_COLOR=1 is present.
        assert_eq!(
            allows_color_with_env_mode(
                &theme,
                env_mode(&[("FORCE_COLOR", "1"), ("NO_COLOR", "1")])
            ),
            theme.terminal_color_mode().allows_color()
        );
        assert!(!allows_color_with_env_mode(
            &theme,
            env_mode(&[("FORCE_COLOR", "0"), ("COLORTERM", "truecolor")])
        ));
        assert!(!allows_color_with_env_mode(
            &theme,
            env_mode(&[("FORCE_COLOR", "false"), ("COLORTERM", "truecolor")])
        ));
        assert!(!allows_color_with_env_mode(
            &theme,
            env_mode(&[("NO_COLOR", "1")])
        ));
        assert!(!allows_color_with_env_mode(
            &theme,
            env_mode(&[("TERM", "dumb"), ("COLORTERM", "truecolor")])
        ));
        assert_eq!(
            allows_color_with_env_mode(
                &theme,
                env_mode(&[("NO_COLOR", ""), ("COLORTERM", "truecolor")])
            ),
            theme.terminal_color_mode().allows_color()
        );
    }
}
