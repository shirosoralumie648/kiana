use super::{
    WorkAcceptance, WorkEvidence, WorkIsolation, WorkRequest, WorkResult, WorkTerminal, WorkUsage,
    terminal_from_outcome,
};
use crate::acceptance::AcceptanceStatus;
use crate::subagent::result::{SubagentStopReason, SubagentTerminal};
use crate::subagent::runner::SubagentRunOutcome;
use serde::{Deserialize, Serialize};

/// Provider or transport failures identified at the model call boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalModelFailureKind {
    /// The selected model is unavailable.
    ModelUnavailable,
    /// The provider rejected authentication or access.
    Auth,
    /// The provider reported a quota or rate limit.
    QuotaOrRateLimit,
    /// The transport could not reach the provider.
    Network,
}

/// Host-observed execution facts for one Run, independent of its acceptance verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkExecutionEvidence {
    /// The runner completed, even if the host could not accept the result.
    Completed,
    /// The runner observed a failure at the model call boundary.
    ModelFailure {
        /// Classification obtained from the provider or transport.
        kind: ExternalModelFailureKind,
        /// The host observed that the entire Run dispatched no actions.
        no_actions: bool,
    },
    /// The runner reached the effective token limit.
    TokenBudget {
        /// Effective limit assigned to this Run.
        #[serde(with = "exact_counter")]
        limit: u64,
        /// Tokens charged against the same limit.
        #[serde(with = "exact_counter")]
        used: u64,
        /// Started model turns when the runner stopped.
        #[serde(with = "exact_counter")]
        step: u64,
    },
}

