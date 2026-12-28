//! 外部配置变更的会话侧应用：变更前 hooks、信任门、派生状态重建与事件通知。
//!
//! watcher 在会话线程的常驻 `LocalSet` 上运行（[`Core::start_config_watch`]）。
//! 变更先经过旧 runner 的 `ConfigChange` hooks，再通过信任门重载配置。
//! 重载成功后重建 hook runner、工作区配置层栈与配置快照，最后发出
//! [`AgentSessionEvent::ConfigChanged`]。
//!
//! effective env、profile 选择、权限引擎、工具表和 system prompt 在会话启动时确定。

use super::session_thread::session_local_set;
use super::*;
use kiana_config::settings::audit::{
    self, ACTOR_SESSION, AuditAction, AuditResult, ConfigAuditEntry,
};
use kiana_config::settings::watch::{ConfigChange, SettingsWatcher};
use kiana_policy::hooks::{HookDecision, POLICY_SETTINGS_SOURCE};

/// 可在运行期整体替换的配置快照（外部配置变更后重建）。
///
/// 不含 effective env、profile 选择与执行策略，这些不随热加载变化。
pub(super) struct ConfigSnapshot {
    pub(super) fingerprint: String,
    pub(super) origins: std::collections::BTreeMap<String, ConfigLayerSource>,
    pub(super) diagnostics: Vec<String>,
}

/// 配置来源对应的 `ConfigChange` hook stdin `source`。
fn config_change_source(scope: ConfigLayerSource) -> Option<&'static str> {
    match scope {
        ConfigLayerSource::System | ConfigLayerSource::Managed | ConfigLayerSource::Enterprise => {
            Some(POLICY_SETTINGS_SOURCE)
        }
        ConfigLayerSource::User => Some("user_settings"),
        ConfigLayerSource::Project => Some("project_settings"),
        ConfigLayerSource::Local => Some("local_settings"),
        _ => None,
    }
}

/// Deny 或 Ask 决策阻止配置应用，并向事件流提供原因。
fn config_change_block_reason(outcome: Option<&HookOutcome>) -> Option<String> {
    let outcome = outcome?;
    match outcome.decision {
        HookDecision::Deny => outcome.blocking_error().map(str::to_string),
        HookDecision::Ask => Some(
            outcome
                .reason
                .clone()
                .unwrap_or_else(|| "Blocked by hook".to_string()),
        ),
        HookDecision::Passthrough | HookDecision::Allow => None,
    }
}

