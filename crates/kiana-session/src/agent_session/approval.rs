//! 实现 Core 的审批记录和权限持久化，提供审批对话与权限检查所用的辅助项。
//! 审批 Broker 和工具调用钩子通过这些方法处理请求、决策与执行记录。

mod standing;

use super::*;

/// 权限层阻止工具调用时的统一返回。
/// 把 `apply_patch` 的补丁文本解析成权限层可见的目标路径。
///
/// `apply_patch` 的参数只有一段补丁文本，权限分类器原本看不到任何路径（只能按
/// `Other` 整个工具批准）。这里复用真正的补丁解析器，把 Add/Delete/Update/Move
/// 的目标路径写成 [`PERMISSION_PATHS_ARG`]，让写策略、受保护目录、PathPrefix 规则与
/// 持久批准的路径范围都能生效。解析失败时不注入路径：请求仍是 `Write`，但没有可批准
/// 的目标，审批只能“允许一次”，不会退化成整个工具放行。
pub(super) fn with_apply_patch_permission_paths(mut args: JsonValue) -> JsonValue {
    // 该键只能由本函数从补丁中解析后注入。先无条件删除客户端传入的同名键，
    // 否则解析失败/缺少 patch 时，模型自报的无害路径会原样进入权限层。
    if let Some(object) = args.as_object_mut() {
        object.remove(PERMISSION_PATHS_ARG);
    }
    if let Some(folded) = kiana_tools::apply_patch::prepare_apply_patch_arguments(&mut args) {
        args = folded;
    }
    let Some(patch) = args.get("patch").and_then(JsonValue::as_str) else {
        return args;
    };
    let Ok(hunks) = kiana_tools::streaming_parser::parse_patch(patch) else {
        return args;
    };
    let mut paths: Vec<JsonValue> = Vec::new();
    for hunk in hunks {
        match hunk {
            kiana_tools::streaming_parser::Hunk::AddFile { path, .. }
            | kiana_tools::streaming_parser::Hunk::DeleteFile { path } => {
                paths.push(JsonValue::String(path));
            }
            kiana_tools::streaming_parser::Hunk::UpdateFile {
                path, move_path, ..
            } => {
                paths.push(JsonValue::String(path));
                if let Some(move_path) = move_path {
                    paths.push(JsonValue::String(move_path));
                }
            }
        }
    }
    if paths.is_empty() {
        return args;
    }
    if let Some(object) = args.as_object_mut() {
        object.insert(PERMISSION_PATHS_ARG.to_string(), JsonValue::Array(paths));
    }
    args
}

pub(super) fn blocked_tool_result(reason: String) -> BeforeToolCallResult {
    BeforeToolCallResult {
        block: Some(true),
        reason: Some(reason),
        terminate: Some(false),
    }
}

/// 把 `shellCommandPrefix` 拼到 bash 工具的 `command` 参数上（仅用于权限检查）。
pub(crate) fn with_shell_command_prefix(args: &JsonValue, prefix: &str) -> JsonValue {
    let JsonValue::Object(map) = args else {
        return args.clone();
    };
    let Some(command) = map.get("command").and_then(JsonValue::as_str) else {
        return args.clone();
    };
    let mut map = map.clone();
    map.insert(
        "command".to_string(),
        JsonValue::String(format!("{prefix}\n{command}")),
    );
    JsonValue::Object(map)
}

/// 审批对话框的固定选项文本（UI 返回同一字符串）。
/// InterruptedPrompt 重放标记（custom entry，不进入 LLM 上下文）。
pub(super) const RECOVERY_REPLAY_MARKER: &str = "kiana.recovery-replay";
/// 重放意图标记：在发请求前写入；只有 [RECOVERY_REPLAY_MARKER] 才表示“已派发”。
///
/// 两阶段标记避免 `start_run` 失败后永久抑制重放（旧实现先写 dispatched 再发请求）。
pub(super) const RECOVERY_REPLAY_INTENT: &str = "kiana.recovery-replay-intent";
const APPROVAL_ALLOW_ONCE: &str = "Allow once";
const APPROVAL_ALWAYS: &str = "Always allow";
const APPROVAL_REJECT: &str = "Reject";
const APPROVAL_SCOPE_SESSION: &str = "This session";
const APPROVAL_SCOPE_PROJECT: &str = "This project";
const APPROVAL_SCOPE_LOCAL: &str = "This machine (local)";
/// CLI `--yes` 自动批准的审计原因（`permission_decided.reason`）。
pub const AUTO_APPROVE_REASON: &str = "Auto-approved by --yes (no interactive UI).";

