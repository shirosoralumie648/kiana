use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use kiana_config::settings::SettingsManager;
use kiana_session::panel_commands::sanitize_status_text;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

pub(crate) fn ops_snapshot(settings: &SettingsManager) -> Value {
    let offline = std::env::var_os("KIANA_OFFLINE").is_some_and(|value| !value.is_empty());
    let telemetry_enabled = !offline
        && settings.get_telemetry_settings().enabled != Some(false)
        && !std::env::var("OTEL_SDK_DISABLED")
            .is_ok_and(|value| value.trim().eq_ignore_ascii_case("true"))
        && !std::env::var("KIANA_TELEMETRY").is_ok_and(|value| value.trim() == "0");
    let cache = kiana_core::updates::VersionCache::load(&settings.agent_dir());
    let update_status = if offline {
        "offline"
    } else if settings.get_updates_settings().check == Some(false) {
        "disabled"
    } else {
        match cache {
            Ok(Some(cache)) => {
                if kiana_core::changelog::is_newer_package_version(
                    &cache.latest_version,
                    kiana_core::config::VERSION,
                ) {
                    "update_available"
                } else {
                    "up_to_date"
                }
            }
            Ok(None) => "unchecked",
            Err(_) => "cache_error",
        }
    };
    let managed = ["updates", "telemetry", "permissions"].iter().any(|key| {
        settings
            .get_key_info(key, None)
            .origin
            .is_some_and(|source| source.is_policy_source())
    });
    json!({
        "updates": {"status": update_status},
        "telemetry": {"enabled": telemetry_enabled},
        "policy": {"managed": managed},
    })
}

pub(crate) fn ops_badge(settings: &SettingsManager) -> String {
    let ops = ops_snapshot(settings);
    let updates = ops["updates"]["status"].as_str().unwrap_or("unknown");
    let telemetry = if ops["telemetry"]["enabled"].as_bool() == Some(true) {
        "on"
    } else {
        "off"
    };
    let policy = if ops["policy"]["managed"].as_bool() == Some(true) {
        "managed"
    } else {
        "local"
    };
    format!("Updates {updates} · Telemetry {telemetry} · Policy {policy}")
}

pub(crate) fn command_payload(
    model: Option<&str>,
    provider: Option<&str>,
    cwd: &str,
    session_id: &str,
    context_percent: Option<f64>,
    ops: Option<Value>,
) -> String {
    let mut value = json!({
        "model": model,
        "provider": provider,
        "cwd": cwd,
        "sessionId": session_id,
        "contextUsedPercent": context_percent,
    });
    if let Some(ops) = ops {
        value["ops"] = ops;
    }
    kiana_json::js_object::stringify(&value)
}

#[cfg(unix)]
struct ProcessGroup(std::cell::Cell<Option<i32>>);

#[cfg(unix)]
impl ProcessGroup {
    fn new(pid: u32) -> Self {
        Self(std::cell::Cell::new(i32::try_from(pid).ok()))
    }

    fn disarm(&self) {
        self.0.set(None);
    }
}

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.get() {
            // SAFETY: this is the process group created for this child and the child has not
            // been reaped yet. A negative PID addresses the group so shell pipelines are
            // cancelled with their parent on timeout or cancellation.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

pub(crate) async fn run_command(
    command: &str,
    cwd: &Path,
    stdin: &str,
    timeout_ms: u64,
    cancel: &CancellationToken,
) -> Option<Vec<String>> {
    if cancel.is_cancelled() {
        return None;
    }
    #[cfg(windows)]
    let mut shell = {
        let mut shell = tokio::process::Command::new("cmd.exe");
        shell.args(["/D", "/C", command]);
        shell
    };
    #[cfg(not(windows))]
    let mut shell = {
        let mut shell = tokio::process::Command::new("sh");
        shell.args(["-c", command]);
        shell
    };
    #[cfg(unix)]
    shell.process_group(0);
    let mut child = shell
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    #[cfg(unix)]
    let process_group = ProcessGroup::new(child.id()?);
    let mut input = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let work = async {
        let write = async move {
            // Commands that do not consume stdin can still produce a valid status frame.
            let _ = input.write_all(stdin.as_bytes()).await;
        };
        let read = async move {
            let mut buf = Vec::new();
            stdout.take(65_536).read_to_end(&mut buf).await.ok()?;
            Some(buf)
        };
        let ((), output) = tokio::join!(write, read);
        let output = output?;
        let status = child.wait().await;
        #[cfg(unix)]
        process_group.disarm();
        if !status.ok()?.success() {
            return None;
        }
        Some(
            String::from_utf8_lossy(&output)
                .lines()
                .map(|line| sanitize_status_text(line.trim()))
                .filter(|line| !line.trim().is_empty())
                .take(3)
                .collect(),
        )
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => None,
        result = tokio::time::timeout(Duration::from_millis(timeout_ms.clamp(100, 30_000)), work) => {
            result.ok().flatten()
        }
    }
}

pub(crate) fn expand_title(template: &str, app: &str, model: &str, cwd: &str) -> String {
    static PLACEHOLDER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\{(app|model|cwd)\}").expect("title placeholder regex")
    });
    PLACEHOLDER
        .replace_all(template, |capture: &regex::Captures<'_>| {
            match &capture[1] {
                "app" => app,
                "model" => model,
                _ => cwd,
            }
        })
        .into_owned()
}
