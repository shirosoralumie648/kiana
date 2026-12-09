//! In-place model setup using the session's model and credential runtime.

use std::{cell::RefCell, rc::Rc, time::Duration};

use kiana_ai::auth::types::{
    AuthError, AuthEvent, AuthInteraction, AuthPrompt, AuthPromptRequest, AuthType,
};
use kiana_ai::models::ModelsRefreshOptions;
use kiana_ai::types::Model;
use kiana_ai::utils::abort::AbortScope;
use kiana_session::agent_session::ModelMutationOptions;
use kiana_tui::keys::{decode_printable_key, parse_key};
use kiana_tui::stdin::{BRACKETED_PASTE_END, BRACKETED_PASTE_START};
use kiana_tui::theme::theme_tokens::ThemeColor;
use kiana_tui::tui::{CURSOR_MARKER, Component};
use tokio::sync::{mpsc, oneshot};
use unicode_segmentation::UnicodeSegmentation;

use crate::cockpit::bottom_pane::{BottomMode, heading};
use crate::cockpit::fit_line;
use crate::components::oauth_selector::AuthSelectorMethod;
use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::InteractiveMode;

#[path = "cockpit_first_run_ollama.rs"]
mod ollama;
use ollama::{
    DEFAULT_OLLAMA_CONTEXT_WINDOW, OLLAMA_PROVIDER, is_loopback_endpoint, local_model_names,
    ollama_config, ollama_max_tokens, persist_ollama_model, probe_ollama_context_window,
};

enum SetupChoice {
    Model(usize),
    Local,
    Login,
    Later,
}

impl InteractiveMode {
    pub(in crate::interactive_mode) async fn run_cockpit_first_run(&mut self) {
        if self.settings_manager().load_policy().read_only
            || std::env::var("KIANA_FIRST_RUN").is_ok_and(|value| value == "off")
        {
            return;
        }
        let session = self.session();
        let runtime = session.model_runtime();
        let model = session.model();
        let ready = !crate::interactive_mode::is_unknown_model(model.as_ref())
            && model.as_ref().is_some_and(|m| {
                runtime.has_configured_auth(&m.provider)
                    || (is_loopback_endpoint(&m.base_url)
                        && runtime.get_model(&m.provider, &m.id).is_some())
            });
        if ready {
            return;
        }
        let session_id = session.session_id();
        while let Some((model, persist)) = self.choose_setup_model().await {
            if self.session().session_id() != session_id {
                break;
            }
            let opts = ModelMutationOptions {
                persist: Some(persist),
            };
            if session.set_model(model, opts).await.is_ok() {
                if persist {
                    self.settings_manager().flush().await;
                }
                self.update_available_provider_count();
                self.inner.borrow().footer.borrow_mut().invalidate();
                break;
            }
            self.show_setup_warning(MessageKey::CockpitSetupFailed);
        }
        self.inner
            .borrow_mut()
            .render_core_host
            .bottom_slots
            .first_run
            .take();
        self.show_top_extension_dialog();
    }

    async fn choose_setup_model(&mut self) -> Option<(Model, bool)> {
        loop {
            let models = self.session().model_runtime().get_available_snapshot();
            let locale = self.bottom_locale();
            let mut choices: Vec<_> = models
                .iter()
                .enumerate()
                .map(|(i, m)| (model_label(m), SetupChoice::Model(i)))
                .collect();
            choices.extend([
                (
                    locale.format(MessageKey::CockpitSetupLocal, &[]),
                    SetupChoice::Local,
                ),
                (
                    locale.format(MessageKey::CockpitSetupLogin, &[]),
                    SetupChoice::Login,
                ),
                (
                    locale.format(MessageKey::CockpitSetupLater, &[]),
                    SetupChoice::Later,
                ),
            ]);
            let title = locale.format(MessageKey::CockpitSetupTitle, &[]);
            match self.setup_choice(title, choices).await? {
                SetupChoice::Model(index) => return models.get(index).cloned().map(|m| (m, true)),
                SetupChoice::Local => {
                    let (local, names) = self.setup_ollama().await;
                    if let Some(model) = self.setup_choose_model(local).await {
                        return Some(self.finalize_ollama_model(model, &names).await);
                    }
                }
                SetupChoice::Login => {
                    let configured = self.setup_provider().await;
                    if let Some(model) = self.setup_choose_model(configured).await {
                        return Some((model, true));
                    }
                }
                SetupChoice::Later => return None,
            }
        }
    }