/// 结构化审批：三次以内的选择（主选择 → 作用域 / 拒绝原因）。
///
/// 使用 `ExtensionUiContext::select` 而不是旧的 Yes/No `confirm`，这样 TUI 与 RPC 都能
/// 展示「只允许一次 / 总是允许 / 拒绝」。选择器关闭或返回未知值时按拒绝处理
/// （fail-closed）。
pub(super) async fn ask_for_approval(
    ui_context: &dyn ExtensionUiContext,
    prompt: &str,
) -> ApprovalDecision {
    let title = format!("Permission required\n{prompt}");
    let options = vec![
        APPROVAL_ALLOW_ONCE.to_string(),
        APPROVAL_ALWAYS.to_string(),
        APPROVAL_REJECT.to_string(),
    ];
    let Some(choice) = ui_context.select(&title, &options, None).await else {
        return ApprovalDecision::Reject {
            reason: Some("Approval was cancelled.".to_string()),
        };
    };
    match choice.as_str() {
        APPROVAL_ALLOW_ONCE => ApprovalDecision::AllowOnce,
        APPROVAL_ALWAYS => {
            let scopes = vec![
                APPROVAL_SCOPE_SESSION.to_string(),
                APPROVAL_SCOPE_PROJECT.to_string(),
                APPROVAL_SCOPE_LOCAL.to_string(),
            ];
            let Some(scope) = ui_context
                .select("Remember this permission?", &scopes, None)
                .await
            else {
                return ApprovalDecision::Reject {
                    reason: Some("Approval was cancelled.".to_string()),
                };
            };
            let scope = match scope.as_str() {
                APPROVAL_SCOPE_SESSION => ApprovalScope::Session,
                APPROVAL_SCOPE_PROJECT => ApprovalScope::Project,
                APPROVAL_SCOPE_LOCAL => ApprovalScope::Local,
                _ => {
                    return ApprovalDecision::Reject {
                        reason: Some("Unknown permission scope.".to_string()),
                    };
                }
            };
            ApprovalDecision::AllowAlways { scope }
        }
        APPROVAL_REJECT => {
            let reason = ui_context
                .input("Reason for rejecting (optional)", None, None)
                .await
                .and_then(|reason| {
                    let reason = reason.trim().to_string();
                    (!reason.is_empty()).then_some(reason)
                });
            ApprovalDecision::Reject { reason }
        }
        _ => ApprovalDecision::Reject {
            reason: Some("Unknown permission choice.".to_string()),
        },
    }
}

/// 审批卡选择 → 权限层决策。
pub(super) fn permission_card_choice_to_decision(choice: PermissionCardChoice) -> ApprovalDecision {
    match choice {
        PermissionCardChoice::AllowOnce => ApprovalDecision::AllowOnce,
        PermissionCardChoice::AllowAlways(scope) => ApprovalDecision::AllowAlways {
            scope: match scope {
                PermissionScopeKind::Session => ApprovalScope::Session,
                PermissionScopeKind::Project => ApprovalScope::Project,
                PermissionScopeKind::Local => ApprovalScope::Local,
            },
        },
        PermissionCardChoice::Reject { reason } => ApprovalDecision::Reject { reason },
    }
}

/// 构造 per-tool 审批卡请求。
///
/// `dangerous` 必须来自权限层的命令分析（[`PermissionRequest::is_dangerous`]），不能用
/// 调用方的猜测：危险动作在卡片里默认聚焦 Reject 且 Enter 不批准。
pub(super) fn build_permission_card_request(
    request: &PermissionRequest,
    reason: String,
    always_scopes: Vec<PermissionScopeKind>,
) -> PermissionCardRequest {
    PermissionCardRequest {
        tool_name: request.tool_name.clone(),
        args: request.args.clone(),
        cwd: request.cwd.display().to_string(),
        decision_reason: reason,
        always_scopes,
        dangerous: request.is_dangerous(),
    }
}

/// PreToolUse hook 对工具调用流程的影响。
pub(super) enum PreToolUseHookEffect {
    /// 继续执行；`allow` 表示 hook 显式 `permissionDecision: allow`（可跳过权限层的
    /// Ask，但不能覆盖 deny），`additional_context` 是已转义的模型上下文。
    Continue {
        allow: bool,
        additional_context: Option<String>,
    },
    /// 阻断本次调用。
    Block(BeforeToolCallResult),
}

