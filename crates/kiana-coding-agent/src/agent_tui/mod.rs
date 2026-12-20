//! Kiana Agent's local terminal. It uses the existing session and sends
//! prompts, steering and one-shot decisions through the same in-process RPC.
mod account;
mod commands;
mod controls;
pub(crate) use controls::Controls;
pub(crate) fn permission_name(mode: kiana_policy::PermissionMode) -> &'static str {
    settings::label(mode)
}
mod compact;
mod composer;
mod dialog;
mod diff;
mod feed;
mod files;
mod init;
mod input;
mod inspector;
mod panels;
mod paths;
mod picker;
mod plan;
mod pointer;
mod progress;
mod render;
mod resources;
mod rewind;
mod selection;
mod sessions;
mod settings;
mod upstream;

use crate::terminal_ui::composer::{Action as ComposeAction, Queue};
use crate::terminal_ui::events::{Events, content};
use crate::terminal_ui::mouse::{self, Hits, Input};
use crate::terminal_ui::{
    Editor, Screen,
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
    ultra: crate::terminal_ui::ultra::Panel,
    upstream: Option<upstream::Wizard>,
    hits: Hits<Target>,
    session: AgentSession,
    sessions: sessions::Sessions,
    cwd: String,
    work: bool,
    local_project: bool,
    init: Option<init::Draft>,
    diff: Option<diff::View>,
    theme: Theme,
    events: Events,
    steering: HashSet<String>,
    feed: Feed,
    // Computing a projection can traverse the entire session branch.
    context_percent: std::cell::OnceCell<Option<f64>>,
    dialogs: VecDeque<Dialog>,
    draft: Editor,
    wrap: Option<usize>,
    queue: Queue,
    stash: Option<Editor>,
    account: account::Account,
    compaction: Option<compact::Pending>,
    restore: rewind::Restore,
    picker: Option<Picker>,
    picker_rows: Vec<Choice>,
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
    fn new(session: AgentSession, opts: Launch, can_return_to_desk: bool) -> Self {
        let feed = Feed::load(&session, opts.work);
        let mut events = Events::default();
        events.set_cwd(&opts.cwd);
        Self {
            hits: Hits::new(0, 0),
            nav: Default::default(),
            ultra: Default::default(),
            approvals: crate::terminal_ui::approvals::Approvals::new(&session, opts.local_project),
            session,
            sessions: Default::default(),
            cwd: opts.cwd,
            work: opts.work,
            local_project: opts.local_project,
            init: None,
            manager: Default::default(),
            upstream: None,
            diff: None,
            theme: Theme::detect(),
            events,
            steering: HashSet::new(),
            history: feed.history(),
            context_percent: Default::default(),
            feed,
            dialogs: VecDeque::new(),
            draft: Editor::new(opts.messages.join("\n")),
            wrap: None,
            queue: Queue::default(),
            stash: None,
            account: Default::default(),
            compaction: None,
            restore: Default::default(),
            picker: None,
            picker_rows: Vec::new(),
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
            images: opts.images.into_iter().map(|i| json!(i)).collect(),
            recalled: None,
            scroll: 0,
            page: 12,
            notice: if can_return_to_desk {
                "已恢复个人事务   /work home 返回团队工作台".into()
            } else {
                String::new()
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
        for update in updates {
            ui.feed.extension_update(&update);
        }
        if !ui.work
            && ui.draft.text.is_empty()
            && ui.feed.empty()
            && readonly_commands::selected_model_id(&ui.session).is_none()
            && ui
                .session
                .model_runtime()
                .get_available_snapshot()
                .is_empty()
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
        Ok(ui)
    }

    fn overlay_open(&self) -> bool {
        self.approvals.active()
            || !self.dialogs.is_empty()
            || self.picker.is_some()
            || self.plan_editor.is_some()
            || self.ultra.visible()
            || self.upstream.is_some()
            || self.init.is_some()
            || self.diff.is_some()
    }

    fn idle(&self) -> Result<(), String> {
        if self.events.active() || !self.steering.is_empty() || self.compaction.is_some() {
            Err("本轮仍在运行，请等它结束或按 Esc 停止。".into())
        } else {
            Ok(())
        }
    }

    async fn send(&mut self, rpc: &mut Rpc, text: &str) -> Result<(), String> {
        if text.trim().is_empty() && self.images.is_empty() {
            return Ok(());
        }
        // The session resolves registered extension commands before model
        // preflight. A local command takes text only. Keep queued images for
        // the next conversation request, just like built-in panels do.
        let extension = text.strip_prefix('/').is_some_and(|s| {
            let name = s.split_once(' ').map_or(s, |(name, _)| name);
            self.session.extension_runner().get_command(name).is_some()
        });
        if !extension && readonly_commands::selected_model_id(&self.session).is_none() {
            return Err("尚未选择对话模型。用 /model 查看可用模型，/runtime 核对配置。".into());
        }
        if self.approval.is_some() {
            return Err("请先完成计划确认。".into());
        }
        let busy = self.events.active();
        let id = Uuid::new_v4().to_string();
        // A turn can settle between the last painted delta and dispatch.
        // Let the host start a normal prompt if it is already idle when it
        // receives the request. An unconditional steer would wait forever.
        let images: &[Value] = if extension { &[] } else { &self.images };
        let message = if extension || self.references.is_empty() {
            text.to_owned()
        } else {
            self.expand_references(text).await?
        };
        let mut request = json!({"type":"prompt","id":id,"message":message,"images":images});
        if busy {
            request["streamingBehavior"] = json!("steer");
        }
        rpc.send(&request).await.map_err(|e| e.to_string())?;
        if busy {
            self.steering.insert(id);
        } else {
            self.events.start(&self.session.session_id(), &id);
            self.started = Instant::now();
            self.progress = Default::default();
        }
        if !extension {
            self.references.retain(|r| !r.included(text));
        }
        let mut label = text.to_owned();
        if !images.is_empty() {
            label.push_str(&format!("   [图片 × {}]", images.len()));
            self.images.clear();
        }
        self.feed.user(label);
        if !text.trim().is_empty() && self.history.last().map(String::as_str) != Some(text) {
            self.history.push(text.to_owned());
        }
        Ok(())
    }

    async fn receive(&mut self, rpc: &mut Rpc, packet: Value) -> io::Result<()> {
        if self.feed.extension_update(&packet) {
            return Ok(());
        }
        if packet["type"] == "response" {
            if self.compact_reply(&packet) {
                return Ok(());
            }
            let id = packet["id"].as_str().unwrap_or_default();
            if self.steering.remove(id) {
                if packet["success"] == false {
                    self.feed
                        .note(true, packet["error"].as_str().unwrap_or("未能追加消息"));
                    self.queue.pause();
                } else if packet["data"]["disposition"] == "started" {
                    self.events.start(&self.session.session_id(), id);
                    self.started = Instant::now();
                    self.progress = Default::default();
                }
                return Ok(());
            }
            if self.events.turn_id() != id {
                return Ok(());
            }
        }
        if self.events.active() {
            self.progress.update(&packet);
            if self.feed.thinking_packet(&packet) {
                self.feed.mark_changed();
            }
        }
        let request = plan::prompt(&self.session, &packet);
        for msg in self.events.event(request.as_ref().unwrap_or(&packet)) {
            if msg["type"] == "extension_ui_response" {
                rpc.send(&msg).await?;
                continue;
            }
            let method = msg["method"].as_str().unwrap_or_default();
            if msg.get("id").is_some() {
                if let Some(dialog) = Dialog::new(&msg, &packet, &self.feed, &self.cwd) {
                    self.dialogs.push_back(dialog);
                } else if let Some(reply) = self
                    .events
                    .answer(&json!({"id":msg["id"],"error":"unsupported"}))
                {
                    rpc.send(&reply).await?;
                }
            } else if method == "serverRequest/resolved" {
                self.dialogs.retain(|d| d.id != msg["params"]["requestId"]);
            } else {
                if method == "turn/completed" {
                    if msg["params"]["turn"]["status"] != "completed" {
                        self.queue.pause();
                    }
                    self.context_percent.take();
                }
                self.feed.update(method, &msg["params"]);
                if method == "turn/completed"
                    && msg["params"]["turn"]["status"] == "failed"
                    && let Some(label) = self.environment_source()
                {
                    self.feed.note(
                        true,
                        format!("{label}。请检查环境配置，或用 /model 切换渠道。"),
                    );
                }
            }
        }
        Ok(())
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
    let inline = opts.inline;
    let mut ui = Ui::start(session, rpc, opts, can_return_to_desk).await?;
    let mut screen = screen.unwrap_or_else(|| Screen::open(inline));
    ui.nav.link = screen.link();
    if !benchmark
        && (!ui.draft.text.is_empty() || !ui.images.is_empty())
        && let Err(error) = Box::pin(ui.key(rpc, "\r", screen.size().1)).await
    {
        ui.feed.note(true, error);
    }
    let mut dirty = true;
    let mut last_dialog = None;
    let mut last = Instant::now();
    loop {
        let was_open = ui.approvals.active();
        dirty |= ui.poll_updates(rpc).await?;
        dirty |= ui.shared_updates(rpc).await;
        let (resized, keys) = screen.poll();
        dirty |= screen.repaint_requested();
        let rows = screen.size().1;
        let mut stale = resized;
        let mut changed = None;
        if dirty || resized || ui.events.active() && last.elapsed() >= Duration::from_millis(250) {
            (stale, changed) = ui.draw(&mut screen, &mut last_dialog, resized);
            last = Instant::now();
            dirty = false;
        }
        if benchmark || screen.eof() || rpc.output.is_closed() {
            break;
        }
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
                    // A wheel movement can change the decision under Enter.
                    // Show the new selection before accepting a click.
                    if stale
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
                    Box::pin(ui.key(rpc, &k, rows)).await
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
    if !benchmark {
        screen.drain().await
    }
    Ok(ui.exit.unwrap_or(Exit::Quit))
}
