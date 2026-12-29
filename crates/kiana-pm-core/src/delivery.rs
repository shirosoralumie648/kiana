//! Authenticated route observations. Bind the first local ticket and
//! ignore duplicate progress. A completed transport frame alone cannot
//! approve a Work. Only the device verifier can supply passing evidence.
use super::store::valid_id;
use super::*;
use kiana_protocol::mesh_sync::relay::{
    MeshTaskStatus,
    work::{
        WorkApprovalOutcome, WorkDecision, WorkMessage, WorkResult, WorkState, valid_deny_reason,
    },
};

impl Ticket {
    fn bind(&mut self, id: &str) -> Result<(), Error> {
        if !valid_id(id) || self.ticket_id.as_deref().is_some_and(|old| old != id) {
            return Err(Error::Conflict);
        }
        self.ticket_id = Some(id.to_owned());
        Ok(())
    }
    fn progress(&mut self, message: WorkMessage, now: u64) -> Result<Option<String>, Error> {
        match message {
            WorkMessage::TaskStatus {
                state: WorkState::Running,
                ticket_id,
                project,
            } => {
                if self.project.as_ref() != Some(&project) {
                    return Err(Error::Conflict);
                }
                self.bind(&ticket_id)?;
                if self.state == State::Running {
                    return Ok(None);
                }
                self.state = State::Running;
                self.attention = None;
                self.reason_code = None;
                self.reason = None;
                Ok(Some(format!("{project} 已接单，正在执行。")))
            }
            WorkMessage::ApprovalRequest(card) => {
                if self.project.as_ref() != Some(&card.project)
                    || !valid_id(&card.request_id)
                    || !valid_id(&card.run_id)
                    || card.instance_id.as_deref().is_some_and(|id| !valid_id(id))
                    || card.work_id < 1
                    || card.expires_at <= now
                    || !text_ok(&card.tool, 96)
                    || !text_ok(&card.summary, 1024)
                    || card.reason.len() > 1024
                    || (!card.reason.is_empty() && !text_ok(&card.reason, 1024))
                {
                    return Err(Error::Invalid);
                }
                self.bind(&card.ticket_id)?;
                if self.answered.contains(&card.request_id)
                    || self.uncertain_approvals.contains(&card.request_id)
                    || self
                        .pending_approvals
                        .iter()
                        .any(|p| p.request_id == card.request_id)
                {
                    return Ok(None);
                }
                if let Some(old) = self
                    .approvals
                    .iter_mut()
                    .find(|a| a.request_id == card.request_id)
                {
                    if old == &card {
                        return Ok(None);
                    }
                    let mut upgraded = old.clone();
                    upgraded.instance_id = card.instance_id.clone();
                    if old.instance_id.is_none() && card.instance_id.is_some() && upgraded == card {
                        *old = card;
                        return Ok(Some("审批身份已更新，请重新核对。".into()));
                    }
                    return Err(Error::Conflict);
                }
                if self.approvals.len() >= 4 || self.answered.len() >= 64 {
                    return Err(Error::Full);
                }
                let text = format!("{} 需要你审批 {}。", card.project, card.tool);
                self.state = State::Running;
                self.approvals.push(card);
                Ok(Some(text))
            }
            WorkMessage::ApprovalResultV2 {
                request_id,
                decision_id,
                outcome,
            } => {
                let Some(index) = self
                    .pending_approvals
                    .iter()
                    .position(|p| p.request_id == request_id && p.decision_id == decision_id)
                else {
                    return Ok(None);
                };
                if outcome == WorkApprovalOutcome::Unknown {
                    return Ok(None);
                }
                if self.approval_receipts.len() >= 64 {
                    return Err(Error::Full);
                }
                self.pending_approvals.remove(index);
                self.uncertain_approvals.retain(|id| id != &request_id);
                self.approvals.retain(|card| card.request_id != request_id);
                if !self.answered.contains(&request_id) {
                    self.answered.push(request_id.clone());
                }
                self.approval_receipts.push(ApprovalReceipt {
                    request_id,
                    decision_id,
                    outcome,
                });
                Ok(Some(match outcome {
                    WorkApprovalOutcome::Applied => "执行设备已应用这项审批决定。".into(),
                    WorkApprovalOutcome::NotPending => {
                        "执行设备确认请求已不再待决，本次决定未应用。".into()
                    }
                    WorkApprovalOutcome::Unknown => unreachable!(),
                }))
            }
            WorkMessage::ApprovalClosed { request_id } => {
                if !self.approvals.iter().any(|a| a.request_id == request_id)
                    || self.uncertain_approvals.contains(&request_id)
                {
                    return Ok(None);
                }
                // Legacy disappearance may mean a failed local query. Keep the
                // identity locked until an authoritative status is obtained.
                self.uncertain_approvals.push(request_id);
                Ok(Some("审批状态未知，请在执行设备核对。".into()))
            }
            _ => Err(Error::Invalid),
        }
    }

