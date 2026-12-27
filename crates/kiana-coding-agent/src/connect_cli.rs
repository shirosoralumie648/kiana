//! CLI entry for the outbound Worker Mesh relay.

use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

use kiana_json::js_object::stringify;
use kiana_protocol::mesh_sync::relay::MeshSessionSummary;
use kiana_server::mesh_client::{
    MeshLiveSessionConfig, MeshLocalCeiling, MeshRelayEndpoint, run_mesh_live_session,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::cli::setup::Output;
use crate::ephemeral::SecretString;

mod local_read;
use local_read::LocalReadExecutor;

const RELAY_ENV: &str = "KIANA_MESH_RELAY";
const DEVICE_ID_ENV: &str = "KIANA_MESH_DEVICE_ID";
const TOKEN_ENV: &str = "KIANA_MESH_TOKEN";
const USAGE: &str = "\
Usage: kiana connect [--relay <wss://...>] [--device-id <id>] [--allow-root <dir>]...
                     [--ceiling-readonly] [--allow-write] [--allow-execute] [--allow-network]
                     [--require-e2ee] [--ephemeral] [--dry-run] [--json] [--help]
                     [--token-env <name>] [--max-reconnects <n>] [--auto-approve-readonly]

Connect a registered device or inspect its outbound Mesh plan.\nAfter kiana login --device-code the device and relay default to that enrollment. Explicit ws://127.0.0.1 and
ws://localhost endpoints are accepted for local debugging.
  --relay <url>       Relay endpoint (or KIANA_MESH_RELAY).
  --device-id <id>    Enrolled device identifier (or KIANA_MESH_DEVICE_ID).
  --allow-root <dir>  Allow an existing directory within the current working directory.
                      With no roots, all workspace paths are denied.
  --ceiling-readonly  Require a read-only ceiling (the default).
  --allow-write       Allow write approvals in the connection plan.
  --allow-execute     Allow execution approvals in the connection plan.
  --allow-network     Allow task network approvals in the connection plan.
  --require-e2ee      Require end-to-end encryption in the connection plan.
  --ephemeral        Disallow device identity storage in the connection plan.
  --dry-run          Validate and display the plan without connecting.
  --token-env <name>  Read a live device credential from this variable (default KIANA_MESH_TOKEN).
  --max-reconnects n Maximum number of live reconnect attempts.
  --auto-approve-readonly
                     Permit eligible read-only requests without an interactive approval.
  --json             Output one JSON object for a dry-run plan or live-session summary.
  --help             Show this help.

Live preview supports read-only workspace tools. Write, execution, network, and E2EE
flags describe plan capabilities. Use --dry-run to inspect them without connecting.";

#[derive(Default)]
struct ConnectOptions {
    relay: Option<String>,
    device_id: Option<String>,
    roots: Vec<PathBuf>,
    ceiling: MeshLocalCeiling,
    readonly: bool,
    ephemeral: bool,
    dry_run: bool,
    json: bool,
    live: LiveOptions,
}

#[derive(Default)]
struct LiveOptions {
    token_env: Option<String>,
    max_reconnects: Option<u32>,
    auto_approve_readonly: bool,
}

struct ConnectPlan {
    endpoint: Option<MeshRelayEndpoint>,
    device_id: Option<String>,
    ceiling: MeshLocalCeiling,
    ephemeral: bool,
    live: LiveOptions,
}

/// Dispatch the `connect` subcommand after the command name has been removed.
pub async fn run(args: &[String], ephemeral: bool, output: &Output) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        output.write_line_stdout(USAGE);
        return 0;
    }
    match run_command(args, ephemeral, output).await {
        Ok(()) => 0,
        Err(error) => {
            output.write_line_stderr(&format!("kiana connect: {error}"));
            1
        }
    }
}

async fn run_command(args: &[String], ephemeral: bool, output: &Output) -> Result<(), String> {
    let mut options = parse(args)?;
    options.ephemeral |= ephemeral;
    let dry_run = options.dry_run;
    let json = options.json;
    // The ephemeral path must never consult the user's device file. Supplying
    // another relay or token explicitly cannot redirect a stored bearer.
    let enrollment = if !options.ephemeral
        && options.live.token_env.is_none()
        && env::var_os(TOKEN_ENV).is_none()
        && env::var_os(RELAY_ENV).is_none()
        && options.relay.is_none()
        && options.device_id.is_none()
        && env::var_os(DEVICE_ID_ENV).is_none()
    {
        kiana_config::cloud::load_device_session().map_err(|e| e.to_string())?
    } else {
        None
    };
    if let Some(device) = &enrollment {
        options.relay = Some(device.relay_url());
        options.device_id = Some(device.device_id.clone());
    }
    let plan = validate(options)?;
    if dry_run {
        if !json {
            output.write_line_stdout("Dry-run Mesh connection plan");
        }
        output.write_line_stdout(&plan.to_json());
        return Ok(());
    }

    let cancel = CancellationToken::new();
    let session = run_live(plan, cancel.clone(), enrollment.as_ref());
    tokio::pin!(session);
    let summary = tokio::select! {
        biased;
        signal = tokio::signal::ctrl_c() => {
            cancel.cancel();
            signal.map_err(|_| "could not listen for Ctrl-C")?;
            session.await?
        }
        result = &mut session => result?,
    };
    write_summary(summary, json, output);
    Ok(())
}

