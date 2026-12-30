//! Capture tool inputs, then record only the effects observed for that exact call.

use super::*;
use crate::checkpoint::history::{FileRevision, ToolFileChange};

impl WorkspaceProvenanceTracker {
    /// Starts pre-tool provenance tracking for `tool_call_id`.
    ///
    /// - For structured mutating tools: snapshots pre-tool target hashes/text and registers
    ///   an active shared-workspace mutator.
    /// - For black-box tools (`bash`, `powershell`, `mcp__*`, `codemode`): captures a bounded
    ///   workspace file snapshot and registers an active shared-workspace mutator.
    pub fn begin_tool_capture(
        &self,
        tool_name: &str,
        tool_call_id: &str,
        args: &JsonValue,
        context: ProvenanceContext,
    ) {
        let structured = is_structured_file_tool(tool_name);
        let black_box = is_black_box_mutating_tool(tool_name);
        if !structured && !black_box {
            return;
        }
        let lower = tool_name.to_ascii_lowercase();
        if lower == "read" {
            return;
        }

        let actor_id = match (&context.session_id, &context.agent_id) {
            (None, None) => format!("call:{tool_call_id}"),
            ids => format!("{ids:?}"),
        };
        let key = capture_key(tool_call_id, &context);
        self.register_mutator(key.clone(), actor_id);

        let mut pre_targets = HashMap::new();
        if structured {
            for target in extract_structured_tool_targets(tool_name, args, None) {
                for raw in target
                    .old_path
                    .into_iter()
                    .chain(std::iter::once(target.path))
                {
                    if let Ok(rel) = normalize_workspace_relative(&self.workdir, Path::new(&raw))
                        && !pre_targets.contains_key(&rel)
                    {
                        pre_targets.insert(rel.clone(), read_pre_tool_state(&self.workdir, &rel));
                    }
                }
            }
        }
        let pre_workspace = black_box.then(|| WorkspaceFileSnapshot::capture(&self.workdir));

        let now = now_millis();
        let mut pending = lock(&self.pending_calls);
        if pending.len() >= MAX_PENDING_CAPTURES {
            pending.retain(|_, capture| {
                now.saturating_sub(capture.started_at_ms) <= STALE_CAPTURE_TTL_MS
            });
            if pending.len() >= MAX_PENDING_CAPTURES {
                self.release_mutator(&key);
                kiana_core::tracing::warn!(target: "provenance", "workspace capture capacity reached");
                return;
            }
        }
        pending.insert(
            key,
            PendingToolCapture {
                context,
                started_at_ms: now,
                is_black_box: black_box,
                pre_targets,
                pre_workspace,
            },
        );
    }

    /// Finalizes tool provenance capture after tool completion and appends any resulting
    /// [`FileProvenanceRecord`]s to the ledger.
    pub fn finish_tool_capture(
        &self,
        tool_name: &str,
        tool_call_id: &str,
        args: &JsonValue,
        result_details: &JsonValue,
        is_error: bool,
        fallback_context: ProvenanceContext,
    ) -> Vec<FileProvenanceRecord> {
        self.finish_with_history(
            ToolEvidence {
                tool_name,
                args,
                result_details,
            },
            tool_call_id,
            is_error,
            fallback_context,
            None,
        )
    }

