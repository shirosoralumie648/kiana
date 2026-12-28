//! 会话内串行执行 hook 事件，并把运行状态和通知投递到会话订阅者。

use super::*;
use kiana_ai::types::{SimpleStreamOptions, StreamOptions};
use kiana_config::models::resolver::find_exact_model_reference_match;
use kiana_policy::hooks::{
    HookHandlerConfig, HookMatcherGroup, HookRunRecord, PromptHookError, PromptHookExecutor,
    PromptHookFuture, PromptHookRequest, PromptHookResponse, PromptHookStatus,
    escape_additional_context,
};
use tokio::sync::{Notify, mpsc, watch};

pub(super) type SessionEventListeners = Arc<Mutex<Vec<(u64, AgentSessionEventListener)>>>;

const MAX_PENDING_REWAKES: usize = 100;
const PROMPT_HOOK_SYSTEM: &str = concat!(
    "Evaluate the hook using the supplied input. Return only a JSON object. ",
    "If the condition is met, return {\"ok\":true}. ",
    "Otherwise return {\"ok\":false,\"reason\":\"explain why\"}."
);
pub(super) const ASYNC_REWAKE_MESSAGE: &str = "hook-async-rewake";
type RewakeKey = (HookEvent, Option<String>, u64);
type AsyncCompletion = (
    Arc<CancellationToken>,
    HookRunRecord,
    Option<(Option<String>, u64)>,
);

#[derive(Default)]
pub(super) struct AsyncHookState {
    cancel: Arc<CancellationToken>,
    cancelled: bool,
    completions: Option<mpsc::UnboundedSender<AsyncCompletion>>,
    pending: VecDeque<(RewakeKey, CustomMessage)>,
    recent: VecDeque<RewakeKey>,
    pub(super) pending_state: Arc<pending_questions::PendingState>,
}

impl AsyncHookState {
    fn remember(&mut self, key: RewakeKey) {
        if self.recent.len() == MAX_PENDING_REWAKES {
            self.recent.pop_front();
        }
        self.recent.push_back(key);
    }
}

pub(crate) struct HookRuntime {
    pub(super) hook_runner: Mutex<Option<Arc<ConfiguredHookRunner>>>,
    pub(super) hook_turn: Mutex<HookTurnState>,
    hook_turn_lock: tokio::sync::Mutex<()>,
    listeners: SessionEventListeners,
    prompt_executor: OnceLock<Arc<dyn PromptHookExecutor>>,
    pub(super) async_hooks: Mutex<AsyncHookState>,
    lifetime: watch::Sender<Option<CancellationToken>>,
    pub(super) rewake_ready: Notify,
    pub(super) rewake_bound: OnceLock<()>,
    pub(super) rewake_pauses: std::sync::atomic::AtomicUsize,
    pub(super) startup_warned: std::sync::atomic::AtomicBool,
}

// 配置热加载和回合入口仍可通过原字段名访问同一份状态。
impl std::ops::Deref for Core {
    type Target = HookRuntime;

    fn deref(&self) -> &Self::Target {
        &self.hook_runtime
    }
}

impl Core {
    pub(super) fn bind_prompt_executor(&self) {
        self.hook_runtime
            .prompt_executor
            .get_or_init(|| Arc::new(SessionPromptHookExecutor(lock(&self.self_ref).clone())));
    }

    pub(super) fn bind_lifetime(&self, lifetime: &CancellationToken) {
        // The turn entry point binds the session lifetime before running its first hook.
        self.bind_prompt_executor();
        self.hook_runtime.bind_lifetime(lifetime);
    }
}

struct SessionPromptHookExecutor(Weak<Core>);