async fn run_live(
    plan: ConnectPlan,
    cancel: CancellationToken,
    enrollment: Option<&kiana_config::cloud::DeviceSession>,
) -> Result<MeshSessionSummary, String> {
    if kiana_core::config::offline_override_enabled()
        || env::var("KIANA_OFFLINE").is_ok_and(|value| {
            value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("yes")
        })
    {
        return Err("live Mesh connections are unavailable in offline mode".into());
    }
    let endpoint = plan.endpoint.ok_or("live mode requires a relay URL")?;
    if endpoint.as_str().contains('?') {
        return Err("live relay URLs must omit queries; supply credentials via --token-env".into());
    }
    let device_id = plan.device_id.ok_or("live mode requires a device ID")?;
    let token = SecretString::from(match enrollment {
        Some(device)
            if device.relay_url() == endpoint.as_str() && device.device_id == device_id =>
        {
            device.access_token().to_owned()
        }
        Some(_) => return Err("设备凭据与中继不匹配".into()),
        None => env::var(plan.live.token_env.as_deref().unwrap_or(TOKEN_ENV))
            .map_err(|_| "no device credential in the configured token environment variable")?,
    });
    if token.is_empty() || token.bytes().any(|byte| !byte.is_ascii_graphic()) {
        return Err(
            "invalid device credential in the configured token environment variable".into(),
        );
    }
    let executor = LocalReadExecutor::new(plan.live.auto_approve_readonly, &plan.ceiling)?;
    // Transfer the original allocation to the transport for reconnect authentication.
    let config = MeshLiveSessionConfig {
        endpoint,
        device_id,
        bearer_token: token.into_inner(),
        ceiling: plan.ceiling,
        ephemeral_guest: plan.ephemeral,
        reconnect: Default::default(),
        max_reconnect_attempts: plan.live.max_reconnects,
    };
    run_mesh_live_session(config, &executor, None, cancel)
        .await
        .map_err(|error| error.to_string())
}

fn write_summary(summary: MeshSessionSummary, json: bool, output: &Output) {
    if json {
        output.write_line_stdout(&stringify(&json!(summary)));
    } else {
        output.write_line_stdout(&format!(
            "Mesh session ended ({} authenticated connections, {} reconnects, {} completed, {} failed, {} cancelled)",
            summary.authenticated_connections,
            summary.reconnect_attempts,
            summary.tasks_completed,
            summary.tasks_failed,
            summary.tasks_cancelled,
        ));
    }
}

fn parse(args: &[String]) -> Result<ConnectOptions, &'static str> {
    let mut options = ConnectOptions::default();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|value| !value.is_empty() && !value.starts_with('-'))
        };
        match arg {
            "--relay" if options.relay.is_none() => {
                options.relay = Some(value().ok_or("--relay requires a URL")?.to_owned());
            }
            "--device-id" if options.device_id.is_none() => {
                options.device_id = Some(value().ok_or("--device-id requires an ID")?.to_owned());
            }
            "--relay" | "--device-id" => return Err("relay and device ID may each be given once"),
            "--token-env" if options.live.token_env.is_none() => {
                options.live.token_env = Some(
                    value()
                        .filter(|name| !name.contains(['=', '\0']))
                        .ok_or("--token-env requires an environment variable name")?
                        .to_owned(),
                );
            }
            "--max-reconnects" if options.live.max_reconnects.is_none() => {
                options.live.max_reconnects = Some(
                    value()
                        .and_then(|value| value.parse().ok())
                        .ok_or("--max-reconnects requires an unsigned integer")?,
                );
            }
            "--token-env" | "--max-reconnects" => {
                return Err("--token-env and --max-reconnects may each be given once");
            }
            "--auto-approve-readonly" => options.live.auto_approve_readonly = true,
            "--allow-root" => options.roots.push(PathBuf::from(
                value().ok_or("--allow-root requires a directory")?,
            )),
            "--ceiling-readonly" => options.readonly = true,
            "--allow-write" => options.ceiling.allow_write = true,
            "--allow-execute" => options.ceiling.allow_execute = true,
            "--allow-network" => options.ceiling.allow_network = true,
            "--require-e2ee" => options.ceiling.require_e2ee = true,
            "--ephemeral" => options.ephemeral = true,
            "--dry-run" => options.dry_run = true,
            "--json" => options.json = true,
            _ => return Err("unknown argument (see kiana connect --help)"),
        }
    }
    Ok(options)
}