impl Core {
    pub(super) async fn permission_request_hook(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        tool_use_id: &str,
        input: JsonValue,
    ) -> Option<HookOutcome> {
        let annotations = self.tool_annotations(&request.tool_name);
        let suggestions = if allows_persistent_approval(annotations.as_ref())
            && engine.approval_can_persist(request)
        {
            ApprovalDecision::AllowAlways {
                scope: ApprovalScope::Session,
            }
            .rules_for(request)
            .iter()
            .map(PermissionRule::to_settings_value)
            .collect()
        } else {
            Vec::new()
        };
        let input = self
            .hook_input(HookEvent::PermissionRequest)
            .with_tool_call(&request.tool_name, input)
            .with_tool_use_id(tool_use_id)
            .with_permission_suggestions(JsonValue::Array(suggestions));
        self.run_hook_event(&input).await.ok().flatten()
    }

    pub(super) async fn permission_prompt_notification(&self, tool_name: &str) {
        let input = self.permission_prompt_notification_input(tool_name);
        let _ = self.run_hook_event(&input).await;
    }

    fn permission_prompt_notification_input(&self, tool_name: &str) -> HookInput {
        self.hook_input(HookEvent::Notification).with_notification(
            "permission_prompt",
            format!("Permission is required to use {tool_name}."),
            "Permission required",
        )
    }

    /// 本会话的审批 Broker 句柄（进程内；未注册时请求会 fail-closed）。
    pub(super) fn approval_broker_handle(&self) -> crate::approval_broker::ApprovalBrokerHandle {
        crate::approval_broker::ApprovalBrokerHandle::new(
            self.registry_id.load(Ordering::SeqCst) as usize,
            Arc::clone(&self.approval_waiters),
            self.approval_ttl_ms.load(Ordering::SeqCst),
        )
    }

    fn approval_store(&self) -> Option<Arc<crate::subagent::DurableWorkStore>> {
        self.continuity
            .as_ref()
            .and_then(|continuity| continuity.work_store().cloned())
    }

    /// 持久化一条审批请求，把 Work 置为 `awaiting_approval` 并通知监听者。
    ///
    /// 只记录 `Ask` 的最终形态；不重新裁决。持久化失败返回 Err，Broker 会让调用方
    /// fail-closed。
    /// 记录审批执行阶段（dispatch / result / outcome_unknown）。
    ///
    /// append-only custom entry；写入失败必须让调用方 fail-closed（执行前）或至少
    /// 留下诊断（执行后）。不新建第二套存储。
    pub(crate) fn record_approval_execution(
        &self,
        approval_id: &str,
        phase: &str,
        data: serde_json::Value,
    ) -> Result<(), String> {
        let payload = serde_json::json!({
            "approvalId": approval_id,
            "phase": phase,
            "atMs": crate::approval_broker::now_ms(),
            "data": data,
        });
        self.with_session_mut(|manager| {
            let transaction = CommitTransaction::begin(manager);
            if phase == "dispatch"
                && crate::approval_broker::grant_revoked_for_dispatch(
                    &manager.get_branch(None),
                    &manager.get_entries(),
                    approval_id,
                )
            {
                return Err("standing approval grant was revoked".to_string());
            }
            let result = manager.append_custom_entry(
                crate::approval_broker::APPROVAL_EXECUTION_CUSTOM_TYPE,
                Some(payload),
            );
            if result.is_err() {
                transaction.rollback(manager);
            }
            result.map_err(|error| error.to_string())
        })
        .map(|_| ())
    }

    pub(crate) async fn freeze_unknown_approval_execution(&self, approval_id: &str) {
        use crate::subagent::work_store::WorkLifecycle;
        let Some(store) = self.approval_store() else {
            return;
        };
        let Some(view) = crate::approval_broker::fold_approvals(
            &self.branch(),
            crate::approval_broker::now_ms(),
        )
        .into_iter()
        .find(|view| view.record.approval_id == approval_id) else {
            return;
        };
        let work_id = crate::subagent::WorkId(view.record.work_id);
        if let Ok(Some(header)) = store.load_work(&self.session_id(), work_id).await
            && let Some(run) = header
                .active_run()
                .filter(|run| run.run_id.0 == view.record.run_id)
        {
            let binding = recovery_protocol::run_binding(&header, run);
            if store
                .freeze_recovery(&self.session_id(), &binding, header.revision)
                .await
                .is_ok()
            {
                self.invalidate_work_scope();
            } else if header.state != WorkLifecycle::NeedsManualReconciliation {
                self.record_persistence_error("could not freeze Work with an unknown tool outcome");
            }
        }
    }

