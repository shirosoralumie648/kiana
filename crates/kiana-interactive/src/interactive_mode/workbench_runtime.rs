//! Live WP15 v2 Work workbench runtime mounted inside `InteractiveMode`.
//!
//! Bridges the active `AgentSession` Work ledger and pending approvals into
//! [`WorkbenchStore`] / [`WorkbenchBoard`], mounts the inline 4-layer completion strip above
//! the editor when `workbench.enabled` is true and Works exist, and hosts the interactive
//! full-viewport Workbench overlay for `F2` / `F4–F10` / `Alt+1..9` and `/work board|inbox|...`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_config::keybindings::KeybindingsManager;
use kiana_session::agent_session::AgentSession;
use kiana_session::approval_broker::{ApprovalStatus, fold_approvals};
use kiana_session::subagent::WorkId;
use kiana_session::subagent::work::WorkTerminal;
use kiana_session::subagent::work_store::{
    WorkHeader as StoredHeader, WorkLifecycle as StoredLifecycle,
};
use kiana_session::work_d0::WorkUid;
use kiana_session::work_d0::ledger::{
    DurableWorkLedgerV3, RunTerminalOutcome, WorkLedgerV3, WorkLifecycleV3,
};
use kiana_session_core::session_manager::SessionEntry;
use kiana_session_core::work_protocol::SCHEMA_VERSION;
use kiana_session_core::work_protocol::foreground::{
    AcceptanceView, AttentionSummary, BudgetSummary, FocusCandidate, FocusResolution, FocusSlot,
    ForegroundSnapshot, GateOutcome, InboxCounts, RunState, RunTerminal, TerminalOutcome, Verdict,
    WorkForegroundView, WorkLifecycle,
};
use kiana_session_core::work_protocol::partitions::{InboxItem, InboxKind};
use kiana_session_core::work_protocol::sanitize::message_key;
use kiana_tui::keys::matches_key;
use kiana_tui::sanitizer::sanitize_single_line;
use kiana_tui::terminal_colors::Terminal;
use kiana_tui::text::truncate_to_width;
use kiana_tui::tui::{Component, OverlayAnchor, OverlayHandle, OverlayOptions, SizeValue};

use crate::workbench::core::inbox::{InboxPriority, InboxRow, InboxView};
use crate::workbench::core::layout::{ScreenAction, WorkbenchBoard, WorkbenchTab};
use crate::workbench::core::store::{SharedWorkbenchStore, WorkbenchStore};

use super::{InteractiveMode, InteractiveModeInner, SharedComponent};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum WorkbenchLens {
    #[default]
    Board,
    Inbox,
    Approvals,
    Receipts,
    Evidence,
    Budget,
    Decisions,
    Memory,
}

impl WorkbenchLens {
    fn tab(self) -> WorkbenchTab {
        match self {
            Self::Board => WorkbenchTab::Timeline,
            Self::Inbox => WorkbenchTab::Inbox,
            Self::Approvals
            | Self::Receipts
            | Self::Evidence
            | Self::Budget
            | Self::Decisions
            | Self::Memory => WorkbenchTab::Context,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Board => "Board",
            Self::Inbox => "Inbox",
            Self::Approvals => "Approvals",
            Self::Receipts => "Receipts",
            Self::Evidence => "Evidence",
            Self::Budget => "Budget",
            Self::Decisions => "Decisions",
            Self::Memory => "Memory",
        }
    }