impl PromptHookExecutor for SessionPromptHookExecutor {
    fn execute(
        &self,
        request: PromptHookRequest,
    ) -> Result<(String, PromptHookFuture<'_>), PromptHookError> {
        let core = self
            .0
            .upgrade()
            .ok_or_else(|| PromptHookError::Model("session is no longer available".to_owned()))?;
        let runtime = core.model_runtime.clone();
        let model = match request.model {
            Some(reference) => {
                find_exact_model_reference_match(&reference, &runtime.get_models(None)).ok_or_else(
                    || PromptHookError::Model(format!("could not resolve model {reference:?}")),
                )?
            }
            None => core.current_model().ok_or_else(|| {
                PromptHookError::Model("the session has no current model".to_owned())
            })?,
        };
        let selected_model = model.id.clone();
        let signal = core.agent.signal().unwrap_or_default().child_token();
        let future: PromptHookFuture<'_> = Box::pin(async move {
            // The model runtime can start provider work in another task. Dropping the
            // request future on timeout or cancellation must also cancel that work.
            let _cancel_on_drop = signal.clone().drop_guard();
            let context = Context {
                system_prompt: Some(PROMPT_HOOK_SYSTEM.to_owned()),
                messages: vec![Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text(request.prompt),
                    timestamp: now_ms(),
                })],
                tools: None,
            };
            let options = SimpleStreamOptions {
                base: StreamOptions {
                    signal: Some(signal),
                    ..Default::default()
                },
                ..Default::default()
            };
            let response = runtime
                .complete_simple(&model, &context, options.into())
                .await;
            if response.stop_reason != StopReason::Stop {
                return Err(PromptHookError::Provider {
                    model: response.model,
                    message: response.error_message.unwrap_or_else(|| {
                        format!("model request ended with {:?}", response.stop_reason)
                    }),
                });
            }
            Ok(PromptHookResponse {
                model: response.model,
                text: content_text_assistant(&response.content, ""),
            })
        });
        Ok((selected_model, future))
    }

    fn status(&self, event: HookEvent, status: PromptHookStatus<'_>) {
        let Some(core) = self.0.upgrade() else { return };
        let hook_event = event.as_str().to_owned();
        let event = match status {
            PromptHookStatus::Started(status_message) => AgentSessionEvent::HookStarted {
                hook_event,
                status_message: status_message.map(str::to_owned),
            },
            PromptHookStatus::Finished => AgentSessionEvent::HookFinished { hook_event },
        };
        core.hook_runtime.emit(event);
    }
}

pub(super) struct ConfiguredHookRunner {
    runner: Arc<HookRunner>,
    configs: Vec<HooksConfig>,
    startup_warnings: Vec<String>,
}

pub(super) fn build_hook_runner(
    layers: &ConfigLayers,
    effective: &MergedConfig,
    settings: &SettingsManager,
    cwd: &str,
    audit: Arc<SessionHookAudit>,
    skill_hooks: &[(String, JsonValue)],
) -> (Option<Arc<ConfiguredHookRunner>>, Vec<String>) {
    let (runner, mut diagnostics) =
        setup::build_hook_runner(layers, effective, settings, cwd, audit, skill_hooks);
    let runner = runner.map(|runner| {
        // runner 目前只在结束时提供审计记录。状态文案取自同一份生效配置快照。
        let trusted = settings.is_project_trusted();
        let mut configs: Vec<_> = layers
            .layers()
            .iter()
            .filter_map(|layer| {
                let priority = match layer.source {
                    ConfigLayerSource::Local if trusted => HookSource::Local.priority(),
                    ConfigLayerSource::Project if trusted => HookSource::Project.priority(),
                    ConfigLayerSource::User => HookSource::User.priority(),
                    ConfigLayerSource::System
                    | ConfigLayerSource::Managed
                    | ConfigLayerSource::Enterprise => HookSource::Policy.priority(),
                    _ => return None,
                };
                let config = HooksConfig::from_settings(&layer.value).config;
                (!config.is_empty()).then_some((priority, config))
            })
            .collect();
        super::hooks::append_skill_hook_configs(effective, skill_hooks, &mut configs);
        configs.sort_by_key(|(priority, _)| *priority);
        let configs: Vec<HooksConfig> = configs.into_iter().map(|(_, config)| config).collect();
        let startup_warnings = super::hook_health::startup_script_warnings(&configs, cwd);
        diagnostics.extend(startup_warnings.iter().cloned());
        Arc::new(ConfiguredHookRunner {
            runner,
            configs,
            startup_warnings,
        })
    });
    (runner, diagnostics)
}

