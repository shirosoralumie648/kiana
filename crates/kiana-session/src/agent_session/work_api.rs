//! 提供 Work 的创建、提交、验证、验收、关闭、fork 和图查询。
//! 会话调用方通过这些方法操作 Work，启动恢复用它们终态化记录。

use super::*;
use crate::receipt::git_workspace_revision;
use kiana_session_core::work_protocol::commands::WorkCommand;

mod creation;
mod verification;

impl AgentSession {
    /// Returns the session-scoped [`kiana_core::artifact_store::ArtifactStore`] when the
    /// session is persisted on disk (`None` for ephemeral / in-memory sessions).
    pub fn artifact_store(&self) -> Option<Arc<kiana_core::artifact_store::ArtifactStore>> {
        self.core.artifact_store()
    }

    /// Resolve an uncertain Run under the current revision and ownership generation.
    pub async fn resolve_reconciliation(
        &self,
        work_uid: &str,
        resolution: crate::subagent::work_store::ReconciliationResolution,
        expected_revision: u64,
        expected_owner_epoch: u64,
    ) -> Result<crate::subagent::work_store::WorkHeader, crate::subagent::WorkStoreError> {
        use crate::subagent::WorkStoreError;
        if let Some(refusal) = self.execution_refusal() {
            return Err(WorkStoreError::new(refusal));
        }
        let store = self
            .durable_work_store()
            .ok_or_else(|| WorkStoreError::new("Work ledger unavailable"))?;
        let header = store
            .resolve_reconciliation(
                &self.session_id(),
                work_uid,
                resolution,
                expected_revision,
                expected_owner_epoch,
            )
            .await?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// 某个 Work 的全部 Run（按创建时间升序）。
    pub async fn work_runs(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<Vec<crate::subagent::WorkRecord>, String> {
        self.work_engine()
            .runs(work_id)
            .await
            .map_err(|error| error.to_string())
    }

    /// 把零 Run / 已拒绝的 Work 标记为 `submitted`（等待验证）。
    ///
    /// 有活动 Run 时拒绝：运行中的 Work 由 Run 终态自动进入 `submitted`。
    pub async fn submit_work(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let header = store
            .set_work_state(
                &self.session_id(),
                work_id,
                &[WorkLifecycle::Open, WorkLifecycle::Rejected],
                WorkLifecycle::Submitted,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// Internal migration and legacy protocol adapter for already decided verification outcomes.
    /// User-facing commands must use the AcceptanceGate or a review change request.
    #[doc(hidden)]
    pub async fn finish_work_verification(
        &self,
        work_id: crate::subagent::WorkId,
        accepted: bool,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let next = if accepted {
            WorkLifecycle::Accepted
        } else {
            WorkLifecycle::Rejected
        };
        let header = store
            .set_work_state(
                &self.session_id(),
                work_id,
                &[WorkLifecycle::Submitted],
                next,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// Records a user review change request against a Work owned by this session.
    pub async fn request_work_rework(
        &self,
        work_id: crate::subagent::WorkId,
        reason: Option<String>,
    ) -> Result<(), String> {
        let engine = self.work_engine();
        let session_id = self.session_id();
        let record = engine
            .status_id(work_id)
            .await
            .map_err(|error| error.to_string())?;
        if !record.is_writable_by(&session_id) {
            return Err(format!("Work {} is read-only in this session.", work_id.0));
        }
        let change = crate::work_d0::control::WorkControlChange {
            command: WorkCommand::ReviewRequestChange,
            payload: reason.as_deref().map_or_else(
                || serde_json::json!({}),
                |value| serde_json::json!({"reason":value}),
            ),
            actor: "user".into(),
            at_ms: crate::approval_broker::now_ms(),
            command_id: uuid::Uuid::new_v4().to_string(),
            submission: None,
        };
        engine
            .apply_control_record(&record, change)
            .await
            .map_err(|error| error.to_string())?;
        let data = serde_json::json!({
            "command": WorkCommand::ReviewRequestChange.as_str(),
            "workId": work_id.0.to_string(),
            "workUid": record.uid.as_str(),
            "reason": reason,
            "requestedBy": "user",
        });
        let entry = self.core.with_session_mut(|manager| {
            if manager.get_session_id() != session_id {
                return Err("The session changed while requesting Work rework.".to_string());
            }
            let id = manager
                .append_custom_entry("kiana.work.rework_requested", Some(data))
                .map_err(|error| format!("Work change request was committed but writing session history failed: {error}"))?;
            Ok(manager.get_entry(&id).cloned())
        })?;
        if let Some(entry) = entry {
            self.core.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(())
    }

    /// Record the history for a feedback operation at most once in this session.
    /// An entry on another branch is not copied into the active branch.
    pub(crate) fn record_usage_rework_history(
        &self,
        session_id: &str,
        work_id: crate::subagent::WorkId,
        work_uid: &str,
        reason: &str,
        command_id: &str,
    ) -> Result<(), String> {
        let data = serde_json::json!({
            "command": WorkCommand::ReviewRequestChange.as_str(),
            "commandId": command_id,
            "workId": work_id.0.to_string(),
            "workUid": work_uid,
            "reason": reason,
            "requestedBy": "user",
        });
        let entry = self.core.with_session_mut(|manager| {
            if manager.get_session_id() != session_id {
                return Err("The session changed while recording feedback rework.".to_owned());
            }
            let mut seen = false;
            for entry in manager.get_entries() {
                if let SessionEntry::Custom(custom) = entry
                    && custom.custom_type == "kiana.work.rework_requested"
                    && custom.data.as_ref().and_then(|value| value["commandId"].as_str()) == Some(command_id)
                {
                    if custom.data.as_ref() != Some(&data) {
                        return Err("Feedback rework history has conflicting operation identity.".to_owned());
                    }
                    seen = true;
                }
            }
            if seen {
                return Ok(None);
            }
            let id = manager.append_custom_entry("kiana.work.rework_requested", Some(data))
                .map_err(|error| format!("Work change request was committed but writing session history failed: {error}"))?;
            Ok(manager.get_entry(&id).cloned())
        })?;
        if let Some(entry) = entry {
            self.core.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(())
    }

    /// 统一 Verification Gate（VER-01 / VER-02）。
    ///
    /// 与 `finish_work_verification` 的裸状态转换不同，本方法必须：
    /// 1. 只验证 `Submitted` 的 Work；
    /// 2. 使用创建时冻结的 `acceptance_criteria`；
    /// 3. 复核持久化工具凭证，并从匹配的原始输出判定命令验收条件；
    /// 4. 用实际工作区的 `git` revision 绑定结论；
    /// 5. 把结论写入 `kiana.work.verification` 审计条目后才改变状态。
    ///
    /// 任一条件无法满足时返回 `Unverified` 并保持 `Submitted`：没有证据就不能
    /// 产生 Verified Acceptance。
    pub async fn verify_work(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<crate::subagent::WorkAcceptanceDecision, String> {
        self.verify_candidate(work_id, None).await
    }

    /// Verify only the exact terminal run signalled by the dispatcher.
    pub async fn verify_work_run(
        &self,
        work_id: crate::subagent::WorkId,
        run_id: &crate::subagent::RunId,
    ) -> Result<crate::subagent::WorkAcceptanceDecision, String> {
        self.verify_candidate(work_id, Some(run_id)).await
    }

    async fn verify_candidate(
        &self,
        work_id: crate::subagent::WorkId,
        expected_run: Option<&crate::subagent::RunId>,
    ) -> Result<crate::subagent::WorkAcceptanceDecision, String> {
        use crate::subagent::WorkVerdict;
        use crate::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest};
        use crate::work_d0::types::{ConversationId, WorkUid};

        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let session_id = self.session_id();
        let v3_ledger = DurableWorkLedgerV3::new(store.root(), &session_id);
        let v3_snapshot = v3_ledger
            .snapshot()
            .await
            .map_err(|error| error.to_string())?;
        let (header, v3_state) = match store.load_work(&session_id, work_id).await {
            Ok(Some(header)) => {
                let uid = WorkUid(header.work_uid.clone());
                let v3_state = v3_snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.works.get(&uid).cloned());
                (header, v3_state)
            }
            Ok(None) => {
                return Err(format!("Work {} was not found in this session.", work_id.0));
            }
            Err(_) if v3_snapshot.is_some() => {
                let record = self
                    .work_engine()
                    .status_id(work_id)
                    .await
                    .map_err(|error| error.to_string())?;
                let header = record.legacy.ok_or_else(|| {
                    format!(
                        "Work {} has no legacy run evidence available for offline verification.",
                        work_id.0
                    )
                })?;
                (header, record.current)
            }
            Err(error) => return Err(error.to_string()),
        };
        verification::require_submitted(&header, v3_state.as_ref(), expected_run)?;
        let (report, verification_record, decision) =
            self.inspect_candidate(&header, v3_state.as_ref()).await;
        self.record_work_verification_audit(&header, &decision)?;
        if decision.verdict != WorkVerdict::Unverified {
            let suggestion =
                self.project_check_suggestion(&header, &decision, report.evidence.as_ref());
            if let Some(state) = v3_state {
                let settled = v3_ledger
                    .commit_async(
                        state.revision,
                        LedgerChange::RecordVerificationOutcome {
                            request: LedgerRequest {
                                work_uid: verification_record.work.clone(),
                                caller: ConversationId(session_id.clone()),
                                expected: state.revision,
                            },
                            candidate: verification_record.candidate.clone(),
                            intent: verification_record.intent,
                            record: Box::new(verification_record),
                        },
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                if let Some(candidate) = suggestion
                    && !state
                        .control
                        .candidates
                        .contains_key(&candidate.candidate_id)
                    && let Err(error) = v3_ledger
                        .commit_async(
                            settled.revision,
                            LedgerChange::ProposeMemoryCandidate {
                                request: LedgerRequest {
                                    work_uid: settled.work_uid,
                                    caller: ConversationId(session_id.clone()),
                                    expected: settled.revision,
                                },
                                candidate,
                            },
                        )
                        .await
                {
                    self.record_continuity_diagnostic(format!(
                        "Could not propose a project check: {error}"
                    ));
                }
            } else {
                store
                    .settle_verified_run(
                        &session_id,
                        &header,
                        &decision,
                        suggestion,
                        self.checked_lesson(&header, &decision, report.evidence.as_ref()),
                    )
                    .await
                    .map_err(|error| error.to_string())?;
            }
            // Never learn from an uncommitted verdict, a user override or
            // the worker's own summary. Only the host checks above can emit
            // an observation for the project skill history.
            self.observe_pmp_acceptance(&header, &decision, report.evidence.as_ref());
            self.core.invalidate_work_scope();
            if decision.verdict == WorkVerdict::Rejected {
                self.retire_verified_hypotheses(
                    &header,
                    decision.run_id.as_deref(),
                    decision.workspace_revision.as_deref(),
                );
            }
        }
        Ok(decision)
    }

    /// 用户显式覆盖未通过的验收。
    ///
    /// 这不是验证成功：状态是 `UserAcceptedUnverified`，审计记录操作者、时间、
    /// 关联 Work/Run、冻结 criteria 哈希、workspace revision 与用户给出的理由。
    pub async fn force_accept_work(
        &self,
        work_id: crate::subagent::WorkId,
        reason: impl Into<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err("a user override must record a reason".to_string());
        }
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let session_id = self.session_id();
        let Some(header) = store
            .load_work(&session_id, work_id)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Err(format!("Work {} was not found in this session.", work_id.0));
        };
        // 用户覆盖可以作用于「等待验证」或「独立验证已拒绝」的 Work；不能覆盖
        // 正在运行/已接受/已关闭的状态。
        if !matches!(
            header.state,
            WorkLifecycle::Submitted | WorkLifecycle::Rejected
        ) {
            return Err(format!(
                "Work {} is {}; user acceptance requires submitted or rejected",
                work_id.0,
                header.state.as_str()
            ));
        }
        let run = header.tip_run();
        let workspace_revision = if let Some(run) = run {
            let workdir = run
                .request
                .workdir
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&self.core.cwd));
            git_workspace_revision(&workdir).await
        } else {
            None
        };
        let data = serde_json::json!({
            "workId": work_id.0.to_string(),
            "workUid": header.work_uid,
            "runId": run.map(|run| run.run_id.0.clone()),
            "decision": "user_accepted_unverified",
            "criteria": header.acceptance_criteria,
            "criteriaHash": crate::subagent::result::sha256_json(
                &serde_json::json!(header.acceptance_criteria)
            ),
            "workspaceRevision": workspace_revision,
            "reason": reason,
            "operator": std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "local-user".to_string()),
            "decidedBy": "user",
            "decidedAtMs": now_ms().max(0) as u64,
            "source": "kiana.work.user_acceptance",
        });
        self.core
            .with_session_mut(|manager| {
                manager.append_custom_entry("kiana.work.user_acceptance", Some(data))
            })
            .map_err(|error| format!("failed to write user-acceptance audit entry: {error}"))?;
        let header = store
            .set_work_state(
                &session_id,
                work_id,
                &[WorkLifecycle::Submitted, WorkLifecycle::Rejected],
                WorkLifecycle::UserAcceptedUnverified,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// 验证审计条目。状态变更前写入；写入失败则整个验证失败（fail-closed）。
    fn record_work_verification_audit(
        &self,
        header: &crate::subagent::work_store::WorkHeader,
        decision: &crate::subagent::WorkAcceptanceDecision,
    ) -> Result<(), String> {
        let data = serde_json::json!({
            "workId": decision.work_id.0.to_string(),
            "workUid": header.work_uid,
            "runId": decision.run_id,
            "verdict": decision.verdict.as_str(),
            "criteria": decision.criteria,
            "criteriaHash": decision.criteria_hash,
            "workspaceRevision": decision.workspace_revision,
            "evidenceVerified": decision.evidence_verified,
            "evidenceMismatches": decision.evidence_mismatches,
            "evidenceUnverifiable": decision.evidence_unverifiable,
            "reasons": decision.reasons,
            "prohibitions": decision.prohibitions,
            "decidedBy": "verifier",
            "decidedAtMs": now_ms().max(0) as u64,
            "source": "kiana.work.verification",
        });
        self.core
            .with_session_mut(|manager| {
                manager.append_custom_entry("kiana.work.verification", Some(data))
            })
            .map_err(|error| format!("failed to write verification audit entry: {error}"))?;
        Ok(())
    }

    /// 用户关闭一个 Work；`archive=true` 再归档。
    pub async fn close_work(
        &self,
        work_id: crate::subagent::WorkId,
        archive: bool,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let session_id = self.session_id();
        let next = if archive {
            WorkLifecycle::Archived
        } else {
            WorkLifecycle::Closed
        };
        let header = store
            .set_work_state(
                &session_id,
                work_id,
                &[
                    WorkLifecycle::Open,
                    WorkLifecycle::Submitted,
                    WorkLifecycle::Accepted,
                    WorkLifecycle::UserAcceptedUnverified,
                    WorkLifecycle::NeedsManualReconciliation,
                    WorkLifecycle::Rejected,
                    WorkLifecycle::Closed,
                ],
                next,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// fork_copy：复制一个已结束的 Work 到本会话（新 workUid）。
    pub async fn fork_work(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let header = store
            .fork_work(&self.session_id(), work_id, None)
            .await
            .map_err(|error| error.to_string())?;
        self.core.record_known_work_uid(
            &header.owner_conversation_id,
            header.work_id,
            header.work_uid.clone(),
        );
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// 当前会话 Work 图的快照。
    pub async fn work_graph(
        &self,
    ) -> Result<Option<crate::subagent::WorkGraph>, crate::subagent::WorkStoreError> {
        let Some(view) = self.work_graph_view() else {
            return Ok(None);
        };
        match view.refresh().await? {
            crate::subagent::GraphRefresh::Graph(graph) => Ok(Some(graph)),
            crate::subagent::GraphRefresh::Set(_) => Ok(None),
        }
    }

    /// 落定崩溃遗留的 Work；若它是某个恢复锚点的后继，同时把锚点还回去。
    ///
    /// 后继在 `begin` 时原子占用了锚点。进程在它运行期间崩溃、`recover_work` 把它
    /// 落定为终态后，这个后继从未完成，锚点必须释放，否则宿主永远无法重试原记录。
    /// 正常完成的后继保留占用（“一个锚点只成功恢复一次”），这里只处理恢复路径。
    pub(super) async fn terminalize_recovered_work(
        store: &crate::subagent::DurableWorkStore,
        parent_session_id: &str,
        record: &crate::subagent::WorkRecord,
        result: crate::subagent::WorkResult,
    ) -> Result<bool, crate::subagent::WorkStoreError> {
        use crate::subagent::work::WorkStore as _;
        use crate::subagent::work_store::WorkFinish;

        if !matches!(
            store.finish(parent_session_id, &result).await?,
            WorkFinish::Finished(_)
        ) {
            return Ok(false);
        }
        if record.resumed_from.is_some() {
            store
                .release_resume(parent_session_id, record.work_id, &record.run_id)
                .await?;
        }
        Ok(true)
    }
}
