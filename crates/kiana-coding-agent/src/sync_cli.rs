//! Read-only CLI for inspecting config and memory synchronization boundaries.

use std::path::Path;

use kiana_config::config_sync_engine::{
    ACCOUNT_SETTINGS_FILE, ConfigSyncEnvelope, ConfigSyncError, ConfigSyncPlan,
    DEVICE_SETTINGS_FILE, split_settings_layers,
};
use kiana_json::js_object::stringify;
use kiana_protocol::mesh_sync::{
    policy::{DeviceSyncConfig, SharingScope},
    wire_integer::MAX_SAFE,
};
use serde_json::{Map, Value, json};

use crate::app::is_truthy_env_flag;
use crate::cli::setup::Output;

const TRUST_FILE: &str = "trust.json";
const USAGE: &str = "\
Usage: kiana sync <status|plan|check-isolation> [--json] [--offline] [--ephemeral]
       kiana sync --help

  status             Show local config metadata and synchronization boundaries.
  plan               Show outbound eligibility and why this invocation is blocked.
  check-isolation    Verify config isolation and report all four memory layers.
  --json             Output one JSON report.
  --offline          Disable outbound activity (also honors KIANA_OFFLINE).
  --ephemeral        Disable outbound activity and local persistence.
Sync preview inspects local state only. All three commands are read-only and perform zero network requests.";

const MEMORY_LAYERS: [(&str, &str, &str); 4] = [
    ("Account", "account_opt_in", "local"),
    ("Project", "project_allowlist", "local"),
    ("Device", "never", "local"),
    ("Ephemeral", "never", "memory_only"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Status,
    Plan,
    CheckIsolation,
}

impl Command {
    const fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Plan => "plan",
            Self::CheckIsolation => "check-isolation",
        }
    }
}

struct Options {
    command: Command,
    json: bool,
    plan: ConfigSyncPlan,
}

impl Options {
    fn parse(args: &[String], ephemeral: bool) -> Result<Self, &'static str> {
        let mut command = None;
        let mut json = false;
        let mut plan = ConfigSyncPlan {
            offline: kiana_core::config::offline_override_enabled()
                || is_truthy_env_flag(std::env::var("KIANA_OFFLINE").ok().as_deref()),
            ephemeral,
        };
        for arg in args {
            let next = match arg.as_str() {
                "status" => Command::Status,
                "plan" => Command::Plan,
                "check-isolation" => Command::CheckIsolation,
                "--json" => {
                    json = true;
                    continue;
                }
                "--offline" => {
                    plan.offline = true;
                    continue;
                }
                "--ephemeral" => {
                    plan.ephemeral = true;
                    continue;
                }
                _ => return Err("unknown argument (see kiana sync --help)"),
            };
            if command.replace(next).is_some() {
                return Err("expected a single sync command");
            }
        }
        Ok(Self {
            command: command.ok_or("expected status, plan, or check-isolation")?,
            json,
            plan,
        })
    }
}

struct DeviceSettings {
    top_level_fields: usize,
    policy: DeviceSyncConfig,
}

struct LocalSettings {
    account: Result<Option<ConfigSyncEnvelope>, &'static str>,
    device: Result<DeviceSettings, &'static str>,
}

impl LocalSettings {
    fn load(plan: &ConfigSyncPlan, agent_dir: &Path) -> Self {
        let account = plan
            .load_account(agent_dir)
            .map_err(|_| "invalid or unreadable account settings");
        let device = plan
            .load_device(agent_dir)
            .map_err(|_| "invalid or unreadable device settings")
            .and_then(|device| {
                let stored = device.as_object();
                let policy = ["sharingScope", "telemetryPrivacyTier"]
                    .into_iter()
                    .filter_map(|key| stored.get(key).map(|value| (key.to_owned(), value.clone())))
                    .collect::<Map<_, _>>();
                let policy = serde_json::from_value(Value::Object(policy))
                    .map_err(|_| "invalid device sync policy")?;
                Ok(DeviceSettings {
                    top_level_fields: stored.len(),
                    policy,
                })
            });
        Self { account, device }
    }

    const fn valid(&self) -> bool {
        self.account.is_ok() && self.device.is_ok()
    }

    fn blocked_by(&self, plan: &ConfigSyncPlan) -> &'static str {
        if plan.offline {
            "offline"
        } else if plan.ephemeral {
            "ephemeral"
        } else if !self.valid() {
            "invalid_local_settings"
        } else if self
            .device
            .as_ref()
            .is_ok_and(|device| device.policy.sharing_scope != SharingScope::AccountSync)
        {
            "account_sync_not_enabled"
        } else if self.account.as_ref().is_ok_and(Option::is_none) {
            "no_account_snapshot"
        } else {
            "no_authenticated_destination"
        }
    }
}

fn probe_config_boundary(plan: &ConfigSyncPlan) -> Result<bool, ConfigSyncError> {
    let fields = json!({
        "theme": "dark",
        "defaultModel": "/local/private-model",
        "deviceOnly": true,
        (TRUST_FILE): true,
    });
    let (payload, local) = split_settings_layers(&fields);
    let isolated = payload.as_object().len() == 1
        && payload.as_object().get("theme") == fields.get("theme")
        && ["defaultModel", "deviceOnly", TRUST_FILE]
            .iter()
            .all(|key| local.as_object().contains_key(*key));
    let envelope = ConfigSyncEnvelope {
        revision: 1,
        base_revision: 0,
        updated_at_ms: 0,
        origin_device_id: "isolation-probe".into(),
        payload,
    };
    let opted_in = DeviceSyncConfig {
        sharing_scope: SharingScope::AccountSync,
        ..DeviceSyncConfig::default()
    };
    Ok(isolated
        && opted_in.can_sync_setting_key("theme")
        && !opted_in.can_sync_setting_key(TRUST_FILE)
        && plan.outbound_json(&opted_in, false, &envelope)?.is_none()
        && plan
            .outbound_json(&DeviceSyncConfig::default(), true, &envelope)?
            .is_none()
        && plan.outbound_json(&opted_in, true, &envelope)?.is_some()
            == (!plan.offline && !plan.ephemeral))
}

