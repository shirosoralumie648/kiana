//! 命令面板的模型选择、思考级别、模型发现和预检。
//!
//! 面板通过同线程暂存槽接入宿主的 `ModelRuntime`，也可在 Tokio 中异步创建目录。
//! 输入处理只更新思考级别草稿或启动发现和预检，`update` 轮询结果并更新条目及状态文字。
//!
//! # 异步任务
//! `Pending` 持有单次结果的 `oneshot` 接收端及任务句柄。已有操作时吸收发现和预检按键，
//! 每次只等待一个任务。宿主提供 `Rc` 回调时在 `LocalSet` 上执行并通知重绘，否则使用
//! 当前 Tokio 运行时。任务提前退出时显示停止状态，面板销毁时中止仍等待的任务。

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use kiana_ai::models::thinking::{
    EXTENDED_THINKING_LEVELS, clamp_thinking_level, clamp_thinking_level_with_info,
    get_supported_thinking_levels,
};
use kiana_ai::types::{Model, ModelThinkingLevel};
use kiana_config::models::remote_catalog::{effective_thinking_budget, preflight_model};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_tui::keys::matches_key;
use kiana_tui::theme::ThemeColor;
use kiana_tui::tui::{Component, Focusable, MouseFocusTarget, TuiMouseEvent, TuiMouseEventResult};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::command_palette::{Action, Entry};
use super::{fit_line, paint_fg};
use crate::components::model_selector::{EffortChange, ModelSelectorComponent, ThinkingDraft};
use crate::workbench::operations::i18n::Locale;

struct StagedHost {
    runtime: ModelRuntime,
    requested: ModelThinkingLevel,
    on_update: Rc<dyn Fn()>,
}

thread_local! {
    static STAGED_HOST: RefCell<Option<StagedHost>> = const { RefCell::new(None) };
}

pub(crate) fn stage_model_manager_host(
    runtime: ModelRuntime,
    requested: ModelThinkingLevel,
    on_update: Rc<dyn Fn()>,
) {
    STAGED_HOST.with(|slot| {
        *slot.borrow_mut() = Some(StagedHost {
            runtime,
            requested,
            on_update,
        });
    });
}

fn take_staged_host() -> Option<StagedHost> {
    STAGED_HOST.with(|slot| slot.borrow_mut().take())
}

struct Update {
    runtime: Option<ModelRuntime>,
    entries: Vec<Entry>,
    status: Option<String>,
}

struct Pending {
    result: oneshot::Receiver<Update>,
    task: JoinHandle<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) struct ModelManager {
    locale: Locale,
    effort: ThinkingDraft,
    runtime: Option<ModelRuntime>,
    pending: Option<Pending>,
    status: Option<String>,
    on_update: Option<Rc<dyn Fn()>>,
}

impl ModelManager {
    pub(super) fn new(locale: Locale) -> Self {
        if let Some(host) = take_staged_host() {
            return Self::with_runtime(locale, host.runtime, host.requested, Some(host.on_update));
        }
        let mut manager = Self {
            locale,
            effort: ThinkingDraft {
                level: ModelThinkingLevel::default(),
                before_ultra: None,
            },
            runtime: None,
            pending: None,
            status: None,
            on_update: None,
        };
        let unavailable = manager
            .text("Unable to load the model catalog", "无法加载模型目录")
            .to_owned();
        manager.start(async move {
            match ModelRuntime::create(CreateModelRuntimeOptions::default()).await {
                Ok(runtime) => Update {
                    runtime: Some(runtime),
                    entries: Vec::new(),
                    status: None,
                },
                Err(_) => update_status(unavailable),
            }
        });
        manager
    }

    pub(crate) fn with_runtime(
        locale: Locale,
        runtime: ModelRuntime,
        requested: ModelThinkingLevel,
        on_update: Option<Rc<dyn Fn()>>,
    ) -> Self {
        Self {
            locale,
            effort: ThinkingDraft {
                level: requested,
                before_ultra: None,
            },
            runtime: Some(runtime),
            pending: None,
            status: None,
            on_update,
        }
    }

