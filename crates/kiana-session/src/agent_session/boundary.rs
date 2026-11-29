//! 实现 Core 的边界消息处理、挂起消息冲刷和空闲等待。
//! 会话运行和 Agent 钩子通过这些方法处理回合边界并等待会话空闲。

use super::*;

impl Core {
    /// `_buildBoundaryContext`。
    pub(super) fn build_boundary_context(
        &self,
        drafts: Vec<SessionBoundaryDraft>,
        boundary: &str,
    ) -> Result<BoundaryContextPreview, AgentSessionError> {
        let manager = self.create_boundary_preview_manager(&drafts)?;
        let projection = manager.build_session_projection();
        // P2-A：扩展看到的边界预览也必须是 scoped 视图，否则它生成的压缩摘要可能
        // 包含其它 Work 的内容。
        let scoped = self
            .resolve_scope_sync(&projection)
            .ok()
            .filter(|scope| scope.status == crate::work_context::ScopeStatus::Applied);
        let (context_entries, context_messages) = match &scoped {
            Some(scope) => {
                let included: std::collections::HashSet<&str> = scope
                    .included_entry_ids
                    .iter()
                    .map(String::as_str)
                    .collect();
                (
                    projection
                        .entries
                        .iter()
                        .filter(|entry| included.contains(entry.source_entry.id()))
                        .cloned()
                        .collect(),
                    scope.messages.clone(),
                )
            }
            None => (projection.entries, projection.messages),
        };
        let pending_messages = self.get_pending_boundary_messages();
        let llm_messages = convert_to_llm(&context_messages);
        let final_role = llm_messages.last().map(|message| message.role());
        let has_non_system_context = llm_messages
            .iter()
            .any(|message| message.role() != "system");
        let context_can_continue = has_non_system_context && final_role != Some("assistant");
        let pending_custom_context = !lock(&self.pending_custom_messages).is_empty();
        Ok(BoundaryContextPreview {
            context_entries,
            context_messages,
            llm_messages,
            pending_messages,
            can_continue: context_can_continue
                || pending_custom_context
                || if boundary == "turn_end" {
                    self.agent.has_queued_messages()
                } else {
                    final_role == Some("assistant") && self.agent.has_queued_messages()
                },
        })
    }

    fn get_pending_boundary_messages(&self) -> Vec<AgentMessage> {
        let mut messages = self.agent.peek_queued_messages();
        messages.extend(
            lock(&self.pending_custom_messages)
                .iter()
                .map(custom_message_agent_message),
        );
        messages
    }

    fn create_boundary_preview_manager(
        &self,
        drafts: &[SessionBoundaryDraft],
    ) -> Result<SessionManager, AgentSessionError> {
        let (header, branch) =
            self.with_session(|manager| (manager.get_header().cloned(), manager.get_branch(None)));
        let Some(header) = header else {
            return Err(AgentSessionError::SessionHeaderMissing);
        };
        let mut files = vec![FileEntry::Header(header)];
        files.extend(branch.into_iter().map(FileEntry::Entry));
        let mut manager = SessionManager::in_memory(&self.cwd, None, Some(files))
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        self.apply_boundary_drafts(&mut manager, drafts, None)?;
        Ok(manager)
    }

