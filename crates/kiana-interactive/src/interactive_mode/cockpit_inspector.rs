//! Projections of the active session for the cockpit Inspector.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiana_agent_core::agent::Subscription;
use kiana_agent_core::{Agent, AgentContext, AgentEvent, AgentMessage};
use kiana_ai::types::Model;
use kiana_ai::utils::transcript::get_current_system_prompt;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::{FingerprintExpectation, SettingsManager, SettingsScope};
use kiana_session::agent_session::{AgentSession, AgentSessionEvent};
use kiana_session::cockpit_projection::{ContextControls, ContextXRay, ControlError};
use kiana_session::subagent::GraphRefresh;
use kiana_session::work_pm_v2::peek::WorkspaceRoot;
use kiana_session_core::work_protocol::foreground::{FocusResolution, WorkForegroundView};
use tokio_util::sync::CancellationToken;

use crate::cockpit::inspector_drawer::{
    ChangeRow, ContextAction, ContextChoice, ContextSummary, InspectorData, InspectorDrawer,
    InspectorView,
};
use crate::cockpit::settings::{
    OutputLanguageBinding, bind_output_language, normalize_output_language,
};
use crate::workbench::core::store::{ConnectionState, WorkbenchStore};
use crate::workbench::operations::i18n::MessageKey;

use super::super::commands::diff::{DiffFileStatus, collect_session_diff_async};
use super::super::{InteractiveMode, InteractiveModeInner};

#[path = "cockpit_inspector/context_files.rs"]
mod context_files;

#[derive(Default)]
pub(super) struct InspectorRuntime {
    context: Option<ObservedContext>,
    scope: Option<(String, PathBuf)>,
    refresh: Option<InspectorRefresh>,
}

struct ObservedContext {
    session_id: String,
    workspace: Option<Arc<WorkspaceRoot>>,
    controls: ContextControls,
    latest: Arc<Mutex<RequestObservation>>,
    usage: Subscription,
    _output_language: Rc<OutputLanguageBinding>,
}

impl Drop for ObservedContext {
    fn drop(&mut self) {
        self.controls.reset();
        self.usage.unsubscribe();
    }
}

#[derive(Default)]
struct RequestObservation {
    model: Option<Model>,
    tracked: Option<ContextXRay>,
    summary: Option<ContextSummary>,
    files: BTreeSet<String>,
}

struct InspectorRefresh {
    view: InspectorView,
    handle: RefreshHandle,
}

#[derive(Clone)]
struct RefreshHandle {
    finished: Rc<Cell<Option<Instant>>>,
    cancel: CancellationToken,
}

impl Drop for InspectorRefresh {
    fn drop(&mut self) {
        self.handle.cancel.cancel();
    }
}

impl InspectorRuntime {
    fn start_refresh(&mut self, view: InspectorView) -> Option<RefreshHandle> {
        if !matches!(view, InspectorView::Plan | InspectorView::Changes) {
            self.refresh = None;
            return None;
        }
        if self.refresh.as_ref().is_some_and(|refresh| {
            refresh.view == view
                && refresh
                    .handle
                    .finished
                    .get()
                    .is_none_or(|ended| ended.elapsed() < Duration::from_secs(1))
        }) {
            return None;
        }
        let handle = RefreshHandle {
            cancel: CancellationToken::new(),
            finished: Rc::new(Cell::new(None)),
        };
        self.refresh = Some(InspectorRefresh {
            view,
            handle: handle.clone(),
        });
        Some(handle)
    }
}