    async fn setup_choose_model(&mut self, models: Vec<Model>) -> Option<Model> {
        if models.is_empty() {
            return None;
        }
        let choices = models.into_iter().map(|m| (model_label(&m), m)).collect();
        let title = self
            .bottom_locale()
            .format(MessageKey::CockpitSetupTitle, &[]);
        self.setup_choice(title, choices).await
    }

    async fn setup_choice<T: 'static>(
        &mut self,
        title: String,
        options: Vec<(String, T)>,
    ) -> Option<T> {
        let (tx, rx) = oneshot::channel();
        let menu = SetupMenu {
            title,
            options,
            selected: 0,
            locale: self.bottom_locale(),
            sender: Some(tx),
        };
        self.mount_cockpit_input(BottomMode::FirstRun, Rc::new(RefCell::new(menu)));
        rx.await.ok().flatten()
    }

    fn show_setup_warning(&mut self, key: MessageKey) {
        self.show_warning(&self.bottom_locale().format(key, &[]));
    }

    async fn setup_provider(&mut self) -> Vec<Model> {
        let providers: Vec<_> = self
            .get_login_provider_options(Some(AuthType::ApiKey))
            .into_iter()
            .filter(|o| matches!(&o.method, Some(AuthSelectorMethod::ApiKey(a)) if a.has_login()))
            .map(|o| (o.name, o.id))
            .collect();
        if providers.is_empty() {
            self.show_setup_warning(MessageKey::CockpitSetupNoProvider);
            return Vec::new();
        }
        let title = self
            .bottom_locale()
            .format(MessageKey::CockpitSetupLogin, &[]);
        let Some(provider) = self.setup_choice(title, providers).await else {
            return Vec::new();
        };
        match self.login_from_setup(&provider).await {
            Some(models) if models.is_empty() => {
                self.show_setup_warning(MessageKey::CockpitSetupNoModels);
                models
            }
            Some(models) => models,
            None => Vec::new(),
        }
    }

    async fn login_from_setup(&mut self, provider: &str) -> Option<Vec<Model>> {
        let runtime = self.session().model_runtime().clone();
        let (sender, mut prompts) = mpsc::channel(1);
        let cancel = tokio_util::sync::CancellationToken::new();
        let interaction = SetupAuth {
            signal: AbortScope::from(cancel.clone()),
            sender,
        };
        let login = runtime.login(provider, AuthType::ApiKey, &interaction, Default::default());
        tokio::pin!(login);
        loop {
            tokio::select! {
                result = &mut login => {
                    if result.is_err() {
                        if !cancel.is_cancelled() {
                            self.show_setup_warning(MessageKey::CockpitSetupFailed);
                        }
                        return None;
                    }
                    break;
                }
                Some((request, responder)) = prompts.recv() => {
                    let answer = self.answer_setup_auth(request).await;
                    let cancelled = answer.is_none();
                    let _ = responder.send(answer);
                    if cancelled {
                        cancel.cancel();
                    }
                }
            }
        }
        let mut models = runtime.get_available_snapshot();
        models.retain(|m| m.provider == provider);
        if models.is_empty() {
            let options = ModelsRefreshOptions {
                providers: Some(vec![provider.to_owned()]),
                ..ModelsRefreshOptions::default()
            };
            let _ = tokio::time::timeout(Duration::from_secs(5), runtime.refresh(options)).await;
            models = runtime.get_available_snapshot();
            models.retain(|m| m.provider == provider);
        }
        Some(models)
    }

    async fn answer_setup_auth(&mut self, request: AuthPromptRequest) -> Option<String> {
        let prompt = self.ask_setup_auth(request.prompt);
        match request.signal {
            Some(signal) => tokio::select! {
                biased;
                _ = signal.cancelled() => None,
                answer = prompt => answer,
            },
            None => prompt.await,
        }
    }

    async fn ask_setup_auth(&mut self, prompt: AuthPrompt) -> Option<String> {
        let title = prompt.message().to_owned();
        if let AuthPrompt::Select { options, .. } = prompt {
            let choices = options.into_iter().map(|o| (o.label, o.id)).collect();
            return self.setup_choice(title, choices).await;
        }
        let (tx, rx) = oneshot::channel();
        let input = CredentialInput {
            title,
            locale: self.bottom_locale(),
            value: String::new(),
            sender: Some(tx),
        };
        self.mount_cockpit_input(BottomMode::FirstRun, Rc::new(RefCell::new(input)));
        rx.await.ok().flatten()
    }

    async fn setup_ollama(&mut self) -> (Vec<Model>, Vec<String>) {
        let names = local_model_names().await;
        if names.is_empty() {
            self.show_setup_warning(MessageKey::CockpitSetupNoLocal);
            return (Vec::new(), Vec::new());
        }
        let runtime = self.session().model_runtime().clone();
        let needs_register = runtime.get_provider(OLLAMA_PROVIDER).is_none()
            || names
                .iter()
                .any(|n| runtime.get_model(OLLAMA_PROVIDER, n).is_none());
        if needs_register {
            let specs: Vec<_> = names
                .iter()
                .map(|n| (n.as_str(), DEFAULT_OLLAMA_CONTEXT_WINDOW))
                .collect();
            if runtime
                .register_provider(OLLAMA_PROVIDER, ollama_config(&specs))
                .is_err()
            {
                self.show_setup_warning(MessageKey::CockpitSetupFailed);
                return (Vec::new(), Vec::new());
            }
        }
        let models = names
            .iter()
            .filter_map(|n| runtime.get_model(OLLAMA_PROVIDER, n))
            .collect();
        (models, names)
    }

    async fn finalize_ollama_model(&mut self, mut model: Model, names: &[String]) -> (Model, bool) {
        let ctx = probe_ollama_context_window(&model.id)
            .await
            .unwrap_or(DEFAULT_OLLAMA_CONTEXT_WINDOW);
        model.context_window = Some(ctx);
        model.max_tokens = Some(ollama_max_tokens(ctx));
        let specs: Vec<_> = names
            .iter()
            .map(|n| {
                (
                    n.as_str(),
                    if n == &model.id {
                        ctx
                    } else {
                        DEFAULT_OLLAMA_CONTEXT_WINDOW
                    },
                )
            })
            .collect();
        let runtime = self.session().model_runtime().clone();
        if !specs.is_empty() {
            let _ = runtime.register_provider(OLLAMA_PROVIDER, ollama_config(&specs));
            if let Some(updated) = runtime.get_model(OLLAMA_PROVIDER, &model.id) {
                model = updated;
            }
        }
        let path = self.settings_manager().agent_dir().join("models.json");
        let persisted = persist_ollama_model(&path, &model.id, ctx).await.is_ok();
        if !persisted {
            self.show_setup_warning(MessageKey::CockpitSetupFailed);
        }
        (model, persisted)
    }
}

