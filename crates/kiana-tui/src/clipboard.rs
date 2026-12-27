//! System clipboard writes and explicit terminal clipboard delivery status.

use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use crate::terminal_osc::{Multiplexer, env_present, query_tmux};

/// Result of a clipboard write. OSC 52 has no acknowledgement for a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardOutcome {
    Copied,
    SentOsc52Unconfirmed,
    Unavailable { reason: String },
}

const MAX_OSC52_BYTES: usize = 75_000;
const NATIVE_TIMEOUT: Duration = Duration::from_millis(750);

type ClipboardCommand = (&'static str, &'static [&'static str]);

fn native_commands(os: &str, env: &impl Fn(&str) -> bool) -> Vec<ClipboardCommand> {
    if os == "macos" {
        return vec![("pbcopy", &[])];
    }
    if os == "windows" {
        return vec![("clip.exe", &[])];
    }

    let mut commands: Vec<ClipboardCommand> = Vec::new();
    if env("WAYLAND_DISPLAY") || env("WAYLAND_SOCKET") {
        commands.push(("wl-copy", &["--type", "text/plain;charset=utf-8"]));
    }
    if env("DISPLAY") {
        commands.extend([
            ("xclip", &["-selection", "clipboard"][..]),
            ("xsel", &["--clipboard", "--input"][..]),
        ]);
    }
    if env("WSL_DISTRO_NAME") || env("WSL_INTEROP") {
        commands.push(("clip.exe", &[]));
    }
    commands
}

#[derive(Debug, PartialEq, Eq)]
enum TmuxClipboard<'a> {
    Passthrough,
    PaneOsc52,
    Client(&'a str),
}

fn tmux_clipboard(options: &str, iterm2: bool) -> TmuxClipboard<'_> {
    let mut fields = options.lines().next().unwrap_or_default().split('\t');
    let passthrough = fields.next().unwrap_or_default();
    let clipboard = fields.next().unwrap_or_default();
    let client = fields.next().unwrap_or_default();
    let features = fields.next().unwrap_or_default();
    if matches!(passthrough, "on" | "all") {
        TmuxClipboard::Passthrough
    } else if clipboard == "on" {
        TmuxClipboard::PaneOsc52
    } else if clipboard == "external"
        && !iterm2
        && !client.is_empty()
        && features.split(',').any(|feature| feature == "clipboard")
    {
        TmuxClipboard::Client(client)
    } else {
        TmuxClipboard::Passthrough
    }
}

fn send_osc52(
    text: &str,
    payload: &str,
    write_terminal: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<()> {
    let mut multiplexer = Multiplexer::detect();
    if multiplexer == Multiplexer::Tmux
        && let Some(options) = query_tmux(
            "#{allow-passthrough}\t#{set-clipboard}\t#{client_name}\t#{client_termfeatures}",
        )
    {
        let iterm2 = ["LC_TERMINAL", "TERM_PROGRAM"].iter().any(|key| {
            std::env::var(key).is_ok_and(|value| {
                matches!(value.to_ascii_lowercase().as_str(), "iterm2" | "iterm.app")
            })
        });
        match tmux_clipboard(&options, iterm2) {
            TmuxClipboard::Passthrough => {}
            TmuxClipboard::PaneOsc52 => multiplexer = Multiplexer::None,
            TmuxClipboard::Client(client) => {
                let deadline = Instant::now() + NATIVE_TIMEOUT;
                if run_native(
                    "tmux",
                    &["load-buffer", "-w", "-t", client, "-"],
                    text,
                    deadline,
                ) {
                    // This only confirms tmux accepted the request. The outer terminal has no ACK.
                    return Ok(());
                }
            }
        }
    }
    write_terminal(&multiplexer.osc(payload))
}

/// Try the local clipboard first and send OSC 52 when the local writer cannot confirm a copy.
/// The terminal sink should flush the sequence and propagate any I/O failure it can observe.
pub fn copy_text(
    text: &str,
    write_terminal: impl FnOnce(&str) -> io::Result<()>,
) -> ClipboardOutcome {
    copy_text_with(
        text,
        &native_commands(std::env::consts::OS, &env_present),
        std::env::var("TERM").is_ok_and(|term| term == "dumb"),
        run_native,
        |text, payload| send_osc52(text, payload, write_terminal),
    )
}

pub(crate) struct PreparedClipboardCopy {
    outcome: ClipboardOutcome,
    sequence: Option<String>,
}

impl PreparedClipboardCopy {
    /// Writes any prepared terminal escape where the terminal is owned.
    pub(crate) fn deliver(
        self,
        write_terminal: impl FnOnce(&str) -> io::Result<()>,
    ) -> ClipboardOutcome {
        match self.sequence.map(|sequence| write_terminal(&sequence)) {
            Some(Err(error)) => terminal_write_error(error),
            _ => self.outcome,
        }
    }
}

/// Runs native helper and tmux polling off the async executor and prepares any OSC fallback.
pub(crate) fn prepare_text_copy(
    runtime: &Handle,
    text: String,
) -> oneshot::Receiver<PreparedClipboardCopy> {
    let (send, result) = oneshot::channel();
    runtime.spawn_blocking(move || {
        let mut sequence = None;
        let outcome = copy_text(&text, |escape| {
            sequence = Some(escape.to_owned());
            Ok(())
        });
        let _ = send.send(PreparedClipboardCopy { outcome, sequence });
    });
    result
}

fn copy_text_with(
    text: &str,
    commands: &[ClipboardCommand],
    dumb_terminal: bool,
    mut run: impl FnMut(&str, &[&str], &str, Instant) -> bool,
    send: impl FnOnce(&str, &str) -> io::Result<()>,
) -> ClipboardOutcome {
    let deadline = Instant::now() + NATIVE_TIMEOUT;
    for &(program, args) in commands {
        if run(program, args, text, deadline) {
            return ClipboardOutcome::Copied;
        }
    }
    if dumb_terminal {
        return ClipboardOutcome::Unavailable {
            reason: "Clipboard unavailable in this terminal".into(),
        };
    }
    if text.len() > MAX_OSC52_BYTES {
        return ClipboardOutcome::Unavailable {
            reason: "Selection exceeds the terminal clipboard limit (75 KB)".into(),
        };
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    match send(text, &format!("52;c;{encoded}")) {
        Ok(()) => ClipboardOutcome::SentOsc52Unconfirmed,
        Err(error) => terminal_write_error(error),
    }
}

fn terminal_write_error(error: io::Error) -> ClipboardOutcome {
    ClipboardOutcome::Unavailable {
        reason: format!("Could not send to the terminal clipboard: {error}"),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "剪贴板程序需保留参数、stdin 与超时语义"
)]
fn run_native(program: &str, args: &[&str], text: &str, deadline: Instant) -> bool {
    if Instant::now() >= deadline {
        return false;
    }
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    // Pipe writes can block if a helper stops reading. The child deadline also bounds that case.
    let mut stdin = child.stdin.take().expect("piped child stdin");
    let input = if program == "clip.exe" {
        std::iter::once(0xfeff)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect()
    } else {
        text.as_bytes().to_vec()
    };
    let writer = std::thread::Builder::new().spawn(move || stdin.write_all(&input));

    if let Ok(writer) = writer {
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(status)) => {
                    while !writer.is_finished() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    return status.success()
                        && writer.is_finished()
                        && writer.join().is_ok_and(|result| result.is_ok());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break,
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_tools_are_tried_in_order_and_confirmation_stops_fallback() {
        let commands = native_commands("linux", &|key| {
            matches!(key, "WAYLAND_DISPLAY" | "DISPLAY" | "WSL_INTEROP")
        });
        let mut attempted = Vec::new();
        let outcome = copy_text_with(
            "中文",
            &commands,
            false,
            |program, _, text, _| {
                assert_eq!(text, "中文");
                attempted.push(program.to_owned());
                program == "clip.exe"
            },
            |_, _| panic!("confirmed native copy must bypass OSC 52"),
        );
        assert_eq!(outcome, ClipboardOutcome::Copied);
        assert_eq!(attempted, ["wl-copy", "xclip", "xsel", "clip.exe"]);
        assert_eq!(native_commands("macos", &|_| false)[0].0, "pbcopy");
        assert_eq!(native_commands("windows", &|_| false)[0].0, "clip.exe");
    }

    #[test]
    fn osc_delivery_never_confirms_copy() {
        let mut sent = String::new();
        let outcome = copy_text_with(
            "中文",
            &[],
            false,
            |_, _, _, _| false,
            |_, payload| {
                sent.push_str(&Multiplexer::Tmux.osc(payload));
                Ok(())
            },
        );
        assert_eq!(outcome, ClipboardOutcome::SentOsc52Unconfirmed);
        assert_eq!(sent, "\x1bPtmux;\x1b\x1b]52;c;5Lit5paH\x1b\x1b\\\x1b\\");

        let outcome = copy_text_with(
            "中文",
            &[],
            false,
            |_, _, _, _| false,
            |_, _| Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        );
        assert!(matches!(outcome, ClipboardOutcome::Unavailable { .. }));
    }

    #[test]
    fn tmux_routes_according_to_passthrough_and_clipboard_capabilities() {
        assert_eq!(
            tmux_clipboard("on\texternal\t/dev/pts/2\tclipboard", false),
            TmuxClipboard::Passthrough
        );
        assert_eq!(
            tmux_clipboard("off\ton\t/dev/pts/2\tclipboard", false),
            TmuxClipboard::PaneOsc52
        );
        let external = "off\texternal\t/dev/pts/2\tRGB,clipboard";
        assert_eq!(
            tmux_clipboard(external, false),
            TmuxClipboard::Client("/dev/pts/2")
        );
        assert_eq!(tmux_clipboard(external, true), TmuxClipboard::Passthrough);
        assert_eq!(
            tmux_clipboard("off\texternal\t/dev/pts/2\tRGB", false),
            TmuxClipboard::Passthrough
        );
    }

    #[test]
    fn oversized_selections_and_dumb_terminals_do_not_receive_osc52() {
        for (text, dumb) in [("中".repeat(25_001), false), ("text".into(), true)] {
            assert!(matches!(
                copy_text_with(
                    &text,
                    &[],
                    dumb,
                    |_, _, _, _| false,
                    |_, _| panic!("unexpected OSC 52"),
                ),
                ClipboardOutcome::Unavailable { .. }
            ));
        }
    }
}