    fn from_action_id(id: &str) -> Option<Self> {
        match id {
            "app.work.board" => Some(Self::Board),
            "app.work.inbox" => Some(Self::Inbox),
            "app.work.approvals" => Some(Self::Approvals),
            "app.work.receipts" => Some(Self::Receipts),
            "app.work.evidence" => Some(Self::Evidence),
            "app.work.budget" => Some(Self::Budget),
            "app.work.decisions" => Some(Self::Decisions),
            "app.work.memory" => Some(Self::Memory),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct WorkCandidateRef {
    pub(crate) work_id: Option<WorkId>,
    pub(crate) work_uid: String,
    pub(crate) label: String,
}

pub(crate) struct WorkbenchUiState {
    pub(crate) store: SharedWorkbenchStore,
    pub(crate) board: Rc<RefCell<WorkbenchBoard>>,
    pub(crate) inline_strip: Option<Rc<RefCell<InlineWorkStrip>>>,
    overlay_handle: Option<Box<dyn OverlayHandle>>,
    overlay_open: Rc<Cell<bool>>,
    candidates: Vec<WorkCandidateRef>,
    next_seq: u64,
    active_lens: WorkbenchLens,
    refresh_scheduled: bool,
}

impl Default for WorkbenchUiState {
    fn default() -> Self {
        let store = WorkbenchStore::default().shared();
        let board = Rc::new(RefCell::new(WorkbenchBoard::new(Rc::clone(&store))));
        Self {
            store,
            board,
            inline_strip: None,
            overlay_handle: None,
            overlay_open: Rc::new(Cell::new(false)),
            candidates: Vec::new(),
            next_seq: 1,
            active_lens: WorkbenchLens::Board,
            refresh_scheduled: false,
        }
    }
}

impl WorkbenchUiState {
    pub(crate) fn is_overlay_open(&self) -> bool {
        self.overlay_open.get() && self.overlay_handle.is_some()
    }

    pub(crate) fn inline_strip_component(&self) -> Option<SharedComponent> {
        self.inline_strip
            .as_ref()
            .map(|strip| Rc::clone(strip) as SharedComponent)
    }
}

pub(crate) struct InlineWorkStrip {
    board: Rc<RefCell<WorkbenchBoard>>,
    chinese: bool,
}

impl InlineWorkStrip {
    fn new(board: Rc<RefCell<WorkbenchBoard>>, chinese: bool) -> Self {
        Self { board, chinese }
    }
}

impl Component for InlineWorkStrip {
    fn render(&mut self, width: usize) -> Vec<String> {
        if width == 0 {
            return Vec::new();
        }
        self.board
            .borrow()
            .render_inline_localized(width, self.chinese)
    }

    fn handles_input(&self) -> bool {
        false
    }
}

struct WorkbenchOverlay {
    weak: Weak<RefCell<InteractiveModeInner>>,
    board: Rc<RefCell<WorkbenchBoard>>,
    terminal: Rc<RefCell<Box<dyn Terminal>>>,
    keybindings: std::sync::Arc<KeybindingsManager>,
}

impl Component for WorkbenchOverlay {
    fn render(&mut self, width: usize) -> Vec<String> {
        if width == 0 {
            return Vec::new();
        }
        let rows = self.terminal.borrow().rows().max(8);
        let board_rows = rows.saturating_sub(1).max(6);
        let mut lines = self.board.borrow().render_board(width, board_rows);
        let hint = "Esc/q close · Tab pane · Up/Down scroll · F4 Inbox · F5-F10 lenses · Alt+1-9 focus · r refresh";
        lines.push(truncate_to_width(hint, width, "…", false));
        lines
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn handle_input(&mut self, data: &str) {
        let action = self.board.borrow_mut().state.handle_key(data);
        match action {
            ScreenAction::LeaveAltScreen => {
                self.dispatch(|mode| mode.close_workbench());
                return;
            }
            ScreenAction::EnterAltScreen | ScreenAction::Redraw => {
                self.dispatch(|mode| mode.request_render());
                return;
            }
            ScreenAction::Unhandled => {}
        }

        if data == "q" || data == "Q" {
            self.dispatch(|mode| mode.close_workbench());
            return;
        }
        if data == "j" {
            self.board.borrow_mut().state.handle_key("\x1b[B");
            self.dispatch(|mode| mode.request_render());
            return;
        }
        if data == "k" {
            self.board.borrow_mut().state.handle_key("\x1b[A");
            self.dispatch(|mode| mode.request_render());
            return;
        }
        if data == "r" || data == "R" {
            self.dispatch_async(|mut mode| async move {
                mode.refresh_workbench_now().await;
            });
            return;
        }

        // Check configured `app.work.*` bindings (including F4–F10 and Alt+1..9).
        for binding in kiana_config::keybindings::work_keybinding_slash_equivalents() {
            if self.keybindings.matches(data, binding.id) {
                let id = binding.id;
                self.dispatch(move |mode| mode.handle_work_action(id));
                return;
            }
        }
        // Built-in default fallbacks when keys are remapped or forwarded directly.
        let fallback_lens = if matches_key(data, "f5") {
            Some(WorkbenchLens::Approvals)
        } else if matches_key(data, "f6") {
            Some(WorkbenchLens::Receipts)
        } else if matches_key(data, "f7") {
            Some(WorkbenchLens::Evidence)
        } else if matches_key(data, "f8") {
            Some(WorkbenchLens::Budget)
        } else if matches_key(data, "f9") {
            Some(WorkbenchLens::Decisions)
        } else if matches_key(data, "f10") {
            Some(WorkbenchLens::Memory)
        } else {
            None
        };
        if let Some(lens) = fallback_lens {
            self.dispatch_async(move |mut mode| async move {
                mode.open_workbench(lens).await;
            });
            return;
        }
        for idx in 1..=9usize {
            let key = format!("alt+{idx}");
            if matches_key(data, &key) {
                self.dispatch_async(move |mut mode| async move {
                    mode.focus_work_candidate(idx - 1).await;
                });
                return;
            }
        }
    }
}

impl WorkbenchOverlay {
    fn dispatch(&self, f: impl FnOnce(&mut InteractiveMode) + 'static) {
        let weak = self.weak.clone();
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                let mut mode = InteractiveMode { inner };
                f(&mut mode);
            }
        });
    }

    fn dispatch_async<Fut>(&self, f: impl FnOnce(InteractiveMode) -> Fut + 'static)
    where
        Fut: std::future::Future<Output = ()> + 'static,
    {
        let weak = self.weak.clone();
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                f(InteractiveMode { inner }).await;
            }
        });
    }
}