fn model_label(model: &Model) -> String {
    format!("{} / {}", model.provider, model.id)
}

type AuthPromptReply = (AuthPromptRequest, oneshot::Sender<Option<String>>);

struct SetupAuth {
    signal: AbortScope,
    sender: mpsc::Sender<AuthPromptReply>,
}

#[async_trait::async_trait]
impl AuthInteraction for SetupAuth {
    fn signal(&self) -> &AbortScope {
        &self.signal
    }

    async fn prompt(&self, request: AuthPromptRequest) -> Result<String, AuthError> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .send((request, tx))
            .await
            .map_err(|_| AuthError::new("Login cancelled"))?;
        rx.await
            .ok()
            .flatten()
            .ok_or_else(|| AuthError::new("Login cancelled"))
    }

    fn notify(&self, _event: &AuthEvent) {}
}

struct SetupMenu<T> {
    title: String,
    options: Vec<(String, T)>,
    selected: usize,
    locale: Locale,
    sender: Option<oneshot::Sender<Option<T>>>,
}

impl<T: 'static> Component for SetupMenu<T> {
    fn render(&mut self, width: usize) -> Vec<String> {
        const VISIBLE_OPTIONS: usize = 5;
        let mut lines = vec![heading(&self.title, width, ThemeColor::DecisionAccent)];
        let offset = self.selected.saturating_sub(VISIBLE_OPTIONS - 1);
        for (i, (label, _)) in self
            .options
            .iter()
            .enumerate()
            .skip(offset)
            .take(VISIBLE_OPTIONS)
        {
            let marker = if i == self.selected { ">" } else { " " };
            lines.push(fit_line(&format!("{marker} {label}"), width));
        }
        let hint = self.locale.format(MessageKey::CockpitSetupSelect, &[]);
        lines.push(heading(&hint, width, ThemeColor::Muted));
        lines
    }

    fn handle_input(&mut self, data: &str) {
        if self.sender.is_none() {
            return;
        }
        let answer = match parse_key(data).as_deref() {
            Some("up") => {
                self.selected = self.selected.saturating_sub(1);
                return;
            }
            Some("down") => {
                let last = self.options.len().saturating_sub(1);
                self.selected = self.selected.saturating_add(1).min(last);
                return;
            }
            Some("escape" | "ctrl+c") => None,
            Some("enter") if !self.options.is_empty() => Some(self.options.remove(self.selected).1),
            _ => return,
        };
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(answer);
        }
    }

    fn handles_input(&self) -> bool {
        true
    }
}

