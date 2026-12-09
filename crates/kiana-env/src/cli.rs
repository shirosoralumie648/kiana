//! Entry points for remote deployment and troubleshooting.

use crate::{VERSION, doctor, session_loop};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};

const HELP: &str = "Remote execution daemon for Kiana

Usage: kiana-env <COMMAND>

Commands:
  serve --token <hex>  Start a stdin/stdout protocol session with a client-provided token
    --silence-timeout-ms <ms>   Set the connected heartbeat timeout (default 30000)
    --detach                  Keep a disconnected session on the host (Unix)
    --keepalive-grace-ms <ms>   Set detached retention (default 120000)
    --resume-session <path>     Reattach to a session's private directory (Unix)
  doctor              Report host capabilities and check temporary directory writes (JSON)

Options:
  -h, --help           Print help
  -V, --version        Print version

Environment:
  SHELL                Default interactive shell on Unix (falls back to /bin/sh)
  COMSPEC              Default interactive shell on Windows (falls back to cmd.exe)
  TMPDIR, TMP, TEMP    Temporary directory overrides (platform-specific priority)";

const USAGE: &str = "Usage: kiana-env <serve --token <hex> | doctor | --help | --version>";
const TOKEN_GUIDANCE: &str = "Check that the launch command and any SSH wrapper forward the client-provided token unchanged.";
const TOKEN_MISSING: &str = "Missing --token value. Start with `kiana-env serve --token <hex>`.";
const TOKEN_INVALID: &str = "Invalid --token value. Use non-empty ASCII hexadecimal digits.";
const TOKEN_CONFLICT: &str = "Conflicting --token values. Supply a single token for the session.";

pub(super) fn run(mut args: impl Iterator<Item = OsString>) -> i32 {
    let command = args.next();
    let result = match command.as_deref().and_then(OsStr::to_str) {
        Some("serve") => return serve(args),
        #[cfg(unix)]
        Some("--detached-worker") => match (millis(args.next()), millis(args.next())) {
            (Ok(silence), Ok(grace)) => crate::detached::worker(silence, grace),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid detached worker timeouts",
            )),
        },
        Some("-h" | "--help") => writeln!(io::stdout().lock(), "{HELP}"),
        Some("-V" | "--version") => writeln!(io::stdout().lock(), "kiana-env {VERSION}"),
        Some("doctor") => writeln!(io::stdout().lock(), "{:#}", doctor::report()),
        _ => {
            let _ = writeln!(
                io::stderr().lock(),
                "{USAGE}\nRun `kiana-env --help` for details."
            );
            return 2;
        }
    };
    report_io_error(result)
}

fn serve(args: impl Iterator<Item = OsString>) -> i32 {
    match ServeArgs::parse(args) {
        Ok(args) => report_io_error(args.run()),
        Err(message) => {
            let _ = writeln!(io::stderr().lock(), "kiana-env: {message} {TOKEN_GUIDANCE}");
            2
        }
    }
}

fn report_io_error(result: io::Result<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "kiana-env: {error}");
            1
        }
    }
}

#[derive(Default)]
struct ServeArgs {
    token: String,
    detach: bool,
    resume_session: Option<std::path::PathBuf>,
    silence_ms: Option<u64>,
    keepalive_ms: Option<u64>,
}

fn millis(arg: Option<OsString>) -> Result<u64, &'static str> {
    arg.and_then(|value| value.to_str()?.parse::<u64>().ok())
        .filter(|value| (1..=86_400_000).contains(value))
        .ok_or("The timeout must be an integer between 1 and 86400000 milliseconds.")
}

impl ServeArgs {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, &'static str> {
        let mut options = Self::default();
        // Preserve tolerance for unknown launcher arguments.
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--token") => {
                    let value = args.next().ok_or(TOKEN_MISSING)?;
                    if value == "--token" {
                        return Err(TOKEN_MISSING);
                    }
                    let value = value.into_string().map_err(|_| TOKEN_INVALID)?;
                    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        return Err(TOKEN_INVALID);
                    }
                    if !options.token.is_empty() && options.token != value {
                        return Err(TOKEN_CONFLICT);
                    }
                    options.token = value;
                }
                Some("--detach") => options.detach = true,
                Some("--resume-session") => {
                    let path = args
                        .next()
                        .map(std::path::PathBuf::from)
                        .filter(|path| path.is_absolute())
                        .ok_or("--resume-session requires an absolute path from hello.")?;
                    options.resume_session = Some(path);
                }
                Some("--silence-timeout-ms") => options.silence_ms = Some(millis(args.next())?),
                Some("--keepalive-grace-ms") => options.keepalive_ms = Some(millis(args.next())?),
                _ => {}
            }
        }
        if options.token.is_empty() {
            return Err(TOKEN_MISSING);
        }
        if options.resume_session.is_some()
            && (options.detach || options.silence_ms.is_some() || options.keepalive_ms.is_some())
        {
            return Err("--resume-session uses the running session's existing timeouts.");
        }
        Ok(options)
    }

    fn run(self) -> io::Result<()> {
        let silence = self.silence_ms.unwrap_or(session_loop::SILENCE_LIMIT_MS);
        if self.detach || self.resume_session.is_some() {
            #[cfg(unix)]
            return match self.resume_session {
                Some(path) => crate::detached::relay(&self.token, &path),
                None => crate::detached::launch(
                    &self.token,
                    silence,
                    self.keepalive_ms.unwrap_or(120_000),
                ),
            };
            #[cfg(not(unix))]
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "detached sessions require Unix",
            ));
        }
        session_loop::serve(
            &self.token,
            self.silence_ms.or(self.keepalive_ms).unwrap_or(silence),
        )
    }
}