    fn reject(&mut self, project: &str, error: Option<&str>) -> String {
        // 设备未就绪的拒绝不消耗这张单：放回“需要你”，清空设备，
        // 让管家可以选择另一台设备重派。
        if let Some(reason) = error.and_then(super::reasons::not_ready_reason) {
            let label = super::reasons::label(reason).unwrap_or("原因未知");
            self.state = State::Queued;
            self.device = None;
            self.attention = Some("device_unavailable".into());
            self.reason_code = Some(reason.to_owned());
            self.reason = Some(label.to_owned());
            return format!("{project} 派工未完成，设备未就绪：{label}。");
        }
        self.state = State::Failed;
        self.attention = Some("rejected".into());
        let reason = match error {
            Some("project_busy") => "项目正在执行其他工单",
            Some("executor_paused") => "执行者已暂停接单",
            Some("permission_ceiling" | "permission_policy_disabled") => "设备权限不足",
            Some("project_binding_changed" | "project_not_registered_or_outside_root") => {
                "项目登记已改变或超出允许范围"
            }
            Some("duplicate_or_invalid_contract") => "已有同一派工或任务说明不合规",
            Some("timeout") => "执行超时",
            _ => "未获得有效的执行回执",
        };
        format!("{project} 派工未完成，{reason}。")
    }

