//! Host-side projections of Work execution receipts. Never ingest chat,
//! answers, tool arguments or a model's self-reported grade into routing.
mod index;
mod recommendation;

use super::AgentSession;
use crate::agent_definition::AgentDefinition;
use crate::subagent::{WorkRecord, WorkTerminal, work_store::WorkHeader};
use kiana_pm_core::TaskKind;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Assignment {
    generation: String,
    model: String,
    kind: TaskKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified: Option<Verified>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Verified {
    receipt: String,
    passed: bool,
}

impl Assignment {
    pub(crate) fn model(&self) -> &str {
        &self.model
    }

    pub(crate) fn set_verdict(&mut self, passed: bool, receipt: Option<String>) {
        self.verified = receipt.map(|receipt| Verified { receipt, passed });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Failure {
    SystemDesign,
    InterAgentMisalignment,
    Verification,
    Unclassified,
}

fn failure(terminal: &WorkTerminal, passed: Option<bool>) -> Option<Failure> {
    use Failure::*;
    use WorkTerminal::*;
    match terminal {
        TimedOut { .. } => Some(SystemDesign),
        Failed {
            stop_reason: Some(code),
            ..
        } if matches!(
            code.as_str(),
            "permission_denied" | "token_capped" | "turn_capped"
        ) =>
        {
            Some(SystemDesign)
        }
        Failed {
            stop_reason: Some(code),
            ..
        } if matches!(
            code.as_str(),
            "contract_conflict" | "yield_contract" | "invalid_handoff"
        ) =>
        {
            Some(InterAgentMisalignment)
        }
        _ if passed == Some(false) => Some(Verification),
        Failed { .. } => Some(Unclassified),
        _ => None,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    device: &'static str,
    agent: String,
    model: String,
    kind: TaskKind,
    run_id: String,
    receipt: Option<String>,
    passed: Option<bool>,
    failure: Option<Failure>,
    reworks: u64,
    elapsed_ms: u64,
    tokens: u64,
    finished_at_ms: u64,
}

fn live_verdict<'a>(
    agent_dir: &Path,
    work: &WorkHeader,
    run: &'a WorkRecord,
    tag: &'a Assignment,
) -> Option<&'a Verified> {
    let result = run.terminal_result()?;
    let verdict = tag.verified.as_ref()?;
    let item = result.evidence.iter().find(|item| {
        item.host_builtin == Some(true)
            && crate::work_ops::work_evidence_id(&run.run_id.0, item.seq) == verdict.receipt
    })?;
    let scope = &result
        .receipt_scopes
        .iter()
        .find(|s| s.first_seq <= item.seq && item.seq <= s.last_seq)?
        .context;
    if scope.work_uid.as_ref() != Some(&work.work_uid)
        || scope.run_id.as_ref() != Some(&run.run_id.0)
        || scope.work_id != Some(run.work_id.0)
        || scope.parent_session_id != run.parent_session_id
    {
        return None;
    }
    let key = crate::receipt::load_receipt_verifying_key(agent_dir).ok()?;
    item.binding(scope)
        .verify(item.signed_receipt.as_ref()?, &key)
        .then_some(verdict)
}

fn rows_for_work(agent_dir: &Path, generation: &str, work: &WorkHeader, rows: &mut Vec<Row>) {
    let mut runs: Vec<_> = work.runs.values().collect();
    runs.sort_by_key(|r| (r.created_at_ms, r.run_seq));
    let mut reworks = 0;
    for run in runs {
        let Some(tag) = run
            .performance
            .as_ref()
            .filter(|p| p.generation == generation)
        else {
            continue;
        };
        let Some(result) = run.terminal_result() else {
            continue;
        };
        if result.run_id.as_ref() != Some(&run.run_id)
            || result.work_id != work.work_id
            || run.work_id != work.work_id
        {
            continue;
        }
        let proof = live_verdict(agent_dir, work, run, tag);
        // If a previously verified source has disappeared or no longer
        // authenticates, drop the entire sample, including its cost statistics.
        if tag.verified.is_some() && proof.is_none() {
            continue;
        }
        let passed = proof.map(|v| v.passed);
        let fail = failure(&result.terminal, passed);
        rows.push(Row {
            device: "local",
            agent: run.request.profile.clone(),
            model: tag.model().to_owned(),
            kind: tag.kind,
            run_id: run.run_id.0.clone(),
            receipt: proof.map(|v| v.receipt.clone()),
            passed,
            failure: fail,
            reworks,
            elapsed_ms: result.finished_at_ms.saturating_sub(result.started_at_ms),
            tokens: result.usage.total_tokens,
            finished_at_ms: result.finished_at_ms,
        });
        if fail.is_some() {
            reworks += 1;
        }
    }
}

impl AgentSession {
    pub(super) fn resume_record(
        &self,
        record: &mut WorkRecord,
        original: &WorkRecord,
        definition: &AgentDefinition,
    ) {
        self.bind_performance(record, definition);
        record.attempts = original.attempts.saturating_add(1);
        record.continuation_of = Some(original.run_id.clone());
        record.isolation_state_dir = original.isolation_state_dir.clone();
        record.worker_session_ids = original.worker_session_ids.clone();
    }
    /// Capture the model resolved for this worker, not the PM's later choice.
    pub(crate) fn bind_performance(&self, run: &mut WorkRecord, definition: &AgentDefinition) {
        let Ok(model) = self.resolve_subagent_model(definition) else {
            return;
        };
        self.bind_history_source(run, format!("{}/{}", model.provider, model.id));
    }

    pub(crate) fn bind_history_source(&self, run: &mut WorkRecord, model: String) {
        let Ok(generation) = index::register(self, Some(&run.parent_session_id)) else {
            self.record_continuity_diagnostic("本次执行未加入项目履历，原始账本仍保留。".into());
            return;
        };
        run.performance = Some(Assignment {
            generation,
            model,
            kind: TaskKind::classify(run.request.prompt.split("\n\n").next().unwrap_or_default()),
            verified: None,
        });
    }

    async fn history_rows(&self) -> Result<Vec<Row>, String> {
        let Some(index) = index::sources(self)? else {
            return Ok(vec![]);
        };
        let store = self.durable_work_store().ok_or("当前会话没有项目账本。")?;
        let agent_dir = self.settings_manager().agent_dir();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for id in &index.sessions {
            if *id != self.session_id()
                && !store
                    .offline_session_path(id)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_dir())
            {
                continue;
            }
            let headers = store
                .list_work_headers(id)
                .await
                .map_err(|_| "项目履历不完整，暂不按通过率推荐。")?;
            for work in headers {
                if work.owner_conversation_id != *id || !seen.insert(work.work_uid.clone()) {
                    continue;
                }
                rows_for_work(&agent_dir, &index.generation, &work, &mut rows);
            }
        }
        rows.sort_by(|a, b| (a.finished_at_ms, &a.run_id).cmp(&(b.finished_at_ms, &b.run_id)));
        Ok(rows)
    }

    pub(crate) async fn performance_command(&self, parts: &[&str]) -> Result<String, String> {
        if parts == ["clear", "confirm"] {
            index::register(self, None)?;
            return Ok("已清空本项目的执行者推荐履历。原始验收回执和 Work 账本保留。".to_string());
        }
        let rows = self.history_rows().await?;
        match parts {
            [] => Ok(summary(&rows)),
            ["export"] => serde_json::to_value(&rows)
                .map(|v| kiana_json::stringify_native_pretty(&v, 2))
                .map_err(|e| e.to_string()),
            _ => Err("用法 /work team history [export | clear confirm]".into()),
        }
    }
}

fn summary(rows: &[Row]) -> String {
    use crate::panel_commands::sanitize_status_text;
    let mut lines = vec!["本项目执行者 · 每类最近 10 次独立验收".to_string()];
    if rows.is_empty() {
        lines.push("还没有可用的执行回执。".into());
    }
    let mut seen = BTreeSet::new();
    for row in rows.iter().rev() {
        let kind = match row.kind {
            TaskKind::Edit => "编辑",
            TaskKind::Test => "测试",
            TaskKind::Research => "调研",
            TaskKind::Migration => "迁移",
            TaskKind::Other => "其他",
        };
        let key = (&row.agent, &row.model, kind);
        if !seen.insert(key) {
            continue;
        }
        let same = rows
            .iter()
            .rev()
            .filter(|v| v.agent == row.agent && v.model == row.model && v.kind == row.kind);
        let outcomes: Vec<_> = same.clone().filter_map(|r| r.passed).take(10).collect();
        let pass = outcomes.iter().filter(|&&p| p).count();
        let rate = if outcomes.is_empty() {
            "未独立验收".to_string()
        } else {
            format!(
                "{pass}/{} 通过 · {}%{}",
                outcomes.len(),
                pass * 100 / outcomes.len(),
                if outcomes.len() < 3 {
                    " · 样本不足"
                } else {
                    ""
                }
            )
        };
        let last = match same.filter_map(|r| r.failure).next() {
            Some(Failure::SystemDesign) => "系统设计",
            Some(Failure::InterAgentMisalignment) => "交接不一致",
            Some(Failure::Verification) => "验收失败",
            Some(Failure::Unclassified) => "未归类",
            None => "暂无",
        };
        lines.push(format!(
            "本机 · {} · {} · {kind} · {rate} · 最近失败 {last}",
            sanitize_status_text(&row.agent),
            sanitize_status_text(&row.model)
        ));
    }
    lines.join("\n")
}