impl InteractiveMode {
    /// Schedules an asynchronous refresh of the live workbench projection without holding
    /// any `RefCell` borrow across `.await`.
    pub(crate) fn schedule_workbench_refresh(&self) {
        {
            let mut inner = self.inner.borrow_mut();
            if inner.workbench_ui.refresh_scheduled {
                return;
            }
            inner.workbench_ui.refresh_scheduled = true;
        }
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            inner.borrow_mut().workbench_ui.refresh_scheduled = false;
            InteractiveMode { inner }.refresh_workbench_now().await;
        });
    }

    /// Dispatches any `app.work.*` keybinding (`F2`, `F4–F10`, `Alt+1..9`).
    pub(crate) fn handle_work_action(&mut self, action_id: &'static str) {
        if let Some(index) = action_id
            .strip_prefix("app.work.focus.")
            .and_then(|digit| digit.parse::<usize>().ok())
            .and_then(|one_based| one_based.checked_sub(1))
        {
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                if let Some(inner) = weak.upgrade() {
                    InteractiveMode { inner }.focus_work_candidate(index).await;
                }
            });
            return;
        }
        let Some(lens) = WorkbenchLens::from_action_id(action_id) else {
            return;
        };
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                InteractiveMode { inner }.open_workbench(lens).await;
            }
        });
    }

    /// Intercepts `/work` subcommands that target the interactive Workbench overlay.
    ///
    /// Returns `true` when handled asynchronously by the workbench runtime; otherwise returns
    /// `false` so existing `/work` text/mutation commands continue running via `handle_text_command`.
    pub(crate) fn try_dispatch_workbench_slash(&mut self, text: &str) -> bool {
        let mut parts = text.split_whitespace();
        if parts.next() != Some("/work") {
            return false;
        }
        let Some(sub) = parts.next() else {
            return false;
        };
        if parts.next().is_some() {
            return false;
        }
        let workbench_enabled = self.settings_manager().get_workbench_settings().enabled;
        let lens = match sub {
            "board" => Some(WorkbenchLens::Board),
            "inbox" => Some(WorkbenchLens::Inbox),
            "receipts" => Some(WorkbenchLens::Receipts),
            "evidence" => Some(WorkbenchLens::Evidence),
            "budget" => Some(WorkbenchLens::Budget),
            "decisions" => Some(WorkbenchLens::Decisions),
            "memory" => Some(WorkbenchLens::Memory),
            "approvals" if workbench_enabled => Some(WorkbenchLens::Approvals),
            _ => None,
        };
        let Some(lens) = lens else {
            return false;
        };
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                InteractiveMode { inner }.open_workbench(lens).await;
            }
        });
        true
    }

    /// Opens or focuses the full-viewport Workbench overlay on the requested tab/lens.
    pub(crate) async fn open_workbench(&mut self, lens: WorkbenchLens) {
        self.inner.borrow_mut().workbench_ui.active_lens = lens;
        self.refresh_workbench_now().await;
        let tab = lens.tab();
        let already_open = {
            let inner = self.inner.borrow();
            let open = inner.workbench_ui.is_overlay_open();
            inner.workbench_ui.board.borrow_mut().state.open(tab);
            open
        };
        if already_open {
            self.request_render();
            return;
        }

        let overlay = {
            let inner = self.inner.borrow();
            WorkbenchOverlay {
                weak: self.downgrade(),
                board: Rc::clone(&inner.workbench_ui.board),
                terminal: inner.ui.terminal(),
                keybindings: std::sync::Arc::clone(&inner.keybindings),
            }
        };
        let options = OverlayOptions {
            width: Some(SizeValue::Percent(100.0)),
            max_height: Some(SizeValue::Percent(100.0)),
            anchor: Some(OverlayAnchor::TopLeft),
            non_capturing: Some(false),
            ..Default::default()
        };
        let handle = self
            .inner
            .borrow_mut()
            .ui
            .show_overlay(Box::new(overlay), options);
        {
            let mut inner = self.inner.borrow_mut();
            inner.workbench_ui.overlay_open.set(true);
            inner.workbench_ui.overlay_handle = Some(handle);
        }
        self.request_render();
    }

    /// Closes the Workbench overlay (if open) and restores focus to the prior component.
    pub(crate) fn close_workbench(&mut self) {
        let handle = {
            let mut inner = self.inner.borrow_mut();
            inner.workbench_ui.board.borrow_mut().state.close();
            inner.workbench_ui.overlay_open.set(false);
            inner.workbench_ui.overlay_handle.take()
        };
        if let Some(mut handle) = handle {
            handle.hide();
            self.request_render();
        }
    }

    /// Switches active Work focus to the `index`-th candidate (`Alt+1..Alt+9`).
    pub(crate) async fn focus_work_candidate(&mut self, index: usize) {
        let settings = self.settings_manager().get_workbench_settings();
        if settings.readonly {
            self.show_warning("Workbench is read-only; focus change blocked.");
            return;
        }
        self.refresh_workbench_now().await;
        let candidate = self
            .inner
            .borrow()
            .workbench_ui
            .candidates
            .get(index)
            .cloned();
        let Some(candidate) = candidate else {
            self.show_warning(&format!("No Work candidate at Alt+{}", index + 1));
            return;
        };
        let Some(work_id) = candidate.work_id else {
            self.show_warning(&format!(
                "Work {} cannot be focused without a local numeric WorkId.",
                candidate.work_uid
            ));
            return;
        };
        self.session().set_active_work(Some(work_id));
        self.refresh_workbench_now().await;
        self.show_status(&format!("Focused Work {}", candidate.label));
    }

    /// Projects live `AgentSession` Work state into [`WorkbenchStore`] and refreshes
    /// the inline 4-layer completion strip above the editor.
    pub(crate) async fn refresh_workbench_now(&mut self) {
        let settings = self.settings_manager().get_workbench_settings();
        let session = self.session();
        let (watermark_seq, lens) = {
            let mut inner = self.inner.borrow_mut();
            let seq = inner.workbench_ui.next_seq;
            inner.workbench_ui.next_seq = seq.saturating_add(1);
            (seq, inner.workbench_ui.active_lens)
        };

        let projected = project_live_session(&session, watermark_seq, lens).await;
        let chinese = self
            .inner
            .borrow()
            .render_core_host
            .translator()
            .locale()
            .starts_with("zh");

        let has_works = !projected.snapshot.work_views.is_empty();
        let show_inline = settings.enabled && has_works;

        let remount = {
            let mut inner = self.inner.borrow_mut();
            let state = &mut inner.workbench_ui;
            {
                let mut store = state.store.borrow_mut();
                store.set_read_only(settings.readonly);
                if store.install_snapshot(projected.snapshot).is_ok() {
                    store.set_inbox(projected.inbox);
                    for (uid, entries) in projected.timelines {
                        store.set_timeline(uid, entries);
                    }
                }
            }
            {
                let mut board = state.board.borrow_mut();
                board.content.drawer = projected.drawer;
                board.content.filtered_empty = false;
            }
            state.candidates = projected.candidates;
            match (show_inline, &state.inline_strip) {
                (true, Some(strip)) => {
                    strip.borrow_mut().chinese = chinese;
                    false
                }
                (true, None) => {
                    state.inline_strip = Some(Rc::new(RefCell::new(InlineWorkStrip::new(
                        Rc::clone(&state.board),
                        chinese,
                    ))));
                    true
                }
                (false, Some(_)) => {
                    state.inline_strip = None;
                    true
                }
                (false, None) => false,
            }
        };

        if remount {
            self.render_widgets();
        } else if show_inline || self.inner.borrow().workbench_ui.is_overlay_open() {
            self.request_render();
        }
    }

    #[doc(hidden)]
    pub async fn test_open_workbench_board(&mut self) {
        self.open_workbench(WorkbenchLens::Board).await;
    }

    #[doc(hidden)]
    pub async fn test_refresh_workbench(&mut self) {
        self.refresh_workbench_now().await;
    }

    #[doc(hidden)]
    pub fn test_workbench_is_open(&self) -> bool {
        self.inner.borrow().workbench_ui.is_overlay_open()
    }

    #[doc(hidden)]
    pub fn test_workbench_inline_lines(&self, width: usize) -> Vec<String> {
        let strip = self.inner.borrow().workbench_ui.inline_strip.clone();
        strip
            .map(|strip| strip.borrow_mut().render(width))
            .unwrap_or_default()
    }

    #[doc(hidden)]
    pub fn test_workbench_board_lines(&self, width: usize, height: usize) -> Vec<String> {
        self.inner
            .borrow()
            .workbench_ui
            .board
            .borrow()
            .render_board(width, height)
    }

    #[doc(hidden)]
    pub fn test_close_workbench(&mut self) {
        self.close_workbench();
    }

    #[doc(hidden)]
    pub fn test_trigger_work_action(&mut self, action: &'static str) {
        self.handle_work_action(action);
    }
}

