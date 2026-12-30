//! 记忆的默认开启、动态开关（`/memory on|off`）与用户明说“记住”的宿主入口（#289）。

use std::sync::Arc;

use kiana_config::settings::{FingerprintExpectation, SettingsScope};
use kiana_ext_api::ui::{
    ASK_USER_DECLINED, AskUserPromptOption, AskUserPromptQuestion, AskUserRequest,
    ExtensionUIDialogOptions, ExtensionUiContext, NotifyKind,
};
use serde_json::json;

use super::{Core, MemoryModelBridge, MemoryResolution, ProviderMemoryModel, SessionMemory, lock};
use crate::memory_wiring::MemoryWiringOptions;

const EPHEMERAL_MEMORY_NOTE: &str = "临时对话不保存记忆。如需长期保存，请退出临时对话后重试。";

pub(crate) fn resolve_session_memory_resolution(
    settings: &kiana_config::settings::SettingsManager,
    cwd: &str,
    enabled_override: Option<bool>,
    explicit: Option<&MemoryWiringOptions>,
    writes_override: Option<&crate::memory_config::MemoryWritePolicy>,
    persisted: bool,
) -> MemoryResolution {
    let mut resolution = crate::memory_config::resolve_memory_settings_for_session(
        settings,
        cwd,
        enabled_override,
        explicit,
        writes_override,
    );
    apply_trusted_default_memory(
        &mut resolution,
        settings,
        persisted,
        enabled_override,
        explicit,
    );
    resolution
}

pub(super) fn apply_trusted_default_memory(
    resolution: &mut MemoryResolution,
    settings: &kiana_config::settings::SettingsManager,
    persisted: bool,
    enabled_override: Option<bool>,
    explicit: Option<&MemoryWiringOptions>,
) {
    if resolution.enabled
        || enabled_override.is_some()
        || explicit.is_some()
        || !settings.is_project_trusted()
        || !persisted
        || crate::provenance::is_ephemeral_env()
        || settings.resolved().value().get("memory").is_some()
        || std::env::var_os("KIANA_MEMORY").is_some()
    {
        return;
    }
    resolution.enabled = true;
    resolution.options.enabled = true;
}

fn live_ui(core: &Core) -> Option<Arc<dyn ExtensionUiContext>> {
    lock(&core.extension_ui_context)
        .clone()
        .filter(|ui| !kiana_extensions::runner::noop_ui::is_no_op_ui_context(ui))
}

fn notify_user(core: &Core, message: &str, kind: NotifyKind) {
    if let Some(ui) = live_ui(core) {
        ui.notify(message, Some(kind));
    } else {
        // `-p` 文本模式只从会话末尾的 assistant 消息写 stdout，无 live UI 时补一条回执消息。
        deliver_memory_receipt(message, |text| push_local_assistant_reply(core, text));
    }
}

fn deliver_memory_receipt(message: &str, deliver: impl FnOnce(&str)) {
    deliver(message);
    kiana_core::tracing::info!(target: "memory", "memory notification delivered");
}

fn push_local_assistant_reply(core: &Core, text: &str) {
    use kiana_agent_core::types::AgentMessage;
    use kiana_ai::types::{
        AssistantContentBlock, AssistantMessage, Message, StopReason, TextContent,
    };

    let model = core.agent.model();
    let assistant = AssistantMessage {
        model: model.id.clone(),
        provider: model.provider.clone(),
        api: model.api.clone(),
        content: vec![AssistantContentBlock::Text(TextContent {
            text: text.to_string(),
            ..Default::default()
        })],
        stop_reason: StopReason::Stop,
        timestamp: super::now_ms(),
        ..Default::default()
    };
    let message = AgentMessage::Standard(Message::Assistant(assistant));
    core.agent.push_message(message.clone());
    core.emit(crate::agent_session::AgentSessionEvent::MessageStart {
        message: message.clone(),
    });
    core.emit(crate::agent_session::AgentSessionEvent::MessageEnd { message });
}

impl Core {
    pub(crate) fn active_memory(&self) -> Option<Arc<SessionMemory>> {
        lock(&self.memory).clone()
    }

    pub(crate) fn memory_resolution_now(&self) -> MemoryResolution {
        lock(&self.memory_resolution).clone()
    }

    pub(crate) fn is_memory_persistent(&self) -> bool {
        !crate::provenance::is_ephemeral_env() && lock(&self.session_manager).is_persisted()
    }

    fn refresh_memory_loadout(&self) {
        let mut names = self.get_active_tool_names();
        names.retain(|name| name != "memory");
        if self.active_memory().is_some() && self.should_register_tool("memory") {
            names.push("memory".to_string());
        }
        self.refresh_tool_registry(Some(names.clone()), false);
        if self.runner().is_none() {
            // `refresh_tool_registry` 在无扩展 runner 时提前返回，这里兜底更新激活工具和系统提示。
            self.set_active_tools_by_name(&names);
        }
        if let Some(options) = self.rebuild_system_prompt(&self.get_active_tool_names()) {
            *lock(&self.run_system_prompt_options) = Some(options);
        }
    }

