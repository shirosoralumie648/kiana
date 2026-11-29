use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use kiana_core::changelog::{LatestKianaRelease, compare_package_versions};
use kiana_core::updates::VersionCache;

use crate::components::extension_selector::{ExtensionSelectorComponent, ExtensionSelectorOptions};

use super::InteractiveMode;
use super::commands::{SelectorCreation, SelectorFocus, shared_component};

const CHOICES: [&str; 3] = ["Update now", "Not now", "Don't remind"];

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Update(String),
    Later,
    Dismiss(String),
}

fn outcome(choice: &str, version: &str) -> Outcome {
    match choice {
        "Update now" => Outcome::Update(version.to_owned()),
        "Don't remind" => Outcome::Dismiss(version.to_owned()),
        _ => Outcome::Later,
    }
}

fn available_version<'a>(
    current: &str,
    latest: &'a str,
    dismissed: Option<&str>,
) -> Option<&'a str> {
    if compare_package_versions(latest, current) != Some(1)
        || dismissed.is_some_and(|version| compare_package_versions(latest, version) == Some(0))
    {
        return None;
    }
    let latest = kiana_json::js_trim(latest);
    Some(latest.strip_prefix('v').unwrap_or(latest))
}

fn dismiss_version(agent_dir: &Path, version: &str) -> io::Result<()> {
    fs::create_dir_all(agent_dir)?;
    // Use the same lock as the version check and keep the latest cache fields
    // from any check that completed while the prompt was open.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(agent_dir.join("version.lock"))?;
    lock.try_lock()?;
    let cache = VersionCache::load(agent_dir)?;
    let latest = cache
        .as_ref()
        .map_or(version, |cache| cache.latest_version.as_str());
    let checked_at = cache.as_ref().map_or(0, |cache| cache.checked_at_ms);
    let value = serde_json::json!({
        "schemaVersion": 1,
        "latestVersion": latest,
        "checkedAtMs": checked_at,
        "dismissedVersion": version,
    });
    let mut file = tempfile::NamedTempFile::new_in(agent_dir)?;
    file.write_all(kiana_json::js_object::stringify(&value).as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(agent_dir.join("version.json"))?;
    Ok(())
}

impl InteractiveMode {
    pub(super) fn show_update_prompt(&mut self, current: &str, release: LatestKianaRelease) {
        let settings = self.settings_manager();
        let agent_dir = settings.agent_dir();
        let updates = settings.get_updates_settings();
        let dismissed = VersionCache::load(&agent_dir)
            .ok()
            .flatten()
            .and_then(|cache| cache.dismissed_version)
            .or(updates.dismissed_version);
        let Some(version) = available_version(current, &release.version, dismissed.as_deref())
        else {
            return;
        };
        let version = version.to_owned();
        self.show_new_version_notification(release);
        if updates.auto_prompt == Some(false)
            || self.inner.borrow().active_selector_token.is_some()
            || self.session().is_streaming()
            || self.session().is_compacting()
        {
            return;
        }

        self.show_selector(move |mode, done| {
            let weak = mode.downgrade();
            let cancel = done.clone();
            let selector = ExtensionSelectorComponent::new(
                &format!("Update to v{version}?"),
                CHOICES.map(str::to_owned).to_vec(),
                move |choice| {
                    done.finish();
                    let result = outcome(choice, &version);
                    let weak = weak.clone();
                    let agent_dir = agent_dir.clone();
                    tokio::task::spawn_local(async move {
                        let Some(inner) = weak.upgrade() else { return };
                        let mut mode = InteractiveMode { inner };
                        match result {
                            Outcome::Update(version) => mode.run_update(&version).await,
                            Outcome::Later => {}
                            Outcome::Dismiss(version) => {
                                match dismiss_version(&agent_dir, &version) {
                                    Ok(()) => mode.show_status(&format!(
                                        "Update reminder dismissed for v{version}"
                                    )),
                                    Err(error) => mode.show_error(&format!(
                                        "Could not save update reminder preference: {error}"
                                    )),
                                }
                            }
                        }
                    });
                },
                move || cancel.finish(),
                ExtensionSelectorOptions::default(),
            );
            SelectorCreation {
                component: shared_component(selector),
                focus: SelectorFocus::Component,
                dispose: None,
            }
        });
    }

    #[doc(hidden)]
    pub fn test_show_update_prompt(&mut self, current: &str, release: LatestKianaRelease) {
        self.show_update_prompt(current, release);
    }

    async fn run_update(&mut self, version: &str) {
        if self
            .settings_manager()
            .get_updates_settings()
            .allow_self_update
            == Some(false)
        {
            self.show_warning("Self-update is disabled in settings.");
            return;
        }
        self.show_panel_text(&format!(
            "Running the self-updater for the v{version} release."
        ));
        // The CLI owns installation-method detection and the updater. Invoke the
        // running executable directly without shell interpolation or a PATH lookup.
        let result = match std::env::current_exe() {
            Ok(executable) => {
                tokio::process::Command::new(executable)
                    .args(["update", "--self"])
                    .stdin(std::process::Stdio::null())
                    .output()
                    .await
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(output) => {
                for bytes in [&output.stdout, &output.stderr] {
                    let text = String::from_utf8_lossy(bytes);
                    if !text.trim().is_empty() {
                        self.show_panel_text(text.trim_end());
                    }
                }
                if output.status.success() {
                    self.show_status(
                        "Self-update finished. Restart Kiana to use the updated version.",
                    );
                } else {
                    self.show_error(&format!("Self-update failed ({})", output.status));
                }
            }
            Err(error) => self.show_error(&format!("Could not start the self-updater: {error}")),
        }
    }
}

#[doc(hidden)]
pub fn test_update_prompt_outcomes(agent_dir: &Path, version: &str) -> io::Result<String> {
    CHOICES
        .iter()
        .map(|choice| {
            let result = outcome(choice, version);
            if let Outcome::Dismiss(version) = &result {
                dismiss_version(agent_dir, version)?;
            }
            Ok(format!("{choice} → {result:?}"))
        })
        .collect::<io::Result<Vec<_>>>()
        .map(|lines| lines.join("\n"))
}

#[doc(hidden)]
pub fn test_available_update<'a>(
    current: &str,
    latest: &'a str,
    dismissed: Option<&str>,
) -> Option<&'a str> {
    available_version(current, latest, dismissed)
}
