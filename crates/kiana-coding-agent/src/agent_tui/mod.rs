//! Kiana Agent's local terminal. It uses the existing session and sends
//! prompts, steering and one-shot decisions through the same in-process RPC.
mod account;
mod attachments;
mod authorization;
mod bash;
mod commands;
mod context_review;
mod controls;
pub(crate) use controls::Controls;
mod compact;
mod composer;
mod dialog;
pub(crate) use dialog::project;
mod diff;
mod feed;
mod follower;
pub(crate) use feed::desk;
pub(crate) mod answer_brief;
pub(crate) mod extension_keys;
pub(crate) use extension_keys::ExtensionKeys;
mod files;
mod init;
mod input;
mod inspector;
mod interruption;
mod local_actions;
mod local_config;
mod local_reports;
mod memory_review;
mod model_list;
mod notify;
mod panels;
mod paths;
mod picker;
mod plan;
mod pointer;
mod preferences;
mod progress;
mod recall_preview;
mod render;
mod resources;
mod rewind;
mod routes;
mod selection;
mod sessions;
mod settings;
mod turn;
mod upstream;

use crate::terminal_ui::composer::{Action as ComposeAction, Queue};
use crate::terminal_ui::events::{Events, content};
use crate::terminal_ui::mouse::{self, Hits, Input};
use crate::terminal_ui::{
    Editor, Screen,
    locale::Locale,
    menu::{self, Choice},
    rpc::{Launch, Rpc},
    style::Theme,
};
use crate::terminal_ui::{matches_key, model_catalog};
use dialog::Dialog;
use feed::Feed;
use input::PendingKey;
use kiana_session::{AgentSession, panel_commands, readonly_commands};
use panels::Panel;
use pointer::Target;
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    io,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Actions,
    Models,
    Permissions,
    Effort,
    Skills,
    Resources,
    History,
    Files,
    Sessions,
    Fork,
    Panel(Panel),
}

pub(crate) enum Exit {
    Quit,
    Desk,
}

struct Ui {
    nav: crate::terminal_ui::shell::Navigation,
    locale: Locale,
    ultra: crate::terminal_ui::ultra::Panel,
    ultra_mode: bool,
    notifier: notify::Notifier,
    retry: turn::Retry,
    ultra_keys: Vec<String>,
    extension_keys: ExtensionKeys,
    upstream: Option<upstream::Wizard>,
    hits: Hits<Target>,
    session: AgentSession,
    sessions: sessions::Sessions,
    follower: follower::Follower,
    cwd: String,
    work: bool,
    local_project: bool,
    init: Option<init::Draft>,
    diff: Option<diff::View>,
    theme: Theme,
    help: Option<crate::terminal_ui::help::Help>,
    fast: Option<local_actions::FastSelection>,
    events: Events,
    steering: HashSet<String>,
    /// 本轮因用户直接拒绝（没写理由）而停下，等 `turn/completed` 时暂停队列并提示。
    stopped_by_reject: bool,
    feed: Feed,
    bash: bash::State,
    // Computing a projection can traverse the entire session branch.
    context_percent: std::cell::OnceCell<Option<(String, bool)>>,
    dialogs: VecDeque<Dialog>,
    last_typed: Option<Instant>,
    draft: Editor,
    wrap: Option<usize>,
    queue: Queue,
    stash: Option<Editor>,
    account: account::Account,
    compaction: Option<compact::Pending>,
    context_review: Option<context_review::Review>,
    interruption: Option<interruption::Pending>,
    restart_draft: bool,
    restore: rewind::Restore,
    picker: Option<Picker>,
    picker_rows: Vec<Choice>,
    review: memory_review::Review,
    selection: settings::Selection,
    catalog: model_catalog::Refresh,
    resources: Vec<Choice>,
    manager: resources::Manager,
    files: files::FileMenu,
    references: Vec<files::Reference>,
    paths: paths::Paths,
    plan_editor: Option<plan::Edit>,
    approval: Option<plan::Approval>,
    approvals: crate::terminal_ui::approvals::Approvals,
    query: Editor,
    selected: usize,
    images: Vec<Value>,
    image_prompt: Option<attachments::ImagePrompt>,
    keep_text_path: Option<String>,
    history: Vec<String>,
    recalled: Option<(usize, Editor)>,
    scroll: usize,
    page: usize,
    notice: String,
    started: Instant,
    progress: progress::Progress,
    can_return_to_desk: bool,
    pending_key: Option<PendingKey>,
    exit: Option<Exit>,
}