    pub(super) fn finish_with_history(
        &self,
        evidence: ToolEvidence<'_>,
        tool_call_id: &str,
        is_error: bool,
        fallback_context: ProvenanceContext,
        history: Option<&mut Option<Vec<ToolFileChange>>>,
    ) -> Vec<FileProvenanceRecord> {
        let tool_name = evidence.tool_name;
        let key = capture_key(tool_call_id, &fallback_context);
        let pending = lock(&self.pending_calls).remove(&key);
        if pending.is_none() && !tool_name.eq_ignore_ascii_case("read") {
            return Vec::new();
        }

        let context = pending
            .as_ref()
            .map(|capture| capture.context.clone())
            .unwrap_or(fallback_context);

        let mut produced = Vec::new();
        if tool_name.eq_ignore_ascii_case("read") {
            if is_error {
                return Vec::new();
            }
            for target in extract_structured_tool_targets(
                tool_name,
                evidence.args,
                Some(evidence.result_details),
            ) {
                let Ok(relative) =
                    normalize_workspace_relative(&self.workdir, Path::new(&target.path))
                else {
                    continue;
                };
                let state = read_pre_tool_state(&self.workdir, &relative);
                let mut record = FileProvenanceRecord::from_context(
                    relative,
                    FileChangeKind::Read,
                    AttributionSource::RecordedTool,
                    &context,
                );
                record.before_sha256 = state.sha256.clone();
                record.after_sha256 = state.sha256;
                record.hunks = target.hunks;
                match lock(&self.ledger).append(record) {
                    Ok(saved) => produced.push(saved),
                    Err(error) => {
                        kiana_core::tracing::warn!(target: "provenance", "failed to record tool provenance: {error}")
                    }
                }
            }
            return produced;
        }

        if is_structured_file_tool(tool_name) {
            if is_error {
                self.release_mutator(&key);
                return Vec::new();
            }
            return self.record_structured(evidence, pending, &key, context, history);
        }

        if pending.as_ref().is_some_and(|capture| capture.is_black_box)
            || is_black_box_mutating_tool(tool_name)
        {
            let Some(pre_snapshot) = pending.and_then(|capture| capture.pre_workspace) else {
                self.release_mutator(&key);
                return Vec::new();
            };
            let post_snapshot = WorkspaceFileSnapshot::capture(&self.workdir);
            let (observed_concurrency, overlapped) = self.release_tool_mutator(&key);
            let deltas = pre_snapshot.diff_against(&post_snapshot);
            if let Some(history) = history {
                *history = Some(shell_changes(&deltas, !overlapped));
            }
            for delta in deltas {
                let (source, reason_summary) = if observed_concurrency {
                    (
                        AttributionSource::UnknownConcurrent,
                        Some(format!(
                            "concurrent shared-workspace mutations during `{tool_name}`; attribution unknown"
                        )),
                    )
                } else {
                    (
                        AttributionSource::RecordedTool,
                        Some(format!(
                            "net workspace file delta observed after `{tool_name}`"
                        )),
                    )
                };
                let hunks = compute_line_diff_hunks(
                    delta.before_text.as_deref(),
                    delta.after_text.as_deref(),
                    Some(format!("{tool_name} delta")),
                );
                let mut record =
                    FileProvenanceRecord::from_context(delta.path, delta.kind, source, &context);
                record.before_sha256 = delta.before_sha256;
                record.after_sha256 = delta.after_sha256;
                record.hunks = hunks;
                record.reason_summary = reason_summary;
                match lock(&self.ledger).append(record) {
                    Ok(saved) => produced.push(saved),
                    Err(error) => {
                        kiana_core::tracing::warn!(target: "provenance", "failed to record tool provenance: {error}")
                    }
                }
            }
        }

        produced
    }