    fn finish(
        &mut self,
        status: MeshTaskStatus,
        output: &Option<Value>,
        error: Option<&str>,
    ) -> Result<String, Error> {
        let project = self.project.as_deref().unwrap_or("项目").to_string();
        self.approvals.clear();
        if status == MeshTaskStatus::Cancelled {
            self.state = State::Cancelled;
            return Ok(format!("{project} 已取消。"));
        }
        let Some(result) = output
            .as_ref()
            .and_then(|o| serde_json::from_value::<WorkResult>(o.clone()).ok())
        else {
            return Ok(self.reject(&project, error));
        };
        self.bind(&result.ticket_id)?;
        let r = result.receipt.unwrap_or(Value::Null);
        let passed = r["checks"] == "passed";
        let evidence = r["checkResults"].as_array().is_some_and(|checks| {
            checks.len() == self.acceptance_criteria.len()
                && checks.iter().all(|c| {
                    c["status"] == "passed"
                        && matches!(
                            c["family"].as_str(),
                            Some(
                                "file_exists"
                                    | "file_non_empty"
                                    | "file_json_valid"
                                    | "file_json_exact"
                                    | "file_csv_columns"
                                    | "file_written"
                                    | "tests_passed"
                                    | "run_answered"
                            )
                        )
                })
        });
        let run = r["runId"].as_str().filter(|s| valid_id(s));
        let work = r["workId"].as_i64().filter(|n| *n > 0);
        let verified = status == MeshTaskStatus::Completed
            && error.is_none()
            && result.state == WorkState::Accepted
            && run.is_some()
            && work.is_some()
            && passed
            && evidence;
        // A missing or inconclusive check must not become a negative rating.
        let failed = !verified
            && work.is_some()
            && run.is_some()
            && r["checks"] == "failed"
            && r["checkResults"].as_array().is_some_and(|rows| {
                rows.len() == self.acceptance_criteria.len()
                    && rows.iter().any(|row| {
                        row["status"] == "failed"
                            && matches!(
                                row["family"].as_str(),
                                Some(
                                    "file_exists"
                                        | "file_non_empty"
                                        | "file_json_valid"
                                        | "file_json_exact"
                                        | "file_csv_columns"
                                        | "file_written"
                                        | "tests_passed"
                                        | "run_answered"
                                )
                            )
                    })
            });
        let reason_code = r["reasonCode"]
            .as_str()
            .filter(|code| super::reasons::is_known(code))
            .or_else(|| {
                (r["checks"] == "unverified").then_some(super::reasons::CHECKS_UNVERIFIABLE)
            });
        let mut receipt = json!({"workId":work,"runId":run,"checks":if verified{"passed"}else if failed{"failed"}else{"unverified"},
            "evidence":r["evidence"].as_u64(),"toolCalls":r["toolCalls"].as_u64(),"revision":r["revision"].as_u64()});
        if let Some(code) = reason_code {
            receipt["reasonCode"] = json!(code);
        }
        if let Some(rows) = r["checkResults"].as_array()
            && let Some(clean) = clean_check_results(rows, self.acceptance_criteria.len())
        {
            receipt["checkResults"] = json!(clean);
        }
        self.receipt = Some(receipt);
        self.state = State::after_run(verified, false, false);
        self.attention = (!verified).then(|| "needs_review".into());
        if verified {
            self.reason_code = None;
            self.reason = None;
            Ok(self.finish_notice(&project, true, None))
        } else {
            let label = reason_code.and_then(super::reasons::label);
            self.reason_code = reason_code.map(str::to_owned);
            self.reason = label.map(str::to_owned);
            Ok(self.finish_notice(&project, false, label))
        }
    }

    fn finish_notice(&self, project: &str, verified: bool, label: Option<&str>) -> String {
        let checks = self
            .receipt
            .as_ref()
            .and_then(|receipt| receipt["checkResults"].as_array());
        if verified
            && checks.is_some_and(|rows| rows.len() == 1 && rows[0]["family"] == "run_answered")
        {
            let criterion = display_criterion(&self.acceptance_criteria[0]);
            return format!(
                "{project} 执行已结束。第 1 项条件摘要“{criterion}”对应回执报告 family=run_answered、status=passed；该回执类型不独立证明条件语义已核实。回答非空，内容和完整性未核实。"
            );
        }
        let base = if verified {
            format!(
                "{project} 已完成，{} 项验收通过。",
                self.acceptance_criteria.len()
            )
        } else {
            match label {
                Some(label) => format!("{project} 需要复核：{label}。"),
                None => format!("{project} 需要复核，请在项目中查看未完成的验收或审批。"),
            }
        };
        let Some(summary) =
            delivery_check_summary(&self.acceptance_criteria, checks.map(Vec::as_slice))
        else {
            return base;
        };
        if verified {
            format!("{project} 已完成，验收结果：{summary}。")
        } else {
            format!("{base} 验收回执：{summary}。")
        }
    }
}

