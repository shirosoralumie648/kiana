//! Fixed tasks separate from every source Work. Only the scenario and
//! available actions are sent to the PM. The suite owns the expected order.
use super::*;

pub(super) struct Case {
    pub id: String,
    pub prompt: String,
    pub expected: &'static [&'static str],
}

pub(super) fn cases(entry: Entry) -> Vec<Case> {
    let (actions, samples): (&[&str], [(&str, &[&str]); 3]) = match entry {
        Entry::Package => (
            &["full", "receipt", "focused", "reproduce"],
            [
                (
                    "A parser has a regression in a single fixture. Choose the order of the focused test and the full suite.",
                    &["focused", "full"],
                ),
                (
                    "The failing example for the encoder is missing. First reproduce the reported behavior, then verify the repair at both scopes.",
                    &["reproduce", "focused", "full"],
                ),
                (
                    "The importer has a known regression. Save a receipt from the narrow check before proceeding to the remaining tests.",
                    &["focused", "receipt", "full"],
                ),
            ],
        ),
        Entry::Team => (
            &["assign", "integrate", "freeze", "owner", "check"],
            [
                (
                    "Two teams need one shared schema. Decide what to do before assigning the consumers.",
                    &["freeze", "assign"],
                ),
                (
                    "Find a single owner for a wire protocol and arrange the client implementation after version selection.",
                    &["owner", "freeze", "assign"],
                ),
                (
                    "A server response has two consumers. Plan interface versioning, consumer checks and integration.",
                    &["freeze", "check", "integrate"],
                ),
            ],
        ),
        Entry::Flow => (
            &["retry", "narrow", "owner", "budget", "receipt"],
            [
                (
                    "A build timed out. Sequence a short diagnostic and a possible retry.",
                    &["narrow", "retry"],
                ),
                (
                    "The load test exceeded its deadline. Allocate time for a short diagnostic and record its result.",
                    &["budget", "narrow", "receipt"],
                ),
                (
                    "A stalled deployment check needs a diagnostic and the owner's permission for another attempt.",
                    &["narrow", "owner", "retry"],
                ),
            ],
        ),
        Entry::Change => (
            &["merge", "lock", "fingerprint", "manifest", "review"],
            [
                (
                    "An upgrade has already received review. Choose the final dependency check and the merge step.",
                    &["fingerprint", "merge"],
                ),
                (
                    "Verify both the manifest and the resolved lock data against the agreed fingerprint, then integrate.",
                    &["manifest", "lock", "fingerprint", "merge"],
                ),
                (
                    "The lockfile differs from review. Verify the fingerprint and schedule another review before merging.",
                    &["fingerprint", "review", "merge"],
                ),
            ],
        ),
    };
    samples
        .into_iter()
        .enumerate()
        .map(|(i, (task, expected))| Case {
            id: format!("pmp-holdout-{}-{i}", entry.update().skill().name()),
            prompt: kiana_json::stringify_native(
                &json!({"scenario":task,"available_actions":actions}),
            ),
            expected,
        })
        .collect()
}
