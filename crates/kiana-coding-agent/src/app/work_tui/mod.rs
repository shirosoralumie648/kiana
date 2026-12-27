//! The terminal is a local client of the same Work office as the browser.
//! Keep navigation, drafts and selection local. The office owns every change.
mod brief_prompt;
mod browser;
mod compare;
mod composer;
mod controls;
mod reminders;
mod reply;
mod transcript;
mod unlocks;
use crate::terminal_ui::composer::{Action as ComposeAction, Queue};
mod forms;
mod keys;
mod pages;
mod palette;
mod pointer;
use crate::terminal_ui::mouse::{self, Hits, Input};
use pointer::Target;
mod dispatch;
mod handoff;
mod progress;
mod projects;
mod render;
use crate::terminal_ui::{Editor, Screen, style::Theme};
use crate::terminal_ui::{matches_key, model_catalog};
use forms::Form;
use kiana_session::{agent_session::AgentSession, personal_home::team::*, readonly_commands};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
type Result<T> = std::result::Result<T, String>;
fn uid(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4().simple())
}
#[derive(Clone, PartialEq, Eq)]
enum Page {
    Home,
    Progress,
    Dispatch,
    Ticket(String),
    Tasks,
    Files,
    Flows,
    People,
    Projects,
    Teams,
    Run(String),
    Flow(String),
    Thread(String),
    Design(bool),
    Staff(PlanningScope),
    Owners(String),
    Teach(String),
    Document(String, String),
    Site(Box<projects::Preview>),
    Browser,
}
const ROOTS: [Page; 7] = [
    Page::Home,
    Page::Progress,
    Page::Files,
    Page::Flows,
    Page::People,
    Page::Projects,
    Page::Teams,
];
const TITLES: [&str; 7] = [
    "私人管家",
    "进行中",
    "产物空间",
    "工作流程",
    "团队成员",
    "项目进展",
    "我的团队",
];
impl Page {
    fn group(&self) -> usize {
        match self {
            Self::Tasks
            | Self::Ticket(_)
            | Self::Run(_)
            | Self::Owners(_)
            | Self::Staff(PlanningScope::Checkpoint { .. }) => 1,
            Self::Site(_) => 5,
            Self::Flow(_) => 3,
            Self::Thread(_) | Self::Teach(_) => 4,
            Self::Design(_) | Self::Staff(PlanningScope::Create) => 6,
            Self::Staff(_) => 3,
            p => ROOTS.iter().position(|v| v == p).unwrap_or(0),
        }
    }
    fn planning(&self) -> Option<&PlanningScope> {
        if let Self::Staff(scope) = self {
            Some(scope)
        } else {
            None
        }
    }
    fn chat(&self) -> bool {
        matches!(
            self,
            Self::Home | Self::Thread(_) | Self::Design(_) | Self::Teach(_) | Self::Staff(_)
        )
    }
}
#[derive(Default)]
struct Item {
    key: String,
    title: String,
    detail: String,
    tag: String,
}
impl Item {
    fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
        tag: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            detail: detail.into(),
            tag: tag.into(),
        }
    }
}
struct Ui {
    nav: crate::terminal_ui::shell::Navigation,
    locale: crate::terminal_ui::locale::Locale,
    controls: Option<crate::agent_tui::Controls>,
    help: Option<crate::terminal_ui::help::Help>,
    suspended_controls: Option<crate::agent_tui::Controls>,
    ultra: crate::terminal_ui::ultra::Panel,
    hits: Hits<Target>,
    session: AgentSession,
    office: Office,
    client: kiana_server::daemon::DeskClient,
    chat_revision: u64,
    browser: Option<browser::Browser>,
    local: projects::Local,
    board: Rc<Board>,
    portfolio: Value,
    progress: kiana_session::personal_home::progress::Progress,
    card: Option<dispatch::Review>,
    approvals: crate::terminal_ui::approvals::Approvals,
    card_painted: bool,
    team: String,
    page: Page,
    selected: String,
    back: Vec<(Page, String)>,
    offset: usize,
    max_offset: usize,
    reader: transcript::Reader,
    chat_size: Option<(usize, usize, usize)>,
    filter: usize,
    form: Option<Form>,
    cmd: Option<Editor>,
    drafts: BTreeMap<String, Editor>,
    message: String,
    reminders: reminders::Reminders,
    brief_prompt: brief_prompt::BriefPrompt,
    unlocks: unlocks::Unlocks,
    refresh_error: Option<String>,
    history: Vec<(String, String)>,
    waiting: String,
    pending: Option<reply::Reply>,
    search: Option<composer::History>,
    stashes: BTreeMap<String, Editor>,
    wrap: Option<usize>,
    queue: Queue,
    retry: Option<String>,
    theme: Theme,
    pick: usize,
    shortcut: Option<&'static str>,
    find: Option<(Editor, String)>,
    handoff: handoff::Desk,
    quit: bool,
    quit_confirmation: Option<Instant>,
}