    fn apply_boundary_drafts(
        &self,
        manager: &mut SessionManager,
        drafts: &[SessionBoundaryDraft],
        applied_scope: Option<&crate::work_context::ScopedProjection>,
    ) -> Result<Vec<SessionEntry>, AgentSessionError> {
        let mut appended = Vec::new();
        for draft in drafts {
            let entry_id = match draft {
                SessionBoundaryDraft::Custom(draft) => manager
                    .append_custom_entry(&draft.custom_type, draft.data.clone())
                    .map_err(|error| AgentSessionError::other(error.to_string()))?,
                SessionBoundaryDraft::CustomMessage(draft) => manager
                    .append_custom_message_entry(
                        &draft.custom_type,
                        serde_json::to_value(&draft.content).unwrap_or(serde_json::Value::Null),
                        draft.display,
                        draft.details.clone(),
                    )
                    .map_err(|error| AgentSessionError::other(error.to_string()))?,
                SessionBoundaryDraft::ContextEdit(draft) => manager
                    .append_context_edit(&draft.target_id, draft.replacement.clone())
                    .map_err(|error| AgentSessionError::other(error.to_string()))?,
                SessionBoundaryDraft::Compaction(draft) => {
                    let projected = manager.build_session_projection();
                    let branch = manager.get_branch(None);
                    let tokens_before =
                        estimate_projected_context_tokens(&projected, &branch).tokens;
                    if let Some(scope) = applied_scope {
                        // P2-A：扩展边界压缩同样遵守 Work 隔离，写 checkpoint 而不是全局条目。
                        let prior_covered = scope
                            .work_id
                            .and_then(|work_id| {
                                crate::work_context::latest_work_checkpoint(
                                    &branch,
                                    work_id,
                                    scope.work_uid.as_deref(),
                                )
                            })
                            .map(|(_, checkpoint)| checkpoint.covered_entry_ids)
                            .unwrap_or_default();
                        let mut covered = prior_covered;
                        match draft.first_kept_entry_id.as_deref() {
                            Some(first_kept) => {
                                for entry_id in &scope.included_entry_ids {
                                    if entry_id == first_kept {
                                        break;
                                    }
                                    covered.push(entry_id.clone());
                                }
                            }
                            None => covered.extend(scope.included_entry_ids.iter().cloned()),
                        }
                        covered.sort();
                        covered.dedup();
                        let checkpoint = crate::work_context::WorkContextCheckpoint {
                            work_uid: scope.work_uid.clone(),
                            work_id: scope
                                .work_id
                                .map(|work_id| work_id.0.to_string())
                                .unwrap_or_default(),
                            summary: draft.summary.clone(),
                            covered_entry_ids: covered,
                            created_at_ms: now_ms().max(0) as u64,
                            policy_version: crate::work_context::WORK_CONTEXT_POLICY_VERSION,
                        };
                        let data = self.bind_work_checkpoint(manager, &checkpoint)?;
                        manager
                            .append_custom_entry(
                                crate::work_context::WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE,
                                Some(data),
                            )
                            .map_err(|error| AgentSessionError::other(error.to_string()))?
                    } else {
                        manager
                            .append_compaction(
                                &draft.summary,
                                draft.first_kept_entry_id.as_deref(),
                                tokens_before as f64,
                                draft.details.clone(),
                                Some(true),
                                draft.usage.clone(),
                            )
                            .map_err(|error| AgentSessionError::other(error.to_string()))?
                    }
                }
            };
            if let Some(entry) = manager.get_entry(&entry_id) {
                appended.push(entry.clone());
            }
        }
        Ok(appended)
    }

    pub(super) async fn commit_boundary_drafts(&self, drafts: Vec<SessionBoundaryDraft>) {
        // 压缩会从 live history 里删掉 read 工具结果；读记录必须同步失效，否则模型可以
        // 用“已经不存在的 read”授权 write/edit（计划第 2 周「读后写」的一部分）。
        // 这里用最保守的整表清空：只影响体验（压缩后第一次写需要重新 read）。
        let compaction_committed = drafts
            .iter()
            .any(|draft| matches!(draft, SessionBoundaryDraft::Compaction(_)));
        self.refresh_work_scope().await;
        let applied_scope = self
            .resolve_scope_sync(&self.projection())
            .ok()
            .filter(|scope| scope.status == crate::work_context::ScopeStatus::Applied);
        let appended = self.with_session_mut(|manager| {
            self.apply_boundary_drafts(manager, &drafts, applied_scope.as_ref())
        });
        match appended {
            Ok(appended) => {
                if compaction_committed {
                    self.read_state.clear();
                }
                self.refresh_finalized_context();
                for entry in appended {
                    self.emit(AgentSessionEvent::EntryAppended { entry });
                }
            }
            // TS 的 `_commitBoundaryDrafts` 没有 catch：写失败会中断这次边界派发并最终
            // reject run。边界钩子没有错误通道，记录后由 `_startRun` 结束时 reject。
            Err(error) => self.record_persistence_error(error),
        }
    }

    pub(super) fn report_invalid_boundary_continuation(&self, event: &str) {
        if let Some(runner) = self.runner() {
            runner.emit_error(ExtensionError {
                extension_path: "<boundary>".to_string(),
                event: event.to_string(),
                error: format!("{event} requested continuation without runnable model context"),
                stack: None,
            });
        }
    }

