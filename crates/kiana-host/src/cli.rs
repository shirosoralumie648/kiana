use std::ffi::OsString;
use std::path::PathBuf;

pub(crate) const DEFAULT_TOKEN_ENV: &str = "KIANA_HOST_TOKEN";
pub(crate) const USAGE: &str = "Usage: kiana-host --session <path> [--token-env <VAR>] [--log <path>] [--cwd <path>]\n       kiana-host --print-schema";

pub(crate) enum Command {
    Serve(Options),
    Help,
    Version,
    PrintSchema,
    DualClientFixture(PathBuf),
}

pub(crate) struct Options {
    pub session: PathBuf,
    pub cwd: Option<PathBuf>,
    pub token_env: String,
    pub log: Option<PathBuf>,
}

pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, &'static str> {
    let mut args = args.into_iter();
    let mut session = None;
    let mut cwd = None;
    let mut token_env = None;
    let mut log = None;
    let mut fixture = None;
    let mut information = None;
    while let Some(flag) = args.next() {
        let slot = match flag.to_str() {
            Some("--session") => &mut session,
            Some("--cwd") => &mut cwd,
            Some("--token-env") => &mut token_env,
            Some("--log") => &mut log,
            Some("--dual-client-fixture") => &mut fixture,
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
            Some("--listen") => return Err("kiana-host only accepts connections over stdio"),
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
    let token_env = token_env
        .unwrap_or_else(|| DEFAULT_TOKEN_ENV.into())
        .into_string()
        .map_err(|_| "invalid token environment variable name")?;
    if token_env.contains('=') {
        return Err("invalid token environment variable name");
    }
    Ok(Command::Serve(Options {
        session: session.ok_or("--session is required")?.into(),
        cwd: cwd.map(PathBuf::from),
        token_env,
        log: log.map(PathBuf::from),
    }))
}
