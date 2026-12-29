//! Conservative interpretation of explicit plan directives in user messages.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intent {
    Continue,
    Cancel,
    Pause,
    FollowUp,
    Unknown,
}

/// Only complete clauses are recognized. Other prose is left to the model.
pub(super) fn classify(text: &str) -> Intent {
    let text = text.trim();
    let lower = text.to_lowercase();
    if is_protected_context(text, &lower) {
        return Intent::Unknown;
    }
    let question = text.ends_with(['?', '？']);
    let bare = text.trim_end_matches(['?', '？', '。', '.', '!', '！']);
    let bare_lower = bare.to_lowercase();
    if !question
        && matches!(
            bare_lower.as_str(),
            "不要取消原计划" | "别取消原计划" | "do not cancel the original plan"
        )
    {
        return Intent::FollowUp;
    }
    classify_clause(text, bare, &bare_lower, question)
}

fn is_protected_context(text: &str, lower: &str) -> bool {
    text.contains(['`', '"', '\'', '“', '”', '‘', '’', '「', '」'])
        || ["如果", "假如", "假设", "倘若", "是否", "要是"]
            .iter()
            .any(|word| text.contains(word))
        || lower
            .split_whitespace()
            .any(|word| matches!(word, "if" | "whether" | "unless"))
}

fn classify_clause(text: &str, bare: &str, bare_lower: &str, question: bool) -> Intent {
    let next_question = question
        && (bare
            .strip_prefix("原计划下一步")
            .or_else(|| bare.strip_prefix("下一步"))
            .is_some_and(|tail| matches!(tail, "怎样" | "怎么做" | "是什么" | "做什么" | "如何"))
            || matches!(
                bare_lower,
                "what is the next step" | "what is the next step in the original plan"
            ));
    let ordered_limit = !question
        && [
            "请先只处理第",
            "先只处理第",
            "只处理第",
            "请先处理第",
            "先处理第",
        ]
        .iter()
        .any(|prefix| bare.starts_with(prefix))
        && ["步", "项", "文件"].iter().any(|word| bare.contains(word));
    let explain_step = !question
        && ["请详细解释第", "详细解释第", "请解释第", "解释第"]
            .iter()
            .any(|prefix| bare.starts_with(prefix))
        && ["步", "项"].iter().any(|word| bare.contains(word));
    let plan_condition = !question
        && [
            "补充条件",
            "原计划补充条件",
            "给原计划补充条件",
            "for the original plan, add the condition",
        ]
        .iter()
        .any(|prefix| bare_lower.starts_with(prefix));
    if (next_question || ordered_limit || explain_step || plan_condition)
        && ![
            "取消",
            "暂停",
            "搁置",
            "不再继续",
            "不要继续",
            "别继续",
            "cancel",
            "pause",
            "stop continuing",
        ]
        .iter()
        .any(|word| bare_lower.contains(word))
    {
        return Intent::FollowUp;
    }
    if question {
        return Intent::Unknown;
    }
    let mut result = None;
    for (index, clause) in text
        .split(['，', ',', '。', '.', '；', ';', '！', '!', '\n'])
        .enumerate()
    {
        let clause = clause.trim().to_lowercase();
        let clause = clause.trim();
        if negated_directive(clause) {
            return Intent::Unknown;
        }
        let action = directive(clause);
        if let Some(action) = action {
            if index != 0 {
                return Intent::Unknown;
            }
            if result.is_some_and(|previous| previous != action) {
                return Intent::Unknown;
            }
            result = Some(action);
        }
    }
    result.unwrap_or(Intent::Unknown)
}

fn negated_directive(clause: &str) -> bool {
    let chinese = ["不要", "不再", "不用", "不必", "无需", "先别", "别", "不"];
    let english = ["do not ", "never ", "not "];
    if chinese
        .iter()
        .chain(&english)
        .filter_map(|prefix| clause.strip_prefix(*prefix))
        .any(|rest| directive(rest).is_some())
    {
        return true;
    }
    if chinese
        .iter()
        .filter_map(|marker| clause.split_once(*marker))
        .any(|(object, action)| {
            !object.is_empty() && directive(&format!("{object}{action}")).is_some()
        })
    {
        return true;
    }
    [" should not ", " must not ", " should never "]
        .iter()
        .filter_map(|marker| clause.split_once(*marker))
        .any(|(object, action)| directive(&format!("{action} {object}")).is_some())
}