    fn start(&mut self, operation: impl Future<Output = Update> + Send + 'static) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (sender, result) = oneshot::channel();
        let task = if let Some(on_update) = self.on_update.clone() {
            tokio::task::spawn_local(async move {
                let _ = sender.send(operation.await);
                on_update();
            })
        } else {
            handle.spawn(async move {
                let _ = sender.send(operation.await);
            })
        };
        self.pending = Some(Pending { result, task });
        self.status = None;
    }

    pub(crate) fn update(&mut self, entries: &mut Vec<Entry>) -> bool {
        use oneshot::error::TryRecvError;
        let received = {
            let Some(pending) = &mut self.pending else {
                return false;
            };
            match pending.result.try_recv() {
                Ok(update) => Some(update),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Closed) => None,
            }
        };
        self.pending = None;
        let update = received.unwrap_or_else(|| {
            update_status(
                self.text("Model operation stopped", "模型操作已停止")
                    .to_owned(),
            )
        });
        let mut changed = update.runtime.is_some();
        if let Some(runtime) = update.runtime {
            self.runtime = Some(runtime);
        }
        self.status = update.status;
        for entry in update.entries {
            if !entries.iter().any(|current| current.action == entry.action) {
                entries.push(entry);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn handle_input(
        &mut self,
        input: &str,
        selected: Option<&Action>,
        query: &str,
    ) -> bool {
        if let Some(change) = EffortChange::from_key(input) {
            let model = model_reference(selected)
                .and_then(|(provider, id)| self.runtime.as_ref()?.get_model(provider, id));
            if let Some(model) = model {
                self.effort.level = clamp_thinking_level(&model, self.effort.level);
                change.apply(&mut self.effort, &get_supported_thinking_levels(&model));
            } else {
                change.apply(&mut self.effort, &EXTENDED_THINKING_LEVELS);
            }
            return true;
        }
        let discover = matches_key(input, "ctrl+d");
        if !discover && !matches_key(input, "ctrl+p") {
            return false;
        }
        if self.pending.is_some() {
            return true;
        }
        let Some(runtime) = self.runtime.clone() else {
            self.status = Some(
                self.text("Model catalog is unavailable", "模型目录不可用")
                    .into(),
            );
            return true;
        };
        let selected = model_reference(selected);
        if discover {
            let query = query.trim();
            let provider = if runtime.get_provider(query).is_some()
                || runtime.model_provider_config(query).is_some()
            {
                Some(query)
            } else {
                selected.map(|(provider, _)| provider)
            };
            if let Some(provider) = provider {
                self.discover(runtime, provider.to_owned());
            } else {
                self.status = Some(
                    self.text(
                        "Select a model or enter a provider ID",
                        "请选择模型或输入供应商 ID",
                    )
                    .into(),
                );
            }
        } else if let Some(model) =
            selected.and_then(|(provider, id)| runtime.get_model(provider, id))
        {
            self.preflight(runtime, model);
        } else {
            self.status = Some(
                self.text("Select a model to run preflight", "请选择要预检的模型")
                    .into(),
            );
        }
        true
    }

    fn discover(&mut self, runtime: ModelRuntime, provider: String) {
        let refreshed = self.text("models discovered", "个已发现模型");
        let offline = self.text("Offline cache", "离线缓存");
        self.start(async move {
            let discovery = match runtime.discover_models(&provider).await {
                Ok(discovery) => discovery,
                Err(error) => return update_status(error.to_string()),
            };
            let mut status = format!("{} {refreshed}", discovery.models.len());
            if discovery.offline {
                status.push_str(&format!(" · {offline}"));
            }
            let entries = runtime
                .get_models(Some(&provider))
                .into_iter()
                .map(|model| {
                    let reference = format!("{provider}/{}", model.id);
                    Entry {
                        action: Action::SelectModel {
                            reference: reference.clone(),
                            thinking: None,
                        },
                        label: model.name,
                        detail: reference,
                    }
                })
                .collect();
            Update {
                runtime: Some(runtime),
                entries,
                status: Some(status),
            }
        });
    }

    fn preflight(&mut self, runtime: ModelRuntime, model: Model) {
        let success = self.text("Preflight passed", "预检通过");
        let failed = self.text("Preflight failed", "预检失败");
        let requested = self.effort.level;
        self.start(async move {
            let result = preflight_model(&runtime, &model, requested, false).await;
            let effort = format_effort(
                result.requested_thinking,
                result.effective_thinking,
                result.budget_tokens,
            );
            let mut status = format!(
                "{} · {effort} · {} ms",
                if result.ok { success } else { failed },
                result.latency_ms
            );
            if let Some(error) = result.error.as_ref().or_else(|| result.warnings.first()) {
                status.push_str(&format!(" · {error}"));
            }
            update_status(status)
        });
    }

    pub(crate) fn source(&self, action: &Action) -> Option<String> {
        let (provider, id) = model_reference(Some(action))?;
        Some(
            self.runtime
                .as_ref()?
                .model_catalog_source(provider, id)
                .to_string(),
        )
    }

    pub(crate) fn detail(&self, selected: Option<&Action>) -> String {
        let model = model_reference(selected)
            .and_then(|(provider, id)| self.runtime.as_ref()?.get_model(provider, id));
        if let Some(model) = model {
            let effective = clamp_thinking_level_with_info(&model, self.effort.level).effective;
            let budget = effective_thinking_budget(&model, self.effort.level);
            format_effort(self.effort.level, effective, budget)
        } else {
            format!(
                "{} {}",
                self.text("Requested effort", "请求的思考档位"),
                effort_name(self.effort.level)
            )
        }
    }

    pub(crate) fn status(&self) -> Option<&str> {
        if self.pending.is_some() {
            Some(self.text("Working…", "处理中…"))
        } else {
            self.status.as_deref()
        }
    }

    pub(crate) fn requested_effort(&self) -> ModelThinkingLevel {
        self.effort.level
    }

    pub(crate) fn help(&self) -> &str {
        self.text(
            "Tab/Shift+Tab effort · Alt+U Ultra · Ctrl+D discover · Ctrl+P preflight",
            "Tab/Shift+Tab 思考档位 · Alt+U Ultra · Ctrl+D 发现 · Ctrl+P 预检",
        )
    }

    fn selector_help(&self) -> &str {
        self.text(
            "Ctrl+D discover · Ctrl+P preflight",
            "Ctrl+D 发现 · Ctrl+P 预检",
        )
    }

    fn text(&self, en: &'static str, zh: &'static str) -> &'static str {
        match self.locale {
            Locale::ZhCn => zh,
            Locale::En | Locale::Pseudo => en,
        }
    }
}

/// Unifies `/model` settings with live `ModelManager` catalog discovery and preflight.
pub(crate) struct CockpitModelSelector {
    selector: ModelSelectorComponent,
    manager: ModelManager,
    discovered: Vec<Entry>,
}

impl CockpitModelSelector {
    pub(crate) fn new(
        selector: ModelSelectorComponent,
        locale: Locale,
        runtime: ModelRuntime,
        requested: ModelThinkingLevel,
        request_render: Rc<dyn Fn()>,
    ) -> Self {
        Self {
            selector,
            manager: ModelManager::with_runtime(locale, runtime, requested, Some(request_render)),
            discovered: Vec::new(),
        }
    }