impl Ui {
    fn new(session: AgentSession, local: projects::Local) -> Result<Self> {
        let client = kiana_server::daemon::DeskClient::new(session.clone())?;
        let office = client.office();
        let board = office.initial_board();
        let team = board
            .teams
            .first()
            .map(|t| t.id.clone())
            .unwrap_or_default();
        let portfolio = session.desk_overview()?;
        let (history, _) = client.snapshot();
        Ok(Self {
            nav: Default::default(),
            locale: Default::default(),
            controls: None,
            help: None,
            suspended_controls: None,
            ultra: Default::default(),
            approvals: crate::terminal_ui::approvals::Approvals::new(&session, false),
            reminders: reminders::Reminders::new(&session),
            brief_prompt: Default::default(),
            unlocks: Default::default(),
            session,
            office,
            progress: kiana_session::personal_home::progress::overview(&board, &portfolio),
            card: None,
            card_painted: false,
            board,
            team,
            portfolio,
            history,
            chat_revision: client.revision(),
            client,
            browser: None,
            local,
            page: Page::Home,
            selected: String::new(),
            back: vec![],
            offset: 0,
            max_offset: usize::MAX,
            reader: transcript::Reader::default(),
            chat_size: None,
            filter: 0,
            form: None,
            cmd: None,
            drafts: BTreeMap::new(),
            message: String::new(),
            refresh_error: None,
            waiting: String::new(),
            pending: None,
            search: None,
            stashes: BTreeMap::new(),
            wrap: None,
            queue: Queue::default(),
            retry: None,
            theme: Theme::detect(),
            hits: Hits::new(0, 0),
            pick: 0,
            shortcut: None,
            find: None,
            handoff: Default::default(),
            quit: false,
            quit_confirmation: None,
        })
    }

    fn team(&self) -> Result<&Team> {
        self.board.team(&self.team)
    }
    fn model(&self) -> Option<String> {
        readonly_commands::selected_model_id(&self.session)
    }
    fn thread(&self) -> (String, String, bool) {
        self.thread_for(&self.page)
    }
    fn thread_for(&self, page: &Page) -> (String, String, bool) {
        match page {
            Page::Teach(id) => (self.team.clone(), id.to_owned(), true),
            Page::Thread(id) => (self.team.clone(), id.to_owned(), false),
            Page::Staff(scope) => (
                if *scope == PlanningScope::Create {
                    String::new()
                } else {
                    self.team.clone()
                },
                "pm".into(),
                true,
            ),
            Page::Design(new) => (
                if *new {
                    String::new()
                } else {
                    self.team.clone()
                },
                "pm".into(),
                true,
            ),
            _ => Default::default(),
        }
    }

    fn active_turns(&self) -> Vec<&Turn> {
        let (team, role, design) = self.thread();
        self.board
            .turns
            .iter()
            .filter(|t| {
                t.team == team
                    && t.role == role
                    && t.configure == design
                    && t.planning.as_ref() == self.page.planning()
            })
            .collect()
    }
    fn artifacts(&self) -> Vec<(&Run, usize, &Delivery)> {
        let mut list = vec![];
        for r in self
            .board
            .runs
            .iter()
            .rev()
            .filter(|r| self.team.is_empty() || r.team == self.team)
        {
            for (i, s) in r.stages.iter().enumerate() {
                for d in s.deliveries.iter().rev() {
                    list.push((r, i, d));
                }
            }
        }
        list.sort_by_key(|(_, _, d)| std::cmp::Reverse(d.at));
        list
    }
    fn choose_team(&mut self, id: String) {
        self.team = id;
        self.back.clear();
        self.root(Page::Flows);
    }
    fn root(&mut self, p: Page) {
        self.back.clear();
        self.set(p, String::new());
    }
    fn go(&mut self, p: Page) {
        if self.page == Page::Dispatch {
            self.set(p, String::new());
            return;
        }
        if self.back.len() >= 12 {
            self.back.remove(0);
        }
        self.back.push((self.page.clone(), self.selected.clone()));
        self.set(p, String::new());
    }
    fn set(&mut self, page: Page, key: String) {
        self.brief_prompt = Default::default();
        self.suspended_controls = None;
        self.search = None;
        if self.page == Page::Home && page != Page::Home {
            self.queue.pause();
        }
        self.card_painted = false;
        if self.page == Page::Dispatch && page != Page::Dispatch {
            self.card = None;
        }
        self.reader.leave();
        self.page = page;
        self.chat_size = None;
        self.selected = key;
        self.offset = 0;
        self.max_offset = usize::MAX;
        self.form = None;
        self.cmd = None;
        self.pick = 0;
        self.shortcut = None;
        self.find = None;
        self.handoff.details = false;
        self.sync_selection();
    }