impl InteractiveMode {
    pub(crate) fn bind_cockpit_context(&self, session: &AgentSession) {
        let session_id = session.session_id();
        let mut inner = self.inner.borrow_mut();
        let runtime = &mut inner.status_line.inspector;
        if let Some(context) = &runtime.context
            && context.session_id == session_id
        {
            return;
        }
        let latest = Arc::new(Mutex::new(RequestObservation::default()));
        let agent = session.agent();
        let cwd = Arc::<Path>::from(PathBuf::from(session.session_manager().get_cwd()));
        let workspace = WorkspaceRoot::open(&cwd).ok().map(Arc::new);
        let controls = ContextControls::default();
        bind_request_observer(&agent, &latest, &controls, workspace.as_ref());
        bind_prompt_observer(&agent, &latest, cwd);
        let usage = bind_usage_observer(&agent, &latest);
        let output_language = bind_output_language_setting(session, self.downgrade());
        runtime.context = Some(ObservedContext {
            session_id,
            workspace,
            controls,
            latest,
            usage,
            _output_language: output_language,
        });
    }

    pub(in crate::interactive_mode) fn reset_cockpit_context(&self) {
        self.inner.borrow_mut().status_line.inspector.context = None;
        self.cockpit_drawer().borrow_mut().clear_context();
    }

    pub(in crate::interactive_mode) fn apply_cockpit_context_action(
        &mut self,
        drawer: &RefCell<InspectorDrawer>,
        action: ContextAction,
    ) {
        let session_id = self.session().session_id();
        let selected = drawer.borrow_mut().reveal_context_choice();
        let result = self
            .inner
            .borrow()
            .status_line
            .inspector
            .context
            .as_ref()
            .filter(|context| context.session_id == session_id)
            .map(|context| context.apply(action, selected));
        if let Some(Err(key)) = result {
            self.show_warning(&self.cockpit_locale().text(key));
        }
    }

    pub(in crate::interactive_mode) fn refresh_visible_cockpit_context(
        &mut self,
        event: &AgentSessionEvent,
    ) {
        if matches!(event, AgentSessionEvent::TurnEnd { .. })
            || matches!(
                event,
                AgentSessionEvent::MessageStart { message }
                    | AgentSessionEvent::MessageEnd { message }
                    if message.as_assistant().is_some()
            )
        {
            let drawer = self.cockpit_drawer();
            if self.cockpit_inspector_open() && drawer.borrow().view() == InspectorView::Context {
                self.refresh_cockpit_inspector(drawer);
                self.request_render();
            }
        }
    }

    pub(crate) fn refresh_cockpit_inspector(&self, drawer: Rc<RefCell<InspectorDrawer>>) {
        let session = self.session();
        let session_id = session.session_id();
        let cwd = PathBuf::from(session.session_manager().get_cwd());
        let refresh = {
            let mut inner = self.inner.borrow_mut();
            let mut drawer = drawer.borrow_mut();
            let view = drawer.view();
            let focused = (view == InspectorView::Acceptance)
                .then(|| focused_work(&inner.workbench_ui.store.borrow(), &session_id));
            let runtime = &mut inner.status_line.inspector;
            if runtime
                .scope
                .as_ref()
                .is_none_or(|scope| scope.0 != session_id || scope.1 != cwd)
            {
                runtime.scope = Some((session_id.clone(), cwd.clone()));
                runtime.refresh = None;
                drawer.graph = InspectorData::Unavailable;
                drawer.changes = InspectorData::Unavailable;
            }
            match view {
                InspectorView::Plan => drawer.plan = session.plan_state(),
                InspectorView::Changes => {
                    if matches!(drawer.changes, InspectorData::Unavailable) {
                        drawer.changes = InspectorData::Loading;
                    }
                }
                InspectorView::Acceptance => {
                    let (work, incomplete) = focused.unwrap_or_default();
                    drawer.work = work;
                    drawer.snapshot_incomplete = incomplete;
                    drawer.session_running = session.is_streaming();
                }
                InspectorView::Context => {
                    if let Some(context) = runtime
                        .context
                        .as_ref()
                        .filter(|context| context.session_id == session_id)
                        && let Ok(latest) = context.latest.lock()
                    {
                        drawer.update_context(
                            latest.summary.clone(),
                            &latest.files,
                            &context.controls.selection(),
                        );
                    } else {
                        drawer.clear_context();
                    }
                }
            }
            runtime.start_refresh(view).map(|handle| (view, handle))
        };
        let Some((view, RefreshHandle { cancel, finished })) = refresh else {
            return;
        };
        let mode = self.downgrade();
        let drawer = Rc::downgrade(&drawer);
        tokio::task::spawn_local(async move {
            match view {
                InspectorView::Plan => refresh_graph(&session, &drawer, &cancel).await,
                InspectorView::Changes => refresh_changes(&cwd, &drawer, &cancel).await,
                InspectorView::Acceptance | InspectorView::Context => return,
            }
            finished.set(Some(Instant::now()));
            if !cancel.is_cancelled()
                && let Some(inner) = mode.upgrade()
            {
                InteractiveMode { inner }.request_render();
            }
        });
    }
}

