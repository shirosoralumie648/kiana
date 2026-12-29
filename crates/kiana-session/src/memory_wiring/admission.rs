//! Bind each proposed claim to what the user actually said. The model may
//! suggest a span, but it cannot grant it a speaker, scope or source key.
use super::*;
use std::collections::BTreeMap;

pub(super) type Decisions = Arc<Mutex<BTreeMap<&'static str, usize>>>;

#[derive(serde::Deserialize)]
pub(super) struct Evidence {
    pub message: usize,
    pub kind: String,
    pub quote: String,
}

pub(super) fn record(decisions: &Decisions, reason: &'static str) {
    *lock(decisions).entry(reason).or_default() += 1;
}

pub(super) fn report(decisions: &Decisions, outcome: &mut ExtractionOutcome) {
    for (reason, count) in lock(decisions).iter() {
        outcome.unmerged_updates += count;
        outcome
            .errors
            .push(format!("{count} 条记忆候选未写入，{reason}"));
    }
}

fn normalize(text: &str) -> &str {
    text.trim().trim_end_matches(['。', '.', '！', '!']).trim()
}

fn disposition(text: &str) -> Result<(), &'static str> {
    let text = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if has(&[
        "否决",
        "并未",
        "不成立",
        "没采纳",
        "已作废",
        "不再考虑",
        "没有决定",
        "不是要",
        "我原来",
        "以前打算",
        "rejected",
        "no longer",
        "never decided",
        "did not choose",
        "decided against",
        "used to ",
        "not confirmed",
    ]) {
        return Err("已否定或过时的内容");
    }
    if has(&[
        "同事说",
        "他说",
        "她说",
        "转述",
        "听说",
        "据说",
        "有人说",
        "引用",
        "听他",
        "同事认为",
        " said ",
        " says ",
        " told ",
        "according to ",
        "allegedly",
        "quoted ",
        "reported that",
    ]) {
        return Err("转述未经确认");
    }
    if has(&[
        "假如",
        "假设",
        "如果",
        "也许",
        "考虑",
        "可能",
        "打算",
        "曾想",
        "模拟",
        "示例",
        "演示",
        "？",
        "?",
        "what if",
        "maybe",
        "might ",
        "could ",
        "would ",
        "suppose ",
        "considering ",
        "simulated",
        "example:",
        "hypothetical",
        "demo ",
        "planning to ",
        "plan to ",
        "i thought ",
        "if ",
    ]) {
        return Err("假设、计划或演示");
    }
    if has(&["“", "”", "「", "」", "\"", "‘", "’", "』", "『", "\u{0060}"]) {
        return Err("引述缺少明确确认");
    }
    Ok(())
}

/// Accept a complete statement or a complete, explicitly confirmed suffix.
/// Never validate an isolated substring of a question, quotation or negation.
fn supported(message: &str, claim: &str) -> Result<(), &'static str> {
    let claim = normalize(claim);
    if claim.is_empty() || claim.chars().count() > 1024 || message.chars().count() > 4000 {
        return Err("证据为空或被截断");
    }
    disposition(claim)?;
    let whole = normalize(message);
    if whole == claim {
        return disposition(whole);
    }
    let suffix = whole
        .rsplit(['，', '。', '；', ';', '\n', ','])
        .next()
        .unwrap_or("")
        .trim();
    for prefix in [
        "最后决定",
        "最终决定",
        "我决定",
        "我确认",
        "确认采用",
        "确认",
        "请记住",
        "我已核实",
        "I confirm",
        "I verified",
        "I decided",
        "Finally decided",
        "Please remember",
    ] {
        if let Some(rest) = suffix.strip_prefix(prefix) {
            let rest = rest.trim_start_matches([' ', ':', '：']);
            let unquoted = [('“', '”'), ('"', '"'), ('「', '」')]
                .into_iter()
                .find_map(|(open, close)| {
                    rest.strip_prefix(open).and_then(|s| s.strip_suffix(close))
                })
                .unwrap_or(rest);
            if normalize(unquoted) == claim && !whole.contains(['?', '？']) {
                return Ok(());
            }
        }
    }
    Err("原文不支持该完整陈述")
}