    /// 换掉或关掉记忆，旧的那份后台提取随之停下。
    fn replace_memory(&self, memory: Option<Arc<SessionMemory>>) {
        let old = std::mem::replace(&mut *lock(&self.memory), memory);
        if let Some(old) = old {
            old.stop_background_extraction();
        }
    }

    pub(crate) fn set_memory_enabled(&self, enabled: bool) -> Result<String, String> {
        if !self.settings_manager.is_project_trusted() && enabled {
            return Err("当前项目未受信，不能打开项目记忆；请先在受信项目中使用。".into());
        }
        let scope = if self.settings_manager.is_project_trusted() {
            SettingsScope::Project
        } else {
            SettingsScope::Global
        };
        self.settings_manager
            .set_value(
                scope,
                "memory.enabled",
                json!(enabled),
                &FingerprintExpectation::Any,
            )
            .map_err(|error| format!("保存记忆开关失败：{error}"))?;

        let mut resolution = self.memory_resolution_now();
        resolution.enabled = enabled;
        resolution.options.enabled = enabled;
        if enabled {
            let project_trusted = self.settings_manager.is_project_trusted();
            let memory = SessionMemory::new_resolved_with_project_trust(
                &resolution,
                &self.cwd,
                lock(&self.permissions).clone(),
                self.permissions_disabled,
                project_trusted,
            )
            .map_err(|error| format!("打开记忆失败：{error}"))?
            .ok_or_else(|| "打开记忆失败：记忆运行时未创建。".to_string())?;
            if let Some(gate) = lock(&self.permissions).clone() {
                memory.enable_permission_gate(gate, &self.cwd);
            }
            if let Some(background) = self.background_model_service() {
                let bridge: Arc<dyn MemoryModelBridge> =
                    Arc::new(ProviderMemoryModel::new(background, memory.stop_token()));
                memory.set_model_bridge(bridge);
            }
            let session_id = lock(&self.session_manager).get_session_id().to_string();
            memory.spawn_background_extraction(Some(session_id));
            self.replace_memory(Some(memory));
        } else {
            self.replace_memory(None);
        }
        *lock(&self.memory_resolution) = resolution;
        self.refresh_memory_loadout();
        Ok(if enabled {
            "已打开记忆（memory.enabled=true），新对话也会生效。".to_string()
        } else {
            "已关闭记忆（memory.enabled=false），新对话也会生效。".to_string()
        })
    }

    pub(crate) fn undo_last_memory(&self) -> Result<String, String> {
        let memory = self
            .active_memory()
            .ok_or_else(|| "记忆未打开，无法撤销。".to_string())?;
        let receipt = memory.undo_last_save().map_err(|error| error.to_string())?;
        if let Some(options) = self.rebuild_system_prompt(&self.get_active_tool_names()) {
            *lock(&self.run_system_prompt_options) = Some(options);
        }
        Ok(receipt)
    }

    pub(crate) fn recent_memory_names(&self) -> Vec<String> {
        self.active_memory()
            .map(|memory| memory.recently_used_names())
            .unwrap_or_default()
    }

    async fn confirm_enable_memory(&self, ui: Arc<dyn ExtensionUiContext>) -> bool {
        let opt = |label: &str, description: &str| AskUserPromptOption {
            label: label.to_string(),
            description: Some(description.to_string()),
        };
        let request = AskUserRequest {
            questions: vec![AskUserPromptQuestion {
                question: "记忆还没打开。要打开记忆并保存这一条吗？".to_string(),
                header: "打开记忆".to_string(),
                options: vec![
                    opt("打开并记住", "持久开启 memory.enabled，并立即保存这条内容"),
                    opt("暂不打开", "本次不保存"),
                ],
                multi_select: false,
            }],
            pending: false,
        };
        let opts = ExtensionUIDialogOptions {
            signal: None,
            timeout: Some(120_000.0),
        };
        match crate::agent_session::run_on_session_thread(async move {
            ui.ask_user(request, Some(opts)).await
        })
        .await
        {
            Some(Ok(answers)) => answers
                .first()
                .is_some_and(|answer| answer.selected_indices.contains(&0)),
            Some(Err(error)) if error == ASK_USER_DECLINED => false,
            _ => false,
        }
    }