    /// `turn_end` 边界派发：先解析 assistant/toolResult 的持久化条目 id（assistant 条目
    /// 解析不到发 `ExtensionError` 并放弃；toolResult 条目解析不到时静默跳过），再构造
    /// context 并派发 `emit_boundary`，提交扩展 drafts，
    /// 最后按 context 的 `can_continue` 校验扩展的 `continue` 请求。返回是否继续。
    pub(super) async fn dispatch_turn_end_boundary(
        &self,
        message: &AssistantMessage,
        tool_results: &[ToolResultMessage],
    ) -> bool {
        *lock(&self.last_activity_outcome) = match message.stop_reason {
            StopReason::Aborted => AgentActivityOutcome::Aborted,
            StopReason::Error => AgentActivityOutcome::Error,
            _ => AgentActivityOutcome::Completed,
        };
        let assistant_message = AgentMessage::Standard(Message::Assistant(message.clone()));
        let message_entry_id = self.find_persisted_message_entry_id(&assistant_message);
        let Some(runner) = self.runner() else {
            return false;
        };
        if !runner.has_handlers("turn_end") {
            return false;
        }
        let Some(message_entry_id) = message_entry_id else {
            runner.emit_error(ExtensionError {
                extension_path: "<boundary>".to_string(),
                event: "turn_end".to_string(),
                error: "turn_end could not resolve the persisted assistant entry ID".to_string(),
                stack: None,
            });
            return false;
        };
        let tool_result_entry_ids: Vec<String> = tool_results
            .iter()
            .filter_map(|result| {
                let message = AgentMessage::Standard(Message::ToolResult(result.clone()));
                self.find_persisted_message_entry_id(&message)
            })
            .collect();
        let context = match self.build_boundary_context(Vec::new(), "turn_end") {
            Ok(context) => context,
            Err(_) => {
                return false;
            }
        };
        let base_event = BoundaryBaseEvent::TurnEnd(TurnEndEvent {
            entries: Vec::new(),
            r#continue: false,
            context,
            outcome: *lock(&self.last_activity_outcome),
            event_type: TurnEndEventType::TurnEnd,
            turn_index: self.turn_index.load(Ordering::SeqCst),
            message: assistant_message,
            tool_results: tool_results.to_vec(),
            message_entry_id,
            tool_result_entry_ids,
        });
        let core = lock(&self.self_ref).clone();
        let build: BuildBoundaryContext = Arc::new(move |drafts| {
            let core = core.clone();
            Box::pin(async move {
                match core.upgrade() {
                    Some(core) => core
                        .build_boundary_context(drafts, "turn_end")
                        .map_err(|error| error.to_string()),
                    None => Err("session is disposed".to_string()),
                }
            })
        });
        let boundary = runner.emit_boundary(base_event, build).await;
        let boundary = match boundary {
            Ok(boundary) => boundary,
            Err(_) => return false,
        };
        self.commit_boundary_drafts(boundary.entries.clone()).await;
        if boundary.r#continue
            && !self
                .build_boundary_context(Vec::new(), "turn_end")
                .map(|context| context.can_continue)
                .unwrap_or(false)
        {
            self.report_invalid_boundary_continuation("turn_end");
            return false;
        }
        boundary.r#continue
    }

    // -- 队列冲刷 -----------------------------------------------------------

    pub(super) fn flush_pending_custom_messages(&self) {
        let pending = std::mem::take(&mut *lock(&self.pending_custom_messages));
        for message in pending {
            if let Err(error) = self.append_custom_message(&message) {
                // TS 的 `_flushPendingCustomMessages` 没有 catch：第一个写失败即中断，
                // 剩余消息丢弃，异常向上抛出。
                self.record_persistence_error(&error);
                return;
            }
        }
    }

    pub(super) fn append_custom_message(
        &self,
        message: &CustomMessage,
    ) -> Result<(), SessionManagerError> {
        self.with_session_mut(|manager| {
            manager.append_custom_message_entry(
                &message.custom_type,
                message.content.clone(),
                message.display,
                message.details.clone(),
            )
        })?;
        self.refresh_finalized_context();
        let agent_message = custom_message_agent_message(message);
        self.emit(AgentSessionEvent::MessageStart {
            message: agent_message.clone(),
        });
        self.emit(AgentSessionEvent::MessageEnd {
            message: agent_message,
        });
        Ok(())
    }

    pub(super) fn flush_pending_bash_messages(&self) {
        let pending = std::mem::take(&mut *lock(&self.pending_bash_messages));
        if pending.is_empty() {
            return;
        }
        for message in pending {
            if let Err(error) =
                self.with_session_mut(|manager| manager.append_message(message.to_agent_message()))
            {
                self.record_persistence_error(&error);
                return;
            }
        }
        self.refresh_finalized_context();
    }

    // -- idle 等待 ----------------------------------------------------------

    pub(super) fn is_idle(&self) -> bool {
        !self.is_agent_run_active.load(Ordering::SeqCst) && !self.is_compacting()
    }

    pub(super) fn is_compacting(&self) -> bool {
        lock(&self.auto_compaction_abort).is_some()
            || lock(&self.compaction_abort).is_some()
            || lock(&self.branch_summary_abort).is_some()
    }

    pub(super) fn resolve_idle_wait_if_idle(&self) {
        if !self.is_idle() {
            return;
        }
        // TS 里所有等待者共享同一个 `_idleWaitPromise`；这里唤醒全部等待者。
        let senders = std::mem::take(&mut *lock(&self.idle_wait));
        for sender in senders {
            let _ = sender.send(());
        }
    }

    pub(super) async fn wait_for_idle(&self) {
        loop {
            if self.is_idle() {
                return;
            }
            let (sender, receiver) = tokio::sync::oneshot::channel();
            // 先登记再复查，避免 `_resolveIdleWaitIfIdle` 在检查与等待之间运行导致丢唤醒。
            lock(&self.idle_wait).push(sender);
            if self.is_idle() {
                self.resolve_idle_wait_if_idle();
            }
            let _ = receiver.await;
        }
    }
}
