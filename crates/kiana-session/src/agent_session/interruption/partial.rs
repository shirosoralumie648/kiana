//! Human-only `.partial` sidecar for text received before an interrupted stream.
//! It never enters `.jsonl` and never enters model context.

use super::*;
use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

const MAX_PARTIAL_BYTES: usize = 65_536;
const THROTTLE: Duration = Duration::from_millis(150);

struct PartialCache {
    last_write: Option<Instant>,
    anchor: String,
    text: String,
}

fn partials() -> &'static Mutex<HashMap<String, PartialCache>> {
    static PARTIALS: std::sync::OnceLock<Mutex<HashMap<String, PartialCache>>> =
        std::sync::OnceLock::new();
    PARTIALS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sidecar_path(core: &Core) -> Option<String> {
    core.session_file().map(|file| format!("{file}.partial"))
}

fn utf8_tail(text: &str) -> &str {
    if text.len() <= MAX_PARTIAL_BYTES {
        return text;
    }
    let mut start = text.len() - MAX_PARTIAL_BYTES;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn write_sidecar(path: &str, session_id: &str, anchor: &str, text: &str) -> std::io::Result<()> {
    let body = kiana_json::stringify(&serde_json::json!({
        "v": 1,
        "sessionId": session_id,
        "anchor": anchor,
        "text": utf8_tail(text),
    }));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(body.as_bytes())?;
    file.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub(super) fn read_partial(core: &Core, task: &InterruptedTask) -> Option<String> {
    let path = sidecar_path(core)?;
    let raw = std::fs::read_to_string(path).ok()?;
    let value = kiana_json::parse_native(&raw).ok()?;
    if value["v"] != 1 || value["sessionId"].as_str() != Some(task.session.as_str()) {
        return None;
    }
    let text = value["text"].as_str()?;
    if text.is_empty() {
        return None;
    }
    let anchor = value["anchor"].as_str().unwrap_or("");
    let branch = core.branch();
    let user_pos = branch.iter().position(|e| e.id() == task.user_id)?;
    let anchor_pos = branch.iter().position(|e| e.id() == anchor)?;
    if anchor_pos < user_pos || !current(&branch, task) {
        return None;
    }
    Some(text.to_owned())
}

impl Core {
    pub(in crate::agent_session) fn note_stream_partial(&self, message: &AgentMessage) {
        if as_assistant(message).is_none() {
            return;
        }
        let text = agent_message_text(message);
        if text.is_empty() {
            return;
        }
        let Some(path) = sidecar_path(self) else {
            return;
        };
        let anchor = self.with_session(|m| m.get_leaf_id().unwrap_or_default().to_owned());
        let session_id = self.session_id();
        let mut map = lock(partials());
        let cache = map.entry(path.clone()).or_insert_with(|| PartialCache {
            last_write: None,
            anchor: anchor.clone(),
            text: String::new(),
        });
        cache.text = text;
        if !anchor.is_empty() {
            cache.anchor = anchor;
        }
        if cache
            .last_write
            .is_none_or(|last| last.elapsed() >= THROTTLE)
        {
            let anchor = cache.anchor.clone();
            let text = cache.text.clone();
            if write_sidecar(&path, &session_id, &anchor, &text).is_ok() {
                cache.last_write = Some(Instant::now());
            }
        }
    }

    pub(in crate::agent_session) fn note_message_persisted(
        &self,
        entry_id: Option<&str>,
        message: &AgentMessage,
    ) {
        if entry_id.is_none() {
            return;
        }
        let Some(assistant) = as_assistant(message) else {
            return;
        };
        if assistant.stop_reason != StopReason::Error
            && assistant.stop_reason != StopReason::Aborted
        {
            self.clear_stream_partial();
            return;
        }
        let Some(path) = sidecar_path(self) else {
            return;
        };
        let mut map = lock(partials());
        if let Some(cache) = map.get_mut(&path)
            && !cache.text.is_empty()
        {
            let session_id = self.session_id();
            if write_sidecar(&path, &session_id, &cache.anchor, &cache.text).is_ok() {
                cache.last_write = Some(Instant::now());
            }
        }
    }

    pub(in crate::agent_session) fn clear_stream_partial(&self) {
        if let Some(path) = sidecar_path(self) {
            let mut map = lock(partials());
            map.remove(&path);
            let _ = std::fs::remove_file(&path);
        }
    }
}
