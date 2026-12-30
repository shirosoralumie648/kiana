//! Validation and canonical bundle helpers for Work run receipts.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{AttemptRecord, RECEIPT_VERSION, Result, RunReceipt, Totals, UsageRecord, UsageStatus};
use crate::subagent::result::sha256_hex;
use crate::work_ops::canonical_lexical_json;

const COST_TOLERANCE: f64 = 1e-9;

pub(super) fn compute_totals(attempts: &[AttemptRecord]) -> Totals {
    if attempts.is_empty() {
        return Totals::empty(UsageStatus::Unknown);
    }
    if !attempts
        .iter()
        .all(|attempt| attempt.usage.status() == UsageStatus::Complete)
    {
        return Totals::empty(UsageStatus::Incomplete);
    }
    let sum = |pick: fn(&UsageRecord) -> Option<u64>| -> Option<u64> {
        let mut total = 0u64;
        for attempt in attempts {
            total = total.saturating_add(pick(&attempt.usage)?);
        }
        Some(total)
    };
    let cost = attempts
        .iter()
        .map(|attempt| attempt.usage.cost_usd.unwrap_or(0.0))
        .sum::<f64>();
    let turns = if attempts.iter().all(|attempt| attempt.usage.turns.is_some()) {
        sum(|usage| usage.turns)
    } else {
        None
    };
    Totals {
        usage_status: UsageStatus::Complete,
        input_tokens: sum(|usage| usage.input_tokens),
        output_tokens: sum(|usage| usage.output_tokens),
        cache_read_tokens: sum(|usage| usage.cache_read_tokens),
        cache_write_tokens: sum(|usage| usage.cache_write_tokens),
        total_tokens: sum(|usage| usage.total_tokens),
        cost_usd: Some(cost),
        tool_calls: sum(|usage| usage.tool_calls),
        turns,
    }
}

pub(super) fn totals_match(computed: &Totals, stored: &Totals) -> bool {
    if computed.usage_status != stored.usage_status {
        return false;
    }
    if computed.usage_status != UsageStatus::Complete {
        return stored.input_tokens.is_none()
            && stored.output_tokens.is_none()
            && stored.cache_read_tokens.is_none()
            && stored.cache_write_tokens.is_none()
            && stored.total_tokens.is_none()
            && stored.cost_usd.is_none()
            && stored.tool_calls.is_none()
            && stored.turns.is_none();
    }
    computed.input_tokens == stored.input_tokens
        && computed.output_tokens == stored.output_tokens
        && computed.cache_read_tokens == stored.cache_read_tokens
        && computed.cache_write_tokens == stored.cache_write_tokens
        && computed.total_tokens == stored.total_tokens
        && computed.tool_calls == stored.tool_calls
        && computed.turns == stored.turns
        && match (computed.cost_usd, stored.cost_usd) {
            (Some(left), Some(right)) => {
                left.is_finite() && right.is_finite() && (left - right).abs() <= COST_TOLERANCE
            }
            _ => false,
        }
}

pub(super) fn validate_run_id(run_id: &str) -> Result<()> {
    if run_id.is_empty()
        || run_id.len() > 128
        || run_id == "."
        || run_id == ".."
        || run_id
            .chars()
            .any(|ch| ch == '/' || ch == '\\' || ch.is_control())
    {
        return Err("runId 必须是不含路径分隔符或控制字符的非空名称。".into());
    }
    Ok(())
}