struct CredentialInput {
    title: String,
    locale: Locale,
    value: String,
    sender: Option<oneshot::Sender<Option<String>>>,
}

impl Component for CredentialInput {
    fn render(&mut self, width: usize) -> Vec<String> {
        let count = self
            .value
            .graphemes(true)
            .count()
            .min(width.saturating_sub(3));
        let mask = "•".repeat(count);
        let hint = self
            .locale
            .format(MessageKey::CockpitSetupCredentialKeys, &[]);
        vec![
            heading(&self.title, width, ThemeColor::DecisionAccent),
            format!("{}{CURSOR_MARKER}", fit_line(&format!("> {mask}"), width)),
            heading(&hint, width, ThemeColor::Muted),
        ]
    }

    fn handle_input(&mut self, data: &str) {
        if self.sender.is_none() {
            return;
        }
        let answer = match parse_key(data).as_deref() {
            Some("escape" | "ctrl+c") => None,
            Some("enter") if !self.value.trim().is_empty() => {
                Some(std::mem::take(&mut self.value).trim().to_owned())
            }
            Some("backspace") => {
                if let Some((start, _)) = self.value.grapheme_indices(true).next_back() {
                    self.value.truncate(start);
                }
                return;
            }
            _ => {
                let decoded = decode_printable_key(data);
                let pasted = data
                    .strip_prefix(BRACKETED_PASTE_START)
                    .and_then(|s| s.strip_suffix(BRACKETED_PASTE_END));
                let text = pasted.map(str::trim).or(decoded.as_deref()).unwrap_or(data);
                if !text.chars().any(char::is_control)
                    && self.value.len().saturating_add(text.len()) <= 32 * 1024
                {
                    self.value.push_str(text);
                }
                return;
            }
        };
        self.value.clear();
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(answer);
        }
    }

    fn handles_input(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_run_api_key_is_never_rendered_and_is_delivered_on_enter() {
        let (sender, mut receiver) = oneshot::channel();
        let mut input = CredentialInput {
            title: "API key".into(),
            locale: Locale::En,
            value: String::new(),
            sender: Some(sender),
        };
        input.handle_input("\x1b[200~example-key\x1b[201~");
        assert!(!input.render(60).join("\n").contains("example-key"));
        assert!(receiver.try_recv().is_err());
        input.handle_input("\r");
        assert_eq!(
            receiver.try_recv().ok().flatten().as_deref(),
            Some("example-key")
        );
        assert!(input.value.is_empty());
    }
}