impl HookRuntime {
    pub(super) fn new(
        runner: Option<Arc<ConfiguredHookRunner>>,
        listeners: SessionEventListeners,
    ) -> Self {
        Self {
            hook_runner: Mutex::new(runner),
            hook_turn: Mutex::new(HookTurnState::new()),
            hook_turn_lock: tokio::sync::Mutex::new(()),
            listeners,
            prompt_executor: OnceLock::new(),
            async_hooks: Mutex::new(AsyncHookState::default()),
            lifetime: watch::channel(None).0,
            rewake_ready: Notify::new(),
            rewake_bound: OnceLock::new(),
            rewake_pauses: Default::default(),
            startup_warned: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub(super) fn has_tool_hooks(&self) -> bool {
        lock(&self.hook_runner).as_ref().is_some_and(|configured| {
            configured.configs.iter().any(|config| {
                [
                    HookEvent::PreToolUse,
                    HookEvent::PostToolUse,
                    HookEvent::PostToolUseFailure,
                ]
                .iter()
                .any(|event| !config.event_groups(*event).is_empty())
            })
        })
    }

    pub(super) async fn run_event(
        self: &Arc<Self>,
        input: &HookInput,
    ) -> Result<Option<HookOutcome>, kiana_policy::hooks::HookError> {
        // 只在短同步锁里读取快照。异步锁串行化同一回合的读取、执行和写回。
        let turn_guard = self.hook_turn_lock.lock().await;
        let Some(configured) = lock(&self.hook_runner).clone() else {
            return Ok(None);
        };
        if let Some(executor) = self.prompt_executor.get() {
            configured.runner.set_prompt_executor(executor);
        }
        let status = configured.status_for(input);
        let mut turn = *lock(&self.hook_turn);
        // 取消时先释放回合锁，再由守卫发送完成事件。
        let mut lifecycle = None;
        let guard = turn_guard;
        if let Some(status_message) = status {
            let hook_event = input.hook_event_name.as_str().to_owned();
            self.emit(AgentSessionEvent::HookStarted {
                hook_event: hook_event.clone(),
                status_message,
            });
            lifecycle = Some(HookLifecycle {
                runtime: self,
                hook_event,
            });
        }
        let completions = configured
            .has_async_hooks(input)
            .then(|| self.completion_sender())
            .flatten();
        let cancel = lock(&self.async_hooks).cancel.clone();
        let lifetime = self.lifetime.subscribe();
        let outcome = configured
            .runner
            .run_event_with_async_completion(
                input,
                &mut turn,
                || async_hook_cancelled(cancel.clone(), lifetime.clone()),
                {
                    let cancel = Arc::clone(&cancel);
                    move |record: HookRunRecord, rewake| {
                        if (rewake.is_some() || !record.warnings.is_empty())
                            && let Some(sender) = &completions
                        {
                            let _ = sender.send((Arc::clone(&cancel), record, rewake));
                        }
                    }
                },
            )
            .await;
        *lock(&self.hook_turn) = turn;
        drop(guard);
        drop(lifecycle);
        let outcome = outcome?;
        self.emit_notifications(&outcome, &configured.startup_warnings);
        Ok(Some(outcome))
    }

    fn emit(&self, event: AgentSessionEvent) {
        dispatch_session_event(&self.listeners, event);
    }

    pub(super) fn bind_lifetime(&self, lifetime: &CancellationToken) {
        self.lifetime.send_if_modified(|current| {
            if current.is_some() {
                return false;
            }
            *current = Some(lifetime.clone());
            true
        });
    }

    pub(super) fn cancel_async_hooks(&self) {
        let mut state = lock(&self.async_hooks);
        state.cancelled = true;
        let cancel = Arc::clone(&state.cancel);
        state.pending.clear();
        state.recent.clear();
        drop(state);
        cancel.cancel();
    }

    pub(super) fn begin_async_hooks(&self) {
        let mut state = lock(&self.async_hooks);
        if state.cancelled {
            state.cancel = Arc::default();
            state.cancelled = false;
        }
    }

    pub(super) fn take_rewakes(&self, limit: usize) -> Vec<(HookEvent, CustomMessage)> {
        let mut state = lock(&self.async_hooks);
        if state.cancelled || self.is_closed() {
            return Vec::new();
        }
        let count = state.pending.len().min(limit);
        let mut messages = Vec::with_capacity(count);
        while messages.len() < count
            && let Some((key, message)) = state.pending.pop_front()
        {
            messages.push((key.0, message));
            state.remember(key);
        }
        messages
    }

    fn is_closed(&self) -> bool {
        self.lifetime
            .borrow()
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
    }

    #[expect(clippy::disallowed_methods, reason = "同步回调每 hook 至多一次")]
    fn completion_sender(self: &Arc<Self>) -> Option<mpsc::UnboundedSender<AsyncCompletion>> {
        let mut state = lock(&self.async_hooks);
        if self.is_closed() {
            return None;
        }
        if let Some(sender) = state.completions.as_ref().filter(|s| !s.is_closed()) {
            return Some(sender.clone());
        }
        let local = session_local_set()?;
        let (sender, mut receiver) = mpsc::unbounded_channel();
        state.completions = Some(sender.clone());
        drop(state);
        let weak = Arc::downgrade(self);
        let lifetime = self.lifetime.subscribe();
        local.spawn_local(async move {
            let closed = async_hook_lifetime_ended(lifetime);
            tokio::pin!(closed);
            loop {
                let completion = tokio::select! {
                    biased;
                    () = &mut closed => {
                        if let Some(runtime) = weak.upgrade() {
                            runtime.cancel_async_hooks();
                        }
                        break;
                    }
                    completion = receiver.recv() => completion,
                };
                let Some(completion) = completion else { break };
                let Some(runtime) = weak.upgrade() else { break };
                runtime.complete_async_hook(completion);
            }
        });
        Some(sender)
    }

    fn complete_async_hook(&self, (cancel, record, rewake): AsyncCompletion) {
        let mut warnings = record.warnings;
        let reminder = rewake.map(|(tool_use_id, identity)| {
            (
                (record.event, tool_use_id, identity),
                rewake_message(&record.stderr, &record.stdout),
            )
        });
        let (queued, overflow) = {
            let mut state = lock(&self.async_hooks);
            if state.cancelled || !Arc::ptr_eq(&cancel, &state.cancel) || self.is_closed() {
                return;
            }
            if let Some((key, message)) = reminder
                && !state.recent.contains(&key)
                && !state.pending.iter().any(|(pending, _)| pending == &key)
            {
                let mut overflow = false;
                if state.pending.len() == MAX_PENDING_REWAKES {
                    if let Some((oldest, _)) = state.pending.pop_front() {
                        state.remember(oldest);
                    }
                    overflow = true;
                }
                state.pending.push_back((key, message));
                (true, overflow)
            } else {
                (false, false)
            }
        };
        // 订阅者可能同步重入会话。发送前必须释放状态锁。
        if queued {
            self.rewake_ready.notify_one();
        }
        if overflow {
            warnings
                .push("Async hook rewake queue is full. Dropped the oldest reminder.".to_owned());
        }
        for message in warnings {
            if cancel.is_cancelled() || self.is_closed() {
                break;
            }
            self.emit(AgentSessionEvent::HookNotification {
                message,
                level: "warning".to_owned(),
                hook_event: record.event.as_str().to_owned(),
            });
        }
    }

    fn emit_notifications(&self, outcome: &HookOutcome, startup_warnings: &[String]) {
        let notify = |level: &str, message: String| {
            self.emit(AgentSessionEvent::HookNotification {
                message,
                level: level.to_owned(),
                hook_event: outcome.event.as_str().to_owned(),
            });
        };
        if !startup_warnings.is_empty()
            && !self
                .startup_warned
                .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            for message in startup_warnings {
                notify("warning", message.clone());
            }
        }
        if !outcome.suppress_output {
            for message in &outcome.system_messages {
                notify("info", message.clone());
            }
        }
        for warning in super::hook_health::warning_messages(
            &outcome.warnings,
            &outcome.runs,
            outcome.is_failure_blocked(),
        ) {
            notify("warning", warning);
        }
        if !outcome.continue_execution
            && let Some(reason) = &outcome.stop_reason
        {
            notify("info", format!("Hook stopped execution: {reason}"));
        }
    }
}

impl ConfiguredHookRunner {
    fn has_async_hooks(&self, input: &HookInput) -> bool {
        self.configs.iter().any(|config| {
            config
                .event_groups(input.hook_event_name)
                .iter()
                .filter(|group| matches_subject(group, input))
                .flat_map(|group| &group.hooks)
                .any(|hook| {
                    matches!(hook, HookHandlerConfig::Command(command) if command.is_async || command.async_rewake)
                })
        })
    }

