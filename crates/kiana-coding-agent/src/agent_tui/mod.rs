//! Kiana Agent's local terminal. It uses the existing session and sends
//! prompts, steering and one-shot decisions through the same in-process RPC.
mod commands;
mod composer;
mod dialog;
mod diff;
mod feed;
mod files;
mod inspector;
mod paths;
mod picker;
mod plan;
mod pointer;
mod progress;
mod render;
mod sessions;
mod settings;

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
use kiana_session::{AgentSession, panel_commands, readonly_commands};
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
    History,
    Files,
    Sessions,
    Fork,
}

pub(crate) enum Exit {
    Quit,
    Desk,
}

struct Ui {
    hits: Hits<Target>,
    session: AgentSession,
    sessions: sessions::Sessions,
    cwd: String,
    work: bool,
    local_project: bool,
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
    picker: Option<Picker>,
    picker_rows: Vec<Choice>,
    selection: settings::Selection,
    catalog: model_catalog::Refresh,
    resources: Vec<Choice>,
    files: files::FileMenu,
    paths: paths::Paths,
    plan_editor: Option<plan::Edit>,
    approval: Option<plan::Approval>,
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
    exit: Option<Exit>,
}

impl Ui {
    fn new(session: AgentSession, opts: Launch, can_return_to_desk: bool) -> Self {
        let feed = Feed::load(&session);
        let mut events = Events::default();
        events.set_cwd(&opts.cwd);
        Self {
            hits: Hits::new(0, 0),
            session,
            sessions: Default::default(),
            cwd: opts.cwd,
            work: opts.work,
            local_project: opts.local_project,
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
            picker: None,
            picker_rows: Vec::new(),
            selection: Default::default(),
            catalog: Default::default(),
            resources: Vec::new(),
            files: files::FileMenu::default(),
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
            exit: None,
        }
    }

    fn overlay_open(&self) -> bool {
        !self.dialogs.is_empty()
            || self.picker.is_some()
            || self.plan_editor.is_some()
            || self.diff.is_some()
    }

    fn idle(&self) -> Result<(), String> {
        if self.events.active() || !self.steering.is_empty() {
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
        let mut request = json!({"type":"prompt","id":id,"message":text,"images":images});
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
        let mut label = text.to_owned();
        if !images.is_empty() {
            label.push_str(&format!("   [图片 × {}]", images.len()));
            self.images.clear();
        }
        self.feed.user(label);
        if !text.trim().is_empty() && self.history.last().map(String::as_str) != Some(text) {
            self.history.push(text.to_owned());
        }
        self.scroll = 0;
        Ok(())
    }

    async fn receive(&mut self, rpc: &mut Rpc, packet: Value) -> io::Result<()> {
        if self.feed.extension_update(&packet) {
            return Ok(());
        }
        if packet["type"] == "response" {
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
            }
        }
        Ok(())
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
        self.finish_approval().await;
    }

    async fn poll_updates(&mut self, rpc: &mut Rpc) -> io::Result<bool> {
        let mut dirty = false;
        for _ in 0..128 {
            let Ok(packet) = rpc.output.try_recv() else {
                break;
            };
            self.receive(rpc, packet).await?;
            dirty = true;
        }
        dirty |= self.poll_approval().await;
        dirty |= self.poll_catalog().await;
        dirty |= self.poll_sessions().await;
        dirty |= self.poll_paths().await;
        if let Some(view) = &mut self.diff {
            dirty |= view.poll().await;
        }
        Ok(dirty)
    }

    fn recall(&mut self, up: bool) {
        if self.history.is_empty() {
            return;
        }
        let (i, saved) = self
            .recalled
            .take()
            .unwrap_or_else(|| (self.history.len(), self.draft.clone()));
        let i = if up { i.saturating_sub(1) } else { i + 1 };
        if let Some(item) = self.history.get(i) {
            self.draft = saved.clone();
            self.draft.recall(item);
            self.recalled = Some((i, saved));
        } else {
            self.draft = saved
        }
    }