    pub(crate) fn dispose(&mut self) {
        self.manager.pending = None;
        self.selector.dispose();
    }

    fn selected_action(&mut self) -> Option<Action> {
        let model = self.selector.selected_model()?;
        let thinking = self.selector.selected_thinking_level();
        if let Some(level) = thinking {
            self.manager.effort.level = level;
        }
        Some(Action::SelectModel {
            reference: format!("{}/{}", model.provider, model.id),
            thinking,
        })
    }

    fn update_models(&mut self) {
        if self.manager.update(&mut self.discovered) {
            self.selector.reload_models();
        }
    }

    fn footer_lines(&self, width: usize, selected: Option<&Action>) -> Vec<String> {
        if width == 0 {
            return Vec::new();
        }
        let mut lines = Vec::new();
        if let Some(action) = selected {
            let detail = self.manager.detail(Some(action));
            let line = match self.manager.source(action) {
                Some(source) => format!("  [{source}] {detail}"),
                None => format!("  {detail}"),
            };
            lines.push(paint_fg(ThemeColor::Muted, &fit_line(&line, width)));
        }
        if let Some(status) = self.manager.status() {
            let line = format!("  {status}");
            lines.push(paint_fg(ThemeColor::Accent, &fit_line(&line, width)));
        }
        let help = format!("  {}", self.manager.selector_help());
        lines.push(paint_fg(ThemeColor::Dim, &fit_line(&help, width)));
        lines
    }
}

impl Component for CockpitModelSelector {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.update_models();
        let mut lines = self.selector.render(width);
        let selected = self.selected_action();
        let footer = self.footer_lines(width, selected.as_ref());
        if self.selector.has_bottom_border() && !lines.is_empty() {
            let insert_at = lines.len() - 1;
            lines.splice(insert_at..insert_at, footer);
        } else {
            lines.extend(footer);
        }
        lines
    }

