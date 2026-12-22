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
        let best = paragraphs.iter().enumerate().find(|(_, text)| {
            let lower = text.to_lowercase();
            markers.iter().any(|marker| lower.contains(marker))
        });
        result.push(match best {
            Some((index, text)) => format!("{label} · 第 {} 段 · {}", index + 1, excerpt(text)),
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
}