struct ProjectedWorkbench {
    snapshot: ForegroundSnapshot,
    inbox: InboxView,
    candidates: Vec<WorkCandidateRef>,
    timelines: HashMap<String, Vec<String>>,
    drawer: Vec<String>,
}

async fn project_live_session(
    session: &AgentSession,
    watermark_seq: u64,
    lens: WorkbenchLens,
) -> ProjectedWorkbench {
    let session_id = session.session_id();
    let entries = session.session_manager().get_branch(None);
    let now_ms = now_ms();
    let approvals = fold_approvals(&entries, now_ms);
    let pending_approvals: Vec<_> = approvals
        .iter()
        .filter(|view| view.status == ApprovalStatus::Pending)
        .collect();

    let mut inbox_rows = Vec::with_capacity(pending_approvals.len());
    let mut pending_by_work: HashMap<String, u32> = HashMap::new();
    for view in &pending_approvals {
        let work_uid = view.record.work_uid.clone().unwrap_or_default();
        if !work_uid.is_empty() {
            *pending_by_work.entry(work_uid.clone()).or_insert(0) += 1;
        }
        let id = view.record.approval_id.clone();
        inbox_rows.push(InboxRow {
            item: InboxItem {
                id: id.clone(),
                work_uid,
                kind: InboxKind::Approval.into(),
                dedup_key: id.clone(),
                message_key: message_key("ApprovalState", "Pending").into(),
                message_args: vec![],
                read: false,
                acknowledged: false,
                detail_id: id.clone(),
            },
            priority: InboxPriority::Security,
            reason_code: format!("{} · {}", sanitize_single_line(&view.record.tool), id),
            source_event_id: id,
        });
    }
    let pending_count = u32::try_from(pending_approvals.len()).unwrap_or(u32::MAX);
    let inbox = InboxView::from_rows(inbox_rows);

    let Some(store) = session.durable_work_store() else {
        return ProjectedWorkbench {
            snapshot: ForegroundSnapshot {
                schema_version: SCHEMA_VERSION,
                session_id,
                watermark_seq,
                focus: FocusResolution::None,
                candidates: Vec::new(),
                inbox_counts: InboxCounts {
                    approval: pending_count,
                    unread: pending_count,
                    ..Default::default()
                },
                work_views: Vec::new(),
                incomplete: false,
            },
            inbox,
            candidates: Vec::new(),
            timelines: HashMap::new(),
            drawer: vec![
                format!("Lens · {}", lens.title()),
                "Continuity / Work ledger is not enabled for this session.".into(),
                "Enable {\"continuity\":{\"enabled\":true}} in settings.json or set KIANA_CONTINUITY=1."
                    .into(),
            ],
        };
    };

    let ledger = DurableWorkLedgerV3::new(store.root(), &session_id);
    let mut v3_works = ledger
        .snapshot()
        .await
        .ok()
        .flatten()
        .map(|snap| snap.works)
        .unwrap_or_default();
    let legacy_works = store
        .list_work_headers(&session_id)
        .await
        .unwrap_or_default();
    let active_work_id = session.active_work();

    let mut work_views = Vec::new();
    let mut candidates = Vec::new();
    let mut candidate_refs = Vec::new();
    let mut timelines = HashMap::new();
    let mut active_uid: Option<String> = None;

    for header in &legacy_works {
        let v3 = v3_works.remove(&WorkUid(header.work_uid.clone()));
        let pending = pending_by_work.get(&header.work_uid).copied().unwrap_or(0);
        if active_work_id == Some(header.work_id) {
            active_uid = Some(header.work_uid.clone());
        }
        let view = project_work_view(Some(header), v3.as_ref(), &entries, pending);
        let reference =
            sanitize_single_line(&format!("#{} {}", header.work_id.0, header.objective));
        candidates.push(FocusCandidate {
            work_uid: header.work_uid.clone(),
            reference: reference.clone(),
        });
        candidate_refs.push(WorkCandidateRef {
            work_id: Some(header.work_id),
            work_uid: header.work_uid.clone(),
            label: reference,
        });
        let run_lines = build_work_timeline(header);
        timelines.insert(header.work_uid.clone(), run_lines);
        work_views.push(view);
    }

    for (uid, v3) in v3_works {
        let pending = pending_by_work.get(&uid.0).copied().unwrap_or(0);
        let view = project_work_view(None, Some(&v3), &entries, pending);
        let reference = sanitize_single_line(&uid.0);
        candidates.push(FocusCandidate {
            work_uid: uid.0.clone(),
            reference: reference.clone(),
        });
        candidate_refs.push(WorkCandidateRef {
            work_id: None,
            work_uid: uid.0.clone(),
            label: reference,
        });
        work_views.push(view);
    }

    let focus = if let Some(work_uid) = active_uid {
        FocusResolution::Applied(FocusSlot {
            work_uid,
            focus_epoch: 1,
            owner_client_id: "tui-local".into(),
            lease_expires_at_ms: now_ms.saturating_add(60_000),
        })
    } else if !work_views.is_empty() {
        FocusResolution::Required
    } else {
        FocusResolution::None
    };

    let focused_header = active_work_id
        .and_then(|id| legacy_works.iter().find(|h| h.work_id == id))
        .or_else(|| legacy_works.first());
    let drawer = build_lens_drawer(lens, focused_header, &approvals, &entries);

    ProjectedWorkbench {
        snapshot: ForegroundSnapshot {
            schema_version: SCHEMA_VERSION,
            session_id,
            watermark_seq,
            focus,
            candidates,
            inbox_counts: InboxCounts {
                approval: pending_count,
                unread: pending_count,
                ..Default::default()
            },
            work_views,
            incomplete: false,
        },
        inbox,
        candidates: candidate_refs,
        timelines,
        drawer,
    }
}