fn validate(mut options: ConnectOptions) -> Result<ConnectPlan, &'static str> {
    let explicit_relay = options.relay.is_some();
    let endpoint = options
        .relay
        .or_else(|| env::var(RELAY_ENV).ok())
        .as_deref()
        .map(|relay| validate_endpoint(relay, explicit_relay))
        .transpose()?;
    let device_id = options.device_id.or_else(|| env::var(DEVICE_ID_ENV).ok());
    if device_id.as_deref().is_some_and(|id| !valid_device_id(id)) {
        return Err(
            "invalid device ID. Use 1–128 ASCII letters, digits, dots, underscores or hyphens, starting with a letter or digit",
        );
    }
    if options.readonly
        && (options.ceiling.allow_write
            || options.ceiling.allow_execute
            || options.ceiling.allow_network)
    {
        return Err("--ceiling-readonly conflicts with write, execute, and network permissions");
    }
    options.ceiling.allowed_workspace_roots = validate_roots(options.roots)?;
    Ok(ConnectPlan {
        endpoint,
        device_id,
        ceiling: options.ceiling,
        ephemeral: options.ephemeral,
        live: options.live,
    })
}

fn validate_endpoint(relay: &str, explicit: bool) -> Result<MeshRelayEndpoint, &'static str> {
    use kiana_server::mesh_client::MeshClientError;

    const INSECURE_RELAY: &str =
        "relay requires wss:// or an explicit ws:// loopback URL at 127.0.0.1 or localhost";
    if relay.starts_with("ws://[") {
        return Err(INSECURE_RELAY);
    }
    MeshRelayEndpoint::parse(relay, explicit).map_err(|error| match error {
        MeshClientError::InsecureEndpoint => INSECURE_RELAY,
        _ => "invalid relay URL",
    })
}

fn valid_device_id(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn validate_roots(roots: Vec<PathBuf>) -> Result<Vec<PathBuf>, &'static str> {
    if roots.is_empty() {
        return Ok(roots);
    }
    let cwd = env::current_dir()
        .and_then(fs::canonicalize)
        .map_err(|_| "could not resolve the current working directory")?;
    let mut validated = Vec::with_capacity(roots.len());
    for path in roots {
        if !valid_root_path(&path) {
            return Err("invalid --allow-root directory path");
        }
        let path = fs::canonicalize(cwd.join(path))
            .map_err(|_| "--allow-root must be an existing directory")?;
        if !path.is_dir() || path.to_str().is_none() || !valid_root_path(&path) {
            return Err("invalid --allow-root directory path");
        }
        if !path.starts_with(&cwd) || path.parent().is_none() {
            return Err("--allow-root is outside the current workspace");
        }
        if !validated.contains(&path) {
            validated.push(path);
        }
    }
    Ok(validated)
}

fn valid_root_path(path: &Path) -> bool {
    use std::path::Prefix;

    !path.as_os_str().as_encoded_bytes().contains(&0)
        && (!path.has_root() || path.is_absolute())
        && path.components().all(|component| match component {
            Component::ParentDir => false,
            Component::Prefix(prefix) => {
                path.is_absolute()
                    && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            }
            Component::Normal(name) if cfg!(windows) => {
                let bytes = name.as_encoded_bytes();
                !bytes.contains(&b':') && !bytes.ends_with(b".") && !bytes.ends_with(b" ")
            }
            _ => true,
        })
}

impl ConnectPlan {
    fn to_json(&self) -> String {
        let endpoint = self.endpoint.as_ref().map(|endpoint| {
            let raw = endpoint.as_str();
            raw.split_once('?').map_or(raw, |(redacted, _)| redacted)
        });
        stringify(&json!({
            "endpoint": endpoint,
            "device_id": self.device_id,
            "ceiling": {
                "allow_read": self.ceiling.allow_read,
                "allow_write": self.ceiling.allow_write,
                "allow_execute": self.ceiling.allow_execute,
                "allow_network": self.ceiling.allow_network,
                "require_step_up_for_writes": self.ceiling.require_step_up_for_writes,
            },
            "allowed_workspace_roots": self.ceiling.allowed_workspace_roots,
            "require_e2ee": self.ceiling.require_e2ee,
            "ephemeral": self.ephemeral,
        }))
    }
}
