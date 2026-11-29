//! IDE 连接管理与状态输出。

use std::fmt::Write as _;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::IntegrationCommandOutcome;
use crate::integrations::ide::{IdeConnectionInfo, IdeIntegration, IdeIntegrationError, IdeStatus};

pub async fn execute(
    args: &[&str],
    runtime: Option<&dyn IdeIntegration>,
    auto_connect: bool,
    cancel: &CancellationToken,
) -> IntegrationCommandOutcome {
    let result = match args {
        ["status"] | ["status", "--json"] => {
            let status = match runtime {
                Some(runtime) => runtime.status().await,
                None => IdeStatus {
                    auto_connect,
                    ..IdeStatus::default()
                },
            };
            Ok(if args.len() == 2 {
                format_json(&status)
            } else {
                format_status(&status)
            })
        }
        ["connect"] => match runtime {
            Some(runtime) => runtime
                .connect(cancel)
                .await
                .map(|info| connection_text(&info)),
            None => Err(IdeIntegrationError::NoLockfile),
        },
        ["disconnect"] => match runtime {
            Some(runtime) => runtime.disconnect().await,
            None => Ok(false),
        }
        .map(|disconnected| {
            if disconnected {
                "IDE disconnected"
            } else {
                "already disconnected"
            }
            .to_owned()
        }),
        ["reconnect"] => match runtime {
            Some(runtime) => runtime
                .reconnect(cancel)
                .await
                .map(|info| connection_text(&info)),
            None => Err(IdeIntegrationError::NoLockfile),
        },
        _ => {
            return IntegrationCommandOutcome::error(
                "Usage: /ide <status [--json]|connect|disconnect|reconnect>",
            );
        }
    };
    IntegrationCommandOutcome::from_output(result.map_err(|error| error.to_string()))
}

fn connection_text(ide: &IdeConnectionInfo) -> String {
    let last_update = ide
        .last_context_update_ms
        .map_or_else(|| "null".to_owned(), |ms| ms.to_string());
    format!(
        "Connected: {}\nport: {}\ntransport: {}\nprotocolVersion: {}\nworkspace: {}\nconnectedAtMs: {}\nlastContextUpdateMs: {last_update}",
        ide.ide_name,
        ide.port,
        ide.transport,
        ide.protocol_version,
        ide.workspace,
        ide.connected_at_ms
    )
}

pub fn format_status(status: &IdeStatus) -> String {
    let mut text = status
        .ide
        .as_ref()
        .map_or_else(|| "IDE: not connected".to_owned(), connection_text);
    if status.discovered.is_empty() {
        text.push_str("\nAvailable IDEs: none");
    } else {
        text.push_str("\nAvailable IDEs:");
        for entry in &status.discovered {
            let _ = write!(
                text,
                "\n- {}\n  port: {}\n  transport: {}\n  workspace: {}\n  status: {}",
                entry.ide_name,
                entry.port,
                entry.transport,
                entry.workspace_folders.join(", "),
                entry.status.as_display_str()
            );
        }
    }
    text
}

pub fn format_json(status: &IdeStatus) -> String {
    let ide = status.ide.as_ref().map(|ide| {
        let mut value = json!({
            "ideName": ide.ide_name,
            "port": ide.port,
            "transport": ide.transport,
            "protocolVersion": ide.protocol_version,
            "workspace": ide.workspace,
            "connectedAtMs": ide.connected_at_ms,
            "lastContextUpdateMs": ide.last_context_update_ms,
        });
        if let Some(error) = &ide.last_error {
            value["lastError"] = Value::from(error.as_str());
        }
        value
    });
    let discovered: Vec<_> = status
        .discovered
        .iter()
        .map(|entry| {
            let mut value = json!({"ideName": entry.ide_name, "port": entry.port});
            if let Some(pid) = entry.pid {
                value["pid"] = Value::from(pid);
            }
            value["transport"] = Value::from(entry.transport.as_str());
            value["workspaceFolders"] = json!(entry.workspace_folders);
            value["lockPath"] = Value::from(entry.lock_path.to_string_lossy().as_ref());
            value["status"] = json!(entry.status);
            value
        })
        .collect();
    let value = json!({
        "connected": status.connected,
        "autoConnect": status.auto_connect,
        "ide": ide,
        "discovered": discovered,
    });
    kiana_json::stringify(&kiana_json::sort_js_keys(&kiana_json::normalize_numbers(
        value,
    )))
}