fn project_work_view(
    legacy: Option<&StoredHeader>,
    v3: Option<&WorkLedgerV3>,
    entries: &[SessionEntry],
    pending_approvals: u32,
) -> WorkForegroundView {
    let work_uid = legacy
        .map(|h| h.work_uid.clone())
        .or_else(|| v3.map(|w| w.work_uid.0.clone()))
        .unwrap_or_default();
    let lifecycle = project_lifecycle(legacy, v3);
    let terminal = project_terminal(legacy, v3);
    let state = match (lifecycle, terminal) {
        (WorkLifecycle::AwaitingApproval, _) => RunState::AwaitingApproval,
        (WorkLifecycle::Running, _) => RunState::Running,
        (_, Some(_)) => RunState::Terminal,
        _ => RunState::Pending,
    };
    let acceptance = project_acceptance(&work_uid, lifecycle, entries);
    let used_micro_usd = legacy.map_or(0, |header| {
        header
            .runs
            .values()
            .filter_map(|run| run.terminal_result())
            .fold(0u64, |acc, res| {
                acc.saturating_add((res.usage.cost * 1_000_000.0).round() as u64)
            })
    });
    let revision = v3
        .map(|w| w.revision.0)
        .unwrap_or_else(|| legacy.map_or(0, |h| h.revision));

    WorkForegroundView {
        work_uid,
        header_revision: revision,
        lifecycle: lifecycle.into(),
        run_terminal: RunTerminal {
            state: state.into(),
            terminal: terminal
                .filter(|_| state == RunState::Terminal)
                .map(Into::into),
        },
        last_receipt_status: None,
        acceptance,
        budget_summary: BudgetSummary {
            used_micro_usd,
            limit_micro_usd: None,
        },
        attention_summary: AttentionSummary {
            blocking: pending_approvals,
            open: pending_approvals,
        },
        timeline_cursor: v3
            .map(|w| w.journal_cursor.0.to_string())
            .unwrap_or_else(|| {
                legacy.map_or_else(String::new, |h| format!("runs:{}", h.runs.len()))
            }),
        as_of_seq: 0,
        incomplete: false,
        routing: None,
        local_repair: None,
        deadlock_detected: None,
        failure_event: None,
    }
}

