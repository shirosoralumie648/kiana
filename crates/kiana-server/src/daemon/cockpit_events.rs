//! Extracts file-touch evidence and patch locations for cockpit updates.

use std::collections::HashMap;

use kiana_session::agent_session::{AgentSession, AgentSessionEvent, PlanStepStatus};
use kiana_session::approval_broker::parse_request;
use kiana_session::cockpit_projection::{FileHunk, HunkKind, Touch, TouchScope};
use serde::Serialize;
use serde_json::Value;

use crate::event_feed::{EventChannel, EventFeed};

use super::super::super::ide::Ide;

#[derive(Default)]
pub(super) struct TouchEvents {
    pending: HashMap<String, Pending>,
    approvals: HashMap<String, String>,
    evidence: Vec<EvidenceRef>,
}

#[derive(PartialEq, Eq, Serialize)]
pub(super) struct EvidenceRef {
    path: String,
    start_line: u64,
}

struct Pending {
    scope: TouchScope,
    path: String,
    cwd: String,
    tool: String,
    end_line: Option<u64>,
    read_range: Option<(u64, u64)>,
    numbered_read: bool,
    worker: Option<String>,
    step_label: Option<String>,
    decision_id: Option<String>,
}

impl TouchEvents {
    pub(super) fn evidence(&self) -> &[EvidenceRef] {
        &self.evidence
    }