    fn status_for(&self, input: &HookInput) -> Option<Option<String>> {
        let home = ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .find(|path| path.is_absolute());
        let roots = kiana_policy::path_glob::GlobRoots {
            workspace_root: Some(&self.runner.config().project_root),
            home: home.as_deref(),
        };
        let mut matching = self
            .configs
            .iter()
            .flat_map(|config| config.event_groups(input.hook_event_name))
            .filter(|group| matches_subject(group, input))
            .flat_map(|group| &group.hooks)
            .filter(|hook| !matches!(hook, HookHandlerConfig::Prompt(_)))
            .filter(|hook| {
                hook.if_condition().is_none_or(|condition| {
                    input.tool_name.as_deref().is_some_and(|name| {
                        condition.matches_with_roots(
                            name,
                            input.tool_input.as_ref().unwrap_or(&JsonValue::Null),
                            &roots,
                        )
                    })
                })
            })
            .peekable();
        matching.peek()?;
        Some(matching.find_map(|hook| hook.status_message().map(str::to_owned)))
    }
}

async fn async_hook_cancelled(
    cancel: Arc<CancellationToken>,
    lifetime: watch::Receiver<Option<CancellationToken>>,
) {
    tokio::select! {
        () = cancel.cancelled() => {},
        () = async_hook_lifetime_ended(lifetime) => {},
    }
}

async fn async_hook_lifetime_ended(mut lifetime: watch::Receiver<Option<CancellationToken>>) {
    loop {
        let lifetime_token = lifetime.borrow_and_update().clone();
        if let Some(token) = lifetime_token {
            token.cancelled().await;
            return;
        }
        if lifetime.changed().await.is_err() {
            return;
        }
    }
}

fn rewake_message(stderr: &str, stdout: &str) -> CustomMessage {
    let text = match (stderr.trim(), stdout.trim()) {
        ("", "") => "The background hook exited with status 2.",
        ("", stdout) => stdout,
        (stderr, _) => stderr,
    };
    let text = escape_additional_context(text);
    CustomMessage {
        role: kiana_session_core::messages::CustomRole::Custom,
        custom_type: ASYNC_REWAKE_MESSAGE.to_owned(),
        content: JsonValue::String(format!(
            "<system-reminder>\n<hook-async-rewake>\n{text}\n</hook-async-rewake>\n</system-reminder>"
        )),
        display: false,
        details: None,
        timestamp: now_ms() as f64,
    }
}

fn matches_subject(group: &HookMatcherGroup, input: &HookInput) -> bool {
    group
        .matcher
        .as_ref()
        .is_none_or(|matcher| matcher.matches(input.matcher_subject()))
}

struct HookLifecycle<'a> {
    runtime: &'a HookRuntime,
    hook_event: String,
}

impl Drop for HookLifecycle<'_> {
    fn drop(&mut self) {
        self.runtime.emit(AgentSessionEvent::HookFinished {
            hook_event: std::mem::take(&mut self.hook_event),
        });
    }
}

pub(super) fn dispatch_session_event(listeners: &SessionEventListeners, event: AgentSessionEvent) {
    let listeners = lock(listeners).clone();
    for (_id, listener) in listeners {
        listener(&event);
    }
}
