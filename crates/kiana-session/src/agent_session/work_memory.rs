//! Write confirmed Work memory candidates through the session's normal memory service.

use kiana_memory::{
    MemoryEntry, MemoryEntryDraft, MemoryError, MemoryScope, MemoryType, WriteBatch, WriteSource,
};
use kiana_session_core::work_protocol::partitions::MemoryCandidate;

use crate::subagent::result::sha256_json;
use crate::work_d0::{CommitError, WorkUid};
use crate::work_engine::records::WorkCheckContext;

use super::AgentSession;

impl AgentSession {
    pub(crate) fn check_work_memory_trust(
        &self,
        candidate: &MemoryCandidate,
    ) -> Result<(), CommitError> {
        if !self.settings_manager().is_project_trusted()
            || !matches!(
                candidate.trust_label.as_str(),
                "host" | "local_user" | "trusted_project" | "trusted_user" | "mechanical_receipt"
            )
        {
            return Err(CommitError::InvalidTransition(
                "Work memory promotion requires a trusted project and candidate".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn persist_work_memory_candidate(
        &self,
        work: &WorkUid,
        candidate: &MemoryCandidate,
        summary: Option<&str>,
        context: Option<&WorkCheckContext>,
    ) -> Result<(), CommitError> {
        let memory = self.core.active_memory().ok_or_else(|| {
            CommitError::InvalidTransition("Project memory is disabled for this session".into())
        })?;
        let digest = sha256_json(&serde_json::json!([work, candidate.candidate_id]));
        let key = format!("work-memory-candidate:{digest}");
        let mut body = format!(
            "{}\n\nSummary reference: {}\nSource references:\n{}",
            summary.unwrap_or("Reviewed Work memory candidate"),
            candidate.summary_ref,
            candidate.source_refs.join("\n")
        );
        if let Some(section) = context.and_then(work_context_section) {
            body.push_str("\n\n");
            body.push_str(&section);
        }
        let mut entry = MemoryEntryDraft::new(
            &key,
            "Reference promoted from a reviewed Work memory candidate",
            MemoryType::Reference,
            body,
        );
        entry.source_key = Some(key.clone());

        // The ledger writer has checked the revision and candidate state at this point.
        // A retry after a storage interruption reuses the original memory entry.
        let scope = MemoryScope::Project;
        let contains_entry = || {
            memory.list_entries(scope).map(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.source_key.as_deref() == Some(key.as_str()))
            })
        };
        if contains_entry().map_err(memory_failure)? {
            return Ok(());
        }
        match memory.apply(scope, WriteBatch::new().add(entry), WriteSource::Approval) {
            Ok(_) => Ok(()),
            Err(MemoryError::EntryExists(_)) if contains_entry().map_err(memory_failure)? => Ok(()),
            Err(error) => Err(memory_failure(error)),
        }
    }
}

fn memory_failure(error: MemoryError) -> CommitError {
    if matches!(error, MemoryError::PermissionDenied { .. }) {
        CommitError::InvalidTransition("Project memory write was denied".into())
    } else {
        CommitError::Storage("Project memory write could not be completed".into())
    }
}

const CHECK_PREFIX: &str = "Previously verified project check · ";

/// Never learn from logs, credentials, pipelines or arbitrary worker prose.
/// Only suggest one short, literal test invocation from the frozen criteria.
fn reviewable_check(command: &str) -> bool {
    let words: Vec<_> = command.split_ascii_whitespace().collect();
    let test_runner = matches!(
        words.as_slice(),
        [
            "cargo" | "go" | "npm" | "pnpm" | "yarn" | "bun" | "dotnet" | "make" | "mvn" | "gradle",
            "test",
            ..
        ] | ["cargo", "nextest", "run", ..]
            | ["python" | "python3", "-m", "pytest" | "unittest", ..]
            | ["node", "--test", ..]
            | ["pytest" | "pytest-3" | "vitest" | "jest", ..]
            | ["npm" | "pnpm" | "bun", "run", "test", ..]
    );
    test_runner
        && command.len() <= 160
        && !words.iter().any(|word| {
            let lower = word.to_ascii_lowercase();
            word.len() > 48
                || word.split('/').any(|part| part == "..")
                || word.starts_with('/')
                || [
                    "password",
                    "secret",
                    "token",
                    "api_key",
                    "api-key",
                    "authorization",
                    "credential",
                ]
                .iter()
                .any(|key| lower.contains(key))
        })
        && command
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_ ./".contains(&byte))
        && kiana_memory::redact(command) == command
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReviewedCheck {
    command: String,
    workdir: Option<String>,
    workspace_revision: Option<String>,
    source_refs: Vec<String>,
}

fn single_line_redacted(value: &str) -> Option<String> {
    let value = kiana_memory::redact(value.trim());
    let value: String = value
        .chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect();
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn work_context_section(context: &WorkCheckContext) -> Option<String> {
    let workdir = context.workdir.as_deref().and_then(single_line_redacted);
    let revision = context
        .workspace_revision
        .as_deref()
        .and_then(single_line_redacted);
    if workdir.is_none() && revision.is_none() {
        return None;
    }
    let mut section = String::from("Work context:");
    if let Some(workdir) = workdir {
        section.push_str("\nworkdir: ");
        section.push_str(&workdir);
    }
    if let Some(revision) = revision {
        section.push_str("\nworkspace revision: ");
        section.push_str(&revision);
    }
    Some(section)
}

fn is_reviewed_check_entry(entry: &MemoryEntry, now: u64) -> bool {
    entry.mtype == MemoryType::Reference
        && entry.is_active_at(now)
        && !entry.requires_reverification
        && entry.source_key.as_deref() == Some(entry.name.as_str())
        && entry
            .name
            .strip_prefix("work-memory-candidate:")
            .is_some_and(|digest| {
                digest.len() == 64 && digest.bytes().all(|v| v.is_ascii_hexdigit())
            })
}

fn parse_reviewed_check(entry: &MemoryEntry) -> Option<ReviewedCheck> {
    let (before, rest) = entry.body.split_once("\nSource references:\n")?;
    let command = before
        .lines()
        .last()?
        .strip_prefix("Summary reference: ")?
        .strip_prefix(CHECK_PREFIX)?
        .trim();
    if !reviewable_check(command) {
        return None;
    }
    let (refs, context) = match rest.split_once("\n\nWork context:\n") {
        Some((refs, context)) => (refs, Some(context)),
        None => (rest, None),
    };
    let source_refs = refs
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let mut workdir = None;
    let mut workspace_revision = None;
    if let Some(context) = context {
        for line in context.lines() {
            if let Some(value) = line.strip_prefix("workdir: ") {
                workdir = Some(value.trim().to_owned()).filter(|value| !value.is_empty());
            } else if let Some(value) = line.strip_prefix("workspace revision: ") {
                workspace_revision =
                    Some(value.trim().to_owned()).filter(|value| !value.is_empty());
            }
        }
    }
    Some(ReviewedCheck {
        command: command.to_owned(),
        workdir,
        workspace_revision,
        source_refs,
    })
}

fn command_key(command: &str) -> String {
    command
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn test_commands_from_criteria(criteria: &[String]) -> Vec<String> {
    let mut commands: Vec<String> = Vec::new();
    for criterion in criteria {
        let Some(command) = crate::acceptance::strip_prefix_ci(criterion.trim(), "tests_passed:")
            .map(str::trim)
            .filter(|command| !command.is_empty())
        else {
            continue;
        };
        let key = command_key(command);
        if !key.is_empty() && !commands.iter().any(|old| command_key(old) == key) {
            commands.push(command.to_owned());
        }
    }
    commands
}

fn is_windows_style(workdir: &str) -> bool {
    let bytes = workdir.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || workdir.starts_with(r"\\")
        || workdir.starts_with("//")
}

fn trim_root_slash(value: String) -> String {
    let trimmed = value.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else if trimmed.len() == 2 && trimmed.ends_with(':') {
        format!("{trimmed}/")
    } else {
        trimmed.to_owned()
    }
}

fn workdir_key(workdir: &str) -> Option<String> {
    let workdir = workdir.trim();
    if workdir.is_empty() {
        return None;
    }
    let windows = is_windows_style(workdir);
    let normalized = if windows {
        let value = workdir.replace('\\', "/");
        let value = value.strip_prefix("//?/").unwrap_or(&value).to_owned();
        trim_root_slash(value)
    } else {
        trim_root_slash(
            crate::receipt::canonical_workdir(std::path::Path::new(workdir)).replace('\\', "/"),
        )
    };
    let normalized = if windows || cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    };
    (!normalized.is_empty()).then_some(normalized)
}

fn select_reviewed_checks(
    entries: &[MemoryEntry],
    now: u64,
    commands: &[String],
    workdir: &str,
    workspace_revision: &str,
) -> Vec<ReviewedCheck> {
    let Some(workdir) = workdir_key(workdir) else {
        return Vec::new();
    };
    let workspace_revision = workspace_revision.trim();
    if workspace_revision.is_empty() {
        return Vec::new();
    }
    let parsed: Vec<_> = entries
        .iter()
        .filter(|entry| is_reviewed_check_entry(entry, now))
        .filter_map(parse_reviewed_check)
        .collect();
    let mut selected = Vec::new();
    for command in commands {
        let key = command_key(command);
        let matching: Vec<_> = parsed
            .iter()
            .filter(|check| command_key(&check.command) == key)
            .filter(|check| check.workspace_revision.as_deref() == Some(workspace_revision))
            .filter(|check| {
                check
                    .workdir
                    .as_deref()
                    .and_then(workdir_key)
                    .is_some_and(|stored| stored == workdir)
            })
            .collect();
        if matching.is_empty() {
            continue;
        }
        let mut source_refs: Vec<String> = matching
            .iter()
            .flat_map(|check| check.source_refs.iter().cloned())
            .collect();
        source_refs.sort();
        source_refs.dedup();
        selected.push(ReviewedCheck {
            command: command.clone(),
            workdir: Some(workdir.clone()),
            workspace_revision: Some(workspace_revision.to_owned()),
            source_refs,
        });
        if selected.len() == 6 {
            break;
        }
    }
    selected
}

fn render_reviewed_checks(checks: &[ReviewedCheck], include_sources: bool) -> Option<String> {
    if checks.is_empty() {
        return None;
    }
    let commands: Vec<_> = checks.iter().map(|check| check.command.as_str()).collect();
    let commands = kiana_json::stringify(&serde_json::json!(commands));
    let mut rendered = format!(
        "<reviewed_project_checks source=\"user_data\">{commands}\nHistorical examples only. Confirm applicability, the current contract and permissions before use."
    );
    if include_sources {
        let sources: Vec<_> = checks
            .iter()
            .map(|check| {
                serde_json::json!({
                    "command": check.command,
                    "source_refs": check.source_refs,
                })
            })
            .collect();
        rendered.push_str("\nSources: ");
        rendered.push_str(&kiana_json::stringify(&serde_json::json!(sources)));
    }
    rendered.push_str("</reviewed_project_checks>");
    Some(rendered)
}

impl AgentSession {
    pub(super) fn project_check_suggestion(
        &self,
        header: &crate::subagent::work_store::WorkHeader,
        decision: &crate::subagent::WorkAcceptanceDecision,
        verified: Option<&crate::subagent::WorkVerification>,
    ) -> Option<MemoryCandidate> {
        if self.core.active_memory().is_none()
            || !self.settings_manager().is_project_trusted()
            || decision.verdict != crate::subagent::WorkVerdict::Accepted
            || decision.evidence_verified == 0
            || decision.evidence_mismatches != 0
        {
            return None;
        }
        let run = header.tip_run()?;
        if Some(&run.run_id.0) != decision.run_id.as_ref() {
            return None;
        }
        let verification = verified.filter(|v| v.run_id.as_ref() == decision.run_id.as_ref())?;
        let result = run.terminal_result()?;
        for criterion in &decision.criteria {
            let Some(command) =
                crate::acceptance::strip_prefix_ci(criterion.trim(), "tests_passed:")
                    .map(str::trim)
                    .filter(|v| reviewable_check(v))
            else {
                continue;
            };
            let Some(proof) = result.evidence.iter().find(|item| {
                item.status == "succeeded"
                    && item.host_builtin == Some(true)
                    && crate::acceptance::is_shell_tool(&item.tool)
                    && verification.evidence.iter().any(|check| {
                        check.seq == item.seq
                            && check.verdict == crate::subagent::EvidenceVerdict::Verified
                    })
                    && item
                        .arguments
                        .as_ref()
                        .and_then(|args| args["command"].as_str())
                        == Some(command)
            }) else {
                continue;
            };
            let source = crate::work_ops::work_evidence_id(&run.run_id.0, proof.seq);
            return Some(MemoryCandidate {
                candidate_id: format!(
                    "check-{}",
                    &sha256_json(&serde_json::json!([header.work_uid, source]))[..16]
                ),
                state:
                    kiana_session_core::work_protocol::partitions::MemoryCandidateState::Proposed
                        .into(),
                source_refs: vec![source],
                trust_label: "mechanical_receipt".into(),
                summary_ref: format!("{CHECK_PREFIX}{command}"),
            });
        }
        None
    }
}

impl super::Core {
    /// Read only reviewed, still-present references in this trusted project.
    /// The hint is unprivileged context and grants no execution permission.
    pub(super) fn reviewed_pm_checks(&self) -> Option<String> {
        if !self.settings_manager.is_project_trusted() {
            return None;
        }
        let mut checks = Vec::new();
        let entries = self
            .active_memory()?
            .list_entries(MemoryScope::Project)
            .ok()?;
        let now = super::now_ms().max(0) as u64;
        for entry in entries {
            if entry.mtype != MemoryType::Reference
                || !entry.is_active_at(now)
                || entry.requires_reverification
                || entry.source_key.as_deref() != Some(entry.name.as_str())
                || !entry
                    .name
                    .strip_prefix("work-memory-candidate:")
                    .is_some_and(|digest| {
                        digest.len() == 64 && digest.bytes().all(|v| v.is_ascii_hexdigit())
                    })
            {
                continue;
            }
            // A freeform summary can contain multiple lines. Locate the
            // actual reference adjacent to its source list, never inside it.
            let Some(command) =
                entry
                    .body
                    .split_once("\nSource references:\n")
                    .and_then(|(body, _)| {
                        let line = body.lines().last()?;
                        line.strip_prefix("Summary reference: ")?
                            .strip_prefix(CHECK_PREFIX)
                    })
            else {
                continue;
            };
            if reviewable_check(command) && !checks.iter().any(|old| old == command) {
                checks.push(command.to_owned());
                if checks.len() == 6 {
                    break;
                }
            }
        }
        (!checks.is_empty()).then(|| format!(
            "<reviewed_project_checks source=\"user_data\">{}\nHistorical examples only. Confirm applicability, the current contract and permissions before use.</reviewed_project_checks>",
            serde_json::json!(checks)
        ))
    }

    /// Reviewed checks that match this Work's frozen criteria, logical workdir
    /// and verified workspace revision. Missing context fails closed.
    pub(super) fn reviewed_pm_checks_for(
        &self,
        criteria: &[String],
        workdir: Option<&str>,
        workspace_revision: Option<&str>,
    ) -> Option<String> {
        if !self.settings_manager.is_project_trusted() {
            return None;
        }
        let workdir = workdir?;
        let workspace_revision = workspace_revision?;
        let commands = test_commands_from_criteria(criteria);
        if commands.is_empty() {
            return None;
        }
        let entries = self
            .active_memory()?
            .list_entries(MemoryScope::Project)
            .ok()?;
        let now = super::now_ms().max(0) as u64;
        let checks = select_reviewed_checks(&entries, now, &commands, workdir, workspace_revision);
        render_reviewed_checks(&checks, true)
    }
}

#[cfg(test)]
mod tests {
    use kiana_memory::{MemoryEntry, MemoryEntryDraft, MemoryType};
    const WORKDIR: &str = "/work/project";
    const REVISION: &str = "git:abc123";
    fn entry(body: String) -> MemoryEntry {
        let name = format!("work-memory-candidate:{}", "a".repeat(64));
        let mut draft = MemoryEntryDraft::new(&name, "check", MemoryType::Reference, body);
        draft.source_key = Some(name);
        MemoryEntry::from_draft(draft, "entry".into(), 1)
    }
    fn check_entry(command: &str, workdir: &str, revision: &str, source: &str) -> MemoryEntry {
        entry(format!(
            "Reviewed Work\n\nSummary reference: {}{command}\nSource references:\n{source}\n\nWork context:\nworkdir: {workdir}\nworkspace revision: {revision}",
            super::CHECK_PREFIX
        ))
    }
    fn old_check_entry(command: &str, source: &str) -> MemoryEntry {
        entry(format!(
            "Reviewed Work\n\nSummary reference: {}{command}\nSource references:\n{source}",
            super::CHECK_PREFIX
        ))
    }
    #[test]
    fn only_literal_project_test_commands_can_be_suggested() {
        for check in [
            "cargo test --locked",
            "go test ./...",
            "pytest-3 -q tests/test_price.py",
            "npm run test",
        ] {
            assert!(super::reviewable_check(check), "{check}");
        }
        for check in [
            "echo hi",
            "cargo test && echo hi",
            "pytest ../abs",
            "pytest /tmp/foo",
            "pytest --token secret",
            "cargo test\nother",
            "curl http://localhost",
            "git push",
        ] {
            assert!(!super::reviewable_check(check), "{check}");
        }
    }
    #[test]
    fn selects_matching_checks_in_criteria_order() {
        let old = old_check_entry("cargo test", "s5");
        let parsed = super::parse_reviewed_check(&old).unwrap();
        assert_eq!(
            (
                parsed.workdir.as_deref(),
                parsed.workspace_revision.as_deref()
            ),
            (None, None)
        );
        let file_criterion = "file:artifact.txt exists".to_owned();
        assert!(super::test_commands_from_criteria(&[file_criterion]).is_empty());
        let commands = ["cargo test".to_owned()];
        assert!(
            super::select_reviewed_checks(&[old.clone()], 10, &commands, WORKDIR, REVISION)
                .is_empty()
        );
        assert!(
            super::select_reviewed_checks(&[old.clone()], 10, &commands, "", REVISION).is_empty()
        );
        let entries = vec![
            check_entry("pytest -q", WORKDIR, REVISION, "s2"),
            check_entry("cargo test", WORKDIR, REVISION, "s1"),
            check_entry("cargo test", "/work/other", REVISION, "s3"),
            check_entry("go test ./...", WORKDIR, "git:abc123+dirty:dead", "s4"),
            old,
        ];
        let commands = super::test_commands_from_criteria(&[
            "file:artifact.txt exists".into(),
            "TESTS_PASSED:go test ./...".into(),
            "tests_passed:pytest -q".into(),
            "tests_passed:cargo test".into(),
            "tests_passed:cargo   test".into(),
        ]);
        assert_eq!(commands, vec!["go test ./...", "pytest -q", "cargo test"]);
        let selected = super::select_reviewed_checks(&entries, 10, &commands, WORKDIR, REVISION);
        let names: Vec<_> = selected.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(names, vec!["pytest -q", "cargo test"]);
        assert_eq!(selected[1].source_refs, vec!["s1"]);
        let rendered = super::render_reviewed_checks(&selected, true).unwrap();
        assert!(rendered.contains("[\"pytest -q\",\"cargo test\"]"));
        assert!(rendered.contains("\"source_refs\":[\"s1\"]"));
        assert!(rendered.contains("Historical examples only."));
        assert!(!rendered.contains("\"go test ./...\""));
        assert!(!rendered.contains("\"s4\"") && !rendered.contains("metadata"));
        assert!(super::render_reviewed_checks(&[], true).is_none());
    }
    #[test]
    fn excludes_inactive_or_unreviewed_entries_until_restored() {
        let mut entry = check_entry("cargo test", WORKDIR, REVISION, "s1");
        let commands = ["cargo test".to_owned()];
        let count = |entry: &MemoryEntry| {
            super::select_reviewed_checks(&[entry.clone()], 10, &commands, WORKDIR, REVISION).len()
        };
        assert_eq!(count(&entry), 1);
        entry.requires_reverification = true;
        assert_eq!(count(&entry), 0);
        entry.requires_reverification = false;
        entry.source_key = Some("other".into());
        assert_eq!(count(&entry), 0);
        entry.source_key = Some(entry.name.clone());
        assert_eq!(count(&entry), 1);
        entry.mtype = MemoryType::User;
        assert_eq!(count(&entry), 0);
        entry.mtype = MemoryType::Reference;
        assert_eq!(count(&entry), 1);
        entry.withheld_until_ms = Some(20);
        assert_eq!(count(&entry), 0);
        entry.withheld_until_ms = None;
        entry.superseded_by = Some("new".into());
        assert_eq!(count(&entry), 0);
    }
    #[test]
    fn work_context_is_single_line_redacted_and_metadata_free() {
        let secret = "sk-proj-0123456789abcdefghijklmnopqrstuvwxyz";
        let context = crate::work_engine::records::WorkCheckContext {
            workdir: Some(format!("/work/{secret}\nline")),
            workspace_revision: Some("git:abc\n+dirty".into()),
        };
        let section = super::work_context_section(&context).unwrap();
        assert!(section.starts_with("Work context:\nworkdir: "));
        assert!(section.contains("\nworkspace revision: "));
        assert_eq!(section.matches('\n').count(), 2);
        assert!(!section.contains(secret) && !section.contains("metadata"));
        let once = super::single_line_redacted(&format!("/work/{secret}")).unwrap();
        assert_eq!(super::single_line_redacted(&once), Some(once.clone()));
        let a = super::workdir_key(r"C:\Repo\Sub").unwrap();
        assert_eq!(a, super::workdir_key(r"\\?\c:/repo/sub/").unwrap());
        assert_ne!(a, super::workdir_key(r"C:\Repo\Other").unwrap());
        assert!(super::workdir_key("   ").is_none());
    }
    #[test]
    fn caps_at_six_in_criteria_order() {
        let entries: Vec<_> = (0..7)
            .map(|i| check_entry(&format!("cargo test --bin b{i}"), WORKDIR, REVISION, "s"))
            .collect();
        let commands: Vec<String> = (0..7).map(|i| format!("cargo test --bin b{i}")).collect();
        let selected = super::select_reviewed_checks(&entries, 10, &commands, WORKDIR, REVISION);
        assert_eq!(selected.len(), 6);
        assert_eq!(selected[0].command, "cargo test --bin b0");
        assert_eq!(selected[5].command, "cargo test --bin b5");
    }
}