    pub(crate) async fn begin_approval(
        &self,
        mut record: crate::approval_broker::ApprovalRecord,
        argument_summary: crate::approval_broker::ApprovalArgumentSummary,
    ) -> Result<(), AgentSessionError> {
        use crate::subagent::work_store::WorkLifecycle;
        if record.work_uid.is_none()
            && let Some(store) = self.approval_store()
            && let Some(header) = store
                .load_work(&self.session_id(), crate::subagent::WorkId(record.work_id))
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?
        {
            record.work_uid = Some(header.work_uid);
        }
        // 先置 Work 子状态再写请求：决定方只会在看到请求后行动，此时 CAS 已生效。
        let mut state_set = false;
        if let Some(store) = self.approval_store()
            && record.work_uid.is_some()
        {
            store
                .set_work_state(
                    &self.session_id(),
                    crate::subagent::WorkId(record.work_id),
                    &[WorkLifecycle::Running, WorkLifecycle::AwaitingApproval],
                    WorkLifecycle::AwaitingApproval,
                )
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            state_set = true;
            self.invalidate_work_scope();
        }
        let mut data = crate::approval_broker::request_data(&record);
        data["argumentSummary"] = serde_json::json!(argument_summary);
        let appended = self.with_session_mut(|manager| {
            let transaction = CommitTransaction::begin(manager);
            let result = manager
                .append_custom_entry(
                    crate::approval_broker::APPROVAL_REQUEST_CUSTOM_TYPE,
                    Some(data),
                )
                .map(|_| ())
                .map_err(|error| AgentSessionError::other(error.to_string()));
            if result.is_err() {
                transaction.rollback(manager);
            }
            result
        });
        if let Err(error) = appended {
            if state_set && let Some(store) = self.approval_store() {
                store
                    .set_work_state(
                        &self.session_id(),
                        crate::subagent::WorkId(record.work_id),
                        &[WorkLifecycle::AwaitingApproval],
                        WorkLifecycle::Running,
                    )
                    .await
                    .map_err(|rollback| {
                        AgentSessionError::other(format!(
                            "{error}; approval rollback failed: {rollback}"
                        ))
                    })?;
                self.invalidate_work_scope();
            }
            return Err(error);
        }
        self.emit(AgentSessionEvent::PermissionRequested {
            tool_name: record.tool.clone(),
            action: "approval".to_string(),
            summary: record.prompt.clone(),
            target: record.tool.clone(),
            reason: record.reason.clone(),
            approval_id: Some(record.approval_id.clone()),
        });
        self.spawn_notification_hooks(vec![
            self.permission_prompt_notification_input(&record.tool),
        ]);
        Ok(())
    }

