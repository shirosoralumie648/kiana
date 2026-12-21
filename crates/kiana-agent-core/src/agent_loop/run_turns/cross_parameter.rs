//! Conservative, per-run cross-parameter startup-failure reminder.
//!
//! Only fingerprints are retained. A batch counts at most once; any executed
//! result that is not a recognized failure breaks the streak.
use std::collections::HashSet;

use kiana_ai::types::ToolResultMessage;
use sha2::{Digest, Sha256};

use crate::loop_guard::{repeat_key, tool_result_text};
use crate::types::AgentToolCall;

#[derive(Default)]
pub(super) struct CrossParameterFailures {
    reason: Option<String>,
    calls: HashSet<String>,
    batches: usize,
    warned: bool,
    pending: bool,
}

impl CrossParameterFailures {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn take_reminder(&mut self) -> Option<String> {
        std::mem::take(&mut self.pending).then(|| "<loop-guard kind=\"cross_parameter_startup_failure\">Several different calls failed with the same startup error. Check the toolchain or environment before retrying; the calls may not have started.</loop-guard>".to_owned())
    }

    pub(super) fn observe_batch(
        &mut self,
        calls: &[AgentToolCall],
        results: &[ToolResultMessage],
        skipped_from: Option<usize>,
    ) {
        let mut executed = false;
        let mut observations = Vec::new();
        for (index, (call, result)) in calls.iter().zip(results).enumerate() {
            if skipped_from.is_some_and(|first| index >= first) || result.duration_ms.is_none() {
                continue;
            }
            executed = true;
            if call.id != result.tool_call_id || call.name != result.tool_name || !result.is_error {
                self.reset();
                return;
            }
            let Some(reason) = fingerprint(&call.name, &tool_result_text(result)) else {
                self.reset();
                return;
            };
            observations.push((reason, repeat_key(&call.name, &call.arguments)));
        }
        // A wholly unexecuted batch contributes nothing, even if cancelled or denied.
        if executed {
            self.observe_fingerprints(&observations);
        }
    }

    fn observe_fingerprints(&mut self, observations: &[(String, String)]) {
        let Some((reason, _)) = observations.first() else {
            return;
        };
        if observations.iter().any(|(other, _)| other != reason) {
            self.reset();
            return;
        }
        let batch_calls: HashSet<_> = observations.iter().map(|(_, key)| key.clone()).collect();
        if self.reason.as_ref() != Some(reason) {
            self.reset();
            self.reason = Some(reason.clone());
            self.calls = batch_calls;
            self.batches = 1;
            return;
        }
        // A previously reported episode stays reported until its reason changes,
        // a success occurs, or the user supplies a new goal.
        if self.warned {
            return;
        }
        if !self.calls.is_disjoint(&batch_calls) {
            // Same arguments are covered by the existing same-call detector.
            self.calls = batch_calls;
            self.batches = 1;
            return;
        }
        self.calls.extend(batch_calls);
        self.batches += 1;
        if self.batches >= 3 && !self.warned {
            self.pending = true;
            self.warned = true;
        }
    }
}