impl ObservedContext {
    fn apply(
        &self,
        action: ContextAction,
        selected: Option<(ContextChoice, bool)>,
    ) -> Result<(), MessageKey> {
        match (action, selected) {
            (ContextAction::Pin, Some((ContextChoice::File(path), pinned))) => {
                if !pinned
                    && self
                        .workspace
                        .as_ref()
                        .and_then(|root| context_files::read_pinned(root, &path))
                        .is_none()
                {
                    return Err(MessageKey::InspectorContextUnreadable);
                }
                self.controls.set_pin(path, !pinned)
            }
            (ContextAction::Exclude, Some((ContextChoice::Memory(id), excluded))) => {
                self.controls.set_memory_excluded(id, !excluded)
            }
            (ContextAction::Reset, _) => {
                self.controls.reset();
                Ok(())
            }
            _ => Ok(()),
        }
        .map_err(|error| match error {
            ControlError::Capacity => MessageKey::InspectorContextCapacity,
            ControlError::InvalidMemoryId => MessageKey::InspectorContextInvalidMemory,
        })
    }
}

fn bind_request_observer(
    agent: &Agent,
    latest: &Arc<Mutex<RequestObservation>>,
    controls: &ContextControls,
    workspace: Option<&Arc<WorkspaceRoot>>,
) {
    let observer = Arc::downgrade(latest);
    let workspace = workspace.map(Arc::downgrade);
    controls.bind(
        agent,
        move |path| {
            let root = workspace.as_ref()?.upgrade()?;
            context_files::read_pinned(&root, path)
        },
        move |report| {
            if let Some(latest) = observer.upgrade()
                && let Ok(mut capture) = latest.lock()
            {
                capture.tracked = Some(report);
            }
        },
    );

    let Some(previous) = agent.prepare_request() else {
        return;
    };
    let observer = Arc::downgrade(latest);
    agent.set_prepare_request(Some(Arc::new(move |request, signal| {
        let previous = previous.clone();
        let observer = observer.clone();
        Box::pin(async move {
            let model = request.model.clone();
            let update = previous(request, signal).await;
            if let Some(latest) = observer.upgrade()
                && let Ok(mut capture) = latest.lock()
            {
                capture.model = Some(
                    update
                        .as_ref()
                        .and_then(|update| update.model.clone())
                        .unwrap_or(model),
                );
                if update.is_none() {
                    capture.tracked = None;
                }
            }
            update
        })
    })));
}

fn bind_prompt_observer(agent: &Agent, latest: &Arc<Mutex<RequestObservation>>, cwd: Arc<Path>) {
    let observer = Arc::downgrade(latest);
    let previous = agent.transform_context();
    let convert = agent.convert_to_llm();
    // Use the request after the session has applied extensions and any explicit prompt override.
    agent.set_transform_context(Some(Arc::new(move |messages, signal| {
        let previous = previous.clone();
        let observer = observer.clone();
        let convert = convert.clone();
        let cwd = Arc::clone(&cwd);
        Box::pin(async move {
            let messages = match previous {
                Some(previous) => previous(messages, signal.clone()).await,
                None => messages,
            };
            if let Some(latest) = observer.upgrade()
                && !signal.as_ref().is_some_and(CancellationToken::is_cancelled)
                && let Some(model) = latest.lock().ok().and_then(|capture| capture.model.clone())
            {
                let llm = convert(messages.clone());
                let raw_system_prompt = get_current_system_prompt(&llm);
                let files = context_files::request_files(&llm, &cwd);
                let context = AgentContext {
                    messages: llm.into_iter().map(AgentMessage::Standard).collect(),
                    tools: None,
                };
                let mut report = ContextXRay::from_request(&context, &model);
                if let Ok(mut capture) = latest.lock() {
                    capture.files = files;
                    report.cache_ledger =
                        capture.tracked.as_ref().and_then(|view| view.cache_ledger);
                    capture.summary = Some(ContextSummary {
                        report,
                        raw_system_prompt,
                        has_cache_usage: false,
                    });
                }
            }
            messages
        })
    })));
}