pub(super) fn validate_receipt(receipt: &RunReceipt) -> Result<()> {
    validate_run_id(&receipt.run_id)?;
    if receipt.goal.trim().is_empty() {
        return Err("回执的 goal 不能为空。".into());
    }
    let mut ids = BTreeSet::new();
    for ticket in &receipt.tickets {
        if ticket.id.trim().is_empty() || !ids.insert(ticket.id.as_str()) {
            return Err("工单 id 必须非空且不重复。".into());
        }
        let id = ticket.id.as_str();
        if ticket.objective.trim().is_empty() {
            return Err(format!("工单 {id} 的 objective 不能为空。"));
        }
        if ticket
            .changes
            .iter()
            .any(|change| change.summary.trim().is_empty())
        {
            return Err(format!("工单 {id} 的变更说明不能为空。"));
        }
    }
    validate_attempts(receipt, &ids)?;
    validate_selection(receipt, &ids)?;
    validate_acceptance(receipt, &ids)?;
    for event in &receipt.events {
        if event.kind.trim().is_empty() {
            return Err("事件 kind 不能为空。".into());
        }
        if event
            .affected_tickets
            .iter()
            .any(|id| !ids.contains(id.as_str()))
        {
            return Err("事件引用了不存在的工单。".into());
        }
    }
    for interruption in &receipt.user_interruptions {
        if interruption.question.trim().is_empty() {
            return Err("用户打扰的 question 不能为空。".into());
        }
    }
    validate_final_report(receipt)?;
    if !totals_match(&compute_totals(&receipt.attempts), &receipt.totals) {
        return Err("totals 与各次尝试的用量不一致。".into());
    }
    Ok(())
}

pub(super) fn validate_attempts(receipt: &RunReceipt, ids: &BTreeSet<&str>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for attempt in &receipt.attempts {
        let ticket_id = attempt.ticket_id.as_str();
        if !ids.contains(ticket_id) {
            return Err(format!("尝试引用了不存在的工单 {ticket_id}。"));
        }
        if attempt.attempt == 0 || !seen.insert((attempt.ticket_id.as_str(), attempt.attempt)) {
            return Err("尝试序号必须从 1 开始且同一工单内不重复。".into());
        }
        if attempt.executor.trim().is_empty()
            || attempt.model.trim().is_empty()
            || attempt.terminal.trim().is_empty()
        {
            return Err("尝试的 executor、model 与 terminal 不能为空。".into());
        }
        if attempt.finished_at_ms < attempt.started_at_ms {
            return Err("尝试的结束时间早于开始时间。".into());
        }
        if attempt
            .usage
            .cost_usd
            .is_some_and(|cost| !cost.is_finite() || cost < 0.0)
        {
            return Err("尝试的花费必须是非负有限数。".into());
        }
        if attempt.usage_status != attempt.usage.status() {
            return Err("尝试的 usageStatus 与 usage 字段不一致。".into());
        }
    }
    Ok(())
}

pub(super) fn validate_selection(receipt: &RunReceipt, ids: &BTreeSet<&str>) -> Result<()> {
    for record in &receipt.selection {
        let ticket_id = record.ticket_id.as_str();
        if !ids.contains(ticket_id) {
            return Err(format!("选人记录引用了不存在的工单 {ticket_id}。"));
        }
        if record.candidates.is_empty()
            || record.chosen.trim().is_empty()
            || record.reason.trim().is_empty()
        {
            return Err("选人记录必须列出候选、选中项和理由。".into());
        }
        if !record
            .candidates
            .iter()
            .any(|candidate| candidate == &record.chosen)
        {
            return Err("选中的执行者不在候选列表里。".into());
        }
    }
    Ok(())
}

pub(super) fn validate_acceptance(receipt: &RunReceipt, ids: &BTreeSet<&str>) -> Result<()> {
    for record in &receipt.acceptance {
        let ticket_id = record.ticket_id.as_str();
        if !ids.contains(ticket_id) {
            return Err(format!("验收记录引用了不存在的工单 {ticket_id}。"));
        }
        if record.attempt == 0
            || record.criterion.trim().is_empty()
            || record.family.trim().is_empty()
            || record.judged_by.trim().is_empty()
        {
            return Err("验收记录缺少工单、序号、判据、家族或判定者。".into());
        }
        let expected = match (record.checked, record.holds) {
            (false, _) => "unverified",
            (true, false) => "failed",
            (true, true) => "passed",
        };
        if record.verdict != expected {
            return Err("验收 verdict 与 checked/holds 不一致。".into());
        }
        if record.returned {
            if record
                .return_reason
                .as_deref()
                .is_none_or(|reason| reason.trim().is_empty())
            {
                return Err("退回的验收必须写明原因。".into());
            }
        } else if record.return_reason.is_some() {
            return Err("未退回的验收不应带退回原因。".into());
        }
        for evidence in &record.evidence {
            if evidence.seq.is_none() && evidence.sha256.is_none() && evidence.artifact.is_none() {
                return Err("验收证据至少要有 seq、sha256 或 artifact。".into());
            }
            if evidence
                .sha256
                .as_deref()
                .is_some_and(|hash| hash.trim().is_empty())
                || evidence
                    .artifact
                    .as_deref()
                    .is_some_and(|artifact| artifact.trim().is_empty())
            {
                return Err("验收证据的 sha256 与 artifact 不能为空字符串。".into());
            }
        }
    }
    Ok(())
}