impl WorkExecutionEvidence {
    /// 只展示同一执行预算下的计数。旧记录没有模型轮次时不推算步数。
    pub fn token_stop_notice(self) -> Option<String> {
        match self {
            Self::TokenBudget { limit, used, step } if limit > 0 && used >= limit && step > 0 => {
                Some(format!(
                    "用到了 token 上限，停在第 {step} 步。本次计入助手独立额度 {used} token，上限 {limit} token。"
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn valid_for(
        self,
        status: Option<&str>,
        stop: Option<SubagentStopReason>,
        checks: Option<AcceptanceStatus>,
        zero_recorded_actions: bool,
    ) -> bool {
        match self {
            Self::Completed => {
                stop.is_none()
                    && (status == Some("success")
                        || status == Some("failed")
                            && matches!(
                                checks,
                                Some(AcceptanceStatus::Failed | AcceptanceStatus::Unverified)
                            ))
            }
            Self::ModelFailure { no_actions, .. } => {
                status == Some("failed")
                    && matches!(stop, None | Some(SubagentStopReason::Error))
                    && (!no_actions || zero_recorded_actions)
            }
            Self::TokenBudget { limit, used, .. } => {
                status == Some("failed")
                    && stop == Some(SubagentStopReason::TokenCapped)
                    && limit > 0
                    && used >= limit
            }
        }
    }
}

impl WorkResult {
    /// 从子代理运行结果构造。
    pub fn from_outcome(
        request: &WorkRequest,
        outcome: &SubagentRunOutcome,
        started_at_ms: u64,
        finished_at_ms: u64,
    ) -> Self {
        let acceptance = outcome.acceptance.clone();
        let mut terminal = terminal_from_outcome(outcome);
        // `RequirePassed` 是宿主声明的硬约束，但只覆盖“本来成功”的 Work：取消/超时/
        // 失败是更高优先级的事实，不能被验收失败改写成 Failed（否则
        // `spawn_subagent_with_work` 就再也无法把超时映射成 TimedOut）。
        // ADR-009：`RequirePassed` 把 `Unverified` 也视为失败；
        // `AllowUnverified` 保留旧行为供兼容宿主显式选择。
        if matches!(terminal, WorkTerminal::Success { .. })
            && let Some(report) = &acceptance
            && request.acceptance_policy.rejects(report.status)
        {
            terminal = WorkTerminal::Failed {
                error: if report.status == AcceptanceStatus::Unverified {
                    "acceptance criteria unverified"
                } else {
                    "acceptance criteria failed"
                }
                .to_owned(),
                stop_reason: outcome
                    .terminal
                    .stop_reason
                    .map(|reason| reason.as_str().to_string()),
            };
        }
        let execution = if outcome.terminal.terminal == SubagentTerminal::Completed {
            Some(WorkExecutionEvidence::Completed)
        } else {
            outcome.execution
        };
        let mut result = Self {
            protocol: request.protocol,
            work_id: request.work_id,
            run_id: Some(request.run_id.clone()),
            terminal,
            execution,
            usage: WorkUsage::from_subagent(&outcome.usage, outcome.receipts.len() as u64),
            acceptance: acceptance.map(|report| WorkAcceptance {
                policy: request.acceptance_policy,
                report,
            }),
            evidence: outcome.receipts.iter().map(WorkEvidence::from).collect(),
            receipt_scopes: outcome.receipt_scopes.clone(),
            session_file: outcome.session_file.clone(),
            isolation: outcome.isolation.as_ref().map(WorkIsolation::from),
            review_gate: outcome.review_gate.clone(),
            started_at_ms,
            finished_at_ms,
        };
        result.retain_consistent_execution();
        result
    }

    pub(crate) fn has_consistent_execution(&self) -> bool {
        self.execution.is_none_or(|execution| {
            let stop = match &self.terminal {
                WorkTerminal::Failed { stop_reason, .. } => match stop_reason.as_deref() {
                    None => None,
                    Some("error") => Some(SubagentStopReason::Error),
                    Some("token_capped") => Some(SubagentStopReason::TokenCapped),
                    Some(_) => return false,
                },
                _ => None,
            };
            self.run_id.is_some()
                && !(execution == WorkExecutionEvidence::Completed
                    && matches!(self.terminal, WorkTerminal::Failed { .. })
                    && self
                        .acceptance
                        .as_ref()
                        .is_none_or(|a| !a.policy.rejects(a.report.status)))
                && execution.valid_for(
                    Some(self.terminal.status()),
                    stop,
                    self.acceptance.as_ref().map(|a| a.report.status),
                    self.usage.tool_calls == 0 && self.evidence.is_empty(),
                )
        })
    }

    pub(crate) fn retain_consistent_execution(&mut self) {
        if !self.has_consistent_execution() {
            self.execution = None;
        }
    }

    /// 构造一个失败的 WorkResult（运行在准备阶段就失败时使用）。
    pub fn failure(
        request: &WorkRequest,
        error: impl Into<String>,
        started_at_ms: u64,
        finished_at_ms: u64,
    ) -> Self {
        Self {
            protocol: request.protocol,
            work_id: request.work_id,
            run_id: Some(request.run_id.clone()),
            terminal: WorkTerminal::Failed {
                error: error.into(),
                stop_reason: None,
            },
            execution: None,
            usage: WorkUsage::default(),
            acceptance: None,
            evidence: Vec::new(),
            receipt_scopes: Vec::new(),
            session_file: None,
            isolation: None,
            review_gate: None,
            started_at_ms,
            finished_at_ms,
        }
    }

    /// 构造一个“进程丢失”中断的 WorkResult（启动 sweep 落定遗留 Running 记录）。
    ///
    /// 保留子代理持久会话文件，供宿主审计或后续显式恢复；不假装有 acceptance 或
    /// tool evidence。
    pub fn interrupted(
        request: &WorkRequest,
        error: impl Into<String>,
        session_file: Option<String>,
        started_at_ms: u64,
        finished_at_ms: u64,
    ) -> Self {
        Self {
            protocol: request.protocol,
            work_id: request.work_id,
            run_id: Some(request.run_id.clone()),
            terminal: WorkTerminal::Failed {
                error: error.into(),
                stop_reason: Some("interrupted".to_string()),
            },
            execution: None,
            usage: WorkUsage::default(),
            acceptance: None,
            evidence: Vec::new(),
            receipt_scopes: Vec::new(),
            session_file,
            isolation: None,
            review_gate: None,
            started_at_ms,
            finished_at_ms,
        }
    }
}

/// Preserve large counters through JS-number wire encoding and local storage.
mod exact_counter {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        if *value < 1 << 53 {
            serializer.serialize_u64(*value)
        } else {
            serializer.serialize_str(&value.to_string())
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum EncodedCounter {
            Number(u64),
            Decimal(String),
        }

        match EncodedCounter::deserialize(deserializer)? {
            EncodedCounter::Number(value) => Ok(value),
            EncodedCounter::Decimal(value) => value.parse().map_err(D::Error::custom),
        }
    }
}