    fn handle_input(&mut self, data: &str) {
        self.update_models();
        if matches_key(data, "ctrl+d") || matches_key(data, "ctrl+p") {
            let selected = self.selected_action();
            let query = self.selector.get_search_input().get_value().to_owned();
            if self.manager.handle_input(data, selected.as_ref(), &query)
                && let Some(on_update) = &self.manager.on_update
            {
                on_update();
            }
            return;
        }
        self.selector.handle_input(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        let address = self as *const Self as *const () as usize;
        self.selector.handle_mouse(event).map(|mut result| {
            if result.focus == Some(true) {
                result.focus_target = Some(MouseFocusTarget::Address(address));
            }
            result
        })
    }

    fn invalidate(&mut self) {
        self.selector.invalidate();
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        Some(self)
    }
}

impl Focusable for CockpitModelSelector {
    fn focused(&self) -> bool {
        self.selector.focused()
    }

    fn set_focused(&mut self, focused: bool) {
        self.selector.set_focused(focused);
    }
}

fn model_reference(action: Option<&Action>) -> Option<(&str, &str)> {
    match action? {
        Action::SelectModel { reference, .. } => reference.split_once('/'),
        _ => None,
    }
}

fn update_status(status: String) -> Update {
    Update {
        runtime: None,
        entries: Vec::new(),
        status: Some(status),
    }
}

fn effort_name(level: ModelThinkingLevel) -> &'static str {
    match level {
        ModelThinkingLevel::Off => "off",
        ModelThinkingLevel::Minimal => "minimal",
        ModelThinkingLevel::Low => "low",
        ModelThinkingLevel::Medium => "medium",
        ModelThinkingLevel::High => "high",
        ModelThinkingLevel::Xhigh => "xhigh",
        ModelThinkingLevel::Max => "max",
    }
}

