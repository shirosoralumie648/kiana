//! Shared install reporting for interactive and headless startup.

use std::fs;
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use kiana_config::defaults::install_report_endpoint;
use kiana_config::settings::SettingsManager;
use kiana_core::changelog::get_kiana_user_agent;
use kiana_core::file_lock::FileLock;
use kiana_core::http_dispatcher::shared_http_client;

use kiana_config::models::catalog_http::encode_uri_component;

pub const STAMP: &str = ".install-telemetry-sent";

/// Report once per installed version, independently of changes in release notes.
pub async fn report_install(agent_dir: &Path, settings: &SettingsManager, version: &str) {
    if let Some(url) = report_url(settings, version) {
        send_report(agent_dir, version, url).await;
    }
}

fn report_url(settings: &SettingsManager, version: &str) -> Option<String> {
    let url = install_report_endpoint(settings).ok()?;
    Some(format!("{url}?version={}", encode_uri_component(version)))
}

async fn send_report(agent_dir: &Path, version: &str, url: String) {
    report_install_once(agent_dir, version, || async {
        if kiana_core::cloud_capabilities::discover()
            .await
            .is_some_and(|manifest| !manifest.legacy_install)
        {
            return true;
        }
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
    let attempts_path = agent_dir.join(".install-telemetry-attempts");
    let attempts = fs::read_to_string(&attempts_path)
        .ok()
        .and_then(|text| {
            let (recorded, count) = text.split_once(' ')?;
            (recorded == version)
                .then(|| count.parse::<u8>().ok())
                .flatten()
        })
        .unwrap_or(0);
    if attempts >= 3
        || !atomic_stamp(
            agent_dir,
            &attempts_path,
            format!("{version} {}", attempts + 1).as_bytes(),
        )
    {
        return;
    }
    if send().await {
        atomic_stamp(agent_dir, &stamp, version.as_bytes());
    }
}

fn atomic_stamp(agent_dir: &Path, path: &Path, bytes: &[u8]) -> bool {
    if let Ok(mut file) = tempfile::NamedTempFile::new_in(agent_dir)
        && file
            .write_all(bytes)
            .and_then(|()| file.as_file().sync_all())
            .is_ok()
    {
        return file.persist(path).is_ok();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn rejected_reports_stop_after_three_attempts_per_version() {
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..3 {
            report_install_once(dir.path(), "1.2.3", || async { false }).await;
        }
        report_install_once(dir.path(), "1.2.3", || async {
            panic!("must not reissue a fourth failed report")
        })
        .await;
        report_install_once(dir.path(), "1.2.4", || async { true }).await;
        assert_eq!(fs::read_to_string(dir.path().join(STAMP)).unwrap(), "1.2.4");
    }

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