    // Several keys can arrive between frames. Clamp each step to the
    // last measured viewport so a key past the end never swallows the
    // next key in the opposite direction.
    fn measure_scroll(&mut self, total: usize, height: usize) {
        self.max_offset = total.saturating_sub(height);
        self.offset = self.offset.min(self.max_offset);
    }
    fn previous(&mut self) {
        let controls = self.suspended_controls.take();
        if let Some((p, key)) = self.back.pop() {
            self.set(p, key);
        } else {
            self.root(Page::Home);
        }
        self.controls = controls;
    }
    fn sync_selection(&mut self) {
        let list = self.visible_items();
        if !list.iter().any(|item| item.key == self.selected) {
            self.selected = list.first().map(|i| i.key.clone()).unwrap_or_default();
        }
    }
    fn begin_pointer_action(&mut self) {
        self.quit_confirmation = None;
        self.message.clear();
    }

    fn sync_chat(&mut self) {
        if self.chat_revision != self.client.revision() {
            self.chat_revision = self.client.revision();
            (self.history, self.waiting) = self.client.snapshot();
            self.shortcut = None;
        }
    }
    fn refresh(&mut self) -> Result<bool> {
        self.sync_chat();
        // The team file is optional. Keep its last readable view while the
        // project ledger advances. Office::apply still checks the file on disk.
        let board = self.office.board();
        self.refresh_error = board.as_ref().err().cloned();
        let board = board.unwrap_or_else(|_| Rc::clone(&self.board));
        let portfolio = self.session.desk_overview()?;
        self.progress = kiana_session::personal_home::progress::overview(&board, &portfolio);
        if board.revision == self.board.revision && portfolio == self.portfolio {
            return Ok(false);
        }
        self.board = board;
        self.portfolio = portfolio;
        if self.team().is_err() {
            let old = std::mem::take(&mut self.team);
            self.team = self
                .board
                .teams
                .first()
                .map(|t| t.id.clone())
                .unwrap_or_default();
            if !old.is_empty() {
                self.root(Page::Teams);
            }
        }
        self.sync_selection();
        Ok(true)
    }

    async fn poll_updates(&mut self, (cols, rows): (usize, usize)) -> bool {
        let visible = cols >= 24 && rows > 8;
        let mut draw = visible && self.poll_reminders().await;
        draw |= visible && rows >= 12 && self.poll_unlocks().await;
        if self
            .quit_confirmation
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(2))
        {
            self.quit_confirmation = None;
            draw = true;
        }
        if self.pending.as_mut().is_some_and(reply::Reply::changed) && self.page == Page::Home {
            draw = true;
        }
        if self.pending.as_ref().is_some_and(|j| j.job.is_finished()) {
            self.completed().await;
            draw = true;
        }
        if self.approvals.poll(&mut self.message).await {
            self.sync_selection();
            draw = true;
        }
        draw |= self.ultra.poll(&mut self.message).await;
        if !self.ultra.visible() && self.controls.is_none() {
            draw |= self.dispatch();
        }
        match self.poll_project().await {
            Ok(changed) => draw |= changed,
            Err(e) => {
                self.message = e;
                draw = true;
            }
        }
        draw |= self.sync_handoff().await;
        draw
    }

    fn apply(&mut self, action: Action) -> Result<String> {
        let id = self.office.apply(Change {
            revision: self.board.revision,
            command: action,
        })?;
        self.refresh()?;
        Ok(id)
    }
}