pub(super) fn admitted(
    transcript: &SessionTranscript,
    memory: RawMemoryJson,
) -> Result<RawMemory, &'static str> {
    let start = transcript.messages.len().saturating_sub(200);
    let (index, kind) = if let Some(evidence) = &memory.evidence {
        if evidence.quote.trim() != memory.body.trim() {
            return Err("正文与原文不符");
        }
        match evidence.kind.as_str() {
            "confirmed" | "preference" | "confirmed_observation" => {
                (evidence.message, evidence.kind.as_str())
            }
            "assistant_plan" | "hypothesis" => return Err("助手建议或未确认计划"),
            "reported" => return Err("转述未经确认"),
            "negated" => return Err("已否定或过时的内容"),
            "tool_observation" => return Err("工具观测未经用户确认"),
            _ => return Err("来源类型不明"),
        }
    } else {
        // Older providers may omit the new field. Only an unambiguous,
        // verbatim, whole user message can still be located.
        let mut exact = transcript
            .messages
            .iter()
            .enumerate()
            .skip(start)
            .filter(|(_, m)| m.role == "user" && m.text.trim() == memory.body.trim());
        let (index, _) = exact.next().ok_or("缺少可核验的用户证据")?;
        if exact.next().is_some() {
            return Err("来源不唯一");
        }
        (index, "literal")
    };
    let msg = transcript
        .messages
        .get(index)
        .filter(|_| index >= start)
        .ok_or("来源超出当前片段")?;
    match msg.role.as_str() {
        "user" => {}
        "assistant" => return Err("助手建议或未确认计划"),
        "tool" | "toolResult" => return Err("工具观测未经用户确认"),
        _ => return Err("说话人不明"),
    }
    supported(&msg.text, &memory.body)?;
    let title = memory.name.trim();
    if title.is_empty() || title.contains(['\n', '\r']) || title.chars().count() > 120 {
        return Err("主题不明确");
    }
    if transcript.messages[index + 1..].iter().any(|later| {
        if later.role != "user" {
            return false;
        }
        let text = later.text.to_lowercase();
        text.contains(&memory.body.to_lowercase()) && disposition(&text).is_err()
            || text.contains(&title.to_lowercase())
            || [
                "更正",
                "撤回",
                "改为",
                "取消",
                "不再",
                "correction:",
                "actually,",
                "instead",
                "withdraw ",
                "forget ",
            ]
            .iter()
            .any(|key| text.contains(key))
    }) {
        return Err("后续用户消息可能更正了该约定");
    }
    let body = memory.body.trim().to_owned();
    let source = kiana_memory::content_digest(
        format!("{}\0{index}\0{body}", transcript.session_id).as_bytes(),
    );
    Ok(RawMemory {
        name: title.into(),
        description: body
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(240)
            .collect(),
        mtype: memory_type_from_str(memory.mtype.as_deref()),
        body,
        derived_from: Vec::new(),
        source_key: Some(format!("user:{kind}:{index}:{}", &source[..24])),
    })
}

pub(super) fn filter(
    transcript: &SessionTranscript,
    payload: ExtractionJson,
    decisions: &Decisions,
) -> ExtractionDraft {
    let memories = payload
        .memories
        .into_iter()
        .filter_map(|candidate| match admitted(transcript, candidate) {
            Ok(confirmed) => Some(confirmed),
            Err(reason) => {
                record(decisions, reason);
                None
            }
        })
        .collect();
    ExtractionDraft {
        memories,
        synopsis: String::new(),
    }
}

pub(super) fn create(draft: &ExtractionDraft, name: &str, body: &str) -> Option<MemoryEntryDraft> {
    let original = draft
        .memories
        .iter()
        .find(|item| item.name == name && item.body == body)?;
    let name = if original.body.to_lowercase().contains(&name.to_lowercase()) {
        name.to_owned()
    } else {
        original
            .body
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(100)
            .collect()
    };
    let entry = MemoryEntryDraft {
        name,
        description: original.description.clone(),
        body: original.body.clone(),
        mtype: original.mtype,
        source_key: original.source_key.clone(),
        derived_from: Vec::new(),
    };
    entry.validate().ok()?;
    Some(entry)
}

#[cfg(test)]
mod tests;
