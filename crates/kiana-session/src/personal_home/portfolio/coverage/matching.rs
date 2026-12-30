//! Fail closed on ambiguous natural language. The only source of a verified
//! result is a matching, independently checked leaf on the current ticket.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

fn pattern(expr: &str) -> Regex {
    Regex::new(expr).expect("constant requirement grammar")
}
static FILE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:生成|创建|写入|新建|请生成|检查|确保|create |generate |write |ensure )?\s*([a-zA-Z0-9_./-]+\.[a-zA-Z0-9_-]+)\s*(?:文件|文件存在|存在|必须存在|应存在|exists?|must exist)?$",
    )
});
static JSON: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^([a-zA-Z0-9_./-]+\.json)\s*(?:必须是|应为|是|为|must be |is )?(?:合法|有效|valid )\s*json$",
    )
});
static FIELD: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i)^(?:([a-zA-Z0-9_./-]+\.json)\s*(?:中|的|中的)?\s*)?(?:字段\s*)?"?([a-zA-Z_][a-zA-Z0-9_-]*)"?\s*(?:必须为|必须是|应为|为|等于|must be|is|=|:|：)\s*(true|false|null|-?[0-9]+|"[^"\\]*")$"#,
    )
});
static COLUMNS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^([a-zA-Z0-9_./-]+\.csv)\s*(?:必须)?包含\s*([a-zA-Z0-9_]+)\s*和\s*([a-zA-Z0-9_]+)\s*(?:两)?列$",
    )
});
static TEST: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:修改后|改后|变更后|after changes?[:,]?)?\s*(?:运行|复测|执行|run )?\s*(.+?)\s*(?:并通过|必须通过|应通过|must pass|passes)$",
    )
});
static RUN_PYTEST: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^(?:请)?(?:修完后?|修改后|改后|变更后)?\s*(?:跑一遍|跑一次|运行|执行|跑|run )\s*(pytest(?: -q)?)\s*(?:并通过|并确保通过)?$",
    )
});

// Only match an unqualified suite request to one complete suite invocation.
// A selector, a count, a shell pipeline or another test command is ambiguous.
fn suite_request(text: &str, checks: &[String]) -> Option<usize> {
    let mut tests = checks.iter().enumerate().filter_map(|(index, check)| {
        let (family, target, _) = crate::acceptance::criterion_target(check)?;
        (family == AcceptanceFamily::TestsPassed).then_some((index, target))
    });
    let (index, target) = tests.next()?;
    if tests.next().is_some() || !matches!(target, "pytest" | "pytest -q") {
        return None;
    }
    if matches!(
        text,
        "让测试通过" | "测试通过" | "确保测试通过" | "测试全部通过"
    ) {
        return Some(index);
    }
    let request = RUN_PYTEST.captures(text)?;
    (&request[1] == target || &request[1] == "pytest").then_some(index)
}

static FILE_REF: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"([a-zA-Z0-9_./-]+\.json)(?:$|[^a-zA-Z0-9_.-])"));

pub(super) fn implicit_field(text: &str) -> bool {
    let clean = text.replace('`', "");
    FIELD
        .captures(clean.trim().trim_end_matches('.').trim())
        .is_some_and(|field| field.get(1).is_none())
}

pub(super) fn mentioned_json(text: &str) -> Option<&str> {
    let mut names = FILE_REF.captures_iter(text);
    let first = names.next()?.get(1)?.as_str();
    names.all(|m| &m[1] == first).then_some(first)
}

/// Require the exact target, asserted value and check family. Mere mentions
/// of a file or similar words in a shell command prove nothing.
pub(super) fn find(
    text: &str,
    checks: &[String],
    implicit_file: Option<&str>,
) -> Option<(usize, AcceptanceFamily)> {
    use AcceptanceFamily::*;
    let clean = text.trim().replace('`', "");
    let text = clean.trim_end_matches('.').trim();
    if text.is_empty() {
        return None;
    }
    if let Some(index) = suite_request(text, checks) {
        return Some((index, TestsPassed));
    }
    let known = crate::acceptance::criterion_target(text);
    let mut candidates = checks.iter().enumerate().filter_map(|(i, c)| {
        let (family, target, spec) = crate::acceptance::criterion_target(c)?;
        let score = if known.is_some() && text == c.trim() {
            3
        } else if let Some(req) = FIELD.captures(text) {
            if req.get(1).map(|p| p.as_str()).or(implicit_file) != Some(target)
                || family != FileJsonExact
            {
                return None;
            }
            let expected: serde_json::Value = serde_json::from_str(spec?).ok()?;
            let wanted: serde_json::Value = serde_json::from_str(&req[3]).ok()?;
            if expected.as_object()?.get(&req[2]) != Some(&wanted) {
                return None;
            }
            3
        } else if let Some(req) = JSON.captures(text) {
            if &req[1] != target {
                return None;
            }
            match family {
                FileJsonValid => 3,
                FileJsonExact => 1,
                _ => return None,
            }
        } else if let Some(req) = COLUMNS.captures(text) {
            if &req[1] != target || family != FileCsvColumns {
                return None;
            }
            let columns: Vec<String> = serde_json::from_str(spec?).ok()?;
            if ![&req[2], &req[3]]
                .iter()
                .all(|key| columns.iter().any(|s| s == key))
            {
                return None;
            }
            3
        } else if let Some(req) = FILE.captures(text) {
            if &req[1] != target {
                return None;
            }
            match family {
                FileExists | FileWritten => 3,
                FileJsonValid | FileJsonExact | FileNonEmpty | FileCsvColumns => 1,
                _ => return None,
            }
        } else {
            let req = TEST.captures(text)?;
            if family != TestsPassed || req[1].trim() != target {
                return None;
            }
            3
        };
        Some((score, i, family))
    });
    let best = candidates.next()?;
    let (_, i, family) = candidates.fold(best, |a, b| if a.0 >= b.0 { a } else { b });
    Some((i, family))
}