fn project_lifecycle(legacy: Option<&StoredHeader>, v3: Option<&WorkLedgerV3>) -> WorkLifecycle {
    if let Some(current) = v3 {
        return match current.lifecycle {
            WorkLifecycleV3::Open => WorkLifecycle::Open,
            WorkLifecycleV3::Running => WorkLifecycle::Running,
            WorkLifecycleV3::AwaitingApproval => WorkLifecycle::AwaitingApproval,
            WorkLifecycleV3::Submitted => WorkLifecycle::Submitted,
            WorkLifecycleV3::Accepted => WorkLifecycle::Accepted,
            WorkLifecycleV3::UserAcceptedUnverified => WorkLifecycle::UserAcceptedUnverified,
            WorkLifecycleV3::NeedsManualReconciliation => WorkLifecycle::NeedsManualReconciliation,
            WorkLifecycleV3::Rejected => WorkLifecycle::Rejected,
            WorkLifecycleV3::Closed => WorkLifecycle::Closed,
            WorkLifecycleV3::Archived => WorkLifecycle::Archived,
        };
    }
    match legacy.map(|h| h.state) {
        None | Some(StoredLifecycle::Open) => WorkLifecycle::Open,
        Some(StoredLifecycle::Running) => WorkLifecycle::Running,
        Some(StoredLifecycle::AwaitingApproval) => WorkLifecycle::AwaitingApproval,
        Some(StoredLifecycle::Submitted) => WorkLifecycle::Submitted,
        Some(StoredLifecycle::Accepted) => WorkLifecycle::Accepted,
        Some(StoredLifecycle::UserAcceptedUnverified) => WorkLifecycle::UserAcceptedUnverified,
        Some(StoredLifecycle::NeedsManualReconciliation) => {
            WorkLifecycle::NeedsManualReconciliation
        }
        Some(StoredLifecycle::Rejected) => WorkLifecycle::Rejected,
        Some(StoredLifecycle::Closed) => WorkLifecycle::Closed,
        Some(StoredLifecycle::Archived) => WorkLifecycle::Archived,
    }
}

