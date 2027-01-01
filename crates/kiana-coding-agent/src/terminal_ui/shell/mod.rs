//! One physical terminal, two independent, lazily opened session runtimes.
//! The inactive view keeps polling its own streams, jobs and approval queue.
//! Only routing, visible status and an explicit model choice cross the boundary.
pub(super) mod chrome;
pub(crate) use chrome::enabled as chrome_enabled;
pub(crate) mod commands;
use super::{Screen, matches_key, mouse::Input};
use kiana_ai::types::ModelThinkingLevel;
use kiana_session::AgentSession;
use std::{cell::RefCell, io, rc::Rc, time::Duration};
use tokio::sync::{Notify, watch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Agent,
    Work,
}
impl Tab {
    fn other(self) -> Self {
        match self {
            Self::Agent => Self::Work,
            Self::Work => Self::Agent,
        }
    }
}
#[derive(Clone, PartialEq)]
struct Selection {
    provider: String,
    id: String,
    endpoint: String,
    level: ModelThinkingLevel,
}
impl Selection {
    fn from_session(session: &AgentSession) -> Option<Self> {
        // Unconfigured sessions have a placeholder for AgentState. Never
        // publish it to the peer or display it as an active model.
        let model = kiana_session::readonly_commands::selected_model(session)?;
        Some(Self {
            provider: model.provider,
            id: model.id,
            endpoint: model.base_url,
            level: session.thinking_level(),
        })
    }
}

#[derive(Default)]
struct Status {
    busy: bool,
    needs: usize,
    selected: Option<Selection>,
    caption: String,
}
struct State {
    active: Tab,
    startup: Tab,
    started: bool,
    closed: bool,
    failed: Option<String>,
    pending: Option<String>,
    transfer: Option<String>,
    revision: u64,
    status: [Status; 2],
    choice: Option<Selection>,
    generation: u64,
}

#[derive(Clone)]
pub(crate) struct Link {
    tab: Tab,
    state: Rc<RefCell<State>>,
    open: Rc<Notify>,
    wake: Rc<watch::Sender<u64>>,
}
impl Link {
    fn new(tab: Tab) -> Self {
        Self {
            tab,
            state: Rc::new(RefCell::new(State {
                active: tab,
                startup: tab,
                started: false,
                closed: false,
                failed: None,
                pending: None,
                transfer: None,
                revision: 1,
                status: Default::default(),
                choice: None,
                generation: 0,
            })),
            open: Rc::new(Notify::new()),
            wake: Rc::new(watch::channel(0u64).0),
        }
    }
    fn bump(&self) {
        self.wake
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }
    pub(crate) fn subscribe_wake(&self) -> watch::Receiver<u64> {
        self.wake.subscribe()
    }
    fn sibling(&self) -> Self {
        Self {
            tab: self.tab.other(),
            ..self.clone()
        }
    }
    pub(super) fn tab(&self) -> Tab {
        self.tab
    }
    pub(super) fn active(&self) -> bool {
        self.state.borrow().active == self.tab
    }
    pub(super) fn closed(&self) -> bool {
        self.state.borrow().closed
    }
    pub(super) fn revision(&self) -> u64 {
        self.state.borrow().revision
    }
    pub(crate) fn switch(&self, command: &str) {
        let mut s = self.state.borrow_mut();
        if s.active != self.tab || s.closed {
            return;
        }
        s.transfer = None;
        s.active = self.tab.other();
        s.pending = (!command.is_empty()).then(|| command.to_owned());
        s.revision += 1;
        self.bump();
        if !s.started {
            s.started = true;
            self.open.notify_one();
        }
    }
    pub(crate) fn offer(&self, command: &str) -> String {
        self.state.borrow_mut().transfer = Some(command.to_owned());
        let destination = match self.tab.other() {
            Tab::Work => "Work",
            Tab::Agent => "Agent",
        };
        let name = command.split_whitespace().next().unwrap_or_default();
        format!("这是 {destination} 的命令，按 Enter 切到 {destination} 执行 {name}，Esc 取消")
    }

    pub(crate) fn confirming(&self) -> bool {
        self.state.borrow().transfer.is_some()
    }

    /// Only the immediately following Enter confirms. Any intervening
    /// key, pointer action or tab switch invalidates this command.
    pub(crate) fn confirm(&self, key: &str) -> bool {
        let command = self.state.borrow_mut().transfer.take();
        let Some(command) = command else {
            return false;
        };
        if matches_key(key, "enter") && !kiana_tui::keys::is_key_repeat(key) {
            self.switch(&command);
            return true;
        }
        matches_key(key, "escape") || matches_key(key, "ctrl+c")
    }