pub(super) async fn open(
    session: AgentSession,
    executor: Option<Rc<dyn kiana_server::daemon::DeskExecutor>>,
    mut screen: Screen,
) -> Result<()> {
    let mut ui = Ui::new(session.clone(), projects::Local::new(executor))?;
    let office = ui.office.clone();
    let stop = CancellationToken::new();
    let _guard = stop.clone().drop_guard();
    let engine = tokio::task::spawn_local(async move {
        office.serve(stop).await;
    });
    (ui.nav.link, ui.locale) = (screen.configure_input(&ui.session), screen.locale());
    let mut next = Instant::now();
    let mut draw = true;
    while !ui.quit {
        draw |= ui.shared_updates().await;
        let (resized, batch) = screen.poll();
        draw |= resized;
        let mut stale = draw;
        for input in batch {
            if ui.approvals.active() {
                ui.approvals
                    .input(input, stale || draw, &mut ui.message)
                    .await;
                draw = true;
                if !ui.approvals.active() {
                    ui.sync_selection();
                    break;
                }
                continue;
            }
            if let (Some(help), Input::Pointer(p)) = (&mut ui.help, &input) {
                help.wheel(p.gesture);
                draw = true;
                continue;
            }
            if ui.controls.is_some() {
                if !(matches!(input, Input::Pointer(_)) && (stale || draw)) {
                    ui.control_input(input).await;
                    draw = true;
                }
                if ui.controls.is_none() {
                    break;
                }
                continue;
            }
            let result = match input {
                Input::Pointer(p) => {
                    if stale || draw && p.gesture == mouse::Gesture::Click {
                        continue;
                    }
                    let Some((target, x)) = ui.hits.target(p) else {
                        continue;
                    };
                    let target = target.clone();
                    ui.begin_pointer_action();
                    stale = p.gesture == mouse::Gesture::Click;
                    if let Target::Key("\x1c") = target {
                        ui.message = screen.select_text();
                        Ok(())
                    } else {
                        Box::pin(ui.pointer(target, x, p.gesture)).await
                    }
                }
                Input::Key(key) => {
                    stale = true;
                    ui.message.clear();
                    Box::pin(ui.key(&key)).await
                }
                Input::Capture(on) => {
                    stale = true;
                    ui.message = mouse::notice(on).into();
                    Ok(())
                }
            };
            draw = true;
            if let Err(e) = result {
                ui.message = e;
            }
            if ui.quit || !screen.active() {
                break;
            }
        }
        if screen.eof() {
            break;
        }
        draw |= ui.poll_updates(screen.size()).await;
        if Instant::now() >= next {
            next = Instant::now() + Duration::from_millis(850);
            if let Err(e) = ui.refresh() {
                ui.refresh_error = Some(e);
            }
            draw = true;
        }
        if (draw || screen.repaint_requested()) && !ui.quit {
            ui.draw_screen(&mut screen);
            draw = false;
        }
        tokio::time::sleep(Duration::from_millis(17)).await;
    }
    _guard.disarm().cancel();
    ui.local.stop().await;
    ui.close_web().await;
    if let Some(reply) = ui.pending.take() {
        let mut job = reply.job;
        session.request_abort();
        if tokio::time::timeout(Duration::from_secs(3), &mut job)
            .await
            .is_err()
        {
            job.abort();
        }
    }
    let _ = engine.await;
    ui.leave(&screen);
    screen.drain().await;
    drop(screen);
    Ok(())
}

// Register new Work routes here and add primary ones to the PTY matrix in
// tests/u3_terminal_support/layout.rs. The exhaustive match runs at compile time.
#[cfg(test)]
const _: fn(Page) = |page| match page {
    Page::Home | Page::Progress | Page::Teams => (), // PTY matrix
    Page::Dispatch
    | Page::Ticket(_)
    | Page::Tasks
    | Page::Files
    | Page::Flows
    | Page::People
    | Page::Projects
    | Page::Run(_)
    | Page::Flow(_)
    | Page::Thread(_)
    | Page::Design(_)
    | Page::Staff(_)
    | Page::Owners(_)
    | Page::Teach(_)
    | Page::Document(..)
    | Page::Site(_)
    | Page::Browser => (), // Specialized flows use their own fixtures.
};
