//! Read-only extracts from a completed answer, with original paragraph references.

use super::{Ui, feed::literal};

pub(crate) fn render(answer: &str, args: &str) -> Result<String, String> {
    let paragraphs = paragraphs(answer);
    if args == "source" {
        return Ok(literal(answer));
    }
    if let Some(number) = args.strip_prefix("source ") {
        let paragraph = number
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|index| paragraphs.get(index))
            .ok_or("没有该段落。")?;
        return Ok(literal(paragraph));
    }
    if !args.is_empty() && args != "brief" {
        return Err("用 /answer brief、/answer source 或 /answer source 段落编号。".into());
    }
    if answer.chars().take(401).count() <= 400 || paragraphs.len() < 2 {
        return Ok("原答较短，直接查看原答。".into());
    }
    let mut result =
        vec!["答复摘录 · 原答仍可展开。以下内容来自助手答复，交付与验收需另行核对。".into()];
    for (label, markers) in [
        (
            "答复提到的进展",
            &["已完成", "已整理", "已修改", "implemented", "completed"][..],
        ),
        (
            "限制或未核实",
            &[
                "未核实",
                "未验证",
                "未测试",
                "限制",
                "not verified",
                "not tested",
            ][..],
        ),
        (
            "下一步或需决定",
            &["你可以", "请确认", "下一步", "please confirm", "next step"][..],
        ),
    ] {
        let best = if label == "限制或未核实" {
            best_limitation(&paragraphs, markers)
        } else {
            paragraphs.iter().enumerate().find_map(|(index, text)| {
                let lower = text.to_lowercase();
                markers
                    .iter()
                    .find(|marker| lower.contains(**marker))
                    .map(|marker| (index, *text, *marker))
            })
        };
        result.push(match best {
            Some((index, text, marker)) if label == "限制或未核实" => {
                let excerpt = limitation_excerpt(text, marker);
                format!("{label} · 第 {} 段 · {excerpt}", index + 1)
            }
            Some((index, text, _)) => {
                format!("{label} · 第 {} 段 · {}", index + 1, excerpt(text))
            }
            None => format!("{label} · 正文中未找到明确表述。"),
        });
    }
    result.push(
        "用 /answer source 展开全文，也可用 /answer source 编号。直接发送更正即可继续。".into(),
    );
    Ok(result.join("\n"))
}