    pub(super) fn handle(&self, event: &Input) -> bool {
        if matches!(event, Input::Pointer(_)) {
            self.state.borrow_mut().transfer = None;
        }
        if let Input::Key(k) = event
            && (matches_key(k, "ctrl+tab")
                || matches_key(k, "f12")
                || matches_key(k, "ctrl+6")
                || matches!(k.as_str(), "\x1b[9;5u" | "\x1b[27;5;9~" | "\x1e"))
        {
            if !kiana_tui::keys::is_key_repeat(k) {
                self.switch("");
            }
            true
        } else {
            false
        }
    }
    pub(crate) fn command(&self, message: &mut String) -> Option<String> {
        let mut state = self.state.borrow_mut();
        if self.tab != state.active {
            return None;
        }
        if let Some(e) = state.failed.take() {
            *message = e;
        }
        state.pending.take()
    }
}

/// One synchronization cursor per running view. A pending change waits
/// for an in-flight request to settle. Never transfer credential stores or
/// silently point a PM at an identically named project-specific endpoint.
#[derive(Default)]
pub(crate) struct Navigation {
    pub(crate) link: Option<Link>,
    seen: u64,
    initialized: bool,
}
impl Navigation {
    pub(crate) async fn update(
        &mut self,
        session: &AgentSession,
        busy: bool,
        needs: usize,
        notice: &mut String,
    ) -> bool {
        let Some(link) = &self.link else { return false };
        let current = Selection::from_session(session);
        let pending = {
            let mut state = link.state.borrow_mut();
            let s = &mut state.status[link.tab as usize];
            let selection_changed = s.selected != current;
            if selection_changed || s.busy != busy || s.needs != needs {
                *s = Status {
                    busy,
                    needs,
                    selected: current.clone(),
                    caption: std::mem::take(&mut s.caption),
                };
                state.revision += 1;
                link.bump();
            }
            if selection_changed
                && (self.initialized || link.tab == state.startup)
                && let Some(chosen) = &current
                && state.choice.as_ref() != Some(chosen)
            {
                state.choice = Some(chosen.clone());
                state.generation += 1;
                self.seen = state.generation;
            }
            self.initialized = true;
            if !busy && self.seen != state.generation {
                self.seen = state.generation;
                state
                    .choice
                    .clone()
                    .filter(|next| current.as_ref() != Some(next))
            } else {
                None
            }
        };
        if let Some(choice) = pending {
            let local = session
                .model_runtime()
                .get_model(&choice.provider, &choice.id)
                .filter(|m| m.base_url == choice.endpoint);
            if let Some(model) = local {
                if let Err(error) = session
                    .set_model_with_thinking(
                        model,
                        choice.level,
                        kiana_session::agent_session::ModelMutationOptions {
                            persist: Some(false),
                        },
                    )
                    .await
                {
                    *notice = format!("模型同步未生效 · {error}");
                }
            } else {
                *notice = "另一标签选择的渠道或地址在这里不可用，请检查 /model。".into()
            }
            // Do not echo a local clamp as another explicit user choice.
            link.state.borrow_mut().status[link.tab as usize].selected =
                Selection::from_session(session);
            return true;
        }
        false
    }
}

pub(crate) async fn run<A, B>(
    first: Tab,
    inline: bool,
    initial: impl FnOnce(Screen) -> A,
    mut companion: impl FnMut(Screen) -> B,
) -> io::Result<i32>
where
    A: Future<Output = io::Result<i32>>,
    B: Future<Output = io::Result<i32>>,
{
    let link = Link::new(first);
    let mut screen = Screen::open(inline);
    let result = {
        let main = initial(screen.child(link.clone()));
        let other = async {
            loop {
                link.open.notified().await;
                if link.state.borrow().closed {
                    return Ok(0);
                }
                match companion(screen.child(link.sibling())).await {
                    Ok(code) => return Ok(code),
                    Err(error) => {
                        screen.clear_session_view(first.other());
                        let mut s = link.state.borrow_mut();
                        if s.closed {
                            return Err(error);
                        }
                        // A busy writer lease should not kill a running task.
                        // A later switch retries after that lease is released.
                        s.active = first;
                        s.started = false;
                        s.revision += 1;
                        s.failed = Some(format!("无法打开另一标签 · {error}"));
                        s.pending = None;
                        link.bump();
                    }
                }
            }
        };
        tokio::pin!(main, other);
        let result = tokio::select! {
            result=&mut main=>{
                let started=link.state.borrow().started;
                link.state.borrow_mut().closed=true;
                link.bump();
                if started {let _=tokio::time::timeout(Duration::from_secs(5),&mut other).await;}
                result
            }
            result=&mut other=>{
                link.state.borrow_mut().closed=true;
                link.bump();
                let _=tokio::time::timeout(Duration::from_secs(5),&mut main).await;
                result
            }
        };
        result
    };
    screen.drain().await;
    result
}