impl Ui {
    fn folder(&self) -> String {
        std::path::Path::new(&self.cwd)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.cwd)
            .to_owned()
    }
    fn brand(&self) -> String {
        let desk = self.work || (!self.local_project && self.session.on_pm_home());
        self.theme.brand(if desk { "Work" } else { "Agent" })
    }

    fn new(session: AgentSession, opts: Launch, can_return_to_desk: bool) -> Self {
        let feed = Feed::load(&session, opts.work);
        let bash = bash::State::new(feed.bash_commands());
        let theme = session
            .settings_manager()
            .get_theme()
            .map_or_else(Theme::detect, |name| Theme::from_setting(Some(&name)));
        let mut events = Events::default();
        events.set_cwd(&opts.cwd);
        let extension_keys = ExtensionKeys::load(&session);
        let extension_notice = extension_keys.notice().to_owned();
        Self {
            hits: Hits::new(0, 0),
            nav: Default::default(),
            locale: Locale::default(),
            ultra: Default::default(),
            ultra_mode: false,
            notifier: Default::default(),
            retry: Default::default(),
            ultra_keys: Self::ultra_keys(&session),
            extension_keys,
            approvals: crate::terminal_ui::approvals::Approvals::new(&session, opts.local_project),
            session,
            sessions: Default::default(),
            follower: Default::default(),
            cwd: opts.cwd,
            work: opts.work,
            local_project: opts.local_project,
            init: None,
            manager: Default::default(),
            upstream: None,
            diff: None,
            theme,
            help: None,
            fast: None,
            events,
            steering: HashSet::new(),
            stopped_by_reject: false,
            history: feed.history(),
            context_percent: Default::default(),
            feed,
            bash,
            dialogs: VecDeque::new(),
            last_typed: None,
            draft: Editor::new(opts.messages.join("\n")),
            wrap: None,
            queue: Queue::default(),
            stash: None,
            account: Default::default(),
            compaction: None,
            context_review: None,
            interruption: None,
            restart_draft: false,
            restore: Default::default(),
            picker: None,
            picker_rows: Vec::new(),
            review: Default::default(),
            selection: Default::default(),
            catalog: Default::default(),
            resources: Vec::new(),
            files: files::FileMenu::default(),
            references: Vec::new(),
            paths: paths::Paths::default(),
            plan_editor: None,
            approval: None,
            query: Editor::default(),
            selected: 0,
            image_prompt: None,
            keep_text_path: None,
            images: opts.images.into_iter().map(|i| json!(i)).collect(),
            recalled: None,
            scroll: 0,
            page: 12,
            notice: if can_return_to_desk {
                "已恢复个人事务   /work home 返回团队工作台".into()
            } else {
                extension_notice
            },
            started: Instant::now(),
            progress: Default::default(),
            can_return_to_desk,
            pending_key: None,
            exit: None,
        }
    }

    async fn start(
        session: AgentSession,
        rpc: &mut Rpc,
        opts: Launch,
        can_return_to_desk: bool,
    ) -> io::Result<Self> {
        // Wait until the session RPC has installed extension UI and event handlers.
        let mut updates = Vec::new();
        let resources = rpc
            .call_observing(json!({"type":"get_commands"}), |event| updates.push(event))
            .await?;
        let mut ui = Ui::new(session, opts, can_return_to_desk);
        ui.resources = commands::resources(&resources);
        ui.show_interruption();
        for update in updates {
            ui.feed.extension_update(&update);
        }
        if !ui.work
            && ui.draft.text.is_empty()
            && ui.feed.empty()
            && readonly_commands::selected_model_id(&ui.session).is_none()
            && model_catalog::available(&ui.session).is_empty()
            && !kiana_core::config::is_offline_mode_enabled()
            && !ui.session.settings_manager().load_policy().read_only
            && !ui
                .session
                .settings_manager()
                .load_policy()
                .skip_user_project_local
            && let Err(reason) = ui.add_upstream()
        {
            ui.notice = reason;
        }
        if ui.notice.is_empty() && !ui.extension_keys.notice().is_empty() {
            ui.notice = ui.extension_keys.notice().to_owned();
        }
        Ok(ui)
    }

    fn overlay_open(&self) -> bool {
        self.approvals.active()
            || self.help.is_some()
            || self.image_prompt.is_some()
            || !self.dialogs.is_empty()
            || self.picker.is_some()
            || self.plan_editor.is_some()
            || self.ultra.visible()
            || self.upstream.is_some()
            || self.init.is_some()
            || self.diff.is_some()
            || self.model_quote_pending()
    }

    fn busy(&self) -> bool {
        self.events.active() || self.bash.running.is_some()
    }

    fn idle(&self) -> Result<(), String> {
        if self.bash.running.is_some() {
            Err("命令仍在运行，请等它结束或按 Esc 停止。".into())
        } else if self.events.active() || !self.steering.is_empty() || self.compaction.is_some() {
            Err("本轮仍在运行，请等它结束或按 Esc 停止。".into())
        } else {
            Ok(())
        }
    }

    fn draw(
        &mut self,
        screen: &mut Screen,
        last_dialog: &mut Option<Value>,
        mut stale: bool,
    ) -> (bool, Option<Hits<Target>>) {
        let (cols, rows) = screen.size();
        let mut changed = None;
        // Streamed text and spinner ticks shouldn't interrupt a click on
        // a stationary control. A new dialog or a relayout always does.
        let old = std::mem::replace(&mut self.hits, Hits::new(cols.saturating_sub(1), rows));
        let dialog = self.dialogs.front().map(|d| d.id.clone());
        let waiting = !self.dialogs.is_empty()
            || !self.approvals.cards.is_empty()
            || self.approvals.active()
            || self.approval.is_some()
            || !self.events.pending_ids().is_empty();
        let minutes = self.started.elapsed().as_secs() / 60;
        let enabled = self
            .session
            .settings_manager()
            .get_terminal_title_settings()
            .enabled;
        screen.set_title(
            self.locale
                .agent_title(enabled, waiting, self.busy(), minutes)
                .as_deref(),
        );
        let painted = screen.show(self.render(cols, rows, screen.mouse_enabled()));
        stale |= dialog != *last_dialog
            || (painted && dialog.is_some())
            || (old != self.hits && self.overlay_open());
        if stale {
            screen.cancel_press();
        } else if old != self.hits {
            screen.cancel_if_moved(|p| pointer::stable(&old, &self.hits, p));
            changed = Some(old);
        }
        *last_dialog = dialog;
        (stale, changed)
    }

    async fn finish_requests(&mut self, rpc: &mut Rpc) {
        for id in self.events.pending_ids() {
            let _ = rpc
                .send(&json!({"type":"extension_ui_response","id":id,"cancelled":true}))
                .await;
        }
        if self.events.active() || !self.steering.is_empty() {
            self.interrupt()
        }
        if self.bash.running.is_some() {
            let _ = rpc.send(&json!({"type":"abort_bash"})).await;
        }
        self.stop_compaction();
        self.finish_approval().await;
    }

    async fn poll_updates(&mut self, rpc: &mut Rpc) -> io::Result<bool> {
        let mut dirty = self.expire_key();
        for _ in 0..128 {
            let Ok(packet) = rpc.output.try_recv() else {
                break;
            };
            self.receive(rpc, packet).await?;
            dirty = true;
        }
        dirty |= self.poll_compaction(rpc).await?;
        dirty |= self.poll_approval().await;
        dirty |= self.approvals.poll(&mut self.notice).await;
        dirty |= self.poll_follower();
        dirty |= self.poll_catalog().await;
        dirty |= self.poll_login().await;
        dirty |= self.poll_sessions().await;
        dirty |= self.poll_resources(rpc).await;
        dirty |= self.ultra.poll(&mut self.notice).await;
        dirty |= self.poll_paths().await;
        dirty |= self.poll_preview().await;
        if let Some(wizard) = &mut self.upstream {
            dirty |= wizard.poll().await;
        }
        if let Some(draft) = &mut self.init {
            dirty |= draft.poll().await;
        }
        if let Some(view) = &mut self.diff {
            dirty |= view.poll().await;
        }
        Ok(dirty)
    }
}