fn delivery_check_summary(criteria: &[String], rows: Option<&[Value]>) -> Option<String> {
    let rows = rows?;
    if rows.len() != criteria.len() {
        return None;
    }
    let labels = rows
        .iter()
        .zip(criteria)
        .enumerate()
        .map(|(index, (row, criterion))| {
            let family = row["family"].as_str()?;
            let check = match family {
                "run_answered" => "回答非空检查",
                "file_exists" => "文件存在检查",
                "file_non_empty" => "文件非空检查",
                "file_json_valid" => "JSON 格式检查",
                "file_json_exact" => "JSON 内容检查",
                "file_csv_columns" => "CSV 列检查",
                "file_written" => "文件写入检查",
                "tests_passed" => "测试结果检查",
                "undecidable" => "自动验收未能判定",
                _ => "验收检查",
            };
            let status = row["status"].as_str()?;
            let status_label = match status {
                "passed" => "通过",
                "failed" => "未通过",
                "unverified" => "无法核实",
                _ => return None,
            };
            Some(format!(
                "第 {} 项条件摘要“{}”：{check}{status_label}（回执 family={family}、status={status}）",
                index + 1,
                display_criterion(criterion),
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(format!(
        "按条件原顺序列出回执行；回执类型不证明其与条件语义相符。{}",
        labels.join("；")
    ))
}

fn display_criterion(criterion: &str) -> String {
    let normalized = criterion
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>();
    let normalized = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = normalized.chars();
    let excerpt = chars.by_ref().take(160).collect::<String>();
    if chars.next().is_some() {
        format!("{excerpt}…")
    } else {
        excerpt
    }
}

impl Desk {
    pub(super) fn receive(&mut self, device: &str, frame: &Frame, now: u64) -> Result<bool, Error> {
        let id = match frame {
            Frame::StreamChunk { task_id, .. } | Frame::TaskResult { task_id, .. } => task_id,
            _ => return Err(Error::Invalid),
        };
        let t = self
            .tickets
            .iter_mut()
            .find(|t| &t.task_id == id)
            .ok_or(Error::Conflict)?;
        if t.device.as_deref() != Some(device) {
            return Err(Error::Conflict);
        }
        if t.expires_at <= now {
            return Ok(false);
        }
        // A result can arrive after the task terminal frame. It may settle an
        // existing identity but must not change the terminal task state.
        if !t.state.active()
            && let Frame::StreamChunk { content, .. } = frame
            && let Ok(message @ WorkMessage::ApprovalResultV2 { .. }) = WorkMessage::parse(content)
        {
            let text = t.progress(message, now)?;
            if let Some(reply) = text {
                t.updated_at = now;
                self.record(now, "pm", reply, Some(id));
                return Ok(true);
            }
            return Ok(false);
        }
        if t.state == State::Cancelled {
            let Frame::TaskResult {
                status,
                output,
                error_message,
                ..
            } = frame
            else {
                return Ok(false);
            };
            if t.late_result.is_some() {
                return Ok(false);
            }
            let mut observed = t.clone();
            let summary = observed.finish(*status, output, error_message.as_deref())?;
            let message = match status {
                MeshTaskStatus::Cancelled => "执行端已确认取消。".to_string(),
                MeshTaskStatus::Completed => format!(
                    "派工取消后收到执行端完成回执。文件或其他操作可能已经发生，请核对项目。{summary}"
                ),
                MeshTaskStatus::Failed => {
                    format!("派工取消后收到执行端失败回执。请核对项目状态。{summary}")
                }
            };
            let id = t.task_id.clone();
            t.updated_at = now;
            t.late_result = Some(LateResult {
                status: *status,
                observed_state: observed.state,
                received_at: now,
                summary,
                ticket_id: observed.ticket_id,
                receipt: observed.receipt,
            });
            self.record(now, "pm", message, Some(&id));
            return Ok(true);
        }
        if !t.state.active() {
            return Ok(false);
        }
        let text = match frame {
            Frame::StreamChunk { content, .. } => t.progress(
                WorkMessage::parse(content).map_err(|_| Error::Invalid)?,
                now,
            )?,
            Frame::TaskResult {
                status,
                output,
                error_message,
                ..
            } => Some(t.finish(*status, output, error_message.as_deref())?),
            _ => return Err(Error::Invalid),
        };
        if let Some(reply) = text {
            if matches!(frame, Frame::TaskResult { .. }) && t.receipt.is_some() {
                t.receipt_received_at = Some(now);
            }
            t.updated_at = now;
            self.record(now, "pm", reply, Some(id));
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn decide(
        &mut self,
        identity: (&str, &str, &str, Option<&str>),
        decision: WorkDecision,
        reason: Option<String>,
        confirmed: bool,
        now: u64,
    ) -> Result<Outbound, Error> {
        let (id, request, decision_id, displayed_instance) = identity;
        let ticket = self.active(id, now)?;
        let pos = ticket
            .approvals
            .iter()
            .position(|a| a.request_id == request && a.expires_at > now)
            .ok_or(Error::Conflict)?;
        let card = &ticket.approvals[pos];
        if ticket.uncertain_approvals.iter().any(|id| id == request)
            || ticket
                .pending_approvals
                .iter()
                .any(|p| p.request_id == request)
            || ticket.pending_approvals.len() >= 64
        {
            return Err(Error::Conflict);
        }
        if !match decision {
            WorkDecision::Deny => reason.as_deref().is_some_and(valid_deny_reason),
            WorkDecision::Once => reason.is_none() && confirmed && card.allow_once,
            WorkDecision::Ticket => reason.is_none() && confirmed && card.allow_ticket,
        } {
            return Err(Error::Invalid);
        }
        if displayed_instance.is_none() || card.instance_id.as_deref() != displayed_instance {
            return Err(Error::Conflict);
        }
        let device = ticket.device.clone().ok_or(Error::Conflict)?;
        let request_id = card.request_id.clone();
        ticket.pending_approvals.push(PendingApproval {
            request_id: request_id.clone(),
            decision_id: decision_id.to_owned(),
            instance_id: card.instance_id.clone(),
            decision,
            submitted_at: now,
        });
        ticket.updated_at = now;
        let frame = WorkMessage::ApprovalDecision {
            request_id,
            decision,
            reason,
        }
        .frame(id)
        .map_err(|_| Error::Invalid)?;
        self.record(
            now,
            "pm",
            "审批决定已提交，等待执行设备回报。".into(),
            Some(id),
        );
        Ok(Outbound { device, frame })
    }

    pub(super) fn expire(&mut self, now: u64) -> (bool, Vec<Outbound>) {
        let mut notices = Vec::new();
        let mut out = Vec::new();
        let mut receipts_expired = false;
        for ticket in &mut self.tickets {
            if ticket.expires_at <= now && !ticket.approval_receipts.is_empty() {
                ticket.approval_receipts.clear();
                receipts_expired = true;
            }
        }
        for t in self.tickets.iter_mut().filter(|t| t.state.active()) {
            if t.expires_at <= now {
                t.state = State::NeedsReview;
                t.attention = Some("expired".into());
                t.approvals.clear();
                t.updated_at = now;
                if let Some(device) = &t.device {
                    out.push(Outbound {
                        device: device.clone(),
                        frame: Frame::TaskCancel {
                            task_id: t.task_id.clone(),
                        },
                    });
                }
                notices.push((t.task_id.clone(), "派工已超时，请核对现场进度。"));
            } else {
                let count = t.approvals.len();
                t.approvals.retain(|a| a.expires_at > now);
                if count != t.approvals.len() {
                    t.updated_at = now;
                    notices.push((t.task_id.clone(), "审批已过期，请等待项目回执。"));
                }
            }
        }
        let changed = receipts_expired || !notices.is_empty();
        for (id, text) in notices {
            self.record(now, "pm", text.into(), Some(&id));
        }
        (changed, out)
    }
}

fn clean_check_results(rows: &[Value], expected: usize) -> Option<Vec<Value>> {
    if rows.len() != expected {
        return None;
    }
    let clean: Vec<_> = rows
        .iter()
        .map(|row| {
            let family = row["family"].as_str().filter(|family| {
                matches!(
                    *family,
                    "file_exists"
                        | "file_non_empty"
                        | "file_json_valid"
                        | "file_json_exact"
                        | "file_csv_columns"
                        | "file_written"
                        | "tests_passed"
                        | "run_answered"
                        | "undecidable"
                )
            });
            let status = row["status"]
                .as_str()
                .filter(|status| matches!(*status, "passed" | "failed" | "unverified"));
            json!({"family": family, "status": status})
        })
        .collect();
    clean
        .iter()
        .all(|row| row["family"].is_string() && row["status"].is_string())
        .then_some(clean)
}