fn bind_usage_observer(agent: &Agent, latest: &Arc<Mutex<RequestObservation>>) -> Subscription {
    let observer = Arc::downgrade(latest);
    agent.subscribe(Arc::new(move |event, _| {
        let observer = observer.clone();
        Box::pin(async move {
            if let AgentEvent::MessageEnd { message } = event
                && let Some(assistant) = message.as_assistant()
                && let Some(latest) = observer.upgrade()
                && let Ok(mut capture) = latest.lock()
                && let Some(mut tracked) = capture.tracked.take()
                && let Some(summary) = capture.summary.as_mut()
            {
                let usage = &assistant.usage;
                if usage.input > 0 || usage.cache_read > 0 || usage.cache_write > 0 {
                    tracked.apply_usage(usage);
                    summary.report.cache_hit_ratio = tracked.cache_hit_ratio;
                    summary.report.cache_ledger = tracked.cache_ledger;
                    summary.has_cache_usage = true;
                }
            }
        })
    }))
}

fn focused_work(store: &WorkbenchStore, session_id: &str) -> (Option<WorkForegroundView>, bool) {
    let Some(snapshot) = store
        .snapshot()
        .filter(|snapshot| snapshot.session_id == session_id)
    else {
        return (None, false);
    };
    let work = match &snapshot.focus {
        FocusResolution::Applied(focus) => snapshot
            .work_views
            .iter()
            .find(|work| work.work_uid == focus.work_uid),
        FocusResolution::None if snapshot.work_views.len() == 1 => snapshot.work_views.first(),
        _ => None,
    };
    (
        work.cloned(),
        snapshot.incomplete || store.connection() != ConnectionState::Current,
    )
}

async fn refresh_graph(
    session: &AgentSession,
    drawer: &std::rc::Weak<RefCell<InspectorDrawer>>,
    cancel: &CancellationToken,
) {
    let data = match session.work_graph_view() {
        Some(view) => tokio::select! {
            _ = cancel.cancelled() => return,
            result = view.refresh() => match result {
                Ok(GraphRefresh::Graph(graph)) => InspectorData::Ready(graph),
                Ok(GraphRefresh::Set(_)) => InspectorData::Unavailable,
                Err(error) => InspectorData::Failed(error.to_string()),
            },
        },
        None => InspectorData::Unavailable,
    };
    if !cancel.is_cancelled()
        && let Some(drawer) = drawer.upgrade()
    {
        drawer.borrow_mut().graph = data;
    }
}

async fn refresh_changes(
    cwd: &Path,
    drawer: &std::rc::Weak<RefCell<InspectorDrawer>>,
    cancel: &CancellationToken,
) {
    let data = match collect_session_diff_async(cwd, None, cancel).await {
        Ok(diff) => InspectorData::Ready(
            diff.files
                .into_iter()
                .map(|file| ChangeRow {
                    path: file.display_path(),
                    status: match file.status {
                        DiffFileStatus::Added => 'A',
                        DiffFileStatus::Modified => 'M',
                        DiffFileStatus::Deleted => 'D',
                        DiffFileStatus::Renamed => 'R',
                        DiffFileStatus::Untracked => '?',
                    },
                    added: file.added,
                    removed: file.removed,
                })
                .collect(),
        ),
        Err(error) => InspectorData::Failed(error.to_string()),
    };
    if !cancel.is_cancelled()
        && let Some(drawer) = drawer.upgrade()
    {
        drawer.borrow_mut().changes = data;
    }
}

