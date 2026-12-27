//! Modal provider setup. Requests run outside the input loop. Backing out
//! drops the in-memory credential and aborts any in-flight request.
use super::*;
use kiana_config::models::remote_catalog::{UpstreamListing, inspect_upstream};
use std::path::PathBuf;
use tokio::task::JoinHandle;

mod fields;
mod render;
mod storage;
use fields::{APIS, Row};

pub(super) const ADD: &str = "@add-upstream";

#[derive(serde::Deserialize)]
struct Preset {
    name: String,
    id: String,
    url: String,
    api: String,
    #[serde(default)]
    local: bool,
    #[serde(default)]
    account: Option<String>,
}

fn presets() -> &'static [Preset] {
    static DATA: std::sync::LazyLock<Vec<Preset>> = std::sync::LazyLock::new(|| {
        let json =
            kiana_json::parse_native(include_str!("presets.json")).expect("valid preset JSON");
        serde_json::from_value(json).expect("typed upstream presets")
    });
    &DATA
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Page {
    Presets,
    Connect,
    Models,
    Detail,
    Confirm,
    Delete,
}

pub(super) struct Wizard {
    directory: PathBuf,
    saved: Vec<String>,
    hosted: bool,
    accounts: Vec<(&'static Preset, kiana_ai::auth::login::LoginMethod)>,
    original: Value,
    previous: Option<String>,
    checked: Option<(String, String, String, bool)>,
    page: Page,
    focus: usize,
    row: usize,
    name: Editor,
    url: Editor,
    protocol: String,
    no_key: bool,
    secret: account::Account,
    models: Vec<Row>,
    editing: Option<Editor>,
    job: Option<JoinHandle<Result<UpstreamListing, String>>>,
    error: String,
}

impl Drop for Wizard {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort()
        }
    }
}

