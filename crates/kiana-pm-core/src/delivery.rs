//! Authenticated route observations. Bind the first local ticket and
//! ignore duplicate progress. A completed transport frame alone cannot
//! approve a Work. Only the device verifier can supply passing evidence.
use super::store::valid_id;
use super::*;
use kiana_protocol::mesh_sync::relay::{
    MeshTaskStatus,
    work::{WorkDecision, WorkMessage, WorkResult, WorkState, valid_deny_reason},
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
                if self.answered.contains(&card.request_id) {
                    return Ok(None);
                }
                if let Some(old) = self
                    .approvals
                    .iter()
                    .find(|a| a.request_id == card.request_id)
                {
                    return if old == &card {
                        Ok(None)
                    } else {
                        Err(Error::Conflict)
                    };
                }
                if self.approvals.len() >= 4 || self.answered.len() >= 64 {
                    return Err(Error::Full);
                }
                let text = format!("{} 需要你审批 {}。", card.project, card.tool);
                self.state = State::Running;
                self.approvals.push(card);
                Ok(Some(text))
            }
            WorkMessage::ApprovalClosed { request_id } => {
                if !self.approvals.iter().any(|a| a.request_id == request_id) {
                    return Ok(None);
                }
                self.approvals.retain(|a| a.request_id != request_id);
                self.answered.push(request_id);
                Ok(Some("审批已由执行设备处理。".into()))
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
        if let Some(rows) = r["checkResults"].as_array() {
            if let Some(clean) = clean_check_results(rows, self.acceptance_criteria.len()) {
                receipt["checkResults"] = json!(clean);
            }
        }
        self.receipt = Some(receipt);
        self.state = State::after_run(verified, false, false);
        self.attention = (!verified).then(|| "needs_review".into());
        if verified {
            self.reason_code = None;
            self.reason = None;
            Ok(format!(
                "{project} 已完成，{} 项验收通过。",
                self.acceptance_criteria.len()
            ))
        } else {
            let label = reason_code.and_then(super::reasons::label);
            self.reason_code = reason_code.map(str::to_owned);
            self.reason = label.map(str::to_owned);
            Ok(match label {
                Some(label) => format!("{project} 需要复核：{label}。"),
                None => format!("{project} 需要复核，请在项目中查看未完成的验收或审批。"),
            })
        }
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
            t.updated_at = now;
            self.record(now, "pm", reply, Some(id));
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn decide(
        &mut self,
        id: &str,
        request: &str,
        decision: WorkDecision,
        reason: Option<String>,
        confirmed: bool,
        now: u64,
    ) -> Result<Outbound, Error> {
        let ticket = self.active(id, now)?;
        let pos = ticket
            .approvals
            .iter()
            .position(|a| a.request_id == request && a.expires_at > now)
            .ok_or(Error::Conflict)?;
        let card = &ticket.approvals[pos];
        if !match decision {
            WorkDecision::Deny => reason.as_deref().is_some_and(valid_deny_reason),
            WorkDecision::Once => reason.is_none() && confirmed && card.allow_once,
            WorkDecision::Ticket => reason.is_none() && confirmed && card.allow_ticket,
        } {
            return Err(Error::Invalid);
        }
        let device = ticket.device.clone().ok_or(Error::Conflict)?;
        let request_id = ticket.approvals.remove(pos).request_id;
        ticket.answered.push(request_id.clone());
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
        let changed = !notices.is_empty();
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