impl Ui {
    async fn open_screen(
        session: AgentSession,
        rpc: &mut Rpc,
        opts: Launch,
        can_return_to_desk: bool,
        screen: Option<Screen>,
    ) -> io::Result<(Self, Screen)> {
        let initial = !opts.benchmark;
        let inline = opts.inline;
        let mut ui = Ui::start(session, rpc, opts, can_return_to_desk).await?;
        let screen = screen.unwrap_or_else(|| Screen::open(inline));
        ui.nav.link = screen.configure_input(&ui.session);
        ui.locale = screen.locale();
        if initial && ui.interruption.is_none() && !ui.restart_draft {
            ui.submit_initial(rpc, screen.size().1).await;
        }
        Ok((ui, screen))
    }

    async fn submit_initial(&mut self, rpc: &mut Rpc, rows: usize) {
        if (!self.draft.text.is_empty() || !self.images.is_empty())
            && let Err(error) = Box::pin(self.follower_key(rpc, "\r", rows)).await
        {
            self.feed.note(true, error);
        }
    }

    async fn shared_updates(&mut self, rpc: &mut Rpc) -> bool {
        let mut dirty = false;
        if let Some(link) = self.nav.link.clone() {
            dirty |= self
                .nav
                .update(
                    &self.session,
                    self.events.active(),
                    self.dialogs.len() + self.approvals.cards.len(),
                    &mut self.notice,
                )
                .await;
            if let Some(command) = link.command(&mut self.notice) {
                if self.overlay_open() {
                    self.notice = "请先完成当前对话框，再执行跨标签命令。".into()
                } else if let Err(e) = Box::pin(self.command(rpc, &command)).await {
                    self.notice = e;
                }
                dirty = true;
            }
        }
        dirty
    }
}

