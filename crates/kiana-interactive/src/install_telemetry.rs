//! Shared install reporting for interactive and headless startup.

use std::fs;
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use kiana_config::defaults::is_install_telemetry_enabled;
use kiana_config::settings::SettingsManager;
use kiana_core::changelog::get_kiana_user_agent;
use kiana_core::config::{get_api_url, is_offline_mode_nonempty};
use kiana_core::file_lock::FileLock;
use kiana_core::http_dispatcher::shared_http_client;

use crate::interactive_mode::encode_uri_component;

pub const STAMP: &str = ".install-telemetry-sent";

/// Report once per installed version, independently of changes in release notes.
pub async fn report_install(agent_dir: &Path, settings: &SettingsManager, version: &str) {
    if let Some(url) = report_url(settings, version) {
        send_report(agent_dir, version, url).await;
    }
}

pub(crate) fn spawn_report_install(settings: &SettingsManager, version: &str) {
    let Some(url) = report_url(settings, version) else {
        return;
    };
    let agent_dir = settings.agent_dir();
    let version = version.to_owned();
    tokio::task::spawn_local(async move {
        send_report(&agent_dir, &version, url).await;
    });
}

fn report_url(settings: &SettingsManager, version: &str) -> Option<String> {
    if is_offline_mode_nonempty() || !is_install_telemetry_enabled(settings) {
        return None;
    }
    let url = get_api_url("api/report-install")?;
    Some(format!("{url}?version={}", encode_uri_component(version)))
}

async fn send_report(agent_dir: &Path, version: &str, url: String) {
    report_install_once(agent_dir, version, || async {
        shared_http_client()
            .get(url)
            .header("User-Agent", get_kiana_user_agent(version))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    })
    .await;
}

async fn report_install_once<F: Future<Output = bool>>(
    agent_dir: &Path,
    version: &str,
    send: impl FnOnce() -> F,
) {
    let stamp = agent_dir.join(STAMP);
    let sent = || fs::read_to_string(&stamp).is_ok_and(|value| value.trim() == version);
    if sent() {
        return;
    }
    let Ok(Some(_lock)) =
        FileLock::try_acquire_exclusive(agent_dir.join(".install-telemetry.lock"))
    else {
        return;
    };
    if sent() {
        return;
    }
    if send().await
        && let Ok(mut file) = tempfile::NamedTempFile::new_in(agent_dir)
        && file
            .write_all(version.as_bytes())
            .and_then(|()| file.as_file().sync_all())
            .is_ok()
    {
        let _ = file.persist(stamp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn install_reporting_retries_failure_and_stamps_success_per_version() {
        let agent_dir = tempfile::tempdir().expect("agent dir");
        let stamp = agent_dir.path().join(STAMP);

        report_install_once(agent_dir.path(), "1.2.9", || async { false }).await;
        assert!(!stamp.exists());
        report_install_once(agent_dir.path(), "1.2.9", || async { true }).await;
        assert_eq!(fs::read_to_string(&stamp).unwrap(), "1.2.9");
        report_install_once(agent_dir.path(), "1.2.9", || async {
            panic!("the stamped release must not be reported again")
        })
        .await;
        report_install_once(agent_dir.path(), "1.2.10", || async { true }).await;
        assert_eq!(fs::read_to_string(stamp).unwrap(), "1.2.10");
    }
}
