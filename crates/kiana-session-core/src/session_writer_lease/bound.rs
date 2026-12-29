//! Isolated bound-takeover protocol primitives (not yet wired to session takeover).
//!
//! The legacy `.takeover` marker is deliberately not used: older writers release
//! their lease without examining the proposed selection.  A permanent per-session
//! gate serializes publication, cancellation and a writer's decision.  The sender
//! holds the active lock for its entire request; a dead sender cannot leave a live
//! request merely because another window shares its PID.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiana_core::file_lock::FileLock;
use serde_json::{Value, json};

use super::owner::write_private_json;
use super::{lease_key, sibling_hidden_path};

fn marker_path(key: &Path) -> PathBuf {
    sibling_hidden_path(key, ".bound-takeover.json")
}
fn gate_path(key: &Path) -> PathBuf {
    sibling_hidden_path(key, ".bound-takeover.gate")
}
fn active_path(key: &Path) -> PathBuf {
    sibling_hidden_path(key, ".bound-takeover.active")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BoundSelection {
    pub session_id: String,
    pub provider: String,
    pub model_id: String,
    pub thinking: String,
    pub leaf_id: Option<Value>,
}

/// Owns the kernel-backed liveness lock until cancellation or completion.
pub(crate) struct BoundRequest {
    key: PathBuf,
    id: String,
    active: Option<FileLock>,
}

impl BoundRequest {
    pub(crate) fn publish(session_file: &Path, selection: &BoundSelection) -> io::Result<Self> {
        let key = lease_key(session_file);
        let _gate = FileLock::acquire_with_timeout(gate_path(&key), Duration::from_millis(250))?;
        let active = FileLock::try_acquire_exclusive(active_path(&key))?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "another bound takeover is pending",
            )
        })?;
        let id = uuid::Uuid::new_v4().to_string();
        let data = json!({
            "version": 1,
            "id": id,
            "state": "pending",
            "sessionId": selection.session_id,
            "provider": selection.provider,
            "modelId": selection.model_id,
            "thinking": selection.thinking,
            "leafPresent": selection.leaf_id.is_some(),
            "leafId": selection.leaf_id,
        });
        if kiana_json::stringify(&data).len() > 4096 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bound takeover selection is too large",
            ));
        }
        write_private_json(&marker_path(&key), &data)?;
        Ok(Self {
            key,
            id,
            active: Some(active),
        })
    }

    /// If the gate cannot be acquired, the caller must report an uncertain
    /// handoff rather than claiming the writer still owns the lease.
    pub(crate) fn finish(&mut self, wait: Duration) -> io::Result<()> {
        let _gate = FileLock::acquire_with_timeout(gate_path(&self.key), wait)?;
        let result = match read_marker(&self.key) {
            Ok(Some((id, _, _))) if id == self.id => std::fs::remove_file(marker_path(&self.key)),
            Ok(_) => Ok(()),
            Err(error) => Err(error),
        };
        self.active.take();
        result
    }

    pub(crate) fn rejected(&self) -> io::Result<bool> {
        let _gate =
            FileLock::acquire_with_timeout(gate_path(&self.key), Duration::from_millis(250))?;
        Ok(read_marker(&self.key)?.is_some_and(|(id, _, rejected)| id == self.id && rejected))
    }
}

fn read_marker(key: &Path) -> io::Result<Option<(String, BoundSelection, bool)>> {
    let path = marker_path(key);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid bound takeover marker",
        ));
    }
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(4097)
        .read_to_string(&mut text)?;
    if text.len() > 4096 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid bound takeover marker",
        ));
    }
    let value: Value = kiana_json::parse(&text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid bound takeover marker");
    if value.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(invalid());
    }
    let string = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(invalid)
    };
    let id = string("id")?;
    uuid::Uuid::parse_str(&id).map_err(|_| invalid())?;
    let rejected = match value.get("state").and_then(Value::as_str) {
        Some("pending") => false,
        Some("rejected") => true,
        _ => return Err(invalid()),
    };
    let leaf_id = match (
        value.get("leafPresent").and_then(Value::as_bool),
        value.get("leafId"),
    ) {
        (Some(true), Some(leaf)) => Some(leaf.clone()),
        (Some(false), Some(Value::Null)) => None,
        _ => return Err(invalid()),
    };
    Ok(Some((
        id,
        BoundSelection {
            session_id: string("sessionId")?,
            provider: string("provider")?,
            model_id: string("modelId")?,
            thinking: string("thinking")?,
            leaf_id,
        },
        rejected,
    )))
}

