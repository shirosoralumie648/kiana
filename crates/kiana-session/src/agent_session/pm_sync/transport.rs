//! Only communicate with a user-selected Worker origin. The workspace, model,
//! extensions and HTTP clients cannot supply an endpoint or a bearer token.

use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Core, PmTimelineEntry, SyncState};

const RESERVED_PREFIX: &str = "KIANA-DESK-";
const CONFIG_LIMIT: u64 = 32_768;
const EVENT_LIMIT: usize = 1_500_000;
const TIMELINE_PATH: &str = "/api/v1/timeline/events";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    enabled: bool,
    endpoint: String,
    token: String,
    device_id: String,
    label: String,
    #[serde(default)]
    projects: Vec<Project>,
    desk: Option<Desk>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Desk {
    profile_id: String,
    channel: uuid::Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    directory: PathBuf,
    repo_fingerprint: String,
}

/// Intentionally neither Debug nor Serialize. The authorization and local
/// workspace paths are never included in status messages or timeline data.
pub(super) struct Account {
    url: Url,
    token: String,
    pub(super) profile: [u8; 32],
    pub(super) device: String,
    label: String,
    repo: String,
    pub(super) desk: bool,
}

fn origin(value: &str) -> Result<Url, SyncState> {
    let mut url = Url::parse(value).map_err(|_| SyncState::InvalidConfig)?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || !(url.scheme() == "https" || (local && url.scheme() == "http"))
    {
        return Err(SyncState::InvalidConfig);
    }
    if !local && kiana_core::config::is_offline_mode_enabled() {
        return Err(SyncState::Unavailable);
    }
    url.set_path(TIMELINE_PATH);
    Ok(url)
}

pub(super) fn device_id(value: &str) -> bool {
    value.len() <= 128
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn private_profile(core: &Core) -> Result<(PathBuf, Vec<u8>), SyncState> {
    let path = core.settings_manager.agent_dir().join("pm-sync.json");
    let metadata = fs::symlink_metadata(&path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => SyncState::Disabled,
        _ => SyncState::InvalidConfig,
    })?;
    if !metadata.is_file() || metadata.len() > CONFIG_LIMIT {
        return Err(SyncState::InvalidConfig);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        if metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
            || metadata.uid() != {
                // SAFETY: geteuid takes no arguments and only reads the effective user ID.
                unsafe { libc::geteuid() }
            }
        {
            return Err(SyncState::InvalidConfig);
        }
    }
    let cwd = core
        .with_session(|m| PathBuf::from(m.get_cwd()))
        .canonicalize()
        .map_err(|_| SyncState::Disabled)?;
    if path
        .canonicalize()
        .map_err(|_| SyncState::InvalidConfig)?
        .starts_with(&cwd)
    {
        return Err(SyncState::InvalidConfig);
    }
    let mut bytes = Vec::new();
    let file = options.open(&path).map_err(|_| SyncState::InvalidConfig)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata().map_err(|_| SyncState::InvalidConfig)?;
        if opened.ino() != metadata.ino()
            || opened.dev() != metadata.dev()
            || opened.mode() != metadata.mode()
            || opened.nlink() != 1
            || opened.uid() != metadata.uid()
        {
            return Err(SyncState::InvalidConfig);
        }
    }
    file.take(CONFIG_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SyncState::InvalidConfig)?;
    if bytes.len() > CONFIG_LIMIT as usize {
        return Err(SyncState::InvalidConfig);
    }
    Ok((cwd, bytes))
}