pub(crate) async fn open(
    session: AgentSession,
    rpc: &mut Rpc,
    opts: Launch,
    can_return_to_desk: bool,
    screen: Option<Screen>,
) -> io::Result<Exit> {
    let benchmark = opts.benchmark;
    let (mut ui, mut screen) =
        Ui::open_screen(session, rpc, opts, can_return_to_desk, screen).await?;
    let mut dirty = true;
    let mut last_dialog = None;
    let mut last = Instant::now();
    loop {
        ui.notifier.focus(screen.focused());
        let was_open = ui.approvals.active();
        dirty |= ui.poll_updates(rpc).await?;
        dirty |= ui.shared_updates(rpc).await;
        let (resized, keys) = screen.poll();
        dirty |= screen.repaint_requested();
        let rows = screen.size().1;
        let mut stale = resized;
        let mut changed = None;
        if dirty || resized || ui.busy() && last.elapsed() >= Duration::from_millis(250) {
            (stale, changed) = ui.draw(&mut screen, &mut last_dialog, resized);
            last = Instant::now();
            dirty = false;
        }
        if benchmark || screen.eof() || rpc.output.is_closed() {
            break;
        }
        ui.pause_auto_resume(!keys.is_empty());
        for input in keys {
            if was_open && !ui.approvals.active() {
                break;
            }
            if ui.approvals.active() {
                ui.approvals
                    .input(input, stale || dirty, &mut ui.notice)
                    .await;
                dirty = true;
                if !ui.approvals.active() {
                    break;
                }
                continue;
            }
            if !matches!(&input, Input::Key(_)) {
                ui.pending_key = None;
            }
            let modal = ui.dialogs.front().map(|d| d.id.clone());
            let result = match input {
                Input::Pointer(p) => {
                    if let Some(help) = &mut ui.help {
                        help.wheel(p.gesture);
                        dirty = true;
                        continue;
                    }
                    // A wheel movement can change the decision under Enter.
                    // Show the new selection before accepting a click.
                    if ui.image_prompt.is_some()
                        || stale
                        || p.gesture == mouse::Gesture::Click
                            && (dirty
                                || changed
                                    .as_ref()
                                    .is_some_and(|old| !pointer::stable(old, &ui.hits, p)))
                    {
                        continue;
                    }
                    let Some((target, x)) = ui.hits.target(p) else {
                        continue;
                    };
                    let target = *target;
                    stale = p.gesture == mouse::Gesture::Click;
                    if let Target::Key("\x1c") = target {
                        ui.notice = screen.select_text();
                        Ok(())
                    } else {
                        Box::pin(ui.pointer(rpc, target, x, p.gesture, rows)).await
                    }
                }
                Input::Key(k) => {
                    stale = true;
                    Box::pin(ui.follower_key(rpc, &k, rows)).await
                }
                Input::Capture(on) => {
                    stale = true;
                    ui.notice = mouse::notice(on).into();
                    Ok(())
                }
            };
            if let Err(error) = result {
                ui.notice = error
            }
            dirty = true;
            if !screen.active()
                || ui.exit.is_some()
                || modal.is_some() && modal.as_ref() != ui.dialogs.front().map(|d| &d.id)
            {
                break;
            }
        }
        if ui.exit.is_some() {
            break;
        }
        dirty |= ui.resume_after_paint(rpc).await;
        dirty |= ui.dispatch(rpc).await;
        // Input runs after the current hit map is painted. Redraw edits
        // immediately, keeping the normal poll interval on idle frames.
        if dirty {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
    }
    ui.finish_requests(rpc).await;
    ui.finish_screen(&mut screen, benchmark).await;
    Ok(ui.exit.unwrap_or(Exit::Quit))
}

// Register new picker routes here and add primary ones to the PTY matrix in
// tests/u3_terminal_support/layout.rs. The exhaustive match runs at compile time.
#[cfg(test)]
const _: fn(Picker) = |picker| match picker {
    Picker::Models | Picker::Sessions | Picker::Panel(Panel::Settings) => (), // PTY matrix
    Picker::Actions
    | Picker::Permissions
    | Picker::Effort
    | Picker::Skills
    | Picker::Resources
    | Picker::History
    | Picker::Files
    | Picker::Fork
    | Picker::Panel(
        Panel::Rewind
        | Panel::Restore
        | Panel::Login
        | Panel::LoginMethod
        | Panel::Authorize
        | Panel::AccountSelect
        | Panel::Logout
        | Panel::Remove
        | Panel::Key
        | Panel::Memory
        | Panel::Trust
        | Panel::Hooks
        | Panel::Scopes
        | Panel::Theme
        | Panel::Tree,
    ) => (), // Specialized flows use their own fixtures.
};