// Match only unambiguous startup diagnostics. Preserve the complete error line
// (including the missing executable/toolchain) in the digest; never retain it.
// Additional output is new evidence, so it prevents a match rather than being
// stripped or normalized. The shell's fixed exit-status suffix is not evidence.
fn fingerprint(tool: &str, output: &str) -> Option<String> {
    if !matches!(
        tool.to_ascii_lowercase().as_str(),
        "bash" | "shell" | "execute_bash" | "run_shell" | "run_shell_command" | "powershell"
    ) {
        return None;
    }
    if output.len() > 1024 {
        return None;
    }
    let mut lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let line = lines.next()?;
    let code = if let Some(status) = lines.next() {
        let code = status
            .strip_prefix("Command exited with code ")?
            .parse::<u32>()
            .ok()?;
        if code == 0 || lines.next().is_some() {
            return None;
        }
        Some(code)
    } else {
        None
    };
    let startup_error = line == "error: no default toolchain configured"
        || (line.starts_with("error: toolchain ") && line.ends_with(" is not installed"))
        || (line.starts_with("error: linker `") && line.ends_with("` not found"))
        || (line.ends_with(": command not found")
            && ["bash: ", "/bin/bash: ", "/usr/bin/bash: ", "sh: "]
                .iter()
                .any(|prefix| line.starts_with(prefix)));
    if !startup_error {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(tool.as_bytes());
    hash.update([0]);
    hash.update(line.as_bytes());
    hash.update(code.unwrap_or_default().to_be_bytes());
    Some(hex::encode(hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(arg: &str, error: &str) -> (String, String) {
        (fingerprint("bash", error).unwrap(), arg.into())
    }
    const ERROR: &str = "error: linker `cc` not found\nCommand exited with code 101";

    #[test]
    fn three_distinct_batches_warn_once_and_remain_advisory() {
        let mut state = CrossParameterFailures::default();
        for arg in ["a", "b"] {
            state.observe_fingerprints(&[observation(arg, ERROR)]);
            assert!(state.take_reminder().is_none());
        }
        state.observe_fingerprints(&[observation("c", ERROR)]);
        assert!(state.take_reminder().unwrap().contains("startup error"));
        state.observe_fingerprints(&[observation("d", ERROR)]);
        assert!(state.take_reminder().is_none());
    }

    #[test]
    fn parallel_is_one_batch_and_same_arguments_do_not_duplicate_warning() {
        let mut state = CrossParameterFailures::default();
        state.observe_fingerprints(&[
            observation("a", ERROR),
            observation("b", ERROR),
            observation("c", ERROR),
        ]);
        assert!(state.take_reminder().is_none());
        state.observe_fingerprints(&[observation("a", ERROR)]);
        state.observe_fingerprints(&[observation("a", ERROR)]);
        assert!(state.take_reminder().is_none());
    }

    #[test]
    fn changed_error_or_goal_restarts_and_objects_stay_distinct() {
        let mut state = CrossParameterFailures::default();
        state.observe_fingerprints(&[observation("a", ERROR)]);
        state.observe_fingerprints(&[observation("b", ERROR)]);
        state.observe_fingerprints(&[observation("c", "error: linker `ld` not found")]);
        assert!(state.take_reminder().is_none());
        state.reset();
        for arg in ["a", "b", "c"] {
            state.observe_fingerprints(&[observation(arg, ERROR)]);
        }
        assert!(state.take_reminder().is_some());
    }

    fn batch(
        arg: &str,
        text: &str,
        executed: bool,
        is_error: bool,
    ) -> (AgentToolCall, ToolResultMessage) {
        let call = serde_json::from_value(serde_json::json!({
            "type": "toolCall", "id": arg, "name": "bash", "arguments": {"command": arg}
        }))
        .unwrap();
        let result = serde_json::from_value(serde_json::json!({
            "role": "toolResult", "toolCallId": arg, "toolName": "bash",
            "content": [{"type": "text", "text": text}], "isError": is_error,
            "timestamp": 0, "durationMs": if executed { Some(1.0) } else { None }
        }))
        .unwrap();
        (call, result)
    }

    #[test]
    fn real_batch_settlement_excludes_unexecuted_and_resets_on_success() {
        let mut state = CrossParameterFailures::default();
        for arg in ["a", "b"] {
            let (call, result) = batch(arg, ERROR, true, true);
            state.observe_batch(&[call], &[result], None);
        }
        let (call, denied) = batch("denied", ERROR, false, true);
        state.observe_batch(&[call], &[denied], None);
        let (call, success) = batch("ok", "done", true, false);
        state.observe_batch(&[call], &[success], None);
        let (call, error) = batch("c", ERROR, true, true);
        state.observe_batch(&[call], &[error], None);
        assert!(state.take_reminder().is_none());
        for arg in ["d", "e"] {
            let (call, result) = batch(arg, ERROR, true, true);
            state.observe_batch(&[call], &[result], None);
        }
        assert!(state.take_reminder().is_some());
        for arg in ["e", "f", "g", "h"] {
            let (call, result) = batch(arg, ERROR, true, true);
            state.observe_batch(&[call], &[result], None);
        }
        assert!(state.take_reminder().is_none());
    }

    #[test]
    fn skipped_batch_does_not_count() {
        let mut state = CrossParameterFailures::default();
        let (call, result) = batch("a", ERROR, true, true);
        state.observe_batch(&[call], &[result], Some(0));
        for arg in ["b", "c"] {
            let (call, result) = batch(arg, ERROR, true, true);
            state.observe_batch(&[call], &[result], None);
        }
        assert!(state.take_reminder().is_none());
    }

    #[test]
    fn unknown_extra_evidence_assertions_and_polling_do_not_match() {
        for text in [
            "assertion failed: x",
            "error: linker `cc` not found\nmore diagnostic evidence",
            "test case 1: command not found",
            "bash: missing: command not found\nCommand exited with code 0",
            "still running",
            "Permission denied",
            "Command aborted",
        ] {
            assert!(fingerprint("bash", text).is_none(), "{text}");
        }
        assert!(fingerprint("read", ERROR).is_none());
        assert_ne!(
            fingerprint("bash", "error: linker `cc` not found"),
            fingerprint("bash", "error: linker `ld` not found")
        );
    }
}
