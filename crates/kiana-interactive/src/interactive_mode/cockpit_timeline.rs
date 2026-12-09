use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use indexmap::IndexMap;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, JsonValue, StopReason, TextContent, ToolResultMessage,
    UserContentBlock,
};
use kiana_tools::path_utils::resolve_to_cwd;
use kiana_tui::layout_node::SharedComponent;
use kiana_tui::sanitizer::sanitize_single_line;
use kiana_tui::tui::Component;

use crate::cockpit::decision_card::DecisionCard;
use crate::cockpit::exec_cell::{ExecCell, ExecItem, ExecStatus, ExploreKind};
use crate::components::tool_execution::{ToolExecutionComponent, ToolExecutionResult};
use crate::render_core::i18n::Translator;
use crate::workbench::operations::i18n::Locale;

use crate::interactive_mode::{InteractiveMode, boxed_shared, render::json_object_value, shared};

#[path = "cockpit_timeline/pulse.rs"]
mod pulse;
#[path = "cockpit_timeline/records.rs"]
mod records;

#[derive(Default)]
pub(crate) struct CockpitTimeline {
    session_id: String,
    pulse: pulse::PulseState,
    open_cell: Option<Rc<RefCell<ExecCell>>>,
    latest_cell: Weak<RefCell<ExecCell>>,
    cells: Vec<Weak<RefCell<ExecCell>>>,
    tools: HashMap<String, TrackedTool>,
    cards: Vec<Weak<RefCell<DecisionCard>>>,
}

enum TrackedTool {
    Explore(Rc<RefCell<ExecCell>>, usize),
    Ordinary(Option<String>),
}

struct TimelineCard<T> {
    content: Rc<RefCell<T>>,
    translator: Rc<RefCell<Translator>>,
}

impl Component for TimelineCard<ExecCell> {
    fn render(&mut self, width: usize) -> Vec<String> {
        let locale = Locale::from_tag(self.translator.borrow().locale());
        self.content.borrow().render(width, locale)
    }
}

impl Component for TimelineCard<DecisionCard> {
    fn render(&mut self, width: usize) -> Vec<String> {
        let locale = Locale::from_tag(self.translator.borrow().locale());
        self.content.borrow().render(width, locale)
    }
}

impl InteractiveMode {
    pub(in crate::interactive_mode) fn prepare_cockpit_replay(&self) {
        let session_id = self.session().session_id();
        let inner = self.inner.borrow();
        let previous = &inner.workbench_ui.cockpit_timeline.session_id;
        let changed_session = *previous != session_id;
        let fresh_transcript = inner.chat_container.borrow().children.is_empty();
        drop(inner);
        if changed_session || fresh_transcript {
            let usage = pulse::session_usage(self);
            let mut inner = self.inner.borrow_mut();
            let timeline = &mut inner.workbench_ui.cockpit_timeline;
            let mut pulse = if changed_session {
                pulse::PulseState::default()
            } else {
                std::mem::take(&mut timeline.pulse)
            };
            pulse.usage = usage;
            *timeline = CockpitTimeline {
                session_id,
                pulse,
                ..CockpitTimeline::default()
            };
        } else {
            self.cockpit_timeline_boundary();
        }
    }

    pub(in crate::interactive_mode) fn cockpit_timeline_boundary(&self) {
        self.inner
            .borrow_mut()
            .workbench_ui
            .cockpit_timeline
            .open_cell = None;
    }

    pub(crate) fn toggle_recent_exec_cell(&mut self) -> bool {
        let recent = self
            .inner
            .borrow()
            .workbench_ui
            .cockpit_timeline
            .latest_cell
            .upgrade();
        if let Some(recent) = recent {
            let mut cell = recent.borrow_mut();
            cell.expanded = !cell.expanded;
            drop(cell);
            self.request_render();
            true
        } else {
            false
        }
    }

    pub(crate) fn set_cockpit_exec_cells_expanded(&self, expanded: bool) {
        let inner = self.inner.borrow();
        for cell in inner
            .workbench_ui
            .cockpit_timeline
            .cells
            .iter()
            .filter_map(Weak::upgrade)
        {
            cell.borrow_mut().expanded = expanded;
        }
    }

    pub(crate) fn recent_cockpit_steer_target(&self) -> Option<String> {
        let inner = self.inner.borrow();
        let timeline = &inner.workbench_ui.cockpit_timeline;
        if let Some(cell) = &timeline.open_cell
            && let Some(item) = cell
                .borrow()
                .items
                .iter()
                .rev()
                .find(|item| item.status == ExecStatus::Running)
        {
            let suffix = if item.target.is_empty() {
                String::new()
            } else {
                format!(" {}", item.target)
            };
            return Some(sanitize_single_line(&format!("{}{suffix}", item.tool)));
        }
        let target = timeline
            .cards
            .iter()
            .rev()
            .filter_map(Weak::upgrade)
            .find_map(|card| {
                let card = card.borrow();
                card.steerable.then(|| {
                    let refs = card
                        .evidence
                        .iter()
                        .map(|ref_| format!("{}:{}", ref_.path, ref_.line))
                        .collect::<Vec<_>>();
                    if refs.is_empty() {
                        card.conclusion.clone()
                    } else {
                        format!("{} ({})", card.conclusion, refs.join(", "))
                    }
                })
            });
        drop(inner);
        target
            .map(|target| sanitize_single_line(&target))
            .or_else(|| pulse::current_plan_steer_target(self))
    }

