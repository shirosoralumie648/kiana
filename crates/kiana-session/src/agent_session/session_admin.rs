//! 提供活动 Work、审批与会话名称等管理接口。
//! 会话前端和命令处理用这些方法查看和更新会话状态。

use super::*;
use crate::requirements::{RequirementList, RequirementSource};

/// Work's legacy parent walk can follow an empty ID, unlike get_branch. Preserve
/// its exact behavior for imported histories containing such a key.
pub(super) fn focus_markers(manager: &SessionManager) -> impl Iterator<Item = &SessionEntry> {
    let legacy = manager.get_entry("").is_some();
    let cached = (!legacy).then(|| manager.current_branch_custom_entries().rev());
    let original = legacy.then(|| crate::work_context::work_branch_rev(manager));
    cached
        .into_iter()
        .flatten()
        .chain(original.into_iter().flatten())
}

/// Registered by an interactive host only. Headless and batch requests
/// never wait for a decision that no client can deliver.
#[derive(Clone)]
pub(super) enum WorkerApprovalTransport {
    Terminal(Arc<dyn ExtensionUiContext>),
    Desktop(CancellationToken),
}

impl AgentSession {
    /// Deliver pending worker actions to the terminal's permission queue.
    pub fn bind_worker_terminal(&self, ui: Arc<dyn ExtensionUiContext>) {
        *lock(&self.core.worker_approval_transport) = Some(WorkerApprovalTransport::Terminal(ui));
        self.bind_pm_updates();
    }

    /// The local Host exposes pending approvals over its authenticated broker.
    pub fn bind_worker_desktop(&self, shutdown: CancellationToken) {
        *lock(&self.core.worker_approval_transport) =
            Some(WorkerApprovalTransport::Desktop(shutdown));
        self.bind_pm_updates();
    }

    fn bind_pm_updates(&self) {
        if self.prompt_mode() == kiana_resources::system_prompt::PromptMode::WorkMasterPm {
            self.core.bind_async_hook_dispatch();
            self.core.rewake_ready.notify_one();
        }
    }

    pub(crate) fn worker_approval_available(&self) -> bool {
        match &*lock(&self.core.worker_approval_transport) {
            Some(WorkerApprovalTransport::Terminal(_)) => true,
            Some(WorkerApprovalTransport::Desktop(shutdown)) => !shutdown.is_cancelled(),
            None => false,
        }
    }
    // -- 会话管理 -----------------------------------------------------------

    /// 当前分支上的要求清单（含历史与系统记录）。
    pub fn requirement_list(&self) -> RequirementList {
        self.core.requirement_list()
    }

    /// 当前生效的用户要求（未被更正的 `source == User` 条目）。
    pub fn active_user_requirements(&self) -> Vec<crate::requirements::RequirementEntry> {
        self.requirement_list().active_user_requirements()
    }

