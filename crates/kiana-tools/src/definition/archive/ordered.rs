//! Budget each text block in place, while archiving a single ordered text record.
use super::*;

pub(super) fn budget(
    archive: &OutputArchive,
    tool: &str,
    result: &mut AgentToolResult<JsonValue>,
    tokens: u64,
    complete: bool,
) -> bool {
    let (safe, redacted) = safe_blocks(result);
    let mut record = String::new();
    for (index, body) in &safe {
        record.push_str(&format!("[text block {index}, {} bytes]\n", body.len()));
        record.push_str(body);
        record.push('\n');
    }
    let id = format!("{}-{}", archive.scope, uuid::Uuid::new_v4().simple());
    let mut handle = archive.store.save_with_id(&id, tool, &record).ok();
    if let Some(handle) = &mut handle {
        handle.redacted |= redacted;
    }
    let lines = record.lines().count();
    let mut label = match &handle {
        Some(handle) => format!(
            "[文本已省略，输出存档：{}{}]",
            handle.uri(),
            if complete {
                ""
            } else {
                "；原文可能不完整"
            }
        ),
        None => format!(
            "[文本已省略，存档失败{}；请缩小范围重试]",
            if complete {
                ""
            } else {
                "；原文可能不完整"
            }
        ),
    };
    if let Some(code) = result
        .structured_content
        .as_ref()
        .and_then(|value| value["exit_code"].as_i64())
        .filter(|code| *code != 0)
    {
        label.push_str(&format!("\nCommand exited with code {code}"));
    }
    // Structural markers are required even when their cost exceeds a tiny
    // budget; actual source text always shares a single remaining allowance.
    let marker = "[…]";
    let overhead = estimate_plain_text_tokens(&label)
        .saturating_add((safe.len() as u64).saturating_mul(estimate_plain_text_tokens(marker)));
    if overhead > archive.limit {
        // With more blocks than the budget can describe, retaining only some
        // captions would imply incorrect pairings. Drop all captions and use
        // a single explicit notice; the archive retains their block indices.
        let notice = if estimate_plain_text_tokens(&label) <= archive.limit {
            label
        } else if archive.limit >= 4 {
            "[全省略]".to_string()
        } else if archive.limit >= 3 {
            "已省略".to_string()
        } else if archive.limit >= 2 {
            "省略".to_string()
        } else if archive.limit == 1 {
            "…".to_string()
        } else {
            String::new()
        };
        let mut notice = Some(notice);
        result.content = std::mem::take(&mut result.content)
            .into_iter()
            .filter_map(|item| match item {
                UserContentBlock::Text(_) => notice.take().map(block),
                other => Some(other),
            })
            .collect();
        publish_metadata(result, handle, lines, tokens, complete);
        if let Some(details) = result.details.as_object_mut() {
            details.insert("allTextOmitted".into(), json!(true));
        }
        return true;
    }
    let mut room = archive.limit.saturating_sub(overhead);
    let count = safe.len();
    for (number, (index, body)) in safe.into_iter().enumerate() {
        let share = room / (count - number) as u64;
        let mut rendered = if estimate_plain_text_tokens(&body) <= share {
            room = room.saturating_sub(estimate_plain_text_tokens(&body));
            body
        } else {
            let head = preview::clip(&body, share / 2, false);
            let tail = preview::clip(&body[head.len()..], share - share / 2, true);
            room = room.saturating_sub(estimate_plain_text_tokens(head));
            room = room.saturating_sub(estimate_plain_text_tokens(tail));
            format!("{head}{marker}{tail}")
        };
        if number == 0 {
            rendered.push_str(&label);
        }
        result.content[index] = block(rendered);
    }
    publish_metadata(result, handle, lines, tokens, complete);
    true
}

fn safe_blocks(result: &AgentToolResult<JsonValue>) -> (Vec<(usize, String)>, bool) {
    let joined: String = result
        .content
        .iter()
        .filter_map(|item| match item {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    // Scan the concatenation as well as individual blocks, so splitting a
    // credential across adjacent text blocks cannot bypass the redactor.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (start, end) in kiana_core::artifact_store::secret_pattern_spans(&joined) {
        if let Some(last) = spans.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            spans.push((start, end));
        }
    }
    let mut span_index = 0;
    let mut offset = 0;
    let mut safe = Vec::new();
    for (index, item) in result.content.iter().enumerate() {
        if let UserContentBlock::Text(text) = item {
            let end = offset + text.text.len();
            let mut body = String::new();
            let mut cursor = offset;
            while span_index < spans.len() && spans[span_index].1 <= offset {
                span_index += 1;
            }
            for &(start, stop) in &spans[span_index..] {
                if start >= end {
                    break;
                }
                let start = start.max(cursor).max(offset);
                let stop = stop.min(end);
                body.push_str(&joined[cursor..start]);
                body.push_str("[REDACTED]");
                cursor = stop;
            }
            body.push_str(&joined[cursor..end]);
            let (body, _) = kiana_core::artifact_store::redact_secrets(&body);
            safe.push((index, body));
            offset = end;
        }
    }
    (safe, !spans.is_empty())
}