    fn add_cockpit_timeline_card<T: 'static>(&self, content: Rc<RefCell<T>>)
    where
        TimelineCard<T>: Component,
    {
        let (chat, translator) = {
            let inner = self.inner.borrow();
            (
                Rc::clone(&inner.chat_container),
                Rc::clone(&inner.transcript_translator),
            )
        };
        let handle: SharedComponent = shared(&Rc::new(RefCell::new(TimelineCard {
            content,
            translator,
        })));
        chat.borrow_mut().add_child(boxed_shared(&handle));
    }

    pub(in crate::interactive_mode) fn preview_live_tools(&mut self, assistant: &AssistantMessage) {
        for content in &assistant.content {
            let AssistantContentBlock::ToolCall(call) = content else {
                continue;
            };
            let args = json_object_value(&call.arguments);
            if self.track_cockpit_tool(&call.id, &call.name, &args, false) {
                continue;
            }
            let existing = self.inner.borrow().pending_tools.get(&call.id).cloned();
            if let Some(component) = existing {
                component.borrow_mut().update_args(args);
            } else {
                let component = self.create_tool_component(&call.name, &call.id, args);
                self.add_tool_component_to_chat(&component);
                self.inner
                    .borrow_mut()
                    .pending_tools
                    .insert(call.id.clone(), component);
            }
        }
    }

    pub(in crate::interactive_mode) fn replay_cockpit_tools(
        &mut self,
        assistant: &AssistantMessage,
        pending: &mut IndexMap<String, Rc<RefCell<ToolExecutionComponent>>>,
    ) {
        for content in &assistant.content {
            let AssistantContentBlock::ToolCall(call) = content else {
                continue;
            };
            let args = json_object_value(&call.arguments);
            let error = match assistant.stop_reason {
                StopReason::Aborted => {
                    let attempt = self.session().retry_attempt();
                    Some(if attempt > 0 {
                        let plural = if attempt == 1 { "" } else { "s" };
                        format!("Aborted after {attempt} retry attempt{plural}")
                    } else {
                        "Operation aborted".to_owned()
                    })
                }
                StopReason::Error => Some(
                    assistant
                        .error_message
                        .clone()
                        .filter(|message| !message.is_empty())
                        .unwrap_or_else(|| "Error".to_owned()),
                ),
                _ => None,
            };
            if self.track_cockpit_tool(&call.id, &call.name, &args, false) {
                if let Some(error) = error {
                    self.finish_cockpit_tool(&call.id, true, None, Some(error));
                }
                continue;
            }
            let component = self.create_tool_component(&call.name, &call.id, args);
            self.add_tool_component_to_chat(&component);
            if let Some(error) = error {
                self.finish_cockpit_tool(&call.id, true, None, None);
                component.borrow_mut().update_result(
                    ToolExecutionResult::new(
                        vec![UserContentBlock::Text(TextContent {
                            text: error,
                            ..TextContent::default()
                        })],
                        JsonValue::Null,
                        true,
                    ),
                    false,
                );
            } else {
                pending.insert(call.id.clone(), component);
            }
        }
    }

    pub(in crate::interactive_mode) fn track_cockpit_tool(
        &self,
        id: &str,
        name: &str,
        args: &JsonValue,
        started: bool,
    ) -> bool {
        let mut inner = self.inner.borrow_mut();
        let expanded = inner.tool_output_expanded;
        let timeline = &mut inner.workbench_ui.cockpit_timeline;
        if let Some(tracked) = timeline.tools.get_mut(id) {
            match tracked {
                TrackedTool::Explore(cell, index) => {
                    update_exec_item(&mut cell.borrow_mut(), *index, args, started);
                    return true;
                }
                TrackedTool::Ordinary(path) => {
                    if let Some(target) = modified_path(name, args) {
                        *path = Some(target.to_owned());
                    }
                    return false;
                }
            }
        }
        let Some(kind) = ExploreKind::from_tool(name) else {
            timeline.open_cell = None;
            let path = modified_path(name, args).map(str::to_owned);
            timeline
                .tools
                .insert(id.to_owned(), TrackedTool::Ordinary(path));
            return false;
        };
        let mut new_cell = None;
        let cell = Rc::clone(timeline.open_cell.get_or_insert_with(|| {
            let cell = Rc::new(RefCell::new(ExecCell::new(expanded)));
            new_cell = Some(Rc::clone(&cell));
            cell
        }));
        let index = {
            let mut content = cell.borrow_mut();
            let index = content.items.len();
            content.items.push(ExecItem {
                kind,
                tool: name.to_owned(),
                target: String::new(),
                status: ExecStatus::Queued,
                duration: None,
                summary: None,
            });
            update_exec_item(&mut content, index, args, started);
            index
        };
        timeline
            .tools
            .insert(id.to_owned(), TrackedTool::Explore(Rc::clone(&cell), index));
        if let Some(cell) = new_cell {
            timeline.latest_cell = Rc::downgrade(&cell);
            timeline.cells.push(Rc::downgrade(&cell));
            drop(inner);
            self.add_cockpit_timeline_card(cell);
        }
        true
    }

