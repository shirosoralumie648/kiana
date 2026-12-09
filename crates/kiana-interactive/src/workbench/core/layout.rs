use std::cell::RefCell;
use std::rc::Rc;

use kiana_session_core::work_protocol::{
    WireState,
    errors::{MessageArg, UiError},
    foreground::{
        AcceptanceView, FocusCandidate, FocusResolution, GateOutcome, Verdict, WorkForegroundView,
        WorkLifecycle,
    },
    partitions::SubPmTree,
};
use kiana_tui::{
    alt_screen::TuiAltScreen,
    keys::matches_key,
    sanitizer::sanitize_single_line,
    terminal_colors::Terminal,
    text::grapheme_width,
    tui::{Component, Tui},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::label;
use super::store::{ConnectionState, SharedWorkbenchStore, WorkbenchStore};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WorkbenchTab {
    Focus,
    #[default]
    Timeline,
    Context,
    Inbox,
}

impl WorkbenchTab {
    const ALL: [Self; 4] = [Self::Focus, Self::Timeline, Self::Context, Self::Inbox];

    fn title(self) -> &'static str {
        match self {
            Self::Focus => "Focus",
            Self::Timeline => "Timeline",
            Self::Context => "Context",
            Self::Inbox => "Inbox",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutMode {
    ThreeColumns,
    TwoPanes,
    SinglePane,
}

impl LayoutMode {
    pub fn for_width(width: usize) -> Self {
        match width {
            120.. => Self::ThreeColumns,
            80..=119 => Self::TwoPanes,
            _ => Self::SinglePane,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenAction {
    EnterAltScreen,
    LeaveAltScreen,
    Redraw,
    Unhandled,
}

#[derive(Default)]
pub struct BoardState {
    open: bool,
    pub tab: WorkbenchTab,
    scroll: [usize; 4],
}

impl BoardState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn scroll_offset(&self, tab: WorkbenchTab) -> usize {
        self.scroll[tab as usize]
    }

    pub fn open(&mut self, tab: WorkbenchTab) -> ScreenAction {
        self.tab = tab;
        if std::mem::replace(&mut self.open, true) {
            ScreenAction::Redraw
        } else {
            ScreenAction::EnterAltScreen
        }
    }

    pub fn close(&mut self) -> ScreenAction {
        if std::mem::replace(&mut self.open, false) {
            ScreenAction::LeaveAltScreen
        } else {
            ScreenAction::Unhandled
        }
    }

    pub fn handle_key(&mut self, key: &str) -> ScreenAction {
        if matches_key(key, "f2") {
            return self.open(self.tab);
        }
        if matches_key(key, "f4") {
            return self.open(WorkbenchTab::Inbox);
        }
        self.handle_navigation_key(key)
    }

    pub(crate) fn handle_navigation_key(&mut self, key: &str) -> ScreenAction {
        if !self.open {
            return ScreenAction::Unhandled;
        }
        if matches_key(key, "escape") {
            self.open = false;
            return ScreenAction::LeaveAltScreen;
        }
        if matches_key(key, "tab") || matches_key(key, "shift+tab") {
            let step = if matches_key(key, "shift+tab") { 3 } else { 1 };
            self.tab = WorkbenchTab::ALL[(self.tab as usize + step) % WorkbenchTab::ALL.len()];
        } else if matches_key(key, "up") {
            self.scroll[self.tab as usize] = self.scroll_offset(self.tab).saturating_sub(1);
        } else if matches_key(key, "down") {
            self.scroll[self.tab as usize] = self.scroll_offset(self.tab).saturating_add(1);
        } else {
            return ScreenAction::Unhandled;
        }
        ScreenAction::Redraw
    }
}

#[derive(Default)]
pub struct BoardContent {
    pub drawer: Vec<String>,
    pub focus_keys: Option<Vec<String>>,
    pub sub_pm_trees: Vec<SubPmTree>,
    pub filtered_empty: bool,
}

impl BoardContent {
    pub fn focus_candidates<'a>(
        &self,
        candidates: &'a [FocusCandidate],
    ) -> Vec<&'a FocusCandidate> {
        candidates
            .iter()
            .filter(|candidate| !self.is_sub_pm_child(&candidate.work_uid))
            .collect()
    }

    fn is_sub_pm_child(&self, uid: &str) -> bool {
        self.sub_pm_trees
            .iter()
            .any(|tree| tree.children.iter().any(|child| child.work_uid == uid))
    }
}

/// Mount this component in the host's alternate-screen renderer when it receives EnterAltScreen.
pub struct WorkbenchBoard {
    pub store: SharedWorkbenchStore,
    pub state: BoardState,
    pub content: BoardContent,
}

impl WorkbenchBoard {
    pub fn new(store: SharedWorkbenchStore) -> Self {
        Self {
            store,
            state: BoardState::default(),
            content: BoardContent::default(),
        }
    }

    pub fn mount_alt_screen(board: &Rc<RefCell<Self>>, screen: &mut TuiAltScreen) {
        screen.add_child(Box::new(BoardViewport {
            board: Rc::clone(board),
            terminal: Rc::clone(screen.terminal()),
        }));
        screen.request_render(true);
    }

    pub fn render_inline(&self, width: usize) -> Vec<String> {
        self.render_inline_localized(width, false)
    }

    pub fn render_inline_localized(&self, width: usize, chinese: bool) -> Vec<String> {
        let store = self.store.borrow();
        let mut lines = foreground_header(&store, &self.content);
        lines.extend(completion_strip(
            selected_work(&store, &self.content),
            width,
            chinese,
        ));
        fit(lines, width)
    }

    pub fn render_board(&self, width: usize, height: usize) -> Vec<String> {
        let store = self.store.borrow();
        let mode = LayoutMode::for_width(width);
        let mut header = vec!["Workbench".into()];
        header.extend(foreground_header(&store, &self.content));
        if mode != LayoutMode::ThreeColumns || self.state.tab == WorkbenchTab::Inbox {
            header.push(
                WorkbenchTab::ALL
                    .iter()
                    .map(|tab| {
                        if *tab == self.state.tab {
                            format!("[{}]", tab.title())
                        } else {
                            tab.title().into()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" · "),
            );
        }
        let work = selected_work(&store, &self.content);
        let timeline_width = match (mode, self.state.tab) {
            (_, WorkbenchTab::Inbox) | (LayoutMode::SinglePane, _) => width,
            (LayoutMode::ThreeColumns, _) => width - 2 * (width / 5) - 6,
            (LayoutMode::TwoPanes, _) => width - width / 4 - 3,
        };
        if let Some(error) = store.error() {
            let strip_rows = completion_strip(work, timeline_width, false).len();
            let error_room = height.saturating_sub(header.len() + strip_rows + 1);
            let mut error_lines = render_error(error);
            if error_room > 0 && error_lines.len() > error_room && !error.trace_id.is_empty() {
                let trace = error_lines.pop().expect("trace is the last error line");
                error_lines.truncate(error_room - 1);
                error_lines.push(trace);
            }
            header.extend(error_lines.into_iter().take(error_room));
        }
        let room = height.saturating_sub(header.len());
        let body = match (mode, self.state.tab) {
            (_, WorkbenchTab::Inbox) | (LayoutMode::SinglePane, _) => {
                let mut lines = self.pane(self.state.tab, &store, work, width, room);
                if self.state.tab != WorkbenchTab::Timeline {
                    let mut strip = completion_strip(work, width, false);
                    lines.truncate(room.saturating_sub(strip.len()));
                    strip.append(&mut lines);
                    strip
                } else {
                    lines
                }
            }
            (LayoutMode::ThreeColumns, _) => {
                let left = width / 5;
                let right = width / 5;
                let center = timeline_width;
                columns(
                    &[
                        (
                            left,
                            self.pane(WorkbenchTab::Focus, &store, work, left, room),
                        ),
                        (
                            center,
                            self.pane(WorkbenchTab::Timeline, &store, work, center, room),
                        ),
                        (
                            right,
                            self.pane(WorkbenchTab::Context, &store, work, right, room),
                        ),
                    ],
                    " │ ",
                )
            }
            (LayoutMode::TwoPanes, tab) => {
                let side = width / 4;
                let center = timeline_width;
                let side_tab = if tab == WorkbenchTab::Context {
                    tab
                } else {
                    WorkbenchTab::Focus
                };
                columns(
                    &[
                        (side, self.pane(side_tab, &store, work, side, room)),
                        (
                            center,
                            self.pane(WorkbenchTab::Timeline, &store, work, center, room),
                        ),
                    ],
                    " │ ",
                )
            }
        };
        header.extend(body);
        header.truncate(height);
        fit(header, width)
    }

    fn pane(
        &self,
        tab: WorkbenchTab,
        store: &WorkbenchStore,
        work: Option<&WorkForegroundView>,
        width: usize,
        room: usize,
    ) -> Vec<String> {
        let mut heading = vec![tab.title().into()];
        let body = match tab {
            WorkbenchTab::Focus => {
                let mut lines = focus_lines(store, &self.content);
                lines.push("Sub-PM".into());
                let tree = work.and_then(|work| {
                    self.content
                        .sub_pm_trees
                        .iter()
                        .find(|tree| tree.work_uid == work.work_uid)
                });
                match tree {
                    Some(tree) if !tree.children.is_empty() => {
                        lines.extend(tree.children.iter().map(|child| {
                            sanitize_single_line(&format!(
                                "{} · {}",
                                child.work_uid,
                                label(&child.lifecycle, |state| state.as_str())
                            ))
                        }))
                    }
                    Some(_) => lines.push("No Sub-PM children".into()),
                    None => lines.push("Sub-PM tree unavailable".into()),
                }
                lines
            }
            WorkbenchTab::Timeline => {
                heading.extend(completion_strip(work, width, false));
                work.map_or_else(
                    || vec!["Select a Work to view its timeline".into()],
                    |work| {
                        let mut lines = work_details(work);
                        let entries = store.timeline(&work.work_uid);
                        if entries.is_empty() {
                            lines.push(sanitize_single_line(&format!(
                                "Timeline cursor · {}",
                                work.timeline_cursor
                            )));
                        } else {
                            lines.extend(entries.iter().map(|id| sanitize_single_line(id)));
                        }
                        lines
                    },
                )
            }
            WorkbenchTab::Context if store.is_access_denied() => {
                vec!["Context unavailable · Request access".into()]
            }
            WorkbenchTab::Context if self.content.drawer.is_empty() => {
                vec!["Context drawer is empty · Open a detail".into()]
            }
            WorkbenchTab::Context => self
                .content
                .drawer
                .iter()
                .map(|line| sanitize_single_line(line))
                .collect(),
            WorkbenchTab::Inbox if store.is_access_denied() => {
                vec!["Inbox unavailable · Request access".into()]
            }
            WorkbenchTab::Inbox => store.inbox().render(),
        };
        let page = room.saturating_sub(heading.len());
        let start = self
            .state
            .scroll_offset(tab)
            .min(body.len().saturating_sub(page));
        heading.extend(body.into_iter().skip(start).take(page));
        heading.truncate(room);
        fit(heading, width)
    }
}

struct BoardViewport {
    board: Rc<RefCell<WorkbenchBoard>>,
    terminal: Rc<RefCell<Box<dyn Terminal>>>,
}

impl Component for BoardViewport {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.board
            .borrow()
            .render_board(width, self.terminal.borrow().rows())
    }

    fn handles_input(&self) -> bool {
        false
    }
}

fn selected_work<'a>(
    store: &'a WorkbenchStore,
    content: &BoardContent,
) -> Option<&'a WorkForegroundView> {
    if store.is_access_denied() || content.filtered_empty {
        return None;
    }
    let snapshot = store.snapshot()?;
    let FocusResolution::Applied(slot) = &snapshot.focus else {
        return None;
    };
    if content.is_sub_pm_child(&slot.work_uid) {
        return None;
    }
    snapshot
        .work_views
        .iter()
        .find(|work| work.work_uid == slot.work_uid)
}

fn foreground_header(store: &WorkbenchStore, content: &BoardContent) -> Vec<String> {
    let mut lines = Vec::new();
    match store.connection() {
        ConnectionState::Disconnected { last_seq } => lines.push(format!(
            "Read-only · Offline · Data may be stale (seq {last_seq})"
        )),
        ConnectionState::ResyncRequired => {
            lines.push("Read-only · Reload foreground snapshot".into())
        }
        _ if store.is_read_only(
            selected_work(store, content).map_or("", |work| work.work_uid.as_str()),
        ) && store.snapshot().is_some() =>
        {
            lines.push("Read-only".into())
        }
        _ => {}
    }
    if store.is_access_denied() {
        lines.push("Work access denied · Request access".into());
        return lines;
    }
    match store.snapshot() {
        None => lines.push("Ledger unavailable (ReadGap) · Reload snapshot".into()),
        Some(snapshot) => {
            lines.push(focus_title(store, content));
            lines.push(format!("Inbox · {} unread", snapshot.inbox_counts.unread));
        }
    }
    lines
}

fn focus_title(store: &WorkbenchStore, content: &BoardContent) -> String {
    if store.is_access_denied() {
        return "Work access denied · Request access".into();
    }
    let Some(snapshot) = store.snapshot() else {
        return "Ledger unavailable (ReadGap) · Reload snapshot".into();
    };
    if content.filtered_empty {
        return "No matching Work · Clear filters".into();
    }
    match &snapshot.focus {
        FocusResolution::RepairRequired { repair_reason } => sanitize_single_line(&format!(
            "Focus needs repair · {repair_reason} · Repair focus"
        )),
        FocusResolution::UnsupportedState(reason) => {
            sanitize_single_line(&format!("Unsupported focus · {reason}"))
        }
        _ if snapshot.work_views.is_empty() && !snapshot.incomplete => {
            "No Work · Open a Work".into()
        }
        _ if snapshot.work_views.is_empty() => "Work list incomplete · Reload snapshot".into(),
        FocusResolution::Applied(slot) if selected_work(store, content).is_some() => {
            sanitize_single_line(&format!("Focus · {}", slot.work_uid))
        }
        FocusResolution::Applied(_) => "Focus needs repair · Target unavailable".into(),
        _ => "No focus · Choose a Work".into(),
    }
}

fn focus_lines(store: &WorkbenchStore, content: &BoardContent) -> Vec<String> {
    let title = focus_title(store, content);
    let Some(snapshot) = store.snapshot().filter(|snapshot| {
        !store.is_access_denied()
            && !content.filtered_empty
            && matches!(
                snapshot.focus,
                FocusResolution::Applied(_) | FocusResolution::Required
            )
    }) else {
        return vec![title];
    };
    let candidates = content.focus_candidates(&snapshot.candidates);
    let mut lines = vec![title];
    lines.extend(candidates.into_iter().enumerate().map(|(index, item)| {
        let shortcut = if snapshot.focus == FocusResolution::Required && index < 9 {
            let keys = content.focus_keys.as_ref().map_or_else(
                || format!("Alt+{}", index + 1),
                |keys| keys.get(index).cloned().unwrap_or_default(),
            );
            if keys.is_empty() {
                String::new()
            } else {
                format!("{keys} · ")
            }
        } else {
            String::new()
        };
        sanitize_single_line(&format!("{shortcut}{} · {}", item.work_uid, item.reference))
    }));
    lines
}

fn work_details(work: &WorkForegroundView) -> Vec<String> {
    let mut lines = Vec::new();
    if work.incomplete {
        lines.push("Work projection incomplete".into());
    }
    if let Some(routing) = &work.routing {
        lines.push(format!(
            "Routing · {}",
            label(&routing.strategy, |strategy| strategy.as_str())
        ));
        if let Some(reason) = &routing.fallback_reason {
            lines.push(sanitize_single_line(&format!(
                "Routing fallback · {reason}"
            )));
        }
    }
    if let Some(repair) = &work.local_repair {
        lines.push(sanitize_single_line(&format!(
            "LocalRepair · {}",
            repair.scope.join(" · ")
        )));
    }
    if let Some(deadlock) = &work.deadlock_detected {
        lines.push("DeadlockDetected".into());
        lines.extend(deadlock.wait_for_cycle.iter().map(|edge| {
            sanitize_single_line(&format!("{} waits for {}", edge.blocked, edge.waiting_on))
        }));
    }
    if let Some(failure) = &work.failure_event {
        lines.push(sanitize_single_line(&format!(
            "MAST · {} · {} {}",
            failure.probe_id,
            failure.message_key,
            failure.message_args.join(" · ")
        )));
    }
    if let Some(conflict) = &work.acceptance.spec_test_conflict {
        lines.push("Resolve conflict · Revise contract or correct test".into());
        lines.extend(
            conflict
                .frozen_clause_refs
                .iter()
                .map(|item| sanitize_single_line(&format!("Frozen clause · {item}"))),
        );
        lines.extend(
            conflict
                .reproduction_evidence_refs
                .iter()
                .map(|item| sanitize_single_line(&format!("Test evidence · {item}"))),
        );
    }
    if work.lifecycle == WorkLifecycle::NeedsManualReconciliation.into()
        || work.acceptance.gate_outcome == Some(GateOutcome::NeedsManualReconciliation.into())
    {
        lines.push("Review reconciliation · /work acceptance reconcile".into());
    }
    lines
}

pub(crate) fn acceptance_label(acceptance: &AcceptanceView) -> String {
    let missing = "Not generated";
    let verdict = acceptance.verdict.as_ref().map_or_else(
        || missing.into(),
        |state| match state {
            WireState::Known(Verdict::SpecTestConflict) => "! SpecTestConflict".into(),
            WireState::Known(Verdict::UserAcceptedUnverified) => {
                "Unverified · User override".into()
            }
            state => label(state, |state| state.as_str()),
        },
    );
    let gate = acceptance.gate_outcome.as_ref().map_or_else(
        || missing.into(),
        |state| label(state, |gate| gate.as_str()),
    );
    format!("{verdict} / {gate}")
}

pub fn completion_strip(
    work: Option<&WorkForegroundView>,
    width: usize,
    chinese: bool,
) -> Vec<String> {
    let missing = if chinese {
        "未产生"
    } else {
        "Not generated"
    };
    let no_work = if chinese { "无焦点" } else { "No focus" };
    let mut values = match work {
        Some(work) => [
            work.run_terminal.terminal.as_ref().map_or_else(
                || {
                    format!(
                        "{missing} · {}",
                        label(&work.run_terminal.state, |state| state.as_str())
                    )
                },
                |state| label(state, |state| state.as_str()),
            ),
            work.last_receipt_status.as_ref().map_or_else(
                || format!("{missing} · No receipt"),
                |state| label(state, |state| state.as_str()),
            ),
            if work.acceptance.verdict.is_none() && work.acceptance.gate_outcome.is_none() {
                format!("{missing} · No gate record")
            } else {
                acceptance_label(&work.acceptance)
            },
            match work.lifecycle {
                WireState::Known(WorkLifecycle::UserAcceptedUnverified) => {
                    "Unverified · User override".into()
                }
                _ => label(&work.lifecycle, |state| state.as_str()),
            },
        ],
        None => std::array::from_fn(|_| format!("{missing} · {no_work}")),
    };
    if let Some(work) = work
        && matches!(
            work.acceptance.verdict,
            Some(WireState::Known(
                Verdict::Unverified | Verdict::Unverifiable
            ))
        )
    {
        let prefix = if work.acceptance.verdict == Some(Verdict::Unverifiable.into()) {
            "Unverifiable"
        } else {
            "Unverified"
        };
        // Keep contradictory gate/lifecycle data visible without presenting it as verified.
        if work.acceptance.gate_outcome == Some(GateOutcome::Accept.into()) {
            values[2] = format!("{prefix} · Gate conflict");
        }
        if work.lifecycle == WorkLifecycle::Accepted.into() {
            values[3] = format!("{prefix} · Ledger conflict");
        }
    }
    let compact = width < 52;
    let separator = if compact { "│" } else { " │ " };
    let second_title = if compact { "L2 Rcpt" } else { "L2 Receipt" };
    let titles = ["L1 Run", second_title, "L3 Gate", "L4 Work"];
    let available = width.saturating_sub(3 * UnicodeWidthStr::width(separator));
    if available < 4 {
        return Vec::new();
    }
    let cells = titles
        .into_iter()
        .zip(values)
        .enumerate()
        .map(|(index, (title, value))| {
            let extra_space_order = [2, 1, 0, 3];
            let width = available / 4 + usize::from(extra_space_order[index] < available % 4);
            let mut rows = wrap(title, width);
            rows.extend(wrap(&value, width));
            (width, rows)
        })
        .collect::<Vec<_>>();
    columns(&cells, separator)
}

pub fn copyable_trace_id(error: &UiError) -> String {
    sanitize_single_line(&error.trace_id)
}

pub fn render_error(error: &UiError) -> Vec<String> {
    let mut lines = vec![format!(
        "{} · {} · {}",
        error.state.as_str(),
        error.reason,
        error.message_key
    )];
    if !error.message_args.is_empty() {
        let args = error
            .message_args
            .iter()
            .map(|arg| match arg {
                MessageArg::Text(text) => sanitize_single_line(text),
                MessageArg::Number(number) => number.to_string(),
                MessageArg::Boolean(boolean) => boolean.to_string(),
                MessageArg::Null(()) => "null".into(),
            })
            .collect::<Vec<_>>();
        lines.push(format!("Details · {}", args.join(" · ")));
    }
    if let Some(delay) = error.retry_after_ms {
        lines.push(format!("Retry after {delay} ms"));
    }
    if let Some(action) = &error.suggested_action {
        lines.push(format!(
            "Action · {} · {}",
            action.label_key, action.command
        ));
    }
    if let Some(url) = &error.doc_url {
        lines.push(format!("Docs · {url}"));
    }
    if !error.trace_id.is_empty() {
        lines.push(format!("Trace ID · {}", copyable_trace_id(error)));
    }
    lines
        .into_iter()
        .map(|line| sanitize_single_line(&line))
        .collect()
}

fn display_width(text: &str) -> usize {
    text.graphemes(true)
        .map(|grapheme| grapheme_width(grapheme).max(UnicodeWidthStr::width(grapheme)))
        .sum()
}

fn fit(lines: Vec<String>, width: usize) -> Vec<String> {
    lines
        .into_iter()
        .map(|line| {
            if display_width(&line) <= width {
                return line;
            }
            if width == 0 {
                return String::new();
            }
            let mut remaining = width - 1;
            let mut prefix = String::new();
            for grapheme in line.graphemes(true) {
                let size = display_width(grapheme);
                if size > remaining {
                    break;
                }
                prefix.push_str(grapheme);
                remaining -= size;
            }
            prefix.push('…');
            prefix
        })
        .collect()
}

fn columns(panes: &[(usize, Vec<String>)], separator: &str) -> Vec<String> {
    let height = panes
        .iter()
        .map(|(_, lines)| lines.len())
        .max()
        .unwrap_or(0);
    (0..height)
        .map(|row| {
            panes
                .iter()
                .map(|(width, lines)| {
                    let text = lines.get(row).map_or("", String::as_str);
                    format!(
                        "{text}{}",
                        " ".repeat(width.saturating_sub(display_width(text)))
                    )
                })
                .collect::<Vec<_>>()
                .join(separator)
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut columns = 0;
    for word in text.split_whitespace() {
        // Keep wire names intact at wider sizes. At narrower sizes wrap long
        // compound states at their uppercase boundaries before splitting letters.
        let words = if display_width(word) > width && word.is_ascii() {
            let mut start = 0;
            let mut parts = Vec::new();
            for (index, pair) in word.as_bytes().windows(2).enumerate() {
                if pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase() {
                    parts.push(&word[start..=index]);
                    start = index + 1;
                }
            }
            parts.push(&word[start..]);
            parts
        } else {
            vec![word]
        };
        for word in words {
            if columns > 0 && columns + 1 + display_width(word) > width {
                lines.push(std::mem::take(&mut line));
                columns = 0;
            }
            if columns > 0 {
                line.push(' ');
                columns += 1;
            }
            for grapheme in word.graphemes(true) {
                let size = display_width(grapheme);
                if columns > 0 && columns + size > width {
                    lines.push(std::mem::take(&mut line));
                    columns = 0;
                }
                if size <= width {
                    line.push_str(grapheme);
                    columns += size;
                }
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
