use super::*;

/// 把用户写的目标拆成逐条要求、约束和受保护路径。
pub fn parse_objective(objective: &str) -> (Vec<GoalRequirement>, Vec<String>, Vec<String>) {
    let mut requirements: Vec<GoalRequirement> = Vec::new();
    let mut constraints: Vec<String> = Vec::new();
    let mut protected_paths: Vec<String> = Vec::new();
    for clause in split_clauses(objective) {
        let text = clause.trim();
        if text.is_empty() {
            continue;
        }
        if is_constraint(text) {
            constraints.push(text.to_string());
            for path in protected_paths_for(text) {
                if !protected_paths.contains(&path) {
                    protected_paths.push(path);
                }
            }
        } else {
            requirements.push(GoalRequirement {
                id: format!("r{}", requirements.len() + 1),
                text: text.to_string(),
                check: extract_check(text),
            });
        }
    }
    if requirements.is_empty() {
        requirements.push(GoalRequirement {
            id: "r1".to_string(),
            text: objective.trim().to_string(),
            check: extract_check(objective),
        });
    }
    (requirements, constraints, protected_paths)
}

fn split_clauses(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut in_backtick = false;
    for ch in text.chars() {
        match ch {
            '[' | '【' => {
                depth += 1;
                current.push(ch);
            }
            ']' | '】' => {
                depth = (depth - 1).max(0);
                current.push(ch);
            }
            '`' => {
                in_backtick = !in_backtick;
                current.push(ch);
            }
            '；' | ';' | '。' | '\n' if depth == 0 && !in_backtick => {
                out.push(std::mem::take(&mut current));
            }
            '，' | ',' if depth == 0 && !in_backtick => {
                out.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

const CONSTRAINT_WORDS: [&str; 13] = [
    "不许", "不得", "不能", "不要", "禁止", "不准", "别改", "不改", "别动", "must not", "never",
    "do not", "don't",
];

fn is_constraint(text: &str) -> bool {
    let lower = text.to_lowercase();
    CONSTRAINT_WORDS.iter().any(|word| lower.contains(word))
}

const TEST_PATH_PATTERNS: [&str; 15] = [
    "tests/**",
    "**/tests/**",
    "test/**",
    "**/test/**",
    "**/test_*.py",
    "**/*_test.py",
    "**/*_test.go",
    "**/*_test.rs",
    "**/*_tests.rs",
    "**/*.test.ts",
    "**/*.test.tsx",
    "**/*.test.js",
    "**/*.spec.ts",
    "**/__tests__/**",
    "**/testdata/**",
];

fn protected_paths_for(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    if lower.contains("测试") || lower.contains("test") {
        return TEST_PATH_PATTERNS.iter().map(|p| p.to_string()).collect();
    }
    Vec::new()
}

/// 把模型拆条的结果和本地 `parse_objective` 抽出的显式检查命令合并：
/// 用户写明的命令优先，模型没给检查的要求补上用户写的检查。
pub fn merge_draft_requirements(
    local: &[GoalRequirement],
    mut drafted: Vec<GoalRequirement>,
) -> Vec<GoalRequirement> {
    for requirement in local {
        let Some(check) = &requirement.check else {
            continue;
        };
        if drafted.iter().any(|item| {
            item.check
                .as_ref()
                .is_some_and(|c| c.command == check.command)
        }) {
            continue;
        }
        let needle = requirement
            .text
            .split("[check:")
            .next()
            .unwrap_or("")
            .trim();
        match drafted
            .iter()
            .position(|item| !needle.is_empty() && item.text.contains(needle))
        {
            Some(index) => drafted[index].check = Some(check.clone()),
            None => drafted.push(GoalRequirement {
                id: format!("r{}", drafted.len() + 1),
                text: requirement.text.clone(),
                check: Some(check.clone()),
            }),
        }
    }
    drafted
}

/// 要求文本里如果带 `[check: <命令>]` 或反引号包着的命令，就用它做自动检查。
fn extract_check(text: &str) -> Option<GoalCheck> {
    for (open, close) in [("[check:", ']'), ("[检查:", ']'), ("【check:", '】')] {
        if let Some(start) = text.find(open) {
            let rest = &text[start + open.len()..];
            let end = rest.find(close).unwrap_or(rest.len());
            let command = rest[..end].trim();
            if !command.is_empty() {
                return Some(GoalCheck {
                    command: command.to_string(),
                    expect_output: None,
                });
            }
        }
    }
    let mut parts = text.split('`');
    let _before = parts.next()?;
    let command = parts.next()?.trim();
    if command.is_empty() || !command.contains(' ') {
        return None;
    }
    Some(GoalCheck {
        command: command.to_string(),
        expect_output: None,
    })
}