    pub(super) fn observe(
        &mut self,
        event: &AgentSessionEvent,
        session: &AgentSession,
        ide: &Ide,
        space: &str,
        run: Option<&str>,
        feed: &EventFeed,
    ) {
        match event {
            AgentSessionEvent::AgentStart | AgentSessionEvent::AgentSettled { .. } => {
                self.pending.clear();
                self.approvals.clear();
                self.evidence.clear();
            }
            AgentSessionEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
                parent_tool_call_id,
            } if matches!(
                tool_name.as_str(),
                "read" | "write" | "edit" | "verify" | "apply_patch"
            ) =>
            {
                let Some(run_id) = run else {
                    return;
                };
                let cwd = session.session_cwd();
                let path = if tool_name == "apply_patch" {
                    String::new()
                } else {
                    let Some(path) = args["path"]
                        .as_str()
                        .and_then(|path| ide.agent_path(space, path, &cwd))
                    else {
                        return;
                    };
                    path
                };
                let scope = TouchScope {
                    space_id: space.to_owned(),
                    work_uid: session
                        .last_context_revision()
                        .and_then(|revision| revision.work_uid)
                        .or_else(|| session.active_work().map(|work| work.0.to_string())),
                    run_id: run_id.to_owned(),
                };
                self.pending.insert(
                    tool_call_id.clone(),
                    Pending {
                        scope,
                        path,
                        cwd,
                        tool: tool_name.clone(),
                        end_line: args["content"]
                            .as_str()
                            .map(|text| text.lines().count().max(1) as u64),
                        read_range: requested_range(args),
                        numbered_read: tool_name == "read"
                            && session
                                .settings_manager()
                                .get_settings()
                                .raw("tools")
                                .and_then(|tools| tools["read"]["lineNumbers"].as_bool())
                                .unwrap_or(true),
                        worker: Some(if parent_tool_call_id.is_some() {
                            "Subagent".into()
                        } else {
                            "Agent".into()
                        }),
                        step_label: session
                            .plan_state()
                            .steps
                            .into_iter()
                            .find(|step| step.status == PlanStepStatus::InProgress)
                            .map(|step| step.step.chars().take(128).collect()),
                        decision_id: self.approvals.remove(tool_call_id),
                    },
                );
            }
            AgentSessionEvent::ToolExecutionEnd {
                tool_call_id,
                result,
                is_error,
                ..
            } => {
                if let Some(pending) = self.pending.remove(tool_call_id)
                    && let Some(reference) = pending.finish(ide, result, *is_error, feed)
                {
                    self.evidence.retain(|previous| *previous != reference);
                    if self.evidence.len() == 16 {
                        self.evidence.remove(0);
                    }
                    self.evidence.push(reference);
                }
            }
            AgentSessionEvent::EntryAppended { entry } if run.is_some() => {
                if let Some(request) = parse_request(entry) {
                    if let Some(pending) = self.pending.get_mut(&request.tool_call_id) {
                        pending.decision_id = Some(request.approval_id);
                    } else if self.approvals.len() < 1024 {
                        self.approvals
                            .insert(request.tool_call_id, request.approval_id);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Pending {
    fn finish(
        self,
        ide: &Ide,
        result: &Value,
        error: bool,
        feed: &EventFeed,
    ) -> Option<EvidenceRef> {
        if self.tool == "apply_patch" {
            if !error {
                self.publish_patch(ide, &result["details"]["files"], feed);
            }
            return None;
        }
        let touch = match (self.tool.as_str(), error) {
            ("read", false) => Touch::Read,
            ("verify", false) => Touch::Verified,
            ("write" | "edit", false) => Touch::Modified,
            ("write" | "edit", true) if edit_conflict(result) => Touch::Conflict,
            _ => return None,
        };
        let mut hunks = Vec::new();
        if touch == Touch::Modified {
            if self.tool == "write" {
                if let Some(end) = self.end_line {
                    hunks.push(self.hunk(1, end, HunkKind::Modify));
                }
            } else {
                hunks.extend(self.edit_hunks(result));
            }
            ide.publish_agent_change(&self.scope.space_id, &self.path, false, feed);
        }
        let range = hunks
            .first()
            .zip(hunks.last())
            .map(|(first, last)| {
                (
                    first.start_line.min(last.start_line),
                    first.end_line.max(last.end_line),
                )
            })
            .or(self.read_range);
        let line = match touch {
            Touch::Read if self.numbered_read => observed_read_line(result),
            Touch::Modified => hunks.first().map(|hunk| hunk.start_line),
            Touch::Read | Touch::Conflict | Touch::Verified => None,
        };
        let event = ide.record_touch(self.scope, self.path, touch, hunks, range)?;
        let _ = feed.publish(EventChannel::Durable, "cockpit.file_touch", &event);
        line.filter(|line| *line > 0).map(|start_line| EvidenceRef {
            path: event.path,
            start_line,
        })
    }

    fn publish_patch(&self, ide: &Ide, files: &Value, feed: &EventFeed) {
        for file in files.as_array().into_iter().flatten() {
            let Some(path) = file["path"]
                .as_str()
                .and_then(|path| ide.agent_path(&self.scope.space_id, path, &self.cwd))
            else {
                continue;
            };
            let kind = match file["change"].as_str() {
                Some("add") => HunkKind::Add,
                Some("delete" | "moveFrom" | "move_from") => HunkKind::Delete,
                _ => HunkKind::Modify,
            };
            let scope = self.scope.clone();
            ide.publish_agent_change(&scope.space_id, &path, kind == HunkKind::Delete, feed);
            let hunks = file["diff"]
                .as_str()
                .unwrap_or_default()
                .lines()
                .filter_map(|line| {
                    let (start, end) = patch_range(line)?;
                    Some(self.hunk(start, end, kind))
                })
                .collect();
            if let Some(event) = ide.record_touch(scope, path, Touch::Modified, hunks, None) {
                let _ = feed.publish(EventChannel::Durable, "cockpit.file_touch", &event);
            }
        }
    }

    fn edit_hunks(&self, result: &Value) -> Vec<FileHunk> {
        let details = &result["details"];
        let mut hunks: Vec<_> = details["hunks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| {
                let range = &value["lineRange"];
                let start = range["startLine"]
                    .as_u64()
                    .or_else(|| range["start"].as_u64())?;
                let end = range["endLine"]
                    .as_u64()
                    .or_else(|| range["end"].as_u64())
                    .unwrap_or(start);
                let hunk = value["hunk"].as_str().unwrap_or_default();
                let added = hunk
                    .lines()
                    .any(|line| line.starts_with('+') && !line.starts_with("+++"));
                let deleted = hunk
                    .lines()
                    .any(|line| line.starts_with('-') && !line.starts_with("---"));
                let kind = match (added, deleted) {
                    (true, false) => HunkKind::Add,
                    (false, true) => HunkKind::Delete,
                    _ => HunkKind::Modify,
                };
                Some(self.hunk(start, end, kind))
            })
            .collect();
        if hunks.is_empty()
            && let Some(start) = details["firstChangedLine"].as_u64()
        {
            hunks.push(self.hunk(start, start, HunkKind::Modify));
        }
        hunks
    }

    fn hunk(&self, start_line: u64, end_line: u64, kind: HunkKind) -> FileHunk {
        FileHunk {
            start_line,
            end_line,
            kind,
            worker: self.worker.clone(),
            step_label: self.step_label.clone(),
            decision_id: self.decision_id.clone(),
        }
    }
}

fn observed_read_line(result: &Value) -> Option<u64> {
    // Numbered text returned by the read tool starts with the actual line and a tab.
    // An unchanged stub or image cannot establish a new line reference.
    let text = result["content"][0]["text"].as_str()?;
    let (number, _) = text.lines().next()?.split_once('\t')?;
    number.parse().ok()
}

fn patch_range(header: &str) -> Option<(u64, u64)> {
    let (_, destination) = header.strip_prefix("@@ -")?.split_once(" +")?;
    let (range, _) = destination.split_once(" @@")?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    let start = start.parse::<u64>().ok()?.max(1);
    let count = count.parse::<u64>().ok()?.max(1);
    Some((start, start.saturating_add(count - 1)))
}

fn requested_range(args: &Value) -> Option<(u64, u64)> {
    let start = args["start_line"]
        .as_u64()
        .or_else(|| args["offset"].as_u64())
        .unwrap_or(1)
        .max(1);
    let end = args["end_line"].as_u64().or_else(|| {
        args["limit"]
            .as_u64()
            .filter(|limit| *limit > 0)
            .map(|limit| start.saturating_add(limit - 1))
    })?;
    (end >= start).then_some((start, end))
}

fn edit_conflict(result: &Value) -> bool {
    result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .any(|text| {
            let lower = text.to_ascii_lowercase();
            [
                "changed since",
                "changed on disk",
                "conflict",
                "modified since",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
        })
}

#[cfg(test)]
#[path = "cockpit_events/tests.rs"]
mod tests;