fn bind_output_language_setting(
    session: &AgentSession,
    weak_mode: Weak<RefCell<InteractiveModeInner>>,
) -> Rc<OutputLanguageBinding> {
    let read_session = session.clone();
    let settings_manager = session.settings_manager();
    bind_output_language(
        Rc::new(move || normalize_output_language(&read_session.output_language())),
        Rc::new(move |raw| {
            let result = persist_output_language(&settings_manager, raw);
            report_output_language_result(&weak_mode, result.clone());
            result
        }),
    )
}

fn report_output_language_result(
    weak: &Weak<RefCell<InteractiveModeInner>>,
    result: Result<String, String>,
) {
    let Some(inner) = weak.upgrade() else {
        return;
    };
    let apply = move |mode: &mut InteractiveMode| {
        let translator = mode.inner.borrow().render_core_host.translator();
        match result {
            Ok(value) => {
                let message = translator.t("settings.output_language.status", &[("value", &value)]);
                mode.show_status(&message);
            }
            Err(error) => {
                let setting = translator.t("settings.item.output-language.label", &[]);
                let message = translator.t(
                    "settings.option.error",
                    &[("setting", &setting), ("error", &error)],
                );
                mode.show_error(&message);
            }
        }
    };
    let renderer_borrowed = match inner.try_borrow() {
        Ok(inner) => inner.renderer.try_borrow_mut().is_err(),
        Err(_) => true,
    };
    if renderer_borrowed {
        let weak = Weak::clone(weak);
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                let mut mode = InteractiveMode { inner };
                apply(&mut mode);
            }
        });
    } else {
        let mut mode = InteractiveMode { inner };
        apply(&mut mode);
    }
}

fn persist_output_language(
    settings_manager: &SettingsManager,
    raw: &str,
) -> Result<String, String> {
    let normalized = normalize_output_language(raw);
    let has_project_override = settings_manager
        .get_key_info("output_language", Some(SettingsScope::Project))
        .value
        .is_some();
    let scope = if has_project_override {
        SettingsScope::Project
    } else {
        SettingsScope::Global
    };
    settings_manager
        .set_value(
            scope,
            "output_language",
            serde_json::Value::String(normalized.clone()),
            &FingerprintExpectation::Any,
        )
        .map_err(|error| error.to_string())?;
    clear_session_output_language(settings_manager);
    Ok(normalized)
}

fn clear_session_output_language(settings_manager: &SettingsManager) {
    let (layers, _) = settings_manager.session_overrides_with_profile();
    let mut map = layers
        .into_iter()
        .find(|layer| layer.source == ConfigLayerSource::Session)
        .and_then(|layer| layer.value.as_object().cloned())
        .unwrap_or_default();
    if map.shift_remove("output_language").is_some() {
        if map.is_empty() {
            settings_manager.clear_session_layers();
        } else {
            settings_manager.push_session_layer(serde_json::Value::Object(map));
        }
    }
}

#[cfg(test)]
#[test]
fn output_language_setting_persists_through_settings_manager() {
    let manager = SettingsManager::in_memory(kiana_config::settings::Settings::default());
    manager.push_session_layer(serde_json::json!({"output_language": "en", "theme": "dark"}));
    assert_eq!(persist_output_language(&manager, "zh-cn").unwrap(), "zh-CN");
    assert_eq!(
        manager.get_global_settings().output_language.as_deref(),
        Some("zh-CN")
    );
    let resolved = manager.resolved();
    assert_eq!(
        resolved.origin("output_language"),
        Some(ConfigLayerSource::User)
    );
    assert_eq!(resolved.origin("theme"), Some(ConfigLayerSource::Session));
}