impl Wizard {
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.job.as_ref().map(|_| now + Duration::from_millis(25))
    }

    pub(super) fn failed_login(&mut self, message: &str) {
        self.error = message.to_owned();
    }

    fn new(session: &AgentSession) -> Result<Self, String> {
        let directory = storage::directory(session)?;
        let saved = storage::names(&directory);
        Ok(Self {
            directory,
            saved,
            accounts: presets()
                .iter()
                .filter_map(|preset| {
                    let id = preset.account.as_deref()?;
                    let method = session.model_runtime().provider_login_method(id);
                    method.interactive().then_some((preset, method))
                })
                .collect(),
            hosted: session.model_runtime().get_provider("kiana").is_some()
                && kiana_config::cloud::has_device_session(),
            original: json!({}),
            previous: None,
            checked: None,
            page: Page::Presets,
            focus: 0,
            row: 0,
            name: Editor::default(),
            url: Editor::default(),
            protocol: APIS[0].0.into(),
            no_key: false,
            secret: Default::default(),
            models: vec![],
            editing: None,
            job: None,
            error: String::new(),
        })
    }

    /// A preset may offer native login only as long as its destination
    /// and protocol are unmodified. Edited gateways keep their own key.
    fn login_button(&self) -> Option<(&'static str, &'static str)> {
        if self.previous.is_some() || self.no_key || self.secret.key.is_some() {
            return None;
        }
        self.accounts.iter().find_map(|(p, method)| {
            let id = p.account.as_deref()?;
            (self.name.text == p.id && self.url.text == p.url && self.protocol == p.api)
                .then_some((id, method.label()))
        })
    }

    fn saved_start(&self) -> usize {
        6 + usize::from(self.login_button().is_some())
    }

    fn identity(&self) -> (String, String, String, bool) {
        (
            self.name.text.trim().to_owned(),
            self.url.text.trim().to_owned(),
            self.protocol.clone(),
            self.no_key,
        )
    }
    fn go(&mut self, page: Page, focus: usize) {
        self.page = page;
        self.focus = focus;
        self.editing = None;
    }
    fn move_by(&mut self, forward: bool) {
        let count = match self.page {
            Page::Presets => presets().len() + usize::from(self.hosted),
            Page::Confirm => 5,
            Page::Connect => {
                if self.previous.is_some() {
                    8
                } else {
                    self.saved_start() + self.saved.len() + usize::from(self.hosted)
                }
            }
            Page::Models => self.models.len(),
            Page::Detail => 7,
            _ => return,
        };
        if self.page == Page::Presets && count > 0 {
            self.focus = if forward {
                (self.focus + 1) % count
            } else {
                (self.focus + count - 1) % count
            };
            return;
        }
        let mut next = self.focus;
        loop {
            let candidate = if forward {
                next.saturating_add(1).min(count.saturating_sub(1))
            } else {
                next.saturating_sub(1)
            };
            if candidate == next {
                break;
            }
            next = candidate;
            if self.page != Page::Connect
                || !((next == 4 && self.no_key) || (next == 0 && self.previous.is_some()))
            {
                self.focus = next;
                break;
            }
        }
    }

    async fn probe(&mut self, ui: &Ui) -> Result<(), String> {
        self.check_target(&ui.session)?;
        let settings = ui.local_settings()?;
        let (name, url, api, _) = self.identity();
        if url.is_empty() {
            self.focus = 1;
            return Err("请填写服务地址。".into());
        }
        let key = self.key_for_probe(&settings).await?;
        let timeout = self.original["providers"][&name]["timeoutMs"].as_u64();
        self.job = Some(tokio::spawn(async move {
            inspect_upstream(&name, &api, &url, key.as_deref(), timeout)
                .await
                .map_err(model_catalog::probe_error)
        }));
        Ok(())
    }

    pub(super) async fn poll(&mut self) -> bool {
        if !self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            return false;
        }
        match self.job.take().unwrap().await {
            Ok(Ok(listing)) if !listing.models.is_empty() => {
                self.url = Editor::new(listing.base_url);
                let old: std::collections::HashMap<_, _> = self
                    .models
                    .iter()
                    .filter(|m| m.selected)
                    .map(|m| (m.id(), &m.value))
                    .collect();
                self.models = listing
                    .models
                    .into_iter()
                    .map(|offered| {
                        let previous = old.get(offered.id.as_str()).copied();
                        Row::offered(offered, &self.protocol, previous, self.previous.is_none())
                    })
                    .collect();
                self.checked = Some(self.identity());
                self.go(Page::Models, 0);
            }
            Ok(Ok(_)) => self.error = "已连接，上游未提供任何模型。".into(),
            Ok(Err(err)) => self.error = err,
            Err(_) => self.error = "连接任务已中断。".into(),
        }
        true
    }

    async fn connect(&mut self, ui: &Ui, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        if self.focus == 2 && (is("right") || is("left") || key == " ") {
            self.protocol = fields::next_api(&self.protocol, !is("left")).into();
        } else if self.focus == 3 && (is("right") || is("left") || key == " ") {
            self.no_key = !self.no_key;
            self.secret = Default::default();
            self.checked = None;
        } else if is("enter") {
            match self.focus {
                5 => self.probe(ui).await?,
                6 if self.previous.is_some() => {
                    if self.checked.as_ref() != Some(&self.identity()) {
                        return Err("连接信息已变化，请先测试连接。".into());
                    }
                    if self.models.is_empty() {
                        return Err("请先测试连接并获取模型。".into());
                    }
                    self.go(Page::Models, 0)
                }
                7 if self.previous.is_some() => self.go(Page::Delete, 0),
                i if i >= self.saved_start() => self.open_existing(i - self.saved_start())?,
                _ => self.move_by(true),
            }
        } else {
            match self.focus {
                0 if self.previous.is_none() => self.name.key(key),
                1 => self.url.key(key),
                4 if !self.no_key => {
                    self.checked = None;
                    self.secret.update_key(key)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn edit(&mut self, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        let model = &mut self.models[self.row];
        if let Some(input) = &mut self.editing {
            if is("enter") {
                model.edit(self.focus, input.text.trim())?;
                self.editing = None;
            } else {
                input.key(key);
            }
        } else if (is("enter") || is("left") || is("right") || key == " ")
            && !model.toggle(self.focus, !is("left"))
        {
            self.editing = Some(Editor::new(model.display(self.focus)));
        }
        Ok(())
    }

    fn back(&mut self) -> bool {
        if let Some(job) = self.job.take() {
            job.abort();
            return false;
        }
        if self.editing.take().is_some() {
            return false;
        }
        match self.page {
            Page::Presets => return true,
            Page::Connect if self.previous.is_none() => self.go(Page::Presets, 0),
            Page::Connect => return true,
            Page::Models | Page::Delete => self.go(Page::Connect, 5),
            Page::Detail | Page::Confirm => self.go(Page::Models, self.row),
        }
        false
    }

    async fn handle(&mut self, ui: &mut Ui, key: &str) -> Result<bool, String> {
        self.error.clear();
        let is = |s| matches_key(key, s);
        if is("escape") || is("ctrl+c") {
            return Ok(self.back());
        }
        if self.job.is_some() {
            return Ok(false);
        }
        if self.editing.is_none() && (is("tab") || is("shift+tab") || is("up") || is("down")) {
            self.move_by(is("tab") || is("down"));
            return Ok(false);
        }
        match self.page {
            Page::Presets if is("enter") => {
                let preset = &presets()[self.focus];
                let custom = preset.id.is_empty();
                self.name = Editor::new(&preset.id);
                self.url = Editor::new(&preset.url);
                self.protocol.clone_from(&preset.api);
                self.no_key = preset.local;
                self.secret = Default::default();
                self.checked = None;
                self.go(
                    Page::Connect,
                    if custom {
                        0
                    } else if self.no_key {
                        5
                    } else if self.login_button().is_some() {
                        6
                    } else {
                        4
                    },
                );
                if self.no_key {
                    self.probe(ui).await?;
                }
            }
            Page::Presets if !key.chars().all(char::is_control) => {
                self.go(Page::Connect, 0);
                self.connect(ui, key).await?;
            }
            Page::Presets => {}
            Page::Connect => self.connect(ui, key).await?,
            Page::Models if is("ctrl+s") => {
                if !self.models.iter().any(|m| m.selected) {
                    return Err("请至少勾选一个模型。".into());
                }
                if let Some(i) = self
                    .models
                    .iter()
                    .position(|m| m.selected && m.needs_context())
                {
                    self.row = i;
                    self.go(Page::Confirm, 1);
                } else {
                    self.persist(ui, false).await?;
                    return Ok(true);
                }
            }
            Page::Models if key == " " => self.models[self.focus].selected ^= true,
            Page::Models if is("enter") || is("right") => {
                self.row = self.focus;
                self.go(Page::Detail, 0)
            }
            Page::Models if is("ctrl+a") => {
                let select = self.models.iter().any(|v| !v.selected);
                for row in &mut self.models {
                    row.selected = select;
                }
            }
            Page::Detail => self.edit(key)?,
            Page::Confirm if key.eq_ignore_ascii_case("y") || is("enter") => {
                if self.focus == 4 && is("enter") {
                    self.go(Page::Detail, 1);
                    self.editing = Some(Editor::default());
                } else {
                    let amount = ["32768", "131072", "200000", "1000000", "131072"][self.focus];
                    for m in self
                        .models
                        .iter_mut()
                        .filter(|m| m.selected && m.needs_context())
                    {
                        m.edit(1, amount)?;
                    }
                    self.persist(ui, false).await?;
                    return Ok(true);
                }
            }
            Page::Delete if key.eq_ignore_ascii_case("y") => {
                self.persist(ui, true).await?;
                return Ok(true);
            }
            Page::Delete => return Ok(self.back()),
            _ => {}
        }
        Ok(false)
    }
}

impl Ui {
    pub(super) fn add_upstream(&mut self) -> Result<(), String> {
        self.local_settings()?;
        let wizard = Wizard::new(&self.session)?;
        self.close_picker();
        self.upstream = Some(wizard);
        Ok(())
    }

    pub(super) async fn upstream_input(&mut self, key: &str) {
        let Some(mut wizard) = self.upstream.take() else {
            return;
        };
        if wizard.page == Page::Connect
            && wizard.focus == 6
            && wizard.job.is_none()
            && matches_key(key, "enter")
            && let Some((id, _)) = wizard.login_button()
        {
            match self.authorize(id) {
                Ok(()) => self.account.resume = Some(Box::new(wizard)),
                Err(reason) => {
                    wizard.error = reason;
                    self.upstream = Some(wizard);
                }
            }
            return;
        }
        let hosted_row = match wizard.page {
            Page::Presets => wizard.focus == presets().len(),
            Page::Connect => wizard.focus == wizard.saved_start() + wizard.saved.len(),
            _ => false,
        };
        if hosted_row
            && wizard.previous.is_none()
            && wizard.hosted
            && matches_key(key, "enter")
            && wizard.job.is_none()
        {
            if let Err(reason) = self.model("refresh kiana").await {
                self.notice = reason
            }
            return;
        }
        match wizard.handle(self, key).await {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => wizard.error = error,
        }
        self.upstream = Some(wizard);
    }
}
