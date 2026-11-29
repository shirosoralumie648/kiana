//! 提供 Work 的创建、提交、验证、验收、关闭、fork 和图查询。
//! 会话调用方通过这些方法操作 Work，启动恢复用它们终态化记录。

use super::*;
use kiana_session_core::work_protocol::commands::WorkCommand;
use work_lifecycle::{evidence_as_execution, git_workspace_revision};

impl AgentSession {
    /// 用户直接创建一个零 Run 的 Work（`/work create` 的编程入口）。
    pub async fn create_work(
        &self,
        objective: impl Into<String>,
        acceptance_criteria: Vec<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work::WorkStore as _;
        use crate::subagent::work_store::{WorkHeader, WorkLifecycle};
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let objective = objective.into();
        let objective = objective.trim();
        if objective.is_empty() {
            return Err("work objective must not be empty".to_string());
        }
        let session_id = self.session_id();
        let work_id = store
            .allocate_work_id(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        let now = crate::subagent::work::WorkClock::now_ms(&crate::subagent::work::SystemWorkClock);
        let header = WorkHeader {
            revision: 1,
            owner_epoch: 1,
            reconciliation: Vec::new(),
            work_uid: crate::subagent::work_store::new_work_uid(),
            work_id,
            conversation_id: session_id.clone(),
            owner_conversation_id: session_id,
            reference_only: false,
            forked_from: None,
            objective: objective.to_string(),
            constraints: Vec::new(),
            acceptance_criteria,
            default_profile: "general-purpose".to_string(),
            state: WorkLifecycle::Open,
            active_run_id: None,
            created_at_ms: now,
            updated_at_ms: now,
            created_by: "user".to_string(),
            legacy_resumed_from: None,
            detached: false,
            runs: std::collections::BTreeMap::new(),
        };
        let legacy_was_on = crate::work_context::legacy_mode_from_entries(&self.core.branch());
        let header = store
            .create_work(header)
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        if legacy_was_on {
            // 新建 Work 后确定性关闭 LegacyChat（D4：legacy 仅显式且不遮蔽新 Work）。
            self.set_work_legacy(false);
        }
        Ok(header)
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

    /// 本会话创建/拥有的 Work header 列表。
    pub async fn work_headers(
        &self,
    ) -> Result<Vec<crate::subagent::work_store::WorkHeader>, String> {
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        store
            .list_work_headers(&self.session_id())
            .await
            .map_err(|error| error.to_string())
    }

    /// 某个 Work 的全部 Run（按创建时间升序）。
    pub async fn work_runs(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<Vec<crate::subagent::WorkRecord>, String> {
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        store
            .list_work_runs(&self.session_id(), work_id)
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
        let store = self
            .durable_work_store()
            .ok_or_else(|| "Work ledger is not enabled for this session.".to_string())?;
        let session_id = self.session_id();
        let header = store
            .load_work(&session_id, work_id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Work {} was not found in this session.", work_id.0))?;
        if header.reference_only || header.owner_conversation_id != session_id {
            return Err(format!("Work {} is read-only in this session.", work_id.0));
        }

        let data = serde_json::json!({
            "command": WorkCommand::ReviewRequestChange.as_str(),
            "workId": work_id.0.to_string(),
            "workUid": header.work_uid,
            "reason": reason,
            "requestedBy": "user",
        });
        let entry = self.core.with_session_mut(|manager| {
            if manager.get_session_id() != session_id {
                return Err("The session changed while requesting Work rework.".to_string());
            }
            let id = manager
                .append_custom_entry("kiana.work.rework_requested", Some(data))
                .map_err(|error| format!("failed to record Work rework request: {error}"))?;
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
    /// 3. 重算持久化证据的 digest（`verify_work`），至少一条 Verified 且无 Mismatch；
    /// 4. 用实际工作区的 `git` revision 绑定结论；
    /// 5. 把结论写入 `kiana.work.verification` 审计条目后才改变状态。
    ///
    /// 任一条件无法满足时返回 `Unverified` 并保持 `Submitted`：没有证据就不能
    /// 产生 Verified Acceptance。
    pub async fn verify_work(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<crate::subagent::WorkAcceptanceDecision, String> {
        use crate::acceptance::{AcceptanceContext, AcceptanceStatus, evaluate_acceptance};
        use crate::subagent::work_store::WorkLifecycle;
        use crate::subagent::{
            EvidenceVerdict, WorkAcceptanceDecision, WorkState, WorkTerminal, WorkVerdict,
        };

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
        if header.state != WorkLifecycle::Submitted {
            return Err(format!(
                "Work {} is {}; verification requires submitted",
                work_id.0,
                header.state.as_str()
            ));
        }
        let criteria = header.acceptance_criteria.clone();
        let criteria_hash = crate::subagent::result::sha256_json(&serde_json::json!(criteria));
        let mut reasons: Vec<String> = Vec::new();

        let Some(record) = header.tip_run() else {
            reasons.push("work has no runs; a claim without execution cannot be verified".into());
            return Ok(WorkAcceptanceDecision {
                work_id,
                run_id: None,
                verdict: WorkVerdict::Unverified,
                criteria,
                criteria_hash,
                workspace_revision: None,
                evidence_verified: 0,
                evidence_mismatches: 0,
                evidence_unverifiable: 0,
                reasons,
            });
        };
        let WorkState::Terminal { result, .. } = &record.state else {
            reasons.push("the latest run is not terminal".into());
            return Ok(WorkAcceptanceDecision {
                work_id,
                run_id: Some(record.run_id.0.clone()),
                verdict: WorkVerdict::Unverified,
                criteria,
                criteria_hash,
                workspace_revision: None,
                evidence_verified: 0,
                evidence_mismatches: 0,
                evidence_unverifiable: 0,
                reasons,
            });
        };

        let evidence = crate::subagent::verify_work(result);
        let evidence_verified = evidence
            .evidence
            .iter()
            .filter(|item| item.verdict == EvidenceVerdict::Verified)
            .count();
        let workspace_revision = git_workspace_revision(
            &record
                .request
                .workdir
                .as_deref()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&self.core.cwd)),
        );

        let base = WorkAcceptanceDecision {
            work_id,
            run_id: Some(record.run_id.0.clone()),
            verdict: WorkVerdict::Unverified,
            criteria: criteria.clone(),
            criteria_hash: criteria_hash.clone(),
            workspace_revision: workspace_revision.clone(),
            evidence_verified,
            evidence_mismatches: evidence.mismatches,
            evidence_unverifiable: evidence.unverifiable,
            reasons: Vec::new(),
        };

        if criteria.is_empty() {
            reasons.push("work has no frozen acceptance criteria".into());
            return Ok(WorkAcceptanceDecision { reasons, ..base });
        }
        if !matches!(result.terminal, WorkTerminal::Success { .. }) {
            reasons.push(format!(
                "the latest run did not succeed ({})",
                result.terminal.status()
            ));
            let decision = WorkAcceptanceDecision {
                verdict: WorkVerdict::Rejected,
                reasons,
                ..base
            };
            self.record_work_verification_audit(&header, &decision)?;
            store
                .set_work_state(
                    &session_id,
                    work_id,
                    &[WorkLifecycle::Submitted],
                    WorkLifecycle::Rejected,
                )
                .await
                .map_err(|error| error.to_string())?;
            self.core.invalidate_work_scope();
            return Ok(decision);
        }
        if evidence.mismatches > 0 {
            reasons.push(format!(
                "{} persisted evidence receipt(s) failed digest re-checking",
                evidence.mismatches
            ));
            let decision = WorkAcceptanceDecision {
                verdict: WorkVerdict::Rejected,
                reasons,
                ..base
            };
            self.record_work_verification_audit(&header, &decision)?;
            store
                .set_work_state(
                    &session_id,
                    work_id,
                    &[WorkLifecycle::Submitted],
                    WorkLifecycle::Rejected,
                )
                .await
                .map_err(|error| error.to_string())?;
            self.core.invalidate_work_scope();
            return Ok(decision);
        }
        if evidence_verified == 0 || !evidence.verified {
            reasons.push(
                "no complete, re-checkable tool evidence; a digest alone is not verification"
                    .to_string(),
            );
            return Ok(WorkAcceptanceDecision { reasons, ..base });
        }
        let Some(revision) = workspace_revision else {
            reasons.push("the workspace revision is unknown; the result cannot be bound".into());
            return Ok(WorkAcceptanceDecision { reasons, ..base });
        };
        let executions: Vec<crate::acceptance::ExecutionRecord> = result
            .evidence
            .iter()
            .filter(|item| {
                evidence.evidence.iter().any(|checked| {
                    checked.seq == item.seq && checked.verdict == EvidenceVerdict::Verified
                })
            })
            .filter_map(evidence_as_execution)
            .collect();
        let workdir = record
            .request
            .workdir
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&self.core.cwd));
        let report = evaluate_acceptance(&criteria, &AcceptanceContext::new(&workdir, &executions));
        let verdict = match report.status {
            AcceptanceStatus::Passed => WorkVerdict::Accepted,
            AcceptanceStatus::Failed => WorkVerdict::Rejected,
            AcceptanceStatus::Unverified => WorkVerdict::Unverified,
        };
        if verdict == WorkVerdict::Unverified {
            reasons
                .push("acceptance criteria could not be decided from independent evidence".into());
        }
        let decision = WorkAcceptanceDecision {
            verdict,
            workspace_revision: Some(revision),
            reasons,
            ..base
        };
        self.record_work_verification_audit(&header, &decision)?;
        if verdict != WorkVerdict::Unverified {
            let next = if verdict == WorkVerdict::Accepted {
                WorkLifecycle::Accepted
            } else {
                WorkLifecycle::Rejected
            };
            store
                .set_work_state(&session_id, work_id, &[WorkLifecycle::Submitted], next)
                .await
                .map_err(|error| error.to_string())?;
            self.core.invalidate_work_scope();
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
        let data = serde_json::json!({
            "workId": work_id.0.to_string(),
            "workUid": header.work_uid,
            "runId": run.map(|run| run.run_id.0.clone()),
            "decision": "user_accepted_unverified",
            "criteria": header.acceptance_criteria,
            "criteriaHash": crate::subagent::result::sha256_json(
                &serde_json::json!(header.acceptance_criteria)
            ),
            "workspaceRevision": run.and_then(|run| {
                let workdir = run.request.workdir.clone().map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(&self.core.cwd));
                git_workspace_revision(&workdir)
            }),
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