impl Account {
    pub(super) fn load(core: &Core) -> Result<Self, SyncState> {
        if crate::provenance::is_ephemeral_env()
            || core.session_file().is_none()
            || core
                .continuity
                .as_ref()
                .and_then(|c| c.work_store())
                .is_none()
        {
            return Err(SyncState::Disabled);
        }
        // Desk startup deliberately disables all project trust. Only a
        // private, locally bound desk may opt into a separate channel.
        let desk_root = core.with_session(crate::personal_home::portfolio::desk_root);
        if desk_root.is_none() && !core.settings_manager.is_project_trusted() {
            return Err(SyncState::Disabled);
        }
        let (cwd, bytes) = private_profile(core)?;
        let profile: Profile =
            serde_json::from_slice(&bytes).map_err(|_| SyncState::InvalidConfig)?;
        if !profile.enabled {
            return Err(SyncState::Disabled);
        }
        let desk = desk_root.is_some();
        let repo = if let Some(root) = desk_root {
            let binding = profile.desk.as_ref().ok_or(SyncState::Disabled)?;
            let owner = crate::personal_home::load(&root)
                .map_err(|_| SyncState::InvalidConfig)?
                .ok_or(SyncState::Disabled)?;
            if binding.profile_id != owner.profile_id
                || binding.channel.is_nil()
                || !core.on_pm_home()
            {
                return Err(SyncState::Disabled);
            }
            let channel = format!("kiana:personal-desk:v1:{}", binding.channel);
            let fingerprint = format!(
                "sha256:{}",
                crate::subagent::result::sha256_hex(channel.as_bytes())
            );
            if profile
                .projects
                .iter()
                .any(|p| p.repo_fingerprint == fingerprint)
            {
                return Err(SyncState::InvalidConfig);
            }
            fingerprint
        } else {
            let mut projects = profile
                .projects
                .into_iter()
                .filter(|p| p.directory.is_absolute() && p.directory == cwd);
            let project = projects.next().ok_or(SyncState::Disabled)?;
            if projects.next().is_some() {
                return Err(SyncState::InvalidConfig);
            }
            project.repo_fingerprint
        };
        if !device_id(&profile.device_id)
            || profile.label.trim().is_empty()
            || profile.label.len() > 128
            || profile.label.chars().any(char::is_control)
            || profile.token.is_empty()
            || !profile.token.bytes().all(|b| b.is_ascii_graphic())
            || !repo
                .strip_prefix("sha256:")
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(SyncState::InvalidConfig);
        }
        Ok(Self {
            profile: Sha256::digest(&bytes).into(),
            url: origin(&profile.endpoint)?,
            token: profile.token,
            device: profile.device_id,
            label: profile.label,
            repo,
            desk,
        })
    }

    pub(super) fn still_authorized(&self, core: &Core) -> bool {
        Self::load(core).is_ok_and(|now| self.profile == now.profile && self.repo == now.repo)
    }

    async fn request(&self, body: Option<Value>) -> Result<Value, SyncState> {
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| SyncState::Unavailable)?;
        let request = match body {
            None => {
                let mut url = self.url.clone();
                url.set_query(Some("view=home&limit=64"));
                client.get(url)
            }
            Some(body) => client.post(self.url.clone()).json(&body),
        };
        let mut response = request
            .header("authorization", format!("Bearer {}", self.token))
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|_| SyncState::Unavailable)?;
        if !response.status().is_success() {
            return Err(SyncState::Unavailable);
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| SyncState::Unavailable)? {
            if data.len().saturating_add(chunk.len()) > EVENT_LIMIT {
                return Err(SyncState::Unavailable);
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).map_err(|_| SyncState::Unavailable)
    }

    fn filtered(&self, text: &str) -> String {
        kiana_memory::redact(&kiana_core::redact::redact(text, &[&self.token]))
    }

    fn parse_home(&self, event: &Value) -> Option<PmTimelineEntry> {
        let source = &event["device_capsule"];
        if event["type"] != "home_message"
            || !event["work_id"].is_null()
            || source["repo_fingerprint"] != self.repo
        {
            return None;
        }
        let id = source["device_id"].as_str()?;
        let seq = event["seq"].as_u64()?;
        let label = source["label"].as_str()?;
        let text = event["data"]["text"].as_str()?;
        if seq == 0
            || !device_id(id)
            || label.len() > 128
            || text.len() > 65_536
            || text.trim().is_empty()
        {
            return None;
        }
        Some(PmTimelineEntry {
            seq,
            at_ms: event["at_ms"].as_u64()?,
            local: self.device == id,
            device: crate::panel_commands::sanitize_status_text(&self.filtered(label)),
            text: self.filtered(text),
        })
    }

    pub(super) async fn recent(&self) -> Result<Vec<PmTimelineEntry>, SyncState> {
        let mut entries = self.read_channel().await?;
        // Typed desk messages require separate local review, including unknown versions.
        if self.desk {
            entries.retain(|entry| !entry.text.trim_start().starts_with(RESERVED_PREFIX));
        }
        Ok(entries)
    }

    pub(super) async fn read_channel(&self) -> Result<Vec<PmTimelineEntry>, SyncState> {
        Ok(self
            .read_sources()
            .await?
            .into_iter()
            .map(|(_, entry)| entry)
            .collect())
    }

    /// Keep the declared device ID distinct from its human-readable label.
    /// It is for routing only. It is not proof that a device is genuine.
    pub(super) async fn read_sources(&self) -> Result<Vec<(String, PmTimelineEntry)>, SyncState> {
        let response = self.request(None).await?;
        let events = response["events"]
            .as_array()
            .ok_or(SyncState::Unavailable)?;
        if events.len() > 64 {
            return Err(SyncState::Unavailable);
        }
        let mut entries: Vec<_> = events
            .iter()
            .filter_map(|event| {
                let item = self.parse_home(event)?;
                Some((event["device_capsule"]["device_id"].as_str()?.into(), item))
            })
            .collect();
        entries.sort_by_key(|(_, entry)| entry.seq);
        entries.dedup_by_key(|(_, entry)| entry.seq);
        Ok(entries)
    }

    pub(super) async fn publish(&self, user: &str, answer: &str) -> Result<(), SyncState> {
        // The existing timeline accepts one text field. Pair the two sides in
        // one event. Never retry a POST after an ambiguous response.
        if self.desk {
            return Err(SyncState::Disabled);
        }
        self.post_text(&format!("User\n{user}\n\nKiana PM\n{answer}"))
            .await
    }

    pub(super) async fn share_note(&self, note: &str) -> Result<(), SyncState> {
        if !self.desk || note.trim().is_empty() || note.trim_start().starts_with(RESERVED_PREFIX) {
            return Err(SyncState::Disabled);
        }
        self.post_text(note).await
    }

    pub(super) fn can_send_envelope(&self, wire: &str) -> bool {
        // Redaction must never silently rewrite an acceptance criterion.
        self.desk
            && wire.len() <= 16_384
            && wire.starts_with(RESERVED_PREFIX)
            && self.filtered(wire) == wire
    }

    pub(super) async fn send_envelope(&self, wire: &str) -> Result<(), SyncState> {
        if !self.can_send_envelope(wire) {
            return Err(SyncState::Disabled);
        }
        self.post_text(wire).await
    }

    async fn post_text(&self, input: &str) -> Result<(), SyncState> {
        let text = self.filtered(input);
        if text.len() > 16_384 {
            return Err(SyncState::TooLong);
        }
        let body = json!({
            "type":"home_message", "text":text,
            "device_capsule":{"device_id":self.device, "label":self.label, "repo_fingerprint":self.repo, "transport":"cloud_relay"}
        });
        let response = self
            .request(Some(body))
            .await
            .map_err(|_| SyncState::PublishUnconfirmed)?;
        if !self
            .parse_home(&response["event"])
            .is_some_and(|entry| entry.local && entry.text == text)
        {
            return Err(SyncState::PublishUnconfirmed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_must_pin_one_origin_without_path_credentials_or_query() {
        assert_eq!(
            origin("http://127.0.0.1:4242").unwrap().path(),
            TIMELINE_PATH
        );
        assert!(origin("http://[::1]:6143").is_ok());
        for endpoint in [
            "http://example.com",
            "http://127.0.0.1.evil.invalid",
            "https://a:b@example.com",
            "https://example.com/proxy",
            "https://example.com/?q=1",
            "https://example.com/#x",
            "file:///tmp",
        ] {
            assert!(
                matches!(origin(endpoint), Err(SyncState::InvalidConfig)),
                "{endpoint}"
            );
        }
    }

    #[test]
    fn only_unbound_home_text_for_the_same_project_can_enter_history() {
        let account = Account {
            url: origin("http://127.0.0.1").unwrap(),
            profile: [0; 32],
            token: "local-test-credential".into(),
            desk: false,
            device: "Mac".into(),
            label: "Desktop".into(),
            repo: "test-repo".into(),
        };
        let mut event = json!({"type":"home_message", "seq":1, "at_ms":500,
            "device_capsule":{"device_id":"PC","label":"Office","repo_fingerprint":"test-repo"},
            "data":{"text":"Hello local-test-credential password=hunter2"}});
        let entry = account.parse_home(&event).unwrap();
        assert!(!entry.local && entry.text.contains("Hello"));
        assert!(!entry.text.contains("hunter2") && !entry.text.contains(&account.token));
        for (path, value) in [
            ("/type", json!("approval_requested")),
            ("/seq", json!(0)),
            ("/device_capsule/repo_fingerprint", json!("foreign")),
            ("/device_capsule/device_id", json!("")),
            ("/data/text", json!("   ")),
            ("/at_ms", json!(-1)),
        ] {
            let mut malformed = event.clone();
            *malformed.pointer_mut(path).unwrap() = value;
            assert!(account.parse_home(&malformed).is_none(), "{path}");
        }
        event["work_id"] = json!("w-private");
        assert!(account.parse_home(&event).is_none());
    }
}