impl Core {
    /// 在会话线程的常驻 `LocalSet` 上启动配置 watcher 与消费循环。
    ///
    /// 文件后端和 `LocalSet` 可用时，同步记录初始 key 快照。消费循环仅在处理变更时
    /// 升级 `Weak<Core>`。
    pub(super) fn start_config_watch(self: &Arc<Self>) {
        let Some(source) = self.settings_manager.watch_source() else {
            return;
        };
        let Some(local_set) = session_local_set() else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let cancel = self.config_watch_cancel.clone();
        let watcher = SettingsWatcher::start(&source.cwd, &source.agent_dir, &source.paths);
        local_set.spawn_local(watcher.run(tx, cancel.clone()));

        let weak = Arc::downgrade(self);
        local_set.spawn_local(async move {
            loop {
                let change = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return,
                    change = rx.recv() => change,
                };
                let Some(change) = change else { return };
                let Some(core) = weak.upgrade() else { return };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return,
                    () = core.apply_config_change(change) => {},
                }
            }
        });
    }

    async fn apply_config_change(&self, change: ConfigChange) {
        let Some(source) = config_change_source(change.scope) else {
            return;
        };
        let input = self
            .hook_input(HookEvent::ConfigChange)
            .with_source(source)
            .with_file_path(change.file.to_string_lossy().into_owned());
        let outcome = match self.run_hook_event(&input).await {
            Ok(outcome) => outcome,
            Err(error) => {
                self.emit_config_watch_warning(format!("config change hooks failed: {error}"));
                None
            }
        };
        if let Some(reason) = config_change_block_reason(outcome.as_ref()) {
            if let Some(warning) = self
                .audit_config_change(
                    &change,
                    AuditAction::Blocked,
                    AuditResult::Blocked,
                    serde_json::json!({ "reason": reason.clone() }),
                )
                .await
            {
                self.emit_config_watch_warning(format!("config change audit failed: {warning}"));
            }
            self.emit_config_watch_warning(format!("config change blocked: {reason}"));
            self.emit_config_changed(&change, source, false, Some(reason));
            return;
        }

        let outcome = self.settings_manager.apply_external_change(&change).await;
        if outcome.applied {
            self.rebuild_after_config_reload();
        }
        if let Some(warning) = &outcome.audit_warning {
            self.emit_config_watch_warning(format!("config change audit failed: {warning}"));
        }
        self.emit_config_changed(&change, source, outcome.applied, outcome.block_reason);
    }

    /// 用重载后的配置层重建 hook runner、工作区层栈与配置快照。
    fn rebuild_after_config_reload(&self) {
        let (layers, effective, _) = self.settings_manager.resolved_with_layers();
        let (hook_runner, hook_diagnostics) = build_hook_runner(
            &layers,
            &effective,
            &self.settings_manager,
            &self.cwd,
            Arc::clone(&self.hook_audit),
            &self.active_skill_hooks(),
        );
        let snapshot = ConfigSnapshot {
            fingerprint: effective.fingerprint().to_string(),
            origins: effective.origins().clone(),
            diagnostics: self
                .settings_manager
                .layer_load_diagnostics()
                .into_iter()
                .chain(effective.diagnostics().iter().map(ToString::to_string))
                .chain(self.config_diagnostics_tail.iter().cloned())
                .chain(unsupported_setting_warnings(effective.value()))
                .chain(hook_diagnostics)
                .collect(),
        };
        *lock(&self.workspace_config_layers) = layers;
        *lock(&self.hook_runner) = hook_runner;
        *lock(&self.config_snapshot) = snapshot;
    }

    /// 写一条配置审计记录；失败返回告警（不阻断热加载）。
    async fn audit_config_change(
        &self,
        change: &ConfigChange,
        action: AuditAction,
        result: AuditResult,
        detail: serde_json::Value,
    ) -> Option<String> {
        let entry = ConfigAuditEntry::new(
            ACTOR_SESSION,
            action,
            Some(change.scope.as_str().to_string()),
            result,
        )
        .with_file(Some(change.file.display().to_string()))
        .with_detail(detail);
        audit::append_async(self.settings_manager.agent_dir(), entry).await
    }

    /// 发一条 `ConfigChange` 事件的 warning 通知。
    fn emit_config_watch_warning(&self, message: String) {
        self.emit(AgentSessionEvent::HookNotification {
            message,
            level: "warning".to_string(),
            hook_event: HookEvent::ConfigChange.as_str().to_string(),
        });
    }

    fn emit_config_changed(
        &self,
        change: &ConfigChange,
        source: &str,
        applied: bool,
        block_reason: Option<String>,
    ) {
        self.emit(AgentSessionEvent::ConfigChanged {
            file: change.file.display().to_string(),
            source: source.to_string(),
            keys: change.keys.clone(),
            applied,
            block_reason,
        });
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        // 即使未调用 `dispose`，空闲 watcher 也能在会话释放时退出。
        self.config_watch_cancel.cancel();
        let state = self.pending_state();
        for record in lock(&state.questions).drain(..) {
            record.cancel.cancel();
        }
        for (_, handle) in lock(&state.listeners).drain() {
            handle.abort();
        }
    }
}

pub(super) fn unsupported_setting_warnings(value: &JsonValue) -> impl Iterator<Item = String> {
    [
        ("enableAnalytics", value.get("enableAnalytics")),
        ("trackingId", value.get("trackingId")),
        (
            "tools.read.pdf.extractThresholdBytes",
            value.pointer("/tools/read/pdf/extractThresholdBytes"),
        ),
        ("web.fetch", value.pointer("/web/fetch")),
        (
            "planning.approval.clearContextOnAccept",
            value.pointer("/planning/approval/clearContextOnAccept"),
        ),
    ]
    .into_iter()
    .filter(|(_, setting)| setting.is_some_and(|value| !value.is_null()))
    .map(|(key, _)| format!("{key}: configured but unsupported at runtime"))
}
