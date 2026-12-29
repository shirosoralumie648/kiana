//! In-process evidence for the bytes read and the content sent to the model.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use kiana_ai::types::UserContentBlock;

tokio::task_local! {
    static READ_CALL_ID: String;
}

/// Binds a read's backend calls to its tool call ID without changing other tasks.
pub(crate) async fn with_call_id<F: std::future::Future>(id: String, future: F) -> F::Output {
    READ_CALL_ID.scope(id, future).await
}

#[derive(Debug, Default)]
struct Call {
    versions: BTreeSet<String>,
    output: Option<String>,
    wire_output: Option<String>,
    sent: bool,
    wire_sent: bool,
}

#[derive(Debug, Default)]
struct State {
    calls: BTreeMap<String, Call>,
    unverified: bool,
    task_sent: bool,
    wire_seen: bool,
    host_adapter_verified: bool,
}

/// Private host-side tracking; data is never accepted from model output.
#[derive(Debug)]
pub(crate) struct ReadEvidence {
    source: PathBuf,
    state: Mutex<State>,
}

impl ReadEvidence {
    pub(crate) fn new(source: PathBuf) -> Self {
        Self {
            source,
            state: Mutex::new(State::default()),
        }
    }

    pub(crate) fn mark_unverified(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unverified = true;
    }

    pub(crate) fn allows(&self, path: &Path) -> bool {
        path == self.source
    }

    pub(crate) fn current_source_bytes(&self, path: &Path, bytes: &[u8]) {
        if READ_CALL_ID
            .try_with(|id| self.source_bytes(id, path, bytes))
            .is_err()
        {
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .unverified = true;
        }
    }

    /// Called on the exact bytes returned by the authorized local read operation.
    pub(crate) fn source_bytes(&self, call_id: &str, path: &Path, bytes: &[u8]) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if path != self.source || call_id.is_empty() {
            state.unverified = true;
            return;
        }
        if state.calls.len() >= 256 && !state.calls.contains_key(call_id) {
            state.unverified = true;
            return;
        }
        state
            .calls
            .entry(call_id.into())
            .or_default()
            .versions
            .insert(crate::subagent::result::sha256_hex(bytes));
    }

    /// Called with the unmodified result of the host-built-in read tool.
    pub(crate) fn tool_output(&self, call_id: &str, content: Vec<UserContentBlock>, failed: bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(call) = state.calls.get_mut(call_id) else {
            state.unverified = true;
            return;
        };
        if failed
            || call.output.is_some()
            || call.versions.len() != 1
            || content
                .iter()
                .any(|block| !matches!(block, UserContentBlock::Text(_)))
        {
            state.unverified = true;
            return;
        }
        call.output = content_hash(&content);
        let text = content
            .iter()
            .filter_map(|block| match block {
                UserContentBlock::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        call.wire_output =
            (!text.trim().is_empty()).then(|| crate::subagent::result::sha256_hex(text.as_bytes()));
        if call.output.is_none() || call.wire_output.is_none() {
            state.unverified = true;
        }
    }

    /// Called for a tool result in the actual normalized model request, after hooks.
    pub(crate) fn sent_result(
        &self,
        call_id: &str,
        tool: &str,
        content: &[UserContentBlock],
        failed: bool,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(call) = state.calls.get_mut(call_id) else {
            state.unverified = true;
            return;
        };
        if failed || tool != "read" || call.output != content_hash(content) {
            state.unverified = true;
        } else {
            call.sent = true;
        }
    }

    /// The original task must appear unchanged in the provider request.
    pub(crate) fn sent_task(&self, matched: bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if matched {
            state.task_sent = true;
        } else {
            state.unverified = true;
        }
    }

    /// Checks the host adapter's final OpenAI Responses payload, after projection.
    pub(crate) fn openai_payload(&self, payload: &serde_json::Value, task: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(input) = payload.get("input").and_then(serde_json::Value::as_array) else {
            state.unverified = true;
            return;
        };
        let users = input
            .iter()
            .filter(|item| item.get("role").and_then(serde_json::Value::as_str) == Some("user"))
            .collect::<Vec<_>>();
        let task_ok = match users.as_slice() {
            [user] => user.get("content").and_then(serde_json::Value::as_array).is_some_and(|content| {
                matches!(content.as_slice(), [item] if item.get("type").and_then(serde_json::Value::as_str) == Some("input_text") && item.get("text").and_then(serde_json::Value::as_str) == Some(task))
            }),
            _ => false,
        };
        if !task_ok {
            state.unverified = true;
            return;
        }
        for call in state.calls.values_mut() {
            call.wire_sent = false;
        }
        let mut seen = BTreeSet::new();
        for item in input {
            let Some(kind) = item.get("type").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if kind != "function_call_output" && kind != "custom_tool_call_output" {
                continue;
            }
            let Some(id) = item.get("call_id").and_then(serde_json::Value::as_str) else {
                state.unverified = true;
                return;
            };
            let Some(output) = item.get("output").and_then(serde_json::Value::as_str) else {
                state.unverified = true;
                return;
            };
            if !seen.insert(id.to_owned()) {
                state.unverified = true;
                return;
            }
            let matching = state
                .calls
                .keys()
                .filter(|key| key.split('|').next() == Some(id))
                .cloned()
                .collect::<Vec<_>>();
            let [key] = matching.as_slice() else {
                state.unverified = true;
                return;
            };
            let call = state.calls.get_mut(key).expect("selected call exists");
            if call.wire_output.as_deref()
                != Some(crate::subagent::result::sha256_hex(output.as_bytes()).as_str())
            {
                state.unverified = true;
                return;
            }
            call.wire_sent = true;
        }
        state.wire_seen = true;
    }

    pub(crate) fn host_adapter(&self, verified: bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if verified {
            state.host_adapter_verified = true;
        } else {
            state.unverified = true;
        }
    }

    #[cfg(test)]
    pub(crate) fn simulate_host_adapter(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .host_adapter_verified = true;
    }

    /// A version is known only when all observed calls are valid and agree.
    pub(crate) fn version(&self) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.unverified
            || !state.task_sent
            || !state.wire_seen
            || !state.host_adapter_verified
            || state.calls.is_empty()
            || state
                .calls
                .values()
                .any(|call| !call.sent || !call.wire_sent || call.versions.len() != 1)
        {
            return None;
        }
        let versions = state
            .calls
            .values()
            .flat_map(|call| call.versions.iter())
            .collect::<BTreeSet<_>>();
        if versions.len() == 1 {
            versions.first().map(|version| version.to_string())
        } else {
            None
        }
    }
}