fn revision_json(revision: u64) -> Value {
    if revision <= MAX_SAFE {
        json!(revision)
    } else {
        Value::String(revision.to_string())
    }
}

fn json_report(options: &Options, local: &LocalSettings, isolation: Option<bool>) -> Value {
    let account = match &local.account {
        Ok(Some(snapshot)) => json!({
            "state": "valid",
            "revision": revision_json(snapshot.revision),
            "top_level_fields": snapshot.payload.as_object().len(),
        }),
        Ok(None) => json!({"state": "absent"}),
        Err(message) => json!({"state": "invalid", "error": message}),
    };
    let device = match &local.device {
        Ok(device) => json!({
            "state": "valid",
            "top_level_fields": device.top_level_fields,
            "sharing_scope": device.policy.sharing_scope,
        }),
        Err(message) => json!({"state": "invalid", "error": message}),
    };
    let memory = MEMORY_LAYERS.map(|(layer, policy, storage)| {
        json!({"layer": layer, "outbound_policy": policy, "outbound_allowed": false, "storage": storage})
    });
    json!({
        "command": options.command.name(),
        "offline": options.plan.offline,
        "ephemeral": options.plan.ephemeral,
        "outbound_requests": 0,
        "disk_writes": 0,
        "config": {
            "account": {"file": ACCOUNT_SETTINGS_FILE, "layer": "portable", "outbound_policy": "account_opt_in_and_trusted_destination", "outbound_allowed": false, "snapshot": account},
            "device": {"file": DEVICE_SETTINGS_FILE, "layer": "machine_local", "outbound_policy": "never", "outbound_allowed": false, "snapshot": device},
            "trust": {"file": TRUST_FILE, "outbound_policy": "never", "outbound_allowed": false},
        },
        "memory": memory,
        "plan": (options.command == Command::Plan).then(|| json!({"blocked_by": local.blocked_by(&options.plan)})),
        "isolation": isolation.map(|passed| json!({
            "passed": passed,
            "config": {"passed": passed},
            "memory": {
                "check": "policy_only",
                "outbound_denied_for_all_layers": true,
                "private_layers_outbound_policy": "never",
                "stored_content_inspected": false,
            },
        })),
    })
}

fn write_text(options: &Options, local: &LocalSettings, isolation: Option<bool>, output: &Output) {
    output.write_line_stdout(&format!("Sync {}", options.command.name()));
    output.write_line_stdout(&format!(
        "Offline {} · Ephemeral {} · Outbound requests 0 · Disk writes 0",
        options.plan.offline, options.plan.ephemeral
    ));
    let account = match &local.account {
        Ok(Some(snapshot)) => format!(
            "revision {}, {} top-level fields",
            snapshot.revision,
            snapshot.payload.as_object().len()
        ),
        Ok(None) => "no local snapshot".to_owned(),
        Err(message) => (*message).to_owned(),
    };
    let device = match &local.device {
        Ok(device) => format!(
            "{} top-level fields, sharing scope {:?}",
            device.top_level_fields, device.policy.sharing_scope
        ),
        Err(message) => (*message).to_owned(),
    };
    output.write_line_stdout(&format!(
        "{ACCOUNT_SETTINGS_FILE} · portable with account opt-in and a trusted destination · {account}"
    ));
    output.write_line_stdout(&format!(
        "{DEVICE_SETTINGS_FILE} · machine-local · never outbound · {device}"
    ));
    output.write_line_stdout("trust.json · never synchronized");
    output.write_line_stdout("Memory · Account requires account opt-in · Project requires project allowlist · Device stays local · Ephemeral stays in memory");
    if options.command == Command::Plan {
        output.write_line_stdout(&format!(
            "Outbound blocked by {}",
            local.blocked_by(&options.plan)
        ));
    }
    if let Some(passed) = isolation {
        output.write_line_stdout("Memory isolation · policy only · all layers denied");
        output.write_line_stdout(if passed {
            "Isolation check passed"
        } else {
            "Isolation check failed"
        });
    }
}

/// Dispatch a sync inspection without initializing storage or a network transport.
pub fn run(args: &[String], ephemeral: bool, agent_dir: &Path, output: &Output) -> i32 {
    if args.is_empty()
        || args
            .iter()
            .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        output.write_line_stdout(USAGE);
        return 0;
    }
    let options = match Options::parse(args, ephemeral) {
        Ok(options) => options,
        Err(message) => {
            output.write_line_stderr(&format!("kiana sync: {message}"));
            return 1;
        }
    };
    let local = LocalSettings::load(&options.plan, agent_dir);
    let isolation = (options.command == Command::CheckIsolation)
        .then(|| local.valid() && probe_config_boundary(&options.plan).unwrap_or(false));
    if options.json {
        output.write_line_stdout(&stringify(&json_report(&options, &local, isolation)));
    } else {
        write_text(&options, &local, isolation, output);
    }
    i32::from(!local.valid() || isolation == Some(false))
}