fn format_effort(
    requested: ModelThinkingLevel,
    effective: ModelThinkingLevel,
    budget: Option<u64>,
) -> String {
    let mut label = format!("{} → {}", effort_name(requested), effort_name(effective));
    if let Some(budget) = budget {
        label.push_str(&format!(" · {budget} tokens"));
    }
    label
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;

    use kiana_ai::auth::types::CredentialStore;
    use kiana_config::auth::storage::{AuthStorage, auth_data_from_value};
    use kiana_config::models::runtime::ModelsPathOption;
    use kiana_session_core::virtual_models::VirtualModelDefinition;
    use serde_json::json;

    use super::*;
    use crate::components::model_selector::ModelSelectorSettings;
    use crate::render_core::i18n::{Translator, builtin_pack};

    async fn in_memory_runtime() -> ModelRuntime {
        ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(
                Arc::new(AuthStorage::in_memory(auth_data_from_value(json!({}))))
                    as Arc<dyn CredentialStore>,
            ),
            models_path: ModelsPathOption::Disabled,
            models_store: None,
            allow_model_network: false,
            ..Default::default()
        })
        .await
        .expect("in-memory model runtime")
    }

    #[test]
    fn displays_the_applied_effort_and_budget() {
        assert_eq!(
            format_effort(
                ModelThinkingLevel::Max,
                ModelThinkingLevel::High,
                Some(2048)
            ),
            "max → high · 2048 tokens"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn staged_host_uses_live_runtime_and_triggers_redraw_on_async_completion() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let runtime = in_memory_runtime().await;
                let redraws = Rc::new(Cell::new(0usize));
                let redraw_counter = Rc::clone(&redraws);
                stage_model_manager_host(
                    runtime.clone(),
                    ModelThinkingLevel::High,
                    Rc::new(move || redraw_counter.set(redraw_counter.get() + 1)),
                );
                let mut manager = ModelManager::new(Locale::En);
                assert_eq!(
                    manager.runtime.as_ref().map(ModelRuntime::identity),
                    Some(runtime.identity())
                );
                assert_eq!(manager.requested_effort(), ModelThinkingLevel::High);

                manager.start(async { update_status("Preflight passed · high → high".into()) });
                assert_eq!(manager.status(), Some("Working…"));
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                }
                assert_eq!(redraws.get(), 1);
                let mut entries = Vec::new();
                manager.update(&mut entries);
                assert_eq!(manager.status(), Some("Preflight passed · high → high"));
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn catalog_update_refreshes_the_borderless_picker_in_place() {
        tokio::task::LocalSet::new()
            .run_until(async {
                kiana_tui::theme::init_theme(Some("dark"), false);
                let runtime = in_memory_runtime().await;
                let add_model = |id: &str| {
                    runtime
                        .register_virtual_model(VirtualModelDefinition {
                            provider: "test-models".into(),
                            id: id.into(),
                            name: id.into(),
                            thinking_levels: None,
                            context_window: None,
                            max_tokens: None,
                            input: None,
                            route: None,
                        })
                        .unwrap()
                };
                add_model("remote-alpha");
                add_model("remote-bravo");
                let english = builtin_pack("en").unwrap();
                let selector = ModelSelectorComponent::with_model_settings(
                    Rc::new(|| {}),
                    None,
                    runtime.clone(),
                    Vec::new(),
                    Box::new(|| {}),
                    Some("remote".into()),
                    None,
                    ModelSelectorSettings {
                        translator: Translator::new(english.clone(), english),
                        thinking_for_model: Box::new(|_| ModelThinkingLevel::Off),
                        on_apply: Box::new(|_, _, _| {}),
                        terminal_rows: Box::new(|| 24),
                    },
                );
                let mut picker = CockpitModelSelector::new(
                    selector,
                    Locale::En,
                    runtime.clone(),
                    ModelThinkingLevel::Off,
                    Rc::new(|| {}),
                );
                picker.handle_input("\x1b[B");
                let selected = picker.selector.selected_model().expect("query results").id;
                add_model("remote-aardvark");
                picker.manager.start(async move {
                    Update {
                        runtime: Some(runtime),
                        entries: vec![],
                        status: None,
                    }
                });
                tokio::task::yield_now().await;

                let lines = picker.render(100);
                assert_eq!(picker.selector.get_search_input().get_value(), "remote");
                assert_eq!(picker.selector.selected_model().unwrap().id, selected);
                assert!(lines.iter().any(|line| line.contains("remote-aardvark")));
                assert!(lines.last().unwrap().contains("Ctrl+D discover"));
            })
            .await;
    }
}