/// The returned guard must remain held through validation and writer release.
pub(crate) fn pending_under_gate(
    session_file: &Path,
) -> io::Result<Option<(FileLock, String, BoundSelection)>> {
    let key = lease_key(session_file);
    match std::fs::symlink_metadata(marker_path(&key)) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let gate = FileLock::acquire_with_timeout(gate_path(&key), Duration::from_millis(250))?;
    let Some((id, selection, rejected)) = read_marker(&key)? else {
        return Ok(None);
    };
    if rejected || FileLock::try_acquire_exclusive(active_path(&key))?.is_some() {
        // The sender exited or dropped its request. Do not release the writer.
        return Ok(None);
    }
    Ok(Some((gate, id, selection)))
}

/// Caller must hold the gate returned by `pending_under_gate`.
pub(crate) fn reject_under_gate(session_file: &Path, id: &str) -> io::Result<()> {
    let key = lease_key(session_file);
    let Some((current, selection, _)) = read_marker(&key)? else {
        return Ok(());
    };
    if current != id {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "bound request changed",
        ));
    }
    write_private_json(
        &marker_path(&key),
        &json!({
            "version": 1, "id": id, "state": "rejected", "sessionId": selection.session_id, "provider": selection.provider,
            "modelId": selection.model_id, "thinking": selection.thinking,
            "leafPresent": selection.leaf_id.is_some(), "leafId": selection.leaf_id,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection() -> BoundSelection {
        BoundSelection {
            session_id: "session".into(),
            provider: "local".into(),
            model_id: "two".into(),
            thinking: "off".into(),
            leaf_id: Some(json!("leaf")),
        }
    }

    #[test]
    fn pending_request_is_distinct_from_legacy_and_rejects_competitors() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let mut request = BoundRequest::publish(&file, &selection()).unwrap();
        assert!(!super::super::takeover_requested_path(&lease_key(&file)));
        assert_eq!(
            BoundRequest::publish(&file, &selection())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        let (guard, _, actual) = pending_under_gate(&file).unwrap().unwrap();
        assert_eq!(actual, selection());
        drop(guard);
        request.finish(Duration::from_secs(1)).unwrap();
        assert!(pending_under_gate(&file).unwrap().is_none());
    }

    #[test]
    fn cancelled_or_dropped_sender_is_not_a_live_request() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let request = BoundRequest::publish(&file, &selection()).unwrap();
        drop(request);
        assert!(pending_under_gate(&file).unwrap().is_none());
        let mut next = BoundRequest::publish(&file, &selection()).unwrap();
        next.finish(Duration::from_secs(1)).unwrap();
    }

    #[test]
    fn cancellation_cannot_complete_during_writer_decision() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let mut request = BoundRequest::publish(&file, &selection()).unwrap();
        let (gate, _, _) = pending_under_gate(&file).unwrap().unwrap();
        assert_eq!(
            request.finish(Duration::ZERO).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        drop(gate);
        request.finish(Duration::from_secs(1)).unwrap();
        assert!(pending_under_gate(&file).unwrap().is_none());
    }
    #[test]
    fn malformed_or_missing_leaf_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let key = lease_key(&file);
        let _request = BoundRequest::publish(&file, &selection()).unwrap();
        let text = std::fs::read_to_string(marker_path(&key)).unwrap();
        let original: Value = kiana_json::parse(&text).unwrap();
        let mut missing = original.clone();
        missing.as_object_mut().unwrap().remove("leafId");
        write_private_json(&marker_path(&key), &missing).unwrap();
        assert_eq!(
            read_marker(&key).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut invalid = original;
        invalid
            .as_object_mut()
            .unwrap()
            .insert("leafPresent".into(), json!(false));
        write_private_json(&marker_path(&key), &invalid).unwrap();
        assert_eq!(
            read_marker(&key).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    #[test]
    fn raw_leaf_identity_round_trips_without_collapsing_null_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        for leaf in [
            None,
            Some(Value::Null),
            Some(json!(42)),
            Some(json!("leaf")),
        ] {
            let mut expected = selection();
            expected.leaf_id = leaf;
            let mut request = BoundRequest::publish(&file, &expected).unwrap();
            let (gate, _, actual) = pending_under_gate(&file).unwrap().unwrap();
            assert_eq!(actual, expected);
            drop(gate);
            request.finish(Duration::from_secs(1)).unwrap();
        }
    }
}