    fn record_structured(
        &self,
        ToolEvidence {
            tool_name,
            args,
            result_details,
        }: ToolEvidence<'_>,
        pending: Option<PendingToolCapture>,
        key: &str,
        context: ProvenanceContext,
        history: Option<&mut Option<Vec<ToolFileChange>>>,
    ) -> Vec<FileProvenanceRecord> {
        let mut produced = Vec::new();
        let lower = tool_name.to_ascii_lowercase();
        let pre_targets = pending
            .map(|capture| capture.pre_targets)
            .unwrap_or_default();
        let targets = extract_structured_tool_targets(tool_name, args, Some(result_details));
        // Keep the mutator registered through the final filesystem read. A writer
        // starting during that read can still affect the observed contents.
        let observed: Vec<_> = targets
            .into_iter()
            .filter_map(|target| {
                let relative =
                    normalize_workspace_relative(&self.workdir, Path::new(&target.path)).ok()?;
                let after = read_pre_tool_state(&self.workdir, &relative);
                let old_relative = target.old_path.as_deref().and_then(|path| {
                    normalize_workspace_relative(&self.workdir, Path::new(path)).ok()
                });
                let old_after = history
                    .as_ref()
                    .and(old_relative.as_deref())
                    .filter(|old| *old != relative)
                    .map(|old| read_pre_tool_state(&self.workdir, old));
                Some((target, relative, after, old_relative, old_after))
            })
            .collect();
        let (observed_concurrency, overlapped) = self.release_tool_mutator(key);
        let mut changes = history.is_some().then(Vec::new);
        for (target, relative, after, old_relative, old_after) in observed {
            let before_key = old_relative.as_deref().unwrap_or(&relative);
            let before = pre_targets.get(before_key);
            if let Some(changes) = &mut changes {
                extend_structured_changes(
                    changes,
                    &pre_targets,
                    (&relative, &after),
                    old_relative.as_deref().zip(old_after.as_ref()),
                    !overlapped,
                );
            }
            let kind = match target.kind {
                FileChangeKind::Modify => {
                    if before.is_some_and(|state| !state.existed) {
                        FileChangeKind::Create
                    } else if !after.existed {
                        FileChangeKind::Delete
                    } else {
                        FileChangeKind::Modify
                    }
                }
                other => other,
            };

            let (source, reason_summary) = if observed_concurrency {
                (
                        AttributionSource::UnknownConcurrent,
                        Some(
                            "concurrent shared-workspace mutating actors active during tool execution; attribution unknown"
                                .to_owned(),
                        ),
                    )
            } else {
                (
                    AttributionSource::RecordedTool,
                    build_structured_reason(&lower, result_details),
                )
            };

            let mut hunks = target.hunks;
            if hunks.is_empty() {
                let before_text = before.and_then(|state| state.text.as_deref());
                let after_text = after.text.as_deref();
                if before_text.is_some() || after_text.is_some() {
                    hunks = compute_line_diff_hunks(
                        before_text,
                        after_text,
                        build_structured_reason(&lower, result_details),
                    );
                }
            }

            let mut record = FileProvenanceRecord::from_context(relative, kind, source, &context);
            record.old_path = old_relative;
            record.before_sha256 = before.and_then(|state| state.sha256.clone());
            record.after_sha256 = after.sha256;
            record.hunks = hunks;
            record.reason_summary = reason_summary;
            match lock(&self.ledger).append(record) {
                Ok(saved) => produced.push(saved),
                Err(error) => {
                    kiana_core::tracing::warn!(target: "provenance", "failed to record tool provenance: {error}")
                }
            }
        }
        if let Some(history) = history {
            *history = changes.map(unique_paths);
        }
        produced
    }
}

fn extend_structured_changes(
    changes: &mut Vec<ToolFileChange>,
    pre_targets: &HashMap<String, PreToolFileState>,
    (relative, after): (&str, &PreToolFileState),
    old: Option<(&str, &PreToolFileState)>,
    exclusive: bool,
) {
    if let Some((old, old_after)) = old {
        changes.push(structured_change(
            old,
            pre_targets.get(old),
            old_after,
            Some(relative.to_owned()),
            exclusive,
        ));
    }
    changes.push(structured_change(
        relative,
        pre_targets.get(relative),
        after,
        old.map(|(path, _)| path.to_owned()),
        exclusive,
    ));
}

fn observed_revision(state: &PreToolFileState) -> Option<FileRevision> {
    state.sha256.as_ref().map(|sha| FileRevision {
        sha: sha.clone(),
        text: state.text.clone(),
    })
}

fn structured_change(
    path: &str,
    before: Option<&PreToolFileState>,
    after: &PreToolFileState,
    peer: Option<String>,
    exclusive: bool,
) -> ToolFileChange {
    ToolFileChange {
        path: path.to_owned(),
        before: before.and_then(observed_revision),
        after: observed_revision(after),
        peer,
        allow_merge: false,
        proven: exclusive
            && before.is_some_and(|before| !before.existed || before.sha256.is_some())
            && (!after.existed || after.sha256.is_some()),
    }
}

