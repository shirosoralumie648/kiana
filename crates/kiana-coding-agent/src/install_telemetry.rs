use std::fs;
use std::path::Path;
use std::time::Duration;

use kiana_config::settings::SettingsManager;
use kiana_core::config::get_api_url;
use kiana_core::file_lock::FileLock;

pub const STAMP: &str = ".install-telemetry-sent";

/// Report once per installed version, independently of changes in release notes.
pub async fn report_install(agent_dir: &Path, settings: &SettingsManager, version: &str) {
    if crate::ops_status::offline_from_env()
        || !settings.get_enable_install_telemetry()
        || !kiana_config::defaults::is_install_telemetry_enabled(settings)
    {
        return;
    }
    let Some(mut url) =
        get_api_url("api/report-install").and_then(|url| url::Url::parse(&url).ok())
    else {
        return;
    };
    let stamp = agent_dir.join(STAMP);
    let is_sent = || fs::read_to_string(&stamp).is_ok_and(|sent| sent.trim() == version);
    if is_sent() {
        return;
    }
    let Ok(Some(_lock)) =
        FileLock::try_acquire_exclusive(agent_dir.join(".install-telemetry.lock"))
    else {
        return;
    };
    if is_sent() {
        return;
    }
    url.query_pairs_mut().append_pair("version", version);
    let result = kiana_core::http_dispatcher::shared_http_client()
        .get(url)
        .header(
            "User-Agent",
            kiana_core::changelog::get_kiana_user_agent(version),
        )
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    if result.is_ok_and(|response| response.status().is_success()) {
        let temp = agent_dir.join(".install-telemetry-sent.tmp");
        if fs::write(&temp, version)
            .and_then(|()| fs::rename(&temp, &stamp))
            .is_err()
        {
            let _ = fs::remove_file(temp);
        }
    }
}