fn project_terminal(
    legacy: Option<&StoredHeader>,
    v3: Option<&WorkLedgerV3>,
) -> Option<TerminalOutcome> {
    if let Some(current) = v3 {
        return current
            .run_terminal
            .as_ref()
            .map(|proj| match proj.outcome {
                RunTerminalOutcome::Success => TerminalOutcome::Success,
                RunTerminalOutcome::Failed => TerminalOutcome::Failed,
                RunTerminalOutcome::Cancelled => TerminalOutcome::Cancelled,
                RunTerminalOutcome::TimedOut => TerminalOutcome::TimedOut,
                RunTerminalOutcome::Suspended | RunTerminalOutcome::Skipped => {
                    TerminalOutcome::Interrupted
                }
            });
    }
    legacy
        .and_then(StoredHeader::tip_run)
        .and_then(|run| run.terminal_result())
        .map(|result| match result.terminal {
            WorkTerminal::Success { .. } => TerminalOutcome::Success,
            WorkTerminal::Failed { .. } => TerminalOutcome::Failed,
            WorkTerminal::Cancelled { .. } => TerminalOutcome::Cancelled,
            WorkTerminal::TimedOut { .. } => TerminalOutcome::TimedOut,
            _ => TerminalOutcome::Interrupted,
        })
}

fn project_acceptance(
    work_uid: &str,
    lifecycle: WorkLifecycle,
    entries: &[SessionEntry],
) -> AcceptanceView {
    let mut view = AcceptanceView {
        verdict: None,
        gate_outcome: None,
        spec_test_conflict: None,
    };
    match lifecycle {
        WorkLifecycle::NeedsManualReconciliation => {
            view.verdict = Some(Verdict::Unverified.into());
            view.gate_outcome = Some(GateOutcome::NeedsManualReconciliation.into());
            return view;
        }
        WorkLifecycle::UserAcceptedUnverified => {
            view.verdict = Some(Verdict::UserAcceptedUnverified.into());
            view.gate_outcome = Some(GateOutcome::StaySubmitted.into());
            return view;
        }
        _ => {}
    }
    let historical = entries.iter().rev().find_map(|entry| {
        let SessionEntry::Custom(custom) = entry else {
            return None;
        };
        (custom.custom_type == "kiana.work.verification")
            .then_some(custom.data.as_ref()?)
            .filter(|data| data["workUid"] == work_uid)
    });
    if let Some(data) = historical {
        let pair = match (data["verdict"].as_str(), lifecycle) {
            (Some("accepted"), WorkLifecycle::Accepted) => {
                Some((Verdict::Passed, GateOutcome::Accept))
            }
            (Some("rejected"), WorkLifecycle::Rejected) => {
                Some((Verdict::Failed, GateOutcome::Reject))
            }
            (
                Some("unverified"),
                WorkLifecycle::Submitted
                | WorkLifecycle::UserAcceptedUnverified
                | WorkLifecycle::Running
                | WorkLifecycle::AwaitingApproval,
            ) => Some((Verdict::Unverified, GateOutcome::StaySubmitted)),
            _ => None,
        };
        if let Some((verdict, outcome)) = pair {
            view.verdict = Some(verdict.into());
            view.gate_outcome = Some(outcome.into());
        }
    }
    view
}

fn build_work_timeline(header: &StoredHeader) -> Vec<String> {
    let mut lines = vec![sanitize_single_line(&format!(
        "Objective · {}",
        header.objective
    ))];
    if !header.acceptance_criteria.is_empty() {
        lines.push(format!(
            "Criteria · {} item(s)",
            header.acceptance_criteria.len()
        ));
    }
    if header.runs.is_empty() {
        lines.push("No runs recorded yet".into());
    } else {
        for (run_id, run) in &header.runs {
            let status = run
                .terminal_result()
                .map(|res| format!("{:?}", res.terminal))
                .unwrap_or_else(|| "running".into());
            lines.push(sanitize_single_line(&format!(
                "Run #{} ({}) · {}",
                run.run_seq, run_id, status
            )));
        }
    }
    lines
}

