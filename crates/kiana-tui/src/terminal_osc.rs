//! Formatting and routing for terminal OSC messages.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::sanitizer::sanitize_single_line;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Multiplexer {
    None,
    Tmux,
    Screen,
}

pub(crate) fn env_present(key: &str) -> bool {
    std::env::var_os(key).is_some_and(|value| !value.is_empty())
}

impl Multiplexer {
    pub(crate) fn detect() -> Self {
        if env_present("TMUX") {
            Self::Tmux
        } else if env_present("STY") {
            Self::Screen
        } else {
            Self::None
        }
    }

    pub(crate) fn osc(self, payload: &str) -> String {
        match self {
            Self::None => format!("\x1b]{payload}\x1b\\"),
            Self::Tmux => format!("\x1bPtmux;\x1b\x1b]{payload}\x1b\x1b\\\x1b\\"),
            // Screen ends its DCS at the first ST. Put the inner OSC terminator inside the DCS.
            Self::Screen => format!("\x1bP\x1b]{payload}\x07\x1b\\"),
        }
    }
}

pub(crate) use kiana_core::terminal_capabilities::query_tmux;

#[derive(Debug, PartialEq, Eq)]
enum NotificationProtocol {
    Osc9,
    Osc99,
    Osc777,
}

fn notification_protocol(
    term: &str,
    program: &str,
    env: impl Fn(&str) -> bool,
) -> NotificationProtocol {
    if term.contains("kitty") || program == "kitty" || env("KITTY_WINDOW_ID") {
        NotificationProtocol::Osc99
    } else if ["ghostty", "vte", "foot", "rxvt"]
        .iter()
        .any(|name| term.contains(name) || program.contains(name))
        || env("VTE_VERSION")
        || env("GHOSTTY_RESOURCES_DIR")
    {
        NotificationProtocol::Osc777
    } else {
        NotificationProtocol::Osc9
    }
}

/// Select the notification protocol from the terminal profile and silence terminal bells.
pub fn format_terminal_notification(title: &str, body: &str) -> String {
    let term = std::env::var("TERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let program = std::env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mode = std::env::var("KIANA_NOTIFICATIONS").unwrap_or_default();
    if term == "dumb"
        || matches!(
            mode.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false"
        )
    {
        return String::new();
    }
    let multiplexer = Multiplexer::detect();
    let profile = if multiplexer == Multiplexer::Tmux {
        query_tmux("#{client_termname}")
            .map(|client| notification_protocol(&client.to_ascii_lowercase(), "", |_| false))
    } else {
        None
    };
    let protocol = profile
        .filter(|protocol| *protocol != NotificationProtocol::Osc9)
        .unwrap_or_else(|| notification_protocol(&term, &program, env_present));
    format_notification(protocol, multiplexer, title, body)
}

fn format_notification(
    protocol: NotificationProtocol,
    multiplexer: Multiplexer,
    title: &str,
    body: &str,
) -> String {
    let title = sanitize_single_line(title);
    let body = sanitize_single_line(body);
    match protocol {
        NotificationProtocol::Osc9 => {
            let title = title.replace(';', "；");
            multiplexer.osc(&format!("9;{title}: {body}"))
        }
        NotificationProtocol::Osc777 => {
            let title = title.replace(';', "；");
            multiplexer.osc(&format!("777;notify;{title};{body}"))
        }
        NotificationProtocol::Osc99 => {
            // Screen cannot carry the ST terminator required by Kitty in its DCS.
            if multiplexer == Multiplexer::Screen {
                return String::new();
            }
            static NOTIFICATION_ID: AtomicU64 = AtomicU64::new(0);
            let id = format!(
                "kiana-{}-{}",
                std::process::id(),
                NOTIFICATION_ID.fetch_add(1, Ordering::Relaxed)
            );
            let title = &title[..title.floor_char_boundary(2048)];
            let body = &body[..body.floor_char_boundary(2048)];
            let header = multiplexer.osc(&format!("99;i={id}:d=0;{title}"));
            let content = multiplexer.osc(&format!("99;i={id}:p=body:s=c2lsZW50;{body}"));
            header + &content
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_legacy_and_desktop_notification_without_bell() {
        assert_eq!(
            format_notification(
                NotificationProtocol::Osc9,
                Multiplexer::None,
                "ki\x1bana",
                "a\x07b\nc\rd"
            ),
            "\x1b]9;kiana: abcd\x1b\\"
        );
        assert_eq!(
            notification_protocol("xterm-256color", "ghostty", |_| false),
            NotificationProtocol::Osc777
        );
        assert_eq!(
            format_notification(
                NotificationProtocol::Osc777,
                Multiplexer::Tmux,
                "题;目",
                "正文;保留"
            ),
            "\x1bPtmux;\x1b\x1b]777;notify;题；目;正文;保留\x1b\x1b\\\x1b\\"
        );
    }

    #[test]
    fn formats_kitty_title_and_silent_body_in_separate_tmux_frames() {
        assert_eq!(
            notification_protocol("tmux-256color", "", |name| name == "KITTY_WINDOW_ID"),
            NotificationProtocol::Osc99
        );
        let notification = format_notification(
            NotificationProtocol::Osc99,
            Multiplexer::Tmux,
            "Build",
            "Complete",
        );
        let frames: Vec<_> = notification
            .split("\x1bPtmux;\x1b\x1b]99;i=")
            .skip(1)
            .collect();
        assert_eq!(frames.len(), 2);
        let (first_id, title) = frames[0].split_once(':').unwrap();
        let (second_id, body) = frames[1].split_once(':').unwrap();
        assert_eq!(first_id, second_id);
        assert_eq!(title, "d=0;Build\x1b\x1b\\\x1b\\");
        assert_eq!(body, "p=body:s=c2lsZW50;Complete\x1b\x1b\\\x1b\\");
    }
}