fn unique_paths(changes: Vec<ToolFileChange>) -> Vec<ToolFileChange> {
    let mut paths = BTreeMap::<String, ToolFileChange>::new();
    for change in changes {
        match paths.entry(change.path.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(change);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if entry.get() != &change {
                    entry.get_mut().proven = false;
                }
            }
        }
    }
    paths.into_values().collect()
}

fn shell_changes(deltas: &[SnapshotDelta], exclusive: bool) -> Vec<ToolFileChange> {
    let mut creates = BTreeMap::<&str, Vec<&str>>::new();
    let mut deletes = BTreeMap::<&str, Vec<&str>>::new();
    for delta in deltas {
        if let (None, Some(sha)) = (&delta.before_sha256, &delta.after_sha256) {
            creates.entry(sha).or_default().push(&delta.path);
        }
        if let (Some(sha), None) = (&delta.before_sha256, &delta.after_sha256) {
            deletes.entry(sha).or_default().push(&delta.path);
        }
    }
    deltas
        .iter()
        .map(|delta| {
            let sha = match delta.kind {
                FileChangeKind::Create => delta.after_sha256.as_deref(),
                FileChangeKind::Delete => delta.before_sha256.as_deref(),
                _ => None,
            };
            let pair = sha.and_then(|sha| creates.get(sha).zip(deletes.get(sha)));
            let peer = match pair {
                Some((created, deleted)) if created.len() == 1 && deleted.len() == 1 => {
                    Some(if delta.kind == FileChangeKind::Create {
                        deleted[0]
                    } else {
                        created[0]
                    })
                }
                _ => None,
            };
            ToolFileChange {
                path: delta.path.clone(),
                before: delta.before_sha256.as_ref().map(|sha| FileRevision {
                    sha: sha.clone(),
                    text: delta.before_text.clone(),
                }),
                after: delta.after_sha256.as_ref().map(|sha| FileRevision {
                    sha: sha.clone(),
                    text: delta.after_text.clone(),
                }),
                peer: peer.map(str::to_owned),
                allow_merge: false,
                proven: exclusive
                    && (peer.is_some()
                        || sha.is_none()
                        || creates.is_empty()
                        || deletes.is_empty()),
            }
        })
        .collect()
}

fn build_structured_reason(tool_name: &str, details: &JsonValue) -> Option<String> {
    if tool_name == "notebook_edit" {
        let mode = details
            .get("edit_mode")
            .and_then(JsonValue::as_str)
            .unwrap_or("replace");
        let cell_id = details
            .get("cell_id")
            .and_then(JsonValue::as_str)
            .unwrap_or("cell");
        return Some(format!("notebook_edit ({mode} {cell_id})"));
    }
    Some(format!("{tool_name} tool mutation"))
}

fn read_pre_tool_state(workdir: &Path, relative: &str) -> PreToolFileState {
    let absolute = workdir.join(relative);
    let metadata = match fs::symlink_metadata(&absolute) {
        Ok(metadata) => metadata,
        Err(error) => {
            return PreToolFileState {
                existed: error.kind() != std::io::ErrorKind::NotFound,
                sha256: None,
                text: None,
            };
        }
    };
    if !metadata.is_file()
        || metadata.len() > MAX_SNAPSHOT_FILE_BYTES
        || !absolute
            .canonicalize()
            .is_ok_and(|path| path.starts_with(canonical_or_owned(workdir)))
    {
        return PreToolFileState {
            existed: true,
            sha256: None,
            text: None,
        };
    }
    match fs::read(&absolute) {
        Ok(bytes) => {
            let sha256 = Some(sha256_hex(&bytes));
            let text = (bytes.len() <= MAX_TEXT_DIFF_BYTES && !bytes.contains(&0))
                .then(|| String::from_utf8(bytes).ok())
                .flatten();
            PreToolFileState {
                existed: true,
                sha256,
                text,
            }
        }
        Err(_) => PreToolFileState {
            existed: true,
            sha256: None,
            text: None,
        },
    }
}