pub(super) fn validate_final_report(receipt: &RunReceipt) -> Result<()> {
    let Some(report) = &receipt.final_report else {
        return Ok(());
    };
    if report.text.trim().is_empty() {
        return Err("finalReport.text 不能为空。".into());
    }
    let evidence_ids = evidence_index(receipt);
    for conclusion in &report.conclusions {
        if conclusion.sentence.trim().is_empty() {
            return Err("结论句子不能为空。".into());
        }
        if conclusion.evidence_ids.is_empty() {
            return Err("结论至少要引用一条验收证据。".into());
        }
        for id in &conclusion.evidence_ids {
            if !evidence_ids.contains(id.as_str()) {
                return Err(format!("结论引用了无法解析的证据 {id}。"));
            }
        }
    }
    Ok(())
}

pub(super) fn evidence_index(receipt: &RunReceipt) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for record in &receipt.acceptance {
        for evidence in &record.evidence {
            if let Some(seq) = evidence.seq {
                ids.insert(format!("seq:{seq}"));
            }
            if let Some(hash) = &evidence.sha256 {
                ids.insert(format!("sha256:{hash}"));
            }
            if let Some(artifact) = &evidence.artifact {
                ids.insert(format!("artifact:{artifact}"));
            }
        }
    }
    ids
}

pub(super) fn validate_payload(payload: &Value) -> Result<RunReceipt> {
    let receipt: RunReceipt = serde_json::from_value(payload.clone())
        .map_err(|error| format!("回执结构不符：{error}"))?;
    validate_receipt(&receipt)?;
    Ok(receipt)
}

pub(super) fn verify_bundle(value: &Value) -> Result<()> {
    let object = value
        .as_object()
        .ok_or_else(|| "回执顶层必须是对象。".to_owned())?;
    if object.len() != 3
        || !object.contains_key("receiptVersion")
        || !object.contains_key("digest")
        || !object.contains_key("payload")
    {
        return Err("回执顶层必须恰好包含 receiptVersion、digest、payload。".into());
    }
    if value["receiptVersion"].as_u64() != Some(u64::from(RECEIPT_VERSION)) {
        return Err("不支持的回执版本。".into());
    }
    if !value["payload"].is_object() {
        return Err("回执 payload 必须是对象。".into());
    }
    let digest = value["digest"]
        .as_str()
        .ok_or_else(|| "回执缺少摘要。".to_owned())?;
    let actual = sha256_hex(canonical_lexical_json(&value["payload"]).as_bytes());
    if digest != actual {
        return Err("回执摘要与内容不符。".into());
    }
    Ok(())
}

pub(super) fn parse_bundle(bundle: &str) -> Result<(Value, RunReceipt)> {
    let value: Value =
        serde_json::from_str(bundle).map_err(|error| format!("回执不是合法 JSON：{error}"))?;
    verify_bundle(&value)?;
    let receipt = validate_payload(&value["payload"])?;
    Ok((value, receipt))
}

pub(super) fn bundle_from_payload(payload: &Value) -> String {
    let digest = sha256_hex(canonical_lexical_json(payload).as_bytes());
    canonical_lexical_json(&json!({
        "receiptVersion": RECEIPT_VERSION,
        "digest": digest,
        "payload": payload,
    }))
}
