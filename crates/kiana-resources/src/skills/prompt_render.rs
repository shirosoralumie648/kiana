//! 技能索引的条目渲染与预算裁剪（[`prompt`](super::prompt) 的内部实现）。

use super::prompt::{
    MAX_SKILL_DESCRIPTION_CHARS, MIN_SKILL_DESCRIPTION_CHARS, cap_description, escape_xml,
    truncate_description,
};

/// 一个待渲染的技能条目。
pub(super) struct PromptSkillEntry<'a> {
    pub(super) name: &'a str,
    /// 已按单条上限处理过的描述（`None` 表示原始技能没有描述）。
    pub(super) capped_description: Option<String>,
    pub(super) location: &'a str,
    pub(super) bundled: bool,
    /// 缺少的依赖（空表示可用）。
    pub(super) missing: Vec<String>,
}

/// 渲染一个技能块。`description: None` 表示省略 `<description>` 行。
fn render_skill_block(
    name: &str,
    description: Option<&str>,
    location: &str,
    missing: &[String],
) -> Vec<String> {
    let mut lines = vec![
        "  <skill>".to_string(),
        format!("    <name>{}</name>", escape_xml(name)),
    ];
    if let Some(description) = description {
        lines.push(format!(
            "    <description>{}</description>",
            escape_xml(description)
        ));
    }
    lines.push(format!("    <location>{}</location>", escape_xml(location)));
    if !missing.is_empty() {
        lines.push(format!(
            "    <missing>{}</missing>",
            escape_xml(&missing.join(", "))
        ));
    }
    lines.push("  </skill>".to_string());
    lines
}

fn assemble(prefix: &[String], blocks: &[Vec<String>]) -> String {
    let mut lines = prefix.to_vec();
    for block in blocks {
        lines.extend(block.iter().cloned());
    }
    lines.push("</available_skills>".to_string());
    lines.join("\n")
}

/// 字符长度（与描述上限一致；确定性、不依赖 locale）。
fn chars_len(text: &str) -> usize {
    text.chars().count()
}

/// 按预算渲染条目。
pub(super) fn render_entries(
    prefix: &[String],
    entries: &[PromptSkillEntry<'_>],
    budget_chars: usize,
) -> String {
    render_entries_with_omitted(prefix, entries, budget_chars).0
}

/// 有技能缺依赖时，在 `<available_skills>` 前插入一行提醒。
fn add_missing_hint(prefix: &mut Vec<String>, entries: &[PromptSkillEntry<'_>]) {
    if entries.iter().any(|entry| !entry.missing.is_empty())
        && prefix
            .last()
            .is_some_and(|line| line == "<available_skills>")
    {
        prefix.insert(
            prefix.len() - 1,
            "Skills with <missing> lack required dependencies and cannot be used; do not select them."
                .to_string(),
        );
    }
}

pub(super) fn render_entries_with_omitted(
    prefix: &[String],
    entries: &[PromptSkillEntry<'_>],
    budget_chars: usize,
) -> (String, Vec<usize>) {
    if entries.is_empty() {
        return (String::new(), Vec::new());
    }
    let mut prefix = prefix.to_vec();
    add_missing_hint(&mut prefix, entries);
    let build = |descriptions: &[Option<String>]| -> Vec<Vec<String>> {
        entries
            .iter()
            .zip(descriptions)
            .map(|(entry, description)| {
                render_skill_block(
                    entry.name,
                    description.as_deref(),
                    entry.location,
                    &entry.missing,
                )
            })
            .collect()
    };
    // 第一轮：完整描述（非 bundled 已按单条上限处理）。
    let full_descriptions: Vec<Option<String>> = entries
        .iter()
        .map(|entry| entry.capped_description.clone())
        .collect();
    let full_blocks = build(&full_descriptions);
    let full = assemble(&prefix, &full_blocks);
    if chars_len(&full) <= budget_chars {
        return (full, Vec::new());
    }

    // 第二轮：bundled 完整，剩余预算均分给非 bundled 描述。
    let non_bundled = entries.iter().filter(|entry| !entry.bundled).count();
    if non_bundled == 0 {
        // 全是 bundled：需求明确“bundled 不截断”，允许超出预算。
        return (full, Vec::new());
    }
    let bundled_blocks: Vec<Vec<String>> = entries
        .iter()
        .map(|entry| {
            render_skill_block(
                entry.name,
                if entry.bundled {
                    entry.capped_description.as_deref()
                } else {
                    None
                },
                entry.location,
                &entry.missing,
            )
        })
        .collect();
    let base = assemble(&prefix, &bundled_blocks);
    let base_len = chars_len(&base);
    let available = budget_chars.saturating_sub(base_len);
    let mut per_description = available / non_bundled;
    per_description = per_description.min(MAX_SKILL_DESCRIPTION_CHARS);

    if per_description >= MIN_SKILL_DESCRIPTION_CHARS {
        // 描述行有固定开销；先按均分裁剪，超了再收敛（最多几轮，结果确定）。
        for _ in 0..8 {
            let descriptions: Vec<Option<String>> = entries
                .iter()
                .map(|entry| {
                    if entry.bundled {
                        entry.capped_description.clone()
                    } else {
                        entry
                            .capped_description
                            .as_deref()
                            .map(|description| truncate_description(description, per_description))
                    }
                })
                .collect();
            let blocks = build(&descriptions);
            let rendered = assemble(&prefix, &blocks);
            let length = chars_len(&rendered);
            if length <= budget_chars {
                return (rendered, Vec::new());
            }
            let overshoot = length - budget_chars;
            let step = overshoot.div_ceil(non_bundled).max(1);
            if per_description <= MIN_SKILL_DESCRIPTION_CHARS + step {
                break;
            }
            per_description -= step;
        }
    }

    // Tail removal must count the escaped text and one joining newline for
    // each line. Traverse once, even when nearly the entire catalog is hidden.
    let mut length = base_len;
    let mut omitted = Vec::new();
    let mut kept = bundled_blocks;
    for (index, entry) in entries.iter().enumerate().rev() {
        if length <= budget_chars {
            break;
        }
        if !entry.bundled {
            for line in kept[index].drain(..) {
                length -= chars_len(&line) + 1;
            }
            omitted.push(index);
        }
    }
    omitted.reverse();
    (assemble(&prefix, &kept), omitted)
}