    async fn key(&mut self, rpc: &mut Rpc, key: &str, rows: usize) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        if is("ctrl+d") && !self.dialogs.is_empty() {
            self.exit = Some(Exit::Quit);
            return Ok(());
        }
        if let Some(dialog) = self.dialogs.front_mut() {
            if let Some(answer) = dialog.key(key, rows) {
                self.dialogs.pop_front();
                if let Some(reply) = self.events.answer(&answer) {
                    rpc.send(&reply).await.map_err(|e| e.to_string())?;
                }
            }
            return Ok(());
        }
        self.notice.clear();
        if self.diff.is_some() {
            self.diff_key(key);
            return Ok(());
        }
        if self.plan_editor.is_some() {
            return self.edit_key(key);
        }
        if (is("enter") || is("tab"))
            && if self.picker.is_some() {
                self.query.rejected
            } else {
                self.draft.rejected
            }
        {
            return Err(Editor::TOO_LONG.into());
        }
        if self.picker.is_some() {
            return Box::pin(self.picker_key(rpc, key)).await;
        }
        if !self.work && is("shift+tab") {
            return self.cycle_permission();
        }
        if self.path_key(key, rows) {
            return Ok(());
        }
        if is("ctrl+c") || is("escape") {
            if self.events.active() {
                self.queue.pause();
                self.interrupt();
                self.notice = "正在停止…".into();
            } else if self.scroll != 0 {
                self.scroll = 0
            } else if is("ctrl+c") {
                if self.draft.text.is_empty() {
                    self.exit = Some(Exit::Quit)
                } else {
                    self.draft = Editor::default();
                    self.recalled = None
                }
            }
        } else if is("ctrl+d") && self.draft.text.is_empty() {
            self.exit = Some(Exit::Quit)
        } else if is("ctrl+p")
            || is("alt+k")
            || is("f1")
            || (self.draft.text.is_empty() && key == "/")
        {
            self.pick(Picker::Actions);
        } else if self.local_project
            && (is("ctrl+t") || is("tab") && self.draft.reference().is_some())
        {
            return self.start_files().await;
        } else if is("tab") && self.events.active() {
            return self.enqueue();
        } else if is("ctrl+q") {
            return self.compose_action(ComposeAction::Toggle);
        } else if is("ctrl+s") {
            return self.compose_action(ComposeAction::Swap);
        } else if !self.work && is("ctrl+n") {
            return Box::pin(self.switch_to(rpc, None)).await;
        } else if !self.work && is("ctrl+g") {
            return self.session_picker(Picker::Sessions, "");
        } else if is("ctrl+r") {
            self.pick(Picker::History)
        } else if is("ctrl+o") {
            self.notice = self.feed.toggle_all();
        } else if is("alt+o") {
            if let Some(id) = self.feed.latest_tool() {
                self.feed.toggle_tool(id, 0)
            } else {
                self.notice = "还没有工具输出。".into();
            }
        } else if is("pageUp") {
            self.scroll = self.scroll.saturating_add(self.page)
        } else if is("pageDown") {
            self.scroll = self.scroll.saturating_sub(self.page)
        } else if is("up") || is("down") {
            if is("up")
                && self.draft.text.is_empty()
                && let Some(item) = self.queue.last()
            {
                return self.compose_action(item);
            }
            if self.recalled.is_some() || !self.draft.move_row(is("up"), self.wrap) {
                self.recall(is("up"))
            }
        } else if is("enter") {
            return Box::pin(self.submit(rpc)).await;
        } else {
            self.recalled = None;
            self.draft.key(key)
        }
        Ok(())
    }
}

pub(crate) async fn open(
    session: AgentSession,
    rpc: &mut Rpc,
    opts: Launch,
    can_return_to_desk: bool,
) -> io::Result<Exit> {
    // Wait until the session RPC has installed extension UI and event handlers.
    let mut updates = Vec::new();
    let resources = rpc
        .call_observing(json!({"type":"get_commands"}), |event| updates.push(event))
        .await?;
    let benchmark = opts.benchmark;
    let mut screen = Screen::open(opts.inline);
    let mut ui = Ui::new(session, opts, can_return_to_desk);
    ui.resources = commands::resources(&resources);
    for update in updates {
        ui.feed.extension_update(&update);
    }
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
        dirty |= ui.poll_updates(rpc).await?;
        let (resized, keys) = screen.poll();
        let (cols, rows) = screen.size();
        let mut stale = resized;
        let mut changed = None;
        if dirty || resized || ui.events.active() && last.elapsed() >= Duration::from_millis(250) {
            // Streamed text and spinner ticks shouldn't interrupt a click on
            // a stationary control. A new dialog or a relayout always does.
            let old = std::mem::replace(&mut ui.hits, Hits::new(cols.saturating_sub(1), rows));
            let dialog = ui.dialogs.front().map(|d| d.id.clone());
            let painted = screen.show(ui.render(cols, rows, screen.mouse_enabled()));
            stale |= dialog != last_dialog
                || (painted && dialog.is_some())
                || (old != ui.hits && ui.overlay_open());
            if stale {
                screen.cancel_press();
            } else if old != ui.hits {
                screen.cancel_if_moved(|p| pointer::stable(&old, &ui.hits, p));
                changed = Some(old);
            }
            last_dialog = dialog;
            last = Instant::now();
            dirty = false;
        }
        if benchmark || screen.eof() || rpc.output.is_closed() {
            break;
        }
        for input in keys {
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
            if ui.exit.is_some()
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