    pub(in crate::interactive_mode) fn finish_cockpit_history_tool(
        &self,
        result: &ToolResultMessage,
    ) -> bool {
        if !result.is_error
            && result.tool_name == "apply_patch"
            && let Some(details) = &result.details
        {
            self.mark_cockpit_patch_stale(details);
        }
        let summary = result.content.iter().find_map(|block| match block {
            UserContentBlock::Text(block) => first_nonempty_line(&block.text),
            UserContentBlock::Image(_) => None,
        });
        self.finish_cockpit_tool(
            &result.tool_call_id,
            result.is_error,
            result.duration_ms,
            summary,
        )
    }

    pub(in crate::interactive_mode) fn finish_cockpit_live_tool(
        &self,
        id: &str,
        name: &str,
        failed: bool,
        duration_ms: Option<f64>,
        result: &JsonValue,
    ) -> bool {
        if !failed && name == "apply_patch" {
            self.mark_cockpit_patch_stale(&result["details"]);
        }
        let summary = result["content"].as_array().and_then(|blocks| {
            blocks
                .iter()
                .find_map(|block| block["text"].as_str().and_then(first_nonempty_line))
        });
        self.finish_cockpit_tool(id, failed, duration_ms, summary)
    }

    pub(in crate::interactive_mode) fn finish_unresolved_cockpit_tools(&self) {
        let mut inner = self.inner.borrow_mut();
        let timeline = &mut inner.workbench_ui.cockpit_timeline;
        for tracked in timeline.tools.drain().map(|(_, tool)| tool) {
            if let TrackedTool::Explore(cell, index) = tracked {
                cell.borrow_mut().finish(index, true, None, None);
            }
        }
        timeline.open_cell = None;
    }

    pub(in crate::interactive_mode) fn finish_cockpit_tool(
        &self,
        id: &str,
        failed: bool,
        duration_ms: Option<f64>,
        summary: Option<String>,
    ) -> bool {
        let tracked = self
            .inner
            .borrow_mut()
            .workbench_ui
            .cockpit_timeline
            .tools
            .remove(id);
        match tracked {
            Some(TrackedTool::Explore(cell, index)) => {
                let duration =
                    duration_ms.and_then(|ms| Duration::try_from_secs_f64(ms / 1_000.0).ok());
                cell.borrow_mut().finish(index, failed, duration, summary);
                true
            }
            Some(TrackedTool::Ordinary(Some(path))) if !failed => {
                self.mark_cockpit_paths_stale(std::iter::once(path.as_str()));
                false
            }
            _ => false,
        }
    }

    fn mark_cockpit_patch_stale(&self, details: &JsonValue) {
        if let Some(files) = details["files"].as_array() {
            self.mark_cockpit_paths_stale(files.iter().filter_map(|file| file["path"].as_str()));
        }
    }

    fn mark_cockpit_paths_stale<'a>(&self, paths: impl Iterator<Item = &'a str>) {
        let manager = self.session_manager();
        let cwd = manager.get_cwd();
        let paths: Vec<_> = paths.map(|path| resolve_to_cwd(path, cwd)).collect();
        let mut inner = self.inner.borrow_mut();
        inner.workbench_ui.cockpit_timeline.cards.retain(|card| {
            let Some(card) = card.upgrade() else {
                return false;
            };
            for evidence in &mut card.borrow_mut().evidence {
                if !evidence.stale {
                    let path = resolve_to_cwd(&evidence.path, cwd);
                    evidence.stale = paths.contains(&path);
                }
            }
            true
        });
    }
}

fn update_exec_item(cell: &mut ExecCell, index: usize, args: &JsonValue, started: bool) {
    if let Some(target) = tool_target(args) {
        cell.items[index].target = target;
    }
    if started {
        cell.start(index);
    }
}

fn modified_path<'a>(name: &str, args: &'a JsonValue) -> Option<&'a str> {
    matches!(name, "edit" | "write" | "multi_edit")
        .then(|| args["path"].as_str())
        .flatten()
        .filter(|path| !path.is_empty())
}

fn tool_target(args: &JsonValue) -> Option<String> {
    let mut parts: Vec<_> = ["operation", "pattern", "query"]
        .into_iter()
        .filter_map(|key| args[key].as_str())
        .collect();
    let path = args["path"].as_str().or_else(|| args["filePath"].as_str());
    parts.extend(path);
    (!parts.is_empty()).then(|| {
        let mut target = parts.join(" ");
        if path.is_some()
            && let Some(line) = args["line"].as_u64().or_else(|| args["offset"].as_u64())
        {
            target.push_str(&format!(":{line}"));
        }
        target
    })
}

fn first_nonempty_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(200).collect())
}