    /// 返回 `true` 表示整句话只是让程序记事，已经处理完，不用再发给模型。
    pub(crate) async fn handle_explicit_memory_intent(&self, raw_text: &str) -> bool {
        let Some(request) = crate::memory_intent::classify_memory_request(raw_text) else {
            return false;
        };
        let body = request.body;
        if !request.only {
            self.save_standing_preference(&body);
            return false;
        }
        if !self.is_memory_persistent() {
            notify_user(self, EPHEMERAL_MEMORY_NOTE, NotifyKind::Warning);
            return true;
        }
        if self.active_memory().is_none() {
            let Some(ui) = live_ui(self) else {
                notify_user(
                    self,
                    "记忆还没打开，这条内容尚未保存。请先输入 /memory on 打开记忆。",
                    NotifyKind::Warning,
                );
                return true;
            };
            if !self.confirm_enable_memory(Arc::clone(&ui)).await {
                ui.notify("未打开记忆，这条内容没有保存。", Some(NotifyKind::Info));
                return true;
            }
            if let Err(error) = self.set_memory_enabled(true) {
                ui.notify(&error, Some(NotifyKind::Error));
                return true;
            }
        }
        let result = self
            .active_memory()
            .ok_or_else(|| "记忆未能启用。".to_string())
            .and_then(|memory| {
                memory
                    .save_explicit(&body)
                    .map_err(|error| error.to_string())
            });
        match result {
            Ok(receipt) => {
                self.refresh_prompt_after_memory_save();
                notify_user(self, &receipt, NotifyKind::Info);
            }
            Err(error) => notify_user(self, &format!("没有保存到记忆：{error}"), NotifyKind::Error),
        }
        true
    }

    /// “以后都用 pnpm”这类规矩顺手存下，话仍然发给模型。
    ///
    /// 记忆没开、临时对话或没有界面显示回执时不存，也不打断，由模型决定要不要记。
    fn save_standing_preference(&self, body: &str) {
        let Some(ui) = live_ui(self).filter(|_| self.is_memory_persistent()) else {
            return;
        };
        let Some(Ok(receipt)) = self
            .active_memory()
            .map(|memory| memory.save_explicit(body))
        else {
            return;
        };
        self.refresh_prompt_after_memory_save();
        ui.notify(&receipt, Some(NotifyKind::Info));
        lock(&self.pending_hook_contexts).push(format!(
            "<memory-saved>This standing preference is already in memory: {}. Do not save it again. Follow it and answer the message.</memory-saved>",
            crate::work_context::escape_xml(body)
        ));
    }

    fn refresh_prompt_after_memory_save(&self) {
        if let Some(options) = self.rebuild_system_prompt(&self.get_active_tool_names()) {
            *lock(&self.run_system_prompt_options) = Some(options);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_wiring::MemoryWiringOptions;
    use kiana_memory::MemoryConfig;
    use std::path::PathBuf;

    #[test]
    fn receipt_reaches_user_without_entering_log() {
        use kiana_core::tracing::{self, Event, Metadata, Subscriber};
        use std::sync::{Arc, Mutex};
        use tracing::field::{Field, Visit};
        use tracing::span::{Attributes, Id, Record};

        #[derive(Clone)]
        struct Capture(Arc<Mutex<Vec<String>>>);
        struct Visitor<'a>(&'a mut Vec<String>);
        impl Visit for Visitor<'_> {
            fn record_debug(&mut self, _: &Field, value: &dyn std::fmt::Debug) {
                self.0.push(format!("{value:?}"));
            }
        }
        impl Subscriber for Capture {
            fn enabled(&self, _: &Metadata<'_>) -> bool {
                true
            }
            fn new_span(&self, _: &Attributes<'_>) -> Id {
                Id::from_u64(1)
            }
            fn record(&self, _: &Id, _: &Record<'_>) {}
            fn record_follows_from(&self, _: &Id, _: &Id) {}
            fn event(&self, event: &Event<'_>) {
                event.record(&mut Visitor(&mut self.0.lock().unwrap()));
            }
            fn enter(&self, _: &Id) {}
            fn exit(&self, _: &Id) {}
        }
        let captured = Arc::new(Mutex::new(Vec::new()));
        let mut delivered = String::new();
        let receipt = "conversation sample; fake-key-523; /home/example/account";
        tracing::subscriber::with_default(Capture(captured.clone()), || {
            deliver_memory_receipt(receipt, |text| delivered.push_str(text));
        });
        assert_eq!(delivered, receipt);
        let logs = captured.lock().unwrap().join(" ");
        assert!(logs.contains("memory notification delivered"));
        assert!(!logs.contains(receipt));
        assert!(!logs.contains("fake-key-523"));
        assert!(!logs.contains("/home/example/account"));
    }

    fn sample_resolution() -> MemoryResolution {
        MemoryResolution {
            enabled: false,
            options: MemoryWiringOptions {
                enabled: false,
                auto_extract: false,
                root: Some(PathBuf::from("/tmp/mem-test")),
                user_scope: false,
                user_root: None,
                session_dir: None,
            },
            config: MemoryConfig {
                auto_extract: false,
                ..MemoryConfig::default()
            },
            writes: crate::memory_config::MemoryWritePolicy::default(),
            diagnostics: Vec::new(),
        }
    }

    #[test]
    fn explicit_options_are_not_overridden_by_trusted_default() {
        let mut resolution = sample_resolution();
        let explicit = resolution.options.clone();
        let settings = kiana_config::settings::SettingsManager::in_memory(Default::default());
        apply_trusted_default_memory(&mut resolution, &settings, true, None, Some(&explicit));
        assert!(!resolution.enabled);
    }

    #[test]
    fn ephemeral_note_is_actionable() {
        assert!(EPHEMERAL_MEMORY_NOTE.contains("临时对话不保存"));
        let _ = sample_resolution();
    }
}
