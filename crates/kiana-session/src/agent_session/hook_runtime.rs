//! 会话内串行执行 hook 事件，并把运行状态和通知投递到会话订阅者。

use super::*;
use kiana_hooks::{HookHandlerConfig, HookMatcherGroup};

pub(super) type SessionEventListeners = Arc<Mutex<Vec<(u64, AgentSessionEventListener)>>>;

pub(crate) struct HookRuntime {
    pub(super) hook_runner: Mutex<Option<Arc<ConfiguredHookRunner>>>,
    pub(super) hook_turn: Mutex<HookTurnState>,
    hook_turn_lock: tokio::sync::Mutex<()>,
    listeners: SessionEventListeners,
}

// 配置热加载和回合入口仍可通过原字段名访问同一份状态。
impl std::ops::Deref for Core {
    type Target = HookRuntime;

    fn deref(&self) -> &Self::Target {
        &self.hook_runtime
    }
}

pub(super) struct ConfiguredHookRunner {
    runner: Arc<HookRunner>,
    configs: Vec<HooksConfig>,
}

pub(super) fn build_hook_runner(
    layers: &ConfigLayers,
    effective: &MergedConfig,
    settings: &SettingsManager,
    cwd: &str,
    audit: Arc<SessionHookAudit>,
) -> (Option<Arc<ConfiguredHookRunner>>, Vec<String>) {
    let (runner, diagnostics) = setup::build_hook_runner(layers, effective, settings, cwd, audit);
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
        configs.sort_by_key(|(priority, _)| *priority);
        Arc::new(ConfiguredHookRunner {
            runner,
            configs: configs.into_iter().map(|(_, config)| config).collect(),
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
        &self,
        input: &HookInput,
    ) -> Result<Option<HookOutcome>, kiana_hooks::HookError> {
        // 只在短同步锁里读取快照。异步锁串行化同一回合的读取、执行和写回。
        let turn_guard = self.hook_turn_lock.lock().await;
        let Some(configured) = lock(&self.hook_runner).clone() else {
            return Ok(None);
        };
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
        let outcome = configured
            .runner
            .run_event_with_state(input, &mut turn)
            .await;
        *lock(&self.hook_turn) = turn;
        drop(guard);
        drop(lifecycle);
        let outcome = outcome?;
        self.emit_notifications(&outcome);
        Ok(Some(outcome))
    }

    fn emit(&self, event: AgentSessionEvent) {
        dispatch_session_event(&self.listeners, event);
    }

    fn emit_notifications(&self, outcome: &HookOutcome) {
        let notify = |level: &str, message: String| {
            self.emit(AgentSessionEvent::HookNotification {
                message,
                level: level.to_owned(),
                hook_event: outcome.event.as_str().to_owned(),
            });
        };
        if !outcome.suppress_output {
            for message in &outcome.system_messages {
                notify("info", message.clone());
            }
        }
        for warning in &outcome.warnings {
            notify("warning", warning.clone());
        }
        if !outcome.continue_execution
            && let Some(reason) = &outcome.stop_reason
        {
            notify("info", format!("Hook stopped execution: {reason}"));
        }
    }
}

impl ConfiguredHookRunner {
    fn status_for(&self, input: &HookInput) -> Option<Option<String>> {
        let home = ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .find(|path| path.is_absolute());
        let roots = kiana_permissions::path_glob::GlobRoots {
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
