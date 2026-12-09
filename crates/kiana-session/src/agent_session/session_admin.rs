//! 提供活动 Work、审批与会话名称等管理接口。
//! 会话前端和命令处理用这些方法查看和更新会话状态。

use super::*;

impl AgentSession {
    // -- 会话管理 -----------------------------------------------------------

    /// 显式选择（或清除）active Work（W-02）。
    ///
    /// 追加一条 `kiana.work.focus` custom entry；不进入 LLM 上下文，也不修改历史
    /// 消息。写入失败走 `record_persistence_error`，在 run 结束点暴露。
    pub fn set_active_work(&self, work_id: Option<crate::subagent::WorkId>) {
        let data = crate::work_context::focus_marker_data(work_id);
        if let Err(error) = self.append_work_control(
            &self.session_id(),
            crate::work_context::ACTIVE_WORK_CUSTOM_TYPE,
            data,
        ) {
            self.core.record_persistence_error(error);
        }
    }

    pub(crate) fn append_work_control(
        &self,
        session_id: &str,
        entry_type: &str,
        data: JsonValue,
    ) -> Result<(), String> {
        let entry = self.core.with_session_mut(|manager| {
            if manager.get_session_id() != session_id {
                return Err("The session changed while updating Work state.".to_string());
            }
            let id = manager
                .append_custom_entry(entry_type, Some(data))
                .map_err(|error| error.to_string())?;
            Ok(manager.get_entry(&id).cloned())
        })?;
        self.core.invalidate_work_scope();
        if let Some(entry) = entry {
            self.core.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(())
    }

    /// Effective main-session prompt mode for the current branch.
    pub fn prompt_mode(&self) -> kiana_resources::system_prompt::PromptMode {
        self.core.prompt_mode()
    }

    /// 当前分支上最后一次显式选择的 Work。
    pub fn active_work(&self) -> Option<crate::subagent::WorkId> {
        self.core.active_work_id()
    }

    /// 显式允许 Degraded 作用域退回完整投影（用户确认；默认 fail-closed）。
    pub fn set_allow_degraded_scope(&self, allow: bool) {
        self.core
            .allow_degraded_scope
            .store(allow, std::sync::atomic::Ordering::SeqCst);
    }

    /// 显式开启/关闭 LegacyChat（`/work legacy on|off`）。
    ///
    /// 关闭时只追加一条 `enabled:false` 标记；新建 Work 会自动关闭。
    pub fn set_work_legacy(&self, enabled: bool) {
        let data = crate::work_context::legacy_marker_data(enabled);
        match self.core.with_session_mut(|manager| {
            manager.append_custom_entry(crate::work_context::LEGACY_SCOPE_CUSTOM_TYPE, Some(data))
        }) {
            Ok(entry_id) => {
                if let Some(entry) = self
                    .core
                    .with_session(|manager| manager.get_entry(&entry_id).cloned())
                {
                    self.core.emit(AgentSessionEvent::EntryAppended { entry });
                }
            }
            Err(error) => self.core.record_persistence_error(&error),
        }
        self.core.invalidate_work_scope();
    }

    /// 最近一次作用域/attestation 失败（typed；运行中可观察）。
    pub fn last_context_error(&self) -> Option<crate::work_context::ContextScopeError> {
        self.core.last_context_error()
    }

    /// 本会话的审批 Broker 句柄（供 Work 运行注入）。
    pub fn approval_broker(&self) -> crate::approval_broker::ApprovalBrokerHandle {
        self.core.approval_broker_handle()
    }

    /// 会话是否连接了交互 UI（TUI/RPC）；print/headless 为 false。
    pub fn has_interactive_ui(&self) -> bool {
        lock(&self.core.extension_ui_context).is_some()
    }

    /// 覆盖审批默认 TTL（毫秒）；测试与宿主可调。
    pub fn set_approval_ttl_ms(&self, ttl_ms: u64) {
        self.core
            .approval_ttl_ms
            .store(ttl_ms, std::sync::atomic::Ordering::SeqCst);
    }

    /// 当前审批列表；`include_decided=false` 只返回仍待处理的。
    pub async fn pending_approvals(
        &self,
        include_decided: bool,
    ) -> Vec<crate::approval_broker::ApprovalView> {
        let now = crate::approval_broker::now_ms();
        let mut views = crate::approval_broker::fold_approvals(&self.core.branch(), now);
        if !include_decided {
            views.retain(|view| view.status.is_pending());
        }
        views
    }

    /// 批准一条审批：同一 Run 回到 running 并继续执行绑定的 tool call。
    pub async fn approve_work(
        &self,
        approval_id: &str,
    ) -> Result<crate::approval_broker::ApprovalView, String> {
        self.core
            .decide_approval(
                approval_id,
                crate::approval_broker::ApprovalDecisionKind::Approved,
                "user",
                None,
            )
            .await
            .map_err(|error| error.to_string())
    }

    /// Approve an eligible Work request and remember the exact read until its deadline.
    pub async fn approve_work_standing(
        &self,
        approval_id: &str,
    ) -> Result<crate::approval_broker::ApprovalView, String> {
        self.core
            .decide_approval(
                approval_id,
                crate::approval_broker::ApprovalDecisionKind::ApprovedAlways,
                "user",
                None,
            )
            .await
            .map_err(|error| error.to_string())
    }

    /// 拒绝一条审批：同一 Run 失败，工具不执行。
    pub async fn deny_work(
        &self,
        approval_id: &str,
        reason: Option<String>,
    ) -> Result<crate::approval_broker::ApprovalView, String> {
        self.core
            .decide_approval(
                approval_id,
                crate::approval_broker::ApprovalDecisionKind::Denied,
                "user",
                reason,
            )
            .await
            .map_err(|error| error.to_string())
    }

    /// 最近一次请求的上下文版本（W-02）；尚未发出请求时为 `None`。
    pub fn last_context_revision(&self) -> Option<crate::work_context::ContextRevision> {
        lock(&self.core.last_context_revision).clone()
    }

    /// `setSessionName(name)`。
    pub fn set_session_name(&self, name: &str) {
        // TS 的同步方法写文件失败会抛异常（事件不会发出）；这个公开签名返回 ()，
        // 因此记录错误，由下一次 run 的结束点暴露（见交付报告 deviations）。
        if let Err(error) = self
            .core
            .with_session_mut(|manager| manager.append_session_info(name))
        {
            self.core.record_persistence_error(error);
            return;
        }
        let event = AgentSessionEvent::SessionInfoChanged {
            name: self.core.session_name(),
        };
        self.core.emit(event.clone());
        if let Some(runner) = self.core.runner()
            && let AgentSessionEvent::SessionInfoChanged { name } = &event
        {
            spawn_local_event(
                runner,
                ExtensionEvent::Session(SessionEvent::InfoChanged(SessionInfoChangedEvent {
                    event_type: SessionInfoChangedEventType::SessionInfoChanged,
                    name: name.clone(),
                })),
            );
        }
    }
}

impl Core {
    pub(super) fn work_focus_state(&self) -> (bool, bool) {
        self.with_session(|manager| {
            let (work_id, uid, legacy) =
                crate::work_context::scope_focus(crate::work_context::work_branch_rev(manager));
            (work_id.is_some() || uid.is_some(), legacy)
        })
    }

    pub(super) fn forced_system_prompt(
        &self,
        options: &NormalizedBuildSystemPromptOptions,
    ) -> Option<String> {
        let force = options.force_system_prompt.as_ref()?;
        (self.prompt_mode() == kiana_resources::system_prompt::PromptMode::AgentPrecision)
            .then(|| force.clone())
    }

    pub(super) fn prompt_mode(&self) -> kiana_resources::system_prompt::PromptMode {
        use kiana_resources::system_prompt::PromptMode;

        let (focused, legacy) = self.work_focus_state();
        if focused && !legacy {
            PromptMode::WorkMasterPm
        } else {
            PromptMode::AgentPrecision
        }
    }
}