    /// 追加一条更正某条当前生效用户要求的新要求；旧条目保留并标记为已更正。
    pub fn correct_requirement(&self, id: &str, text: &str) -> Result<String, String> {
        if self.is_streaming() || self.is_compacting() {
            return Err("Requirements cannot be corrected while the session is busy".to_string());
        }
        if self.prompt_mode() != kiana_resources::system_prompt::PromptMode::AgentPrecision {
            return Err("Requirements can only be corrected in Agent sessions".to_string());
        }
        let new_id = self
            .core
            .append_requirement(text, RequirementSource::User, Some(id))?;
        if let Some(entry) = self
            .core
            .with_session(|manager| manager.get_entry(&new_id).cloned())
        {
            self.core.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(new_id)
    }

    /// 显式选择（或清除）active Work（W-02）。
    ///
    /// 追加一条 `kiana.work.focus` custom entry；不进入 LLM 上下文，也不修改历史
    /// 消息。写入失败走 `record_persistence_error`，在 run 结束点暴露。
    pub fn set_active_work(&self, work_id: Option<crate::subagent::WorkId>) {
        let mut data = crate::work_context::focus_marker_data(work_id);
        if let Some(work_id) = work_id {
            data["engineFocus"] = serde_json::json!(true);
            if let Some(work_uid) = self.core.known_work_uid(work_id) {
                data["workUid"] = serde_json::json!(work_uid);
            }
        }
        if let Err(error) = self.append_work_control(
            &self.session_id(),
            crate::work_context::ACTIVE_WORK_CUSTOM_TYPE,
            data,
        ) {
            self.core.record_persistence_error(error);
        }
    }

    /// 当前分支上最近一条位置标记是否就是 `data`。
    pub(crate) fn focus_marker_is_current(&self, data: &JsonValue) -> bool {
        self.core
            .with_session(|manager| crate::work_context::latest_scope_marker(manager) == Some(data))
    }

    pub(crate) fn append_work_control(
        &self,
        session_id: &str,
        entry_type: &str,
        data: JsonValue,
    ) -> Result<(), String> {
        self.core.append_work_control(session_id, entry_type, data)
    }

    /// Effective main-session prompt mode for the current branch.
    pub fn prompt_mode(&self) -> kiana_resources::system_prompt::PromptMode {
        self.core.prompt_mode()
    }

    /// True when the current branch is a Work conversation (an active Work,
    /// PM Home, or another Work role) rather than an ordinary Agent chat.
    ///
    /// A durable Work store can also be configured for Agent sessions by the
    /// local Host, so capability alone does not identify a Work session.
    pub fn is_work_session(&self) -> bool {
        use kiana_resources::system_prompt::PromptMode;
        matches!(
            self.prompt_mode(),
            PromptMode::WorkMasterPm | PromptMode::WorkSubPm | PromptMode::IndependentVerifier
        )
    }

    /// True only for a personal PM conversation without an active Work.
    pub fn on_pm_home(&self) -> bool {
        self.core.on_pm_home()
    }

    /// The most recent target on this branch, used to label a stream once
    /// at its start. A numeric-only legacy marker requires ledger lookup.
    pub fn marked_conversation(
        &self,
    ) -> Option<kiana_session_core::work_protocol::commands::ConversationScope> {
        use kiana_session_core::work_protocol::commands::ConversationScope;
        self.core.with_session(|manager| {
            let branch = manager.get_branch(None);
            let (active, uid, _) = crate::work_context::scope_focus(branch.iter().rev());
            if let Some(uid) = uid {
                Some(ConversationScope::Work {
                    work_uid: uid.to_owned(),
                })
            } else if active.is_some() {
                None
            } else if crate::work_context::personal_home(branch.iter().rev()) {
                Some(ConversationScope::PmHome)
            } else {
                Some(ConversationScope::Agent)
            }
        })
    }

    /// Visible transcript for a client. Full history and storage remain
    /// untouched. Match the entry's original scope, including PM Home.
    pub fn foreground_entries(&self) -> Vec<SessionEntry> {
        self.visible_entries(None)
    }

    /// Project the transcript for a window without moving the session's
    /// execution focus. A Work UID must resolve in this session before we
    /// consider legacy markers which only have a numeric ID.
    pub async fn conversation_entries(
        &self,
        scope: &kiana_session_core::work_protocol::commands::ConversationScope,
    ) -> Result<Vec<SessionEntry>, crate::work_engine::WorkEngineError> {
        use kiana_session_core::work_protocol::commands::ConversationScope;
        let selected = match scope {
            ConversationScope::Agent => (None, None, false),
            ConversationScope::PmHome => (None, None, true),
            ConversationScope::Work { work_uid } => {
                let record = self
                    .work_engine()
                    .status_uid(&crate::work_d0::WorkUid(work_uid.clone()))
                    .await?;
                let id = record.legacy.as_ref().map(|header| header.work_id);
                (id, Some(work_uid.as_str()), false)
            }
        };
        Ok(self.visible_entries(Some(selected)))
    }

    fn visible_entries(
        &self,
        selected: Option<(Option<crate::subagent::WorkId>, Option<&str>, bool)>,
    ) -> Vec<SessionEntry> {
        self.core.with_session(|manager| {
            let mut entries = manager.build_context_entries();
            let branch = manager.get_branch(None);
            let (active, uid, home) = if let Some(target) = selected {
                target
            } else {
                let (active, uid, legacy) = crate::work_context::scope_focus(branch.iter().rev());
                if legacy || !crate::work_context::has_focus_history(&branch) {
                    return entries;
                }
                (
                    active,
                    uid,
                    crate::work_context::personal_home(branch.iter().rev()),
                )
            };
            let mut visible = active.is_none() && uid.is_none() && !home;
            let mut ids = HashSet::new();
            for entry in &branch {
                if let Some(id) = crate::work_context::focus_work_id(entry) {
                    let here = crate::work_context::focus_work_uid(entry);
                    visible = (match (uid, here) {
                        (Some(wanted), Some(found)) => wanted == found,
                        (None, None) => active == id,
                        _ => active.is_some() && active == id,
                    }) && home
                        == crate::work_context::personal_home(std::iter::once(entry));
                } else if visible {
                    ids.insert(entry.id());
                }
            }
            entries.retain(|entry| ids.contains(entry.id()));
            entries
        })
    }

    /// 当前分支上最后一次显式选择的 Work。
    pub fn active_work(&self) -> Option<crate::subagent::WorkId> {
        self.core.active_work_id()
    }

    /// Host-issued identity for the current run: active Work Run ID when a Work Run is live,
    /// otherwise `<session_id>:<run_sequence>`.
    pub fn current_run_id(&self) -> String {
        if let Some(active_work_run) = self.core.active_work_run_id() {
            return active_work_run;
        }
        format!(
            "{}:{}",
            self.session_id(),
            self.core.run_sequence.load(Ordering::SeqCst)
        )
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

    /// Record a ticket-local approval as an ordinary per-call decision.
    /// This actor is auditable and cannot create a persistent standing grant.
    pub async fn approve_ticket_call(
        &self,
        approval_id: &str,
        ticket_id: &str,
        source_id: &str,
    ) -> Result<crate::approval_broker::ApprovalView, String> {
        self.core
            .decide_approval(
                approval_id,
                crate::approval_broker::ApprovalDecisionKind::Approved,
                &format!("ticket:{ticket_id}:{source_id}"),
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
        if let Err(error) = self.core.apply_session_name(name, false) {
            self.core.record_persistence_error(error);
        }
    }
}

impl Core {
    /// 设置会话名；`only_if_unnamed` 为真时只在还没有名字时写入（自动起标题用）。
    pub(super) fn apply_session_name(
        &self,
        name: &str,
        only_if_unnamed: bool,
    ) -> Result<bool, SessionManagerError> {
        let applied = self.with_session_mut(|manager| {
            if only_if_unnamed && manager.get_session_name().is_some() {
                return Ok::<bool, SessionManagerError>(false);
            }
            manager.append_session_info(name)?;
            Ok(true)
        })?;
        if applied {
            self.emit_session_info_changed();
        }
        Ok(applied)
    }

    /// 发出 `SessionInfoChanged` 事件（本地事件 + 扩展 runner）。
    pub(super) fn emit_session_info_changed(&self) {
        let event = AgentSessionEvent::SessionInfoChanged {
            name: self.session_name(),
        };
        self.emit(event.clone());
        if let AgentSessionEvent::SessionInfoChanged { name } = event
            && let Some(runner) = self.runner()
        {
            spawn_local_event(
                runner,
                ExtensionEvent::Session(SessionEvent::InfoChanged(SessionInfoChangedEvent {
                    event_type: SessionInfoChangedEventType::SessionInfoChanged,
                    name,
                })),
            );
        }
    }

    pub(super) fn on_pm_home(&self) -> bool {
        self.with_session(|manager| {
            crate::work_context::personal_home(focus_markers(manager))
                && !crate::work_context::scope_focus(focus_markers(manager)).2
        })
    }

    pub(super) fn work_focus_state(&self) -> (bool, bool) {
        self.with_session(|manager| {
            let (work_id, uid, legacy) = crate::work_context::scope_focus(focus_markers(manager));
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
        if !legacy && (focused || self.on_pm_home()) {
            PromptMode::WorkMasterPm
        } else {
            PromptMode::AgentPrecision
        }
    }
}

impl Core {
    pub(super) fn requirement_list(&self) -> RequirementList {
        let branch = self.with_session(|manager| manager.get_branch(None));
        RequirementList::fold(&branch)
    }

    /// 追加一条要求条目。调用方负责在锁外先确认会话处于 Agent 模式。
    pub(super) fn append_requirement(
        &self,
        text: &str,
        source: RequirementSource,
        corrects: Option<&str>,
    ) -> Result<String, String> {
        if self.prompt_mode() != kiana_resources::system_prompt::PromptMode::AgentPrecision {
            return Err("Requirements are only recorded in Agent sessions".to_string());
        }
        if text.trim().is_empty() {
            return Err("Requirement text cannot be empty".to_string());
        }
        let data = crate::requirements::encode_requirement_data(text, source, corrects)?;
        self.with_session_mut(|manager| {
            if let Some(target_id) = corrects {
                let branch = manager.get_branch(None);
                let list = RequirementList::fold(&branch);
                match list.get(target_id) {
                    Some(target)
                        if target.source == RequirementSource::User
                            && target.superseded_by.is_none() => {}
                    Some(target) if target.source != RequirementSource::User => {
                        return Err(format!("Requirement {target_id} is not a user requirement"));
                    }
                    Some(_) => {
                        return Err(format!("Requirement {target_id} was already corrected"));
                    }
                    None => return Err(format!("Requirement {target_id} not found")),
                }
            }
            manager
                .append_custom_entry(crate::requirements::REQUIREMENT_ENTRY, Some(data))
                .map_err(|error| error.to_string())
        })
    }

    /// 自动记录要求；失败只记日志，不阻塞本轮请求。
    pub(super) fn record_requirement_best_effort(&self, text: &str, source: RequirementSource) {
        if self.prompt_mode() != kiana_resources::system_prompt::PromptMode::AgentPrecision
            || text.trim().is_empty()
        {
            return;
        }
        if let Err(error) = self.append_requirement(text, source, None) {
            kiana_core::tracing::warn!(
                target: "kiana::requirements",
                "failed to record requirement: {error}"
            );
        }
    }

    /// 在请求消息副本上附加压缩快照与更正 overlay；仅 Agent 模式生效。
    pub(super) fn attach_requirement_overlays(&self, context: &mut AgentContext) {
        if self.prompt_mode() != kiana_resources::system_prompt::PromptMode::AgentPrecision {
            return;
        }
        self.with_session(|manager| {
            let branch = manager.current_request_branch();
            let projection = manager.build_session_projection_shared();
            crate::requirements::insert_overlays(&mut context.messages, &branch, &projection);
        });
    }
}

impl Core {
    pub(super) fn append_work_control(
        &self,
        session_id: &str,
        entry_type: &str,
        data: JsonValue,
    ) -> Result<(), String> {
        let entry = self.with_session_mut(|manager| {
            if manager.get_session_id() != session_id {
                return Err("The session changed while updating Work state.".to_string());
            }
            if entry_type == crate::work_context::ACTIVE_WORK_CUSTOM_TYPE && data["pmHome"] == true
            {
                // An otherwise empty PM Home must survive a client reconnect
                // before the first message. In-memory sessions remain ephemeral.
                manager
                    .persist_work_owner()
                    .map_err(|error| error.to_string())?;
            }
            let id = manager
                .append_custom_entry(entry_type, Some(data))
                .map_err(|error| error.to_string())?;
            Ok(manager.get_entry(&id).cloned())
        })?;
        if entry_type != super::request_compile::WORK_COMPILE_ENTRY {
            self.invalidate_work_scope();
        }
        if entry_type == crate::work_context::ACTIVE_WORK_CUSTOM_TYPE {
            self.context_focus_changed();
        }
        if let Some(entry) = entry {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        if entry_type == crate::work_context::ACTIVE_WORK_CUSTOM_TYPE {
            self.bind_async_hook_dispatch();
            self.rewake_ready.notify_one();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_context::{
        ACTIVE_WORK_CUSTOM_TYPE, LEGACY_SCOPE_CUSTOM_TYPE, personal_home, scope_focus,
    };
    use kiana_session_core::session_manager::{CustomEntry, CustomEntryType};

    #[test]
    fn focus_queries_skip_long_message_tails_and_follow_branch_changes() {
        use crate::subagent::WorkId;
        use crate::work_context::focus_work_id;
        use kiana_ai::types::{AssistantMessage, Message};

        let mut manager = SessionManager::in_memory(".", None, None).unwrap();
        let selected = manager
            .append_custom_entry(
                ACTIVE_WORK_CUSTOM_TYPE,
                Some(serde_json::json!({"workId": "42", "workUid": "work-a"})),
            )
            .unwrap();
        assert_eq!(
            scope_focus(focus_markers(&manager)),
            (Some(WorkId(42)), Some("work-a"), false)
        );
        for timestamp in 0..160 {
            manager
                .append_message(AgentMessage::Standard(Message::Assistant(
                    AssistantMessage {
                        timestamp,
                        ..AssistantMessage::default()
                    },
                )))
                .unwrap();
        }
        assert_eq!(crate::work_context::work_branch_rev(&manager).count(), 161);
        assert_eq!(focus_markers(&manager).count(), 1);
        let active = |m: &SessionManager| focus_markers(m).find_map(focus_work_id).flatten();
        assert_eq!(active(&manager), Some(WorkId(42)));

        let cleared = manager
            .append_custom_entry(
                ACTIVE_WORK_CUSTOM_TYPE,
                Some(crate::work_context::focus_marker_data(None)),
            )
            .unwrap();
        assert_eq!(active(&manager), None);
        assert_eq!(scope_focus(focus_markers(&manager)), (None, None, false));
        manager.branch(&selected).unwrap();
        assert_eq!(active(&manager), Some(WorkId(42)));
        manager.branch(&cleared).unwrap();
        assert_eq!(active(&manager), None);
    }

    #[test]
    fn focus_markers_keep_home_and_legacy_across_branch_changes_and_empty_ids() {
        for id in ["home", ""] {
            let home = FileEntry::Entry(SessionEntry::Custom(CustomEntry {
                kind: CustomEntryType::Marker,
                id: id.into(),
                parent_id: None,
                timestamp: "0".into(),
                custom_type: ACTIVE_WORK_CUSTOM_TYPE.into(),
                data: Some(serde_json::json!({"engineFocus": true, "pmHome": true})),
            }));
            let child = FileEntry::Entry(SessionEntry::Custom(CustomEntry {
                kind: CustomEntryType::Marker,
                id: "child".into(),
                parent_id: Some(id.into()),
                timestamp: "1".into(),
                custom_type: "unrelated".into(),
                data: None,
            }));
            let mut manager =
                SessionManager::in_memory("/tmp", None, Some(vec![home, child])).unwrap();
            assert!(personal_home(focus_markers(&manager)));
            assert!(!scope_focus(focus_markers(&manager)).2);
            manager
                .append_custom_entry(
                    LEGACY_SCOPE_CUSTOM_TYPE,
                    Some(crate::work_context::legacy_marker_data(true)),
                )
                .unwrap();
            assert!(scope_focus(focus_markers(&manager)).2);
            manager.branch("child").unwrap();
            assert!(personal_home(focus_markers(&manager)));
            assert!(!scope_focus(focus_markers(&manager)).2);
        }
    }
}