    /// 记录一次审批决定（first-wins）并唤醒等待者。
    ///
    /// 批准：Work `awaiting_approval → running`，同一 Run 继续执行绑定的 tool call。
    /// 拒绝/过期：同一 Run 落定 `failed`（`approval_denied`/`approval_expired`），
    /// 工具不执行。
    pub(crate) async fn decide_approval(
        &self,
        approval_id: &str,
        requested: crate::approval_broker::ApprovalDecisionKind,
        decided_by: &str,
        reason: Option<String>,
    ) -> Result<crate::approval_broker::ApprovalView, AgentSessionError> {
        use crate::approval_broker::ApprovalDecisionKind;
        use crate::subagent::WorkStore as _;
        use crate::subagent::work_store::WorkLifecycle;
        let now = crate::approval_broker::now_ms();
        let branch = self.branch();
        let Some(view) = crate::approval_broker::fold_approvals(&branch, now)
            .into_iter()
            .find(|view| view.record.approval_id == approval_id)
        else {
            return Err(AgentSessionError::other(format!(
                "unknown approval {approval_id}"
            )));
        };
        let existing = view.decision.as_ref();
        let decision = existing.map(|record| record.decision).unwrap_or_else(|| {
            if now >= view.record.expires_at_ms {
                ApprovalDecisionKind::Expired
            } else {
                requested
            }
        });
        if existing.is_none() {
            self.record_approval_decision(approval_id, decision, decided_by, now, reason.clone())?;
        }
        let owner = self.session_id();
        let store = self.approval_store();
        let header = if let (Some(store), Some(uid)) = (&store, &view.record.work_uid) {
            let header = store
                .load_work(&owner, crate::subagent::WorkId(view.record.work_id))
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?
                .filter(|header| {
                    &header.work_uid == uid && header.runs.contains_key(&view.record.run_id)
                })
                .ok_or_else(|| AgentSessionError::other("approval Work or Run is unavailable"))?;
            Some(header)
        } else {
            None
        };
        if decision.is_approved()
            && let (Some(store), Some(header)) = (&store, &header)
            && header
                .active_run_id
                .as_ref()
                .is_some_and(|run| run.0 == view.record.run_id)
            && header.state == WorkLifecycle::AwaitingApproval
        {
            store
                .set_work_state(
                    &owner,
                    header.work_id,
                    &[WorkLifecycle::AwaitingApproval],
                    WorkLifecycle::Running,
                )
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            self.invalidate_work_scope();
        }
        if matches!(
            decision,
            ApprovalDecisionKind::Denied | ApprovalDecisionKind::Expired
        ) && let (Some(store), Some(run)) = (
            &store,
            header
                .as_ref()
                .and_then(|h| h.runs.get(&view.record.run_id)),
        ) && !run.is_terminal()
        {
            let stop_reason = if decision == ApprovalDecisionKind::Expired {
                "approval_expired"
            } else {
                "approval_denied"
            };
            let error = format!(
                "work {} run {} failed: {stop_reason}",
                view.record.work_id, view.record.run_id
            );
            let result = crate::subagent::WorkResult {
                protocol: crate::subagent::WORK_PROTOCOL_VERSION,
                work_id: crate::subagent::WorkId(view.record.work_id),
                run_id: Some(crate::subagent::RunId::new(view.record.run_id.clone())),
                terminal: crate::subagent::WorkTerminal::Failed {
                    error,
                    stop_reason: Some(stop_reason.to_string()),
                },
                usage: crate::subagent::WorkUsage::default(),
                acceptance: None,
                evidence: Vec::new(),
                receipt_scopes: Vec::new(),
                session_file: run.session_file().map(str::to_owned),
                isolation: AgentSession::record_workspace_ownership(run)
                    .map(crate::subagent::WorkIsolation::from_workspace),
                review_gate: None,
                started_at_ms: view.record.created_at_ms,
                finished_at_ms: now,
            };
            store
                .finish(&self.session_id(), &result)
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
        }
        self.approval_broker_handle()
            .resolve_local(approval_id, decision);
        self.emit(AgentSessionEvent::PermissionDecided {
            tool_name: view.record.tool.clone(),
            decision: decision.as_str().to_string(),
            scope: None,
            reason,
            target: view.record.tool.clone(),
            approval_id: Some(approval_id.to_string()),
        });
        let branch = self.branch();
        let now = crate::approval_broker::now_ms();
        crate::approval_broker::fold_approvals(&branch, now)
            .into_iter()
            .find(|view| view.record.approval_id == approval_id)
            .ok_or_else(|| AgentSessionError::other("approval disappeared after decision"))
    }

    /// 启动/查询时清理过期审批：写 `expired` 决定并落定同一 Run。
    pub(crate) async fn expire_approval(
        &self,
        approval_id: &str,
    ) -> Result<crate::approval_broker::ApprovalView, AgentSessionError> {
        self.decide_approval(
            approval_id,
            crate::approval_broker::ApprovalDecisionKind::Expired,
            "policy",
            Some("approval expired".to_string()),
        )
        .await
    }

