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
                        worker: Some(display_field(args, "worker").unwrap_or_else(|| {
                            if parent_tool_call_id.is_some() {
                                "Subagent".into()
                            } else {
                                "Agent".into()
                            }
                        })),
                        step_label: display_field(args, "step_label").or_else(|| {
                            session
                                .plan_state()
                                .steps
                                .into_iter()
                                .find(|step| step.status == PlanStepStatus::InProgress)
                                .map(|step| step.step.chars().take(128).collect())
                        }),
                        decision_id: self
                            .approvals
                            .remove(tool_call_id)
                            .or_else(|| display_field(args, "decision_id")),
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

fn display_field(args: &Value, key: &str) -> Option<String> {
    args[key]
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 128)
        .map(str::to_owned)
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
mod tests {
    use super::super::context_feed::ContextFeed;
    use super::*;
    use kiana_ai::types::Usage;
    use kiana_session::cockpit_projection::ContextXRay;

    #[test]
    fn read_evidence_uses_the_line_returned_by_the_tool() {
        let result = serde_json::json!({"content": [{"type": "text", "text": "42\tobserved contents\n43\tnext line"}]});
        assert_eq!(observed_read_line(&result), Some(42));
        let stub = serde_json::json!({"content": [{"type": "text", "text": "File unchanged since last read"}]});
        assert_eq!(observed_read_line(&stub), None);
    }

    #[test]
    fn cockpit_payloads_are_available_in_the_local_replay() {
        let root = std::env::temp_dir().join(format!("kiana-cockpit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let ide = Ide::new(&root).unwrap();
        std::fs::write(root.join("tracked.txt"), "contents\n").unwrap();
        let feed = EventFeed::default();
        let pending = Pending {
            scope: TouchScope {
                space_id: ide.default_space_id().to_owned(),
                work_uid: Some("work-1".into()),
                run_id: "run-1".into(),
            },
            path: "tracked.txt".into(),
            cwd: root.to_string_lossy().into_owned(),
            tool: "write".into(),
            end_line: Some(1),
            read_range: None,
            numbered_read: false,
            worker: Some("worker-a".into()),
            step_label: Some("Update fixture".into()),
            decision_id: Some("decision-1".into()),
        };
        let observed = pending.finish(&ide, &Value::Null, false, &feed).unwrap();
        assert_eq!(
            serde_json::to_value(observed).unwrap(),
            serde_json::json!({"path": "tracked.txt", "start_line": 1})
        );
        let model = kiana_ai::types::Model {
            context_window: Some(4096),
            ..Default::default()
        };
        let view = ContextXRay::from_request(
            &kiana_agent_core::AgentContext {
                messages: Vec::new(),
                tools: None,
            },
            &model,
        );
        let mut context = ContextFeed::default();
        let space_id = ide.default_space_id();
        context.prepare(view.clone());
        context.publish_prepared(&[], space_id, &feed);
        context.finish(
            &Usage {
                input: 1,
                cache_read: 3,
                ..Usage::default()
            },
            space_id,
            &feed,
        );
        context.prepare(view);
        context.publish_prepared(&[], space_id, &feed);
        let events = feed.latest_page(10).events;
        let frame = |index: usize| {
            let frame = super::super::super::local_event(&events[index]).unwrap();
            crate::daemon::assert_local_ide_event_contract(&frame);
            frame
        };
        assert_eq!(frame(0)["type"], "workspace.fs_changed");
        let touch = frame(1);
        assert_eq!(touch["type"], "cockpit.file_touch");
        assert_eq!(touch["touch"], "modified");
        assert_eq!(touch["hunks"][0]["decision_id"], "decision-1");
        assert!(touch.get("data").is_none());
        assert_eq!(frame(2)["type"], "cockpit.context_xray");
        assert_eq!(frame(2)["space_id"], space_id);
        assert_eq!(
            frame(3)["system_prompt_layers"].as_array().unwrap().len(),
            7
        );
        assert_eq!(frame(3)["cache_hit_ratio"], 0.75);
        assert_eq!(frame(2)["context_revision"], frame(3)["context_revision"]);
        assert_eq!(frame(4)["cache_hit_ratio"], 0.0);
        std::fs::remove_dir_all(root).unwrap();
    }
}