fn paragraphs(answer: &str) -> Vec<&str> {
    answer
        .split("\n\n")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

fn excerpt(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let head = text.chars().take(160).collect::<String>();
    let suffix = if head.len() < text.len() { "…" } else { "" };
    literal(&format!("{head}{suffix}"))
}

fn best_limitation<'a>(
    paragraphs: &[&'a str],
    markers: &[&'static str],
) -> Option<(usize, &'a str, &'static str)> {
    let candidates = paragraphs
        .iter()
        .enumerate()
        .flat_map(|(index, text)| {
            markers.iter().filter_map(move |marker| {
                let (_, end) = find_marker(text, marker)?;
                Some((index, *text, *marker, end))
            })
        })
        .collect::<Vec<_>>();
    candidates
        .iter()
        .find(|(_, text, _, end)| marker_has_adjacent_recommendation(text, *end))
        .or_else(|| candidates.first())
        .map(|(index, text, marker, _)| (*index, *text, *marker))
}

fn limitation_excerpt(text: &str, marker: &str) -> String {
    const MAX_CHARS: usize = 160;
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((marker_start, marker_end)) = find_marker(&text, marker) else {
        return "限制没有完整摘出，请查看原段。".into();
    };
    let sentence_start = sentence_start_before(&text, marker_start);
    let mut sentence_end = sentence_end_after(&text, marker_end).unwrap_or(text.len());
    let tail = text[sentence_end..].trim_start();
    if starts_with_recommendation(tail) {
        let next_start = text.len() - tail.len();
        sentence_end = sentence_end_after(&text, next_start).unwrap_or(text.len());
    }
    let sentence = text[sentence_start..sentence_end].trim();
    if sentence.chars().count() <= MAX_CHARS {
        return literal(sentence);
    }
    "本段限制较长，未能完整摘出；请查看对应段落原文。".into()
}

fn sentence_start_before(text: &str, before: usize) -> usize {
    text[..before]
        .char_indices()
        .filter(|(index, ch)| is_sentence_punctuation(text, *index, *ch))
        .last()
        .map_or(0, |(index, ch)| index + ch.len_utf8())
}

fn sentence_end_after(text: &str, after: usize) -> Option<usize> {
    text[after..]
        .char_indices()
        .find(|(offset, ch)| is_sentence_punctuation(text, after + *offset, *ch))
        .map(|(offset, ch)| after + offset + ch.len_utf8())
}

fn is_sentence_punctuation(text: &str, index: usize, ch: char) -> bool {
    if !matches!(ch, '。' | '！' | '？' | '.' | '!' | '?') {
        return false;
    }
    if ch == '.' {
        let before = text[..index].chars().next_back();
        let after = text[index + ch.len_utf8()..].chars().next();
        if before.is_some_and(|value| value.is_ascii_digit())
            && after.is_some_and(|value| value.is_ascii_digit())
        {
            return false;
        }
    }
    true
}

fn starts_with_recommendation(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "不要", "请勿", "不能", "不应", "先别", "建议", "请先", "应当", "do not", "don't",
        "should", "must", "please", "hold", "wait",
    ]
    .iter()
    .any(|cue| lower.starts_with(cue))
}

fn find_marker(text: &str, marker: &str) -> Option<(usize, usize)> {
    let candidates = text.char_indices().filter_map(|(start, _)| {
        let tail = &text[start..];
        let end = tail
            .char_indices()
            .nth(marker.chars().count())
            .map_or(text.len(), |(offset, _)| start + offset);
        let candidate = text.get(start..end)?;
        candidate
            .eq_ignore_ascii_case(marker)
            .then_some((start, end))
    });
    let candidates = candidates.collect::<Vec<_>>();
    candidates
        .iter()
        .copied()
        .find(|(_, end)| marker_has_adjacent_recommendation(text, *end))
        .or_else(|| candidates.first().copied())
}

fn marker_has_adjacent_recommendation(text: &str, marker_end: usize) -> bool {
    let rest = &text[marker_end..];
    let sentence_end = sentence_end_after(rest, 0).unwrap_or(rest.len());
    let lower_sentence = rest[..sentence_end].to_lowercase();
    let action_in_sentence = [
        "不要", "请勿", "不能", "不应", "建议", "do not", "don't", "should", "must",
    ]
    .iter()
    .any(|cue| lower_sentence.contains(cue));
    action_in_sentence || starts_with_recommendation(rest[sentence_end..].trim_start())
}

impl Ui {
    pub(super) fn answer_brief(&mut self, args: &str) -> Result<(), String> {
        self.idle()?;
        let entries = self.session.foreground_entries();
        let message = entries
            .iter()
            .rev()
            .filter_map(|entry| entry.message())
            .find_map(|message| message.as_assistant())
            .ok_or("还没有完成的答复。")?;
        if message.stop_reason != kiana_ai::types::StopReason::Stop {
            return Err("上一轮没有正常结束，保留原答复供核对。".into());
        }
        let value = serde_json::to_value(message).map_err(|error| error.to_string())?;
        let answer = super::content(&value);
        self.feed.note(false, render(&answer, args)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_keeps_the_answer_and_excerpts_do_not_certify_completion() {
        let answer = format!(
            "已整理预算。{}\n\n附件未核实，签字页缺失。\n\n请确认是否先查看草稿。",
            "正文。".repeat(140)
        );
        let brief = render(&answer, "brief").unwrap();
        assert!(brief.contains("第 2 段 · 附件未核实，签字页缺失"));
        assert!(brief.contains("第 3 段 · 请确认"));
        assert_eq!(render(&answer, "source").unwrap(), answer);
        assert_eq!(
            render(&answer, "source 2").unwrap(),
            "附件未核实，签字页缺失。"
        );
        assert!(render(&answer, "source 5").is_err());
        assert_eq!(
            render("只提到做完了。", "brief").unwrap(),
            "原答较短，直接查看原答。"
        );
    }

    #[test]
    fn long_chinese_boundary_keeps_a_contextual_limit_or_says_it_is_missing() {
        let lead = "已完成格式整理。";
        let n = 160;
        let first = format!(
            "{lead}{}未验证，先不要发出。",
            "甲".repeat(n - lead.chars().count())
        );
        let answer = format!("{first}\n\n{}", "补充资料。".repeat(65));
        let brief = render(&answer, "brief").unwrap();
        assert!(brief.contains("本段限制较长，未能完整摘出"));
        assert!(brief.contains("第 1 段"));
        assert_eq!(render(&answer, "source 1").unwrap(), first);
    }

    #[test]
    fn english_limit_keeps_negation_and_adjacent_recommendation() {
        let first = format!(
            "The report is ready. Not verified. Do not send it to the client. {}",
            "Additional context. ".repeat(20)
        );
        let answer = format!("{first}\n\n{}", "More notes. ".repeat(20));
        let brief = render(&answer, "brief").unwrap();
        assert!(brief.contains("Not verified. Do not send it to the client."));
        assert!(brief.contains("第 1 段"));
    }

    #[test]
    fn limitation_match_does_not_truncate_to_the_first_160_chars() {
        let first = format!(
            "已完成排版。{}但北区退款金额未验证，先不要发给客户。",
            "表格字段均已整理。".repeat(20)
        );
        let answer = format!("{first}\n\n{}", "补充资料。".repeat(65));
        let brief = render(&answer, "brief").unwrap();
        assert!(brief.contains("但北区退款金额未验证，先不要发给客户。"));
        assert!(!brief.contains("本段限制较长，未能完整摘出"));
    }

    #[test]
    fn false_mention_does_not_hide_an_actionable_limit_later_in_the_paragraph() {
        let first = format!(
            "The phrase 'not verified' is only mentioned as an example. Amount not verified. Do not send it. {}",
            "Supporting context. ".repeat(20)
        );
        let answer = format!("{first}\n\n{}", "More notes. ".repeat(20));
        let brief = render(&answer, "brief").unwrap();
        assert!(brief.contains("Amount not verified. Do not send it."));
        assert!(!brief.contains("The phrase 'not verified' is only mentioned as an example."));
    }

    #[test]
    fn actionable_match_wins_across_different_limit_markers() {
        let first = format!(
            "‘未核实’只是示例。金额未验证，先不要发。{}",
            "补充上下文。".repeat(30)
        );
        let answer = format!("{first}\n\n{}", "其他资料。".repeat(40));
        let brief = render(&answer, "brief").unwrap();
        assert!(brief.contains("金额未验证，先不要发。"));
        assert!(!brief.contains("只是示例"));
    }

    #[test]
    fn decimal_point_does_not_cut_off_the_amount() {
        let first = format!(
            "退款 1.5 万元未验证，先不要发。{}",
            "补充上下文。".repeat(30)
        );
        let answer = format!("{first}\n\n{}", "其他资料。".repeat(90));
        assert!(answer.chars().count() > 400);
        let brief = render(&answer, "brief").unwrap();
        assert!(brief.contains("退款 1.5 万元未验证，先不要发。"));
    }
}