    /// 仅持久化审批过期决定（不直接覆盖 Work 终态，交由恢复引擎以 CAS 保留 `session_file` 落定）。
    pub(crate) fn record_approval_expired_decision(
        &self,
        approval_id: &str,
    ) -> Result<(), AgentSessionError> {
        use crate::approval_broker::{
            APPROVAL_DECISION_CUSTOM_TYPE, ApprovalDecisionKind, ApprovalDecisionRecord,
        };

        let now = crate::approval_broker::now_ms();
        let branch = self.branch();
        let Some(view) = crate::approval_broker::fold_approvals(&branch, now)
            .into_iter()
            .find(|view| view.record.approval_id == approval_id)
        else {
            return Err(AgentSessionError::other(format!(
                "unknown approval {approval_id}"
            )));
        };
        if let Some(existing) = view.decision {
            self.approval_broker_handle()
                .resolve_local(approval_id, existing.decision);
            return Ok(());
        }
        let reason = Some("approval expired".to_string());
        let decision_record = ApprovalDecisionRecord {
            approval_id: approval_id.to_string(),
            decision: ApprovalDecisionKind::Expired,
            decided_by: "policy".to_string(),
            decided_at_ms: now,
            reason: reason.clone(),
        };
        let data = crate::approval_broker::decision_data(&decision_record);
        self.with_session_mut(|manager| {
            manager
                .append_custom_entry(APPROVAL_DECISION_CUSTOM_TYPE, Some(data))
                .map(|_| ())
                .map_err(|error| AgentSessionError::other(error.to_string()))
        })?;
        self.approval_broker_handle()
            .resolve_local(approval_id, ApprovalDecisionKind::Expired);
        self.emit(AgentSessionEvent::PermissionDecided {
            tool_name: view.record.tool.clone(),
            decision: ApprovalDecisionKind::Expired.as_str().to_string(),
            scope: None,
            reason,
            target: view.record.tool,
            approval_id: Some(approval_id.to_string()),
        });
        Ok(())
    }

    /// 把 `AllowAlways` 写入对应作用域，并把规则立即加入当前引擎。
    ///
    /// `Deny` 规则仍优先（引擎的匹配顺序不变），所以这里只生成 `Allow` 规则。
    pub(super) fn persist_approval(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        scope: ApprovalScope,
    ) -> Result<(), String> {
        // MCP annotations 是不可信提示：destructive/open-world 工具只允许“本次批准”，
        // 不能写成 session/local/user 规则。非 MCP 工具没有 annotations，恒为允许。
        let annotations = self.tool_annotations(&request.tool_name);
        if !allows_persistent_approval(annotations.as_ref()) {
            return Err(
                "This MCP tool declares destructive/open-world behavior; approve it once per call."
                    .to_string(),
            );
        }
        // 安全确认（`.git`/`.kiana` 写入）每次都必须重新询问；即使 UI 客户端无视
        // `always_scopes` 直接返回 AllowAlways，也在这里 fail-closed。
        if !engine.approval_can_persist(request) {
            return Err(
                "This action writes to a protected .git/.kiana path; approve it once per call."
                    .to_string(),
            );
        }
        let decision = ApprovalDecision::AllowAlways { scope };
        let rules = decision.rules_for(request);
        if rules.is_empty() {
            return Err("Could not derive a permission rule for this action.".to_string());
        }
        match scope {
            ApprovalScope::Session => {
                engine.record_session_allow(request);
                return Ok(());
            }
            ApprovalScope::Local => {
                self.settings_manager
                    .update_local_permissions(|permissions| {
                        let previous = permissions.clone();
                        for rule in &rules {
                            kiana_config::settings::permissions::append_rule_to_permissions(
                                permissions,
                                &rule.to_settings_value(),
                            )?;
                        }
                        Ok(*permissions != previous)
                    })
                    .map_err(|error| {
                        format!("Could not save the local permission rule: {error}")
                    })?;
            }
            ApprovalScope::Project => {
                let values = rules
                    .iter()
                    .map(PermissionRule::to_settings_value)
                    .collect::<Vec<_>>();
                let mut append_error = None;
                self.settings_manager
                    .update_project_permissions(|current| {
                        // 已有的 `permissions` 类型不对时不要覆盖用户配置：保留原值并把
                        // 错误交给调用方，让本次调用 fail-closed。
                        if let Some(value) = current
                            && !value.is_object()
                        {
                            append_error =
                                Some("project permissions must be a JSON object".to_string());
                            return value.clone();
                        }
                        let mut permissions = current
                            .cloned()
                            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
                        for value in &values {
                            if let Err(error) =
                                kiana_config::settings::permissions::append_rule_to_permissions(
                                    &mut permissions,
                                    value,
                                )
                            {
                                append_error = Some(error.to_string());
                            }
                        }
                        permissions
                    })
                    .map_err(|error| {
                        format!("Could not save the project permission rule: {error}")
                    })?;
                if let Some(error) = append_error {
                    return Err(format!(
                        "Could not save the project permission rule: {error}"
                    ));
                }
            }
        }
        engine.add_rules(rules);
        Ok(())
    }
}
