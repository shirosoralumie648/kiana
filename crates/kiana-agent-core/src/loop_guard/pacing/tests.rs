use super::*;

#[test]
fn spaced_poll_threshold_and_pending_detection() {
    assert!(!is_spaced_poll(1_000, 60_999));
    assert!(is_spaced_poll(1_000, 61_000));
    assert!(looks_like_pending_poll(r#"{"status":"in_progress"}"#));
    assert!(looks_like_pending_poll("CI check in progress (3/5)"));
    assert!(looks_like_pending_poll(r#"{"state":"queued"}"#));
    assert!(!looks_like_pending_poll(r#"{"status":"success"}"#));
}

#[test]
fn effective_mutation_ignores_noop_edits() {
    assert!(is_effective_file_mutation("edit", "Updated a.rs", false));
    assert!(!is_effective_file_mutation(
        "edit",
        "No changes made",
        false
    ));
    assert!(!is_effective_file_mutation(
        "apply_patch",
        "No files were modified.",
        false
    ));
    assert!(!is_effective_file_mutation("read", "content", false));
    assert!(is_two_stage_tool_kind(LoopDetectorKind::ShellStagnation));
    assert!(!is_two_stage_tool_kind(LoopDetectorKind::ContentChanting));
}