fn build_lens_drawer(
    lens: WorkbenchLens,
    header: Option<&StoredHeader>,
    approvals: &[kiana_session::approval_broker::ApprovalView],
    entries: &[SessionEntry],
) -> Vec<String> {
    let mut lines = vec![format!("Lens · {}", lens.title())];
    match lens {
        WorkbenchLens::Approvals => {
            if approvals.is_empty() {
                lines.push("No approval records in this session.".into());
            } else {
                for item in approvals {
                    lines.push(sanitize_single_line(&format!(
                        "{:?} · {} · {}",
                        item.status, item.record.tool, item.record.approval_id
                    )));
                }
            }
        }
        WorkbenchLens::Budget => {
            if let Some(header) = header {
                let total_usd: f64 = header
                    .runs
                    .values()
                    .filter_map(|run| run.terminal_result())
                    .map(|res| res.usage.cost)
                    .sum();
                let total_tokens: u64 = header
                    .runs
                    .values()
                    .filter_map(|run| run.terminal_result())
                    .map(|res| res.usage.total_tokens)
                    .sum();
                lines.push(format!("Work #{} · ${total_usd:.4}", header.work_id.0));
                lines.push(format!("Tokens · {total_tokens}"));
                lines.push(format!("Runs · {}", header.runs.len()));
            } else {
                lines.push("No focused Work for budget summary.".into());
            }
        }
        WorkbenchLens::Evidence => {
            if let Some(header) = header {
                let mut count = 0usize;
                for (run_id, run) in &header.runs {
                    if let Some(res) = run.terminal_result() {
                        for item in &res.evidence {
                            count += 1;
                            lines.push(sanitize_single_line(&format!(
                                "{run_id}#{} · {} · {}",
                                item.seq,
                                item.tool,
                                &item.output_sha256[..item.output_sha256.len().min(12)]
                            )));
                        }
                    }
                }
                if count == 0 {
                    lines.push("No tool evidence recorded for this Work.".into());
                }
            } else {
                lines.push("Select a Work to inspect evidence.".into());
            }
        }
        WorkbenchLens::Receipts => {
            if let Some(header) = header {
                if header.runs.is_empty() {
                    lines.push("No run receipts recorded yet.".into());
                } else {
                    for (run_id, run) in &header.runs {
                        let summary = run
                            .terminal_result()
                            .map(|res| format!("{} evidence", res.evidence.len()))
                            .unwrap_or_else(|| "in progress".into());
                        lines.push(sanitize_single_line(&format!(
                            "Run #{} ({run_id}) · {summary}",
                            run.run_seq
                        )));
                    }
                }
            } else {
                lines.push("Select a Work to inspect receipts.".into());
            }
        }
        WorkbenchLens::Decisions => {
            let verifications: Vec<_> = entries
                .iter()
                .rev()
                .filter_map(|entry| {
                    let SessionEntry::Custom(custom) = entry else {
                        return None;
                    };
                    (custom.custom_type == "kiana.work.verification").then_some(custom)
                })
                .take(10)
                .collect();
            if verifications.is_empty() {
                lines.push("No verification or decision records yet.".into());
            } else {
                for item in verifications {
                    let verdict = item
                        .data
                        .as_ref()
                        .and_then(|d| d["verdict"].as_str())
                        .unwrap_or("unknown");
                    let uid = item
                        .data
                        .as_ref()
                        .and_then(|d| d["workUid"].as_str())
                        .unwrap_or("-");
                    lines.push(sanitize_single_line(&format!(
                        "{} · {} · {}",
                        item.timestamp, uid, verdict
                    )));
                }
            }
        }
        WorkbenchLens::Memory => {
            lines.push("Memory candidates are managed via /work memory & /memory.".into());
            if let Some(header) = header {
                lines.push(sanitize_single_line(&format!(
                    "Focused Work · #{} {}",
                    header.work_id.0, header.objective
                )));
            }
        }
        WorkbenchLens::Board | WorkbenchLens::Inbox => {
            if let Some(header) = header {
                lines.push(sanitize_single_line(&format!(
                    "Work #{} · {:?}",
                    header.work_id.0, header.state
                )));
                lines.push(sanitize_single_line(&format!(
                    "Objective · {}",
                    header.objective
                )));
                for criterion in &header.acceptance_criteria {
                    lines.push(sanitize_single_line(&format!("Accept · {criterion}")));
                }
            } else {
                lines.push("Use /work create <objective> to start a tracked Work.".into());
            }
        }
    }
    lines
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