fn content_hash(content: &[UserContentBlock]) -> Option<String> {
    let value = serde_json::to_value(content).ok()?;
    Some(crate::subagent::result::sha256_hex(
        kiana_json::stringify_native(&value).as_bytes(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{TextContent, TextKind};

    fn text(value: &str) -> Vec<UserContentBlock> {
        vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: value.into(),
            text_signature: None,
        })]
    }

    #[test]
    fn records_the_bytes_really_delivered_not_the_later_file() {
        let evidence = ReadEvidence::new("/a.txt".into());
        evidence.sent_task(true);
        evidence.simulate_host_adapter();
        evidence.source_bytes("one", Path::new("/a.txt"), b"B");
        evidence.tool_output("one", text("B"), false);
        evidence.sent_result("one", "read", &text("B"), false);
        evidence.openai_payload(
            &serde_json::json!({"input": [
                {"role": "user", "content": [{"type": "input_text", "text": "task"}]},
                {"type": "function_call_output", "call_id": "one", "output": "B"}
            ]}),
            "task",
        );
        assert_eq!(
            evidence.version(),
            Some(crate::subagent::result::sha256_hex(b"B"))
        );
    }

    #[test]
    fn changed_hook_output_or_multiple_versions_are_unverified() {
        let changed = ReadEvidence::new("/a.txt".into());
        changed.sent_task(true);
        changed.source_bytes("one", Path::new("/a.txt"), b"B");
        changed.tool_output("one", text("B"), false);
        changed.sent_result("one", "read", &text("A"), false);
        assert_eq!(changed.version(), None);

        let mixed = ReadEvidence::new("/a.txt".into());
        mixed.sent_task(true);
        for (id, value) in [("one", "A"), ("two", "B")] {
            mixed.source_bytes(id, Path::new("/a.txt"), value.as_bytes());
            mixed.tool_output(id, text(value), false);
            mixed.sent_result(id, "read", &text(value), false);
        }
        assert_eq!(mixed.version(), None);
    }

    #[test]
    fn missing_delivery_and_same_name_other_path_are_unverified() {
        let unsent = ReadEvidence::new("/first/a.txt".into());
        unsent.source_bytes("one", Path::new("/first/a.txt"), b"A");
        unsent.tool_output("one", text("A"), false);
        assert_eq!(unsent.version(), None);
        let other = ReadEvidence::new("/first/a.txt".into());
        other.source_bytes("one", Path::new("/second/a.txt"), b"A");
        other.tool_output("one", text("A"), false);
        other.sent_result("one", "read", &text("A"), false);
        assert_eq!(other.version(), None);
    }
    #[test]
    fn provider_payload_must_include_unchanged_task_and_tool_result() {
        let evidence = ReadEvidence::new("/a.txt".into());
        evidence.sent_task(true);
        evidence.source_bytes("one", Path::new("/a.txt"), b"B");
        evidence.tool_output("one", text("B"), false);
        evidence.sent_result("one", "read", &text("B"), false);
        evidence.openai_payload(
            &serde_json::json!({"input": [
                {"role": "user", "content": [{"type": "input_text", "text": "task"}]},
                {"type": "function_call_output", "call_id": "one", "output": "A"}
            ]}),
            "task",
        );
        assert_eq!(evidence.version(), None);
    }
    #[test]
    fn payload_without_host_adapter_proof_is_not_verified() {
        let evidence = ReadEvidence::new("/a.txt".into());
        evidence.sent_task(true);
        evidence.source_bytes("one", Path::new("/a.txt"), b"B");
        evidence.tool_output("one", text("B"), false);
        evidence.sent_result("one", "read", &text("B"), false);
        evidence.openai_payload(
            &serde_json::json!({"input": [
                {"role": "user", "content": [{"type": "input_text", "text": "task"}]},
                {"type": "function_call_output", "call_id": "one", "output": "B"}
            ]}),
            "task",
        );
        assert_eq!(evidence.version(), None);
    }
}