/// A complete imperative combines a plan reference and an action. No task text is matched.
fn directive(clause: &str) -> Option<Intent> {
    const ZH_OBJECTS: &[&str] = &[
        "原计划",
        "当前计划",
        "这个计划",
        "之前的计划",
        "原来的计划",
        "之前的安排",
        "那个方案",
    ];
    const EN_OBJECTS: &[&str] = &[
        "the plan",
        "the original plan",
        "the current plan",
        "the previous plan",
        "that plan",
        "the previous arrangement",
    ];
    let mut zh = clause;
    for prefix in ["请", "先", "暂时"] {
        zh = zh.strip_prefix(prefix).unwrap_or(zh);
    }
    for (verb, intent) in [
        ("取消", Intent::Cancel),
        ("搁置", Intent::Pause),
        ("暂停", Intent::Pause),
        ("放下", Intent::Pause),
        ("继续", Intent::Continue),
        ("恢复", Intent::Continue),
    ] {
        if zh
            .strip_prefix(verb)
            .is_some_and(|object| ZH_OBJECTS.contains(&object))
            || zh
                .strip_suffix(verb)
                .is_some_and(|object| ZH_OBJECTS.contains(&object))
        {
            return Some(intent);
        }
    }
    let mut en = clause;
    for prefix in ["please ", "first ", "temporarily "] {
        en = en.strip_prefix(prefix).unwrap_or(en);
    }
    for (verb, intent) in [
        ("cancel ", Intent::Cancel),
        ("pause ", Intent::Pause),
        ("suspend ", Intent::Pause),
        ("continue ", Intent::Continue),
        ("resume ", Intent::Continue),
        ("start ", Intent::Continue),
    ] {
        if en
            .strip_prefix(verb)
            .is_some_and(|object| EN_OBJECTS.contains(&object))
        {
            return Some(intent);
        }
    }
    en.strip_prefix("put ")?
        .strip_suffix(" on hold")
        .filter(|object| EN_OBJECTS.contains(object))
        .map(|_| Intent::Pause)
}

#[cfg(test)]
mod tests {
    use super::{Intent, classify};

    #[test]
    fn directives_must_be_unambiguous_clauses() {
        for text in [
            "原计划取消，先查询日程",
            "Cancel the current plan; check the room",
        ] {
            assert_eq!(classify(text), Intent::Cancel, "{text}");
        }
        for text in [
            "暂时搁置原计划",
            "Pause the original plan",
            "先放下之前的安排，晚点再做",
            "Put the previous arrangement on hold, do it later",
        ] {
            assert_eq!(classify(text), Intent::Pause, "{text}");
        }
        for text in [
            "继续原计划",
            "Resume the original plan",
            "继续那个方案",
            "Continue that plan",
        ] {
            assert_eq!(classify(text), Intent::Continue, "{text}");
        }
        assert_eq!(classify("原计划下一步是什么？"), Intent::FollowUp);
        assert_eq!(classify("不要取消原计划"), Intent::FollowUp);
        for text in [
            "是否取消原计划？",
            "如果明天有空，取消原计划",
            "打印‘取消原计划’",
            "`取消原计划`",
            "Cancel the original plan?",
            "If needed, cancel the original plan",
            "取消原计划，继续原计划",
            "继续那个方案，不要继续那个方案",
            "Continue that plan, do not continue that plan",
            "继续那个方案，那个方案不要继续",
            "继续原计划，原计划不再继续",
            "Continue that plan, that plan should not continue",
            "能不能把原计划第一步换成只读？",
            "Could we make the first step read-only?",
        ] {
            assert_eq!(classify(text), Intent::Unknown, "{text}");
        }
    }
}
