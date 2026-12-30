//! Project-local, signed mutations. Never inspect today's working tree to
//! reconstruct yesterday's diff. Tool counts are per operation, not a net diff.
use super::*;
mod write;
use crate::provenance::FileChangeKind;
use crate::subagent::WorkRecord;
use crate::subagent::verify::{WorkReceiptExpectation, authenticate_evidence};
use kiana_core::artifact_store::{ArtifactStore, redact_secrets};
use serde_json::Value;

const MAX_PATCH: usize = 64 * 1024;
const MAX_DISPLAY: usize = 256 * 1024;

pub struct HandoffChange {
    pub path: String,
    pub kind: FileChangeKind,
    pub lines: Option<(u32, u32)>,
    pub patch: Option<String>,
}

pub(super) fn collect(
    session: &AgentSession,
    root: &Path,
    project: &Path,
    work: &WorkHeader,
    run: &WorkRecord,
    result: &WorkResult,
) -> Vec<HandoffChange> {
    let Ok(key) =
        crate::receipt::load_receipt_verifying_key(&session.settings_manager().agent_dir())
    else {
        return Vec::new();
    };
    let artifacts = crate::workspace_home::directory(root, project)
        .ok()
        .and_then(|dir| ArtifactStore::new(dir, &run.parent_session_id).ok());
    let cwd = result
        .isolation
        .as_ref()
        .map_or(project, |i| Path::new(&i.path));
    let expected = WorkReceiptExpectation {
        work_uid: &work.work_uid,
        work_id: work.work_id,
        run_id: &run.run_id.0,
        parent_session_id: &run.parent_session_id,
        worker_session_ids: &run.worker_session_ids,
        workdir: Some(crate::receipt::canonical_workdir(cwd)),
        workspace_revision: None,
    };
    let proofs = if result.evidence.iter().any(|e| e.tool == "write") {
        writes::load(root, project, &run.parent_session_id)
    } else {
        Vec::new()
    };
    let mut history = write::Writes::new(proofs);
    let mut changes = Vec::new();
    let mut remaining = MAX_DISPLAY;
    for item in &result.evidence {
        if item.status != "succeeded"
            || item.host_builtin != Some(true)
            || !(matches!(item.tool.as_str(), "edit" | "apply_patch" | "write")
                || item.tool == "read" && history.enabled())
            || [item.args_artifact.as_ref(), item.output_artifact.as_ref()]
                .into_iter()
                .flatten()
                .any(|a| {
                    a.byte_len > 2 * 1024 * 1024
                        || item.tool == "read" && a.redacted
                        || a.source_tool_call_id != item.tool_call_id
                        || a.trust_label != "host_builtin"
                })
        {
            continue;
        }
        let Ok((context, _, Some(args), Some(output))) = authenticate_evidence(
            item,
            result,
            Some(&key),
            Some(&expected),
            artifacts.as_ref(),
        ) else {
            continue;
        };
        let cwd = Path::new(&context.workdir);
        let details = &output["details"];
        if item.tool == "apply_patch" {
            for file in details["files"].as_array().into_iter().flatten() {
                let kind = match file["change"].as_str() {
                    Some("add" | "moveTo") => FileChangeKind::Create,
                    Some("delete" | "moveFrom") => FileChangeKind::Delete,
                    Some("update") => FileChangeKind::Modify,
                    _ => continue,
                };
                changes.extend(change(
                    cwd,
                    &file["path"],
                    kind,
                    &file["diff"],
                    &mut remaining,
                ));
            }
        } else if let Some(mut file) = change(
            cwd,
            &args["path"],
            FileChangeKind::Modify,
            &Value::Null,
            &mut remaining,
        ) {
            match item.tool.as_str() {
                "read" => {
                    history.remember(file.path, item.seq, &args, &output);
                    continue;
                }
                "write" => history.patch(&mut file, item, context, &key, &args, &mut remaining),
                _ => {
                    if let Some(patch) = details["patch"].as_str() {
                        set_diff(
                            &mut file,
                            args["path"].as_str().unwrap_or_default(),
                            patch,
                            &mut remaining,
                        );
                    }
                }
            }
            changes.push(file);
        }
    }
    changes
}

fn change(
    cwd: &Path,
    raw: &Value,
    kind: FileChangeKind,
    diff: &Value,
    remaining: &mut usize,
) -> Option<HandoffChange> {
    let raw = raw.as_str()?;
    let path = crate::subagent::write_proof::local_path(cwd, raw)?;
    if raw.chars().any(char::is_control) || display_text(raw).0 != raw {
        return None;
    }
    let mut change = HandoffChange {
        path,
        kind,
        lines: None,
        patch: None,
    };
    if let Some(patch) = diff.as_str() {
        set_diff(&mut change, raw, patch, remaining);
    }
    Some(change)
}

fn set_diff(change: &mut HandoffChange, raw: &str, patch: &str, remaining: &mut usize) {
    if let Some(body) = patch.strip_prefix(&format!("--- {raw}\n+++ {raw}\n")) {
        let (mut added, mut removed) = (0_u32, 0_u32);
        for line in body.lines() {
            match line.as_bytes().first() {
                Some(b'+') => added = added.saturating_add(1),
                Some(b'-') => removed = removed.saturating_add(1),
                _ => {}
            }
        }
        change.lines = Some((added, removed));
        if patch.len() <= MAX_PATCH.min(*remaining) && !body.is_empty() {
            *remaining -= patch.len();
            let text = redact_secrets(patch).0;
            change.patch = Some(clean_text(&text));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn absolute_history_cannot_be_redirected_to_a_later_link_target() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let name = root.join("a.py");
        let target = root.join("b.py");
        let history = |raw: &Path| {
            change(
                &root,
                &json!(raw),
                FileChangeKind::Modify,
                &Value::Null,
                &mut 0,
            )
        };
        assert_eq!(history(&name).unwrap().path, "a.py");
        std::fs::write(&target, "later").unwrap();
        symlink(&target, &name).unwrap();
        assert!(history(&name).is_none());
        assert!(history(Path::new("a.py")).is_none());
        symlink(&root, root.join("sub")).unwrap();
        assert!(history(&root.join("sub/b.py")).is_none());
        assert!(history(Path::new("@b.py")).is_none());
        assert!(history(&root.join("../other")).is_none());
    }

    #[test]
    fn counts_body_lines_only_and_never_uses_an_unrelated_patch() {
        let dir = tempfile::tempdir().unwrap();
        let mut cap = MAX_DISPLAY;
        let patch = json!(
            "--- src/a\n+++ src/a\n@@ -2,3 +2,4 @@\n context\n--- deleted\n+++ added\n+extra\n tail\n"
        );
        let file = change(
            dir.path(),
            &json!("src/a"),
            FileChangeKind::Modify,
            &patch,
            &mut cap,
        )
        .unwrap();
        assert_eq!(file.lines, Some((2, 1)));
        assert_eq!(file.patch.as_deref(), patch.as_str());
        let wrong = change(
            dir.path(),
            &json!("other"),
            FileChangeKind::Modify,
            &patch,
            &mut cap,
        )
        .unwrap();
        assert!(wrong.patch.is_none() && wrong.lines.is_none());
        for path in ["../outside", ".env", "foo\nbar"] {
            assert!(
                change(
                    dir.path(),
                    &json!(path),
                    FileChangeKind::Modify,
                    &patch,
                    &mut cap
                )
                .is_none()
            );
        }
    }
}
