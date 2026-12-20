//! Command-line parsing for serving the host, printing its schema, and running diagnostics.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

pub(crate) const DEFAULT_TOKEN_ENV: &str = "KIANA_HOST_TOKEN";
// Existing integrations use this stdio protocol name in their launch arguments.
const STDIO_PROTOCOL_ARG: &str = stringify!(wp21);

pub(crate) fn usage() -> String {
    format!(
        concat!(
            "Usage: kiana-host [--protocol {}] --session <path> [--token-env <VAR>] [--log <path>] [--cwd <path>] [--offline] [--no-extensions]",
            "\n       kiana-host --protocol acp [--cwd <path>] [--log <path>] [--offline] [--no-extensions]",
            "\n       kiana-host pm [--listen 127.0.0.1:8788]",
            "\n       kiana-host --print-schema",
            "\n       kiana-host --protocol http [--listen 127.0.0.1:0] [--token-env <VAR>] [--print-ready-json] [--cwd <path>] [--log <path>] [--offline] [--no-extensions]",
        ),
        STDIO_PROTOCOL_ARG
    )
}

pub(crate) enum Command {
    Serve(Options),
    Help,
    Version,
    PrintSchema,
    DualClientFixture(PathBuf),
}

pub(crate) struct Options {
    pub protocol: Protocol,
    pub cwd: Option<PathBuf>,
    pub token_env: String,
    pub log: Option<PathBuf>,
    pub offline: bool,
    pub no_extensions: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Protocol {
    Wp21 {
        session: PathBuf,
    },
    Acp,
    Http {
        listen: SocketAddr,
        print_ready: bool,
    },
}

pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, &'static str> {
    let mut args = args.into_iter();
    let mut session = None;
    let mut cwd = None;
    let mut token_env = None;
    let mut log = None;
    let mut fixture = None;
    let mut information = None;
    let mut protocol = None;
    let mut listen = None;
    let mut print_ready = false;
    let mut offline = false;
    let mut no_extensions = false;
    while let Some(flag) = args.next() {
        let slot = match flag.to_str() {
            Some("--session") => &mut session,
            Some("--cwd") => &mut cwd,
            Some("--token-env") => &mut token_env,
            Some("--log") => &mut log,
            Some("--protocol") => &mut protocol,
            Some("--listen") => &mut listen,
            Some("--dual-client-fixture") => &mut fixture,
            Some(value @ ("--offline" | "--no-extensions" | "--print-ready-json")) => {
                let enabled = match value {
                    "--offline" => &mut offline,
                    "--print-ready-json" => &mut print_ready,
                    _ => &mut no_extensions,
                };
                if std::mem::replace(enabled, true) {
                    return Err("duplicate option");
                }
                continue;
            }
            Some("--print-schema") => {
                information = Some(Command::PrintSchema);
                continue;
            }
            Some("--help" | "-h") => {
                information = Some(Command::Help);
                continue;
            }
            Some("--version" | "-V") => {
                information = Some(Command::Version);
                continue;
            }
            _ => return Err("unknown argument"),
        };
        if slot.is_some() {
            return Err("duplicate option");
        }
        *slot = Some(
            args.next()
                .filter(|arg| !arg.is_empty() && !arg.as_encoded_bytes().starts_with(b"--"))
                .ok_or("missing option value")?,
        );
    }
    if let Some(information) = information {
        return Ok(information);
    }
    if let Some(path) = fixture {
        return Ok(Command::DualClientFixture(path.into()));
    }
    let protocol = protocol.as_deref().map(|value| value.to_str());
    if protocol != Some(Some("http")) && (listen.is_some() || print_ready) {
        return Err("--listen and --print-ready-json require --protocol http");
    }
    let protocol = match protocol {
        None | Some(Some(STDIO_PROTOCOL_ARG)) => Protocol::Wp21 {
            session: session.ok_or("--session is required")?.into(),
        },
        Some(Some("acp")) if session.is_none() && token_env.is_none() => Protocol::Acp,
        Some(Some("acp")) => return Err("--session and --token-env are unavailable in ACP mode"),
        Some(Some("http")) if session.is_none() => Protocol::Http {
            listen: loopback_addr(listen.as_deref())?,
            print_ready,
        },
        Some(Some("http")) => return Err("--session is unavailable in HTTP mode"),
        Some(_) => return Err("invalid --protocol value"),
    };
    let token_env = token_env
        .unwrap_or_else(|| DEFAULT_TOKEN_ENV.into())
        .into_string()
        .map_err(|_| "invalid token environment variable name")?;
    if token_env.contains(['=', '\0']) {
        return Err("invalid token environment variable name");
    }
    Ok(Command::Serve(Options {
        protocol,
        cwd: cwd.map(PathBuf::from),
        token_env,
        log: log.map(PathBuf::from),
        offline,
        no_extensions,
    }))
}

fn loopback_addr(value: Option<&std::ffi::OsStr>) -> Result<SocketAddr, &'static str> {
    let listen = match value {
        Some(value) => value
            .to_str()
            .and_then(|value| value.parse::<SocketAddr>().ok())
            .ok_or("--listen requires a loopback IP address and port")?,
        None => SocketAddr::from(([127, 0, 0, 1], 0)),
    };
    listen
        .ip()
        .is_loopback()
        .then_some(listen)
        .ok_or("--listen requires a loopback IP address and port")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str]) -> Options {
        match parse(args.iter().map(OsString::from)).ok() {
            Some(Command::Serve(options)) => options,
            _ => panic!("expected serve options"),
        }
    }

    #[test]
    fn startup_uses_environment_unless_flags_are_explicit() {
        let default = options(&["--session", "session.jsonl"]);
        assert!(!default.offline);
        assert!(!default.no_extensions);
        let explicit = options(&["--session", "session.jsonl", "--offline", "--no-extensions"]);
        assert!(explicit.offline);
        assert!(explicit.no_extensions);
    }

    #[test]
    fn acp_is_selected_without_a_wp21_session() {
        assert_eq!(options(&["--protocol", "acp"]).protocol, Protocol::Acp);
        for invalid in [
            &["--protocol", "invalid"][..],
            &["--protocol", "acp", "--session", "session.jsonl"],
            &["--protocol", "acp", "--offline", "--offline"],
        ] {
            assert!(parse(invalid.iter().map(OsString::from)).is_err());
        }
    }
}
