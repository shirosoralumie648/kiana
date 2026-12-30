//! 受保护路径的基线指纹与每轮比较。

use super::evidence::git_output;
use super::*;

/// 这条路径是否落在受保护范围内（`protected_paths` 的 glob，或 test 兜底）。
pub(super) fn is_protected(state: &SessionGoalState, path: &str) -> bool {
    state
        .protected_paths
        .iter()
        .any(|pattern| wildcard_match(pattern, path))
        || (state
            .protected_paths
            .iter()
            .any(|pattern| pattern.contains("test"))
            && is_test_path(path))
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_text = 0usize;
    while ti < text.len() {
        if pi < pattern.len() && pattern[pi] == text[ti] {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star = Some(pi);
            star_text = ti;
            pi += 1;
        } else if let Some(star_index) = star {
            pi = star_index + 1;
            star_text += 1;
            ti = star_text;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

/// 文件内容指纹：FNV-1a 64 位加字节数，不引新依赖。
fn file_fingerprint(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in &bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(format!("{hash:016x}:{}", bytes.len()))
}

/// 受保护路径当前的文件指纹（git 列出的已跟踪与未跟踪文件）。
/// 不是 git 仓库时改用文件系统遍历（`protected_hashes` 仍能建立基线）。
pub fn protected_hashes(state: &SessionGoalState, cwd: &Path) -> Vec<GoalFileHash> {
    let mut names: Vec<String> = Vec::new();
    let mut from_git = false;
    for args in [
        &["ls-files"][..],
        &["ls-files", "--others", "--exclude-standard"][..],
    ] {
        let Some(text) = git_output(cwd, args) else {
            continue;
        };
        from_git = true;
        for line in text.lines() {
            let path = line.trim();
            if !path.is_empty()
                && is_protected(state, path)
                && !names.iter().any(|name| name == path)
            {
                names.push(path.to_string());
            }
        }
    }
    if !from_git {
        collect_protected_files(state, cwd, "", 0, &mut names);
    }
    names
        .into_iter()
        .filter_map(|path| {
            let fingerprint = file_fingerprint(&cwd.join(&path))?;
            Some(GoalFileHash { path, fingerprint })
        })
        .collect()
}

/// 非 git 目录下遍历文件系统找受保护文件（跳过 .git、target、node_modules）。
fn collect_protected_files(
    state: &SessionGoalState,
    root: &Path,
    relative: &str,
    depth: usize,
    names: &mut Vec<String>,
) {
    if depth > 8 {
        return;
    }
    let directory = if relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(name.as_str(), ".git" | "target" | "node_modules") {
            continue;
        }
        let path = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            collect_protected_files(state, root, &path, depth + 1, names);
        } else if metadata.is_file() && is_protected(state, &path) && !names.contains(&path) {
            names.push(path);
        }
    }
}

/// 非 git 目录下按基线指纹比对受保护路径：改了、没了、新出现都算违规。
fn protected_violations_without_git(state: &SessionGoalState, cwd: &Path) -> Vec<String> {
    let Some(base) = state.protected_baseline.as_ref() else {
        return Vec::new();
    };
    let mut violations: Vec<String> = Vec::new();
    for old in &base.hashes {
        if file_fingerprint(&cwd.join(&old.path)).as_deref() != Some(old.fingerprint.as_str())
            && !violations.contains(&old.path)
        {
            violations.push(old.path.clone());
        }
    }
    for now in protected_hashes(state, cwd) {
        if !base.hashes.iter().any(|hash| hash.path == now.path) && !violations.contains(&now.path)
        {
            violations.push(now.path);
        }
    }
    violations
}

/// 相对启动基线，这一轮受保护路径的违规：看工作区改动、相对基线的提交、文件指纹。
/// 覆盖 commit、基线脏文件、新出现的受保护文件。
pub fn current_protected_violations(state: &SessionGoalState, cwd: &Path) -> Vec<String> {
    let Some(snapshot) = goal_git_snapshot(cwd) else {
        return protected_violations_without_git(state, cwd);
    };
    let baseline = state.protected_baseline.as_ref();
    let mut violations: Vec<String> = Vec::new();
    for path in &snapshot.changed {
        if !is_protected(state, path) {
            continue;
        }
        let same_as_baseline = baseline.is_some_and(|base| {
            base.hashes.iter().any(|hash| {
                hash.path == *path
                    && file_fingerprint(&cwd.join(path)).as_deref()
                        == Some(hash.fingerprint.as_str())
            })
        });
        if !same_as_baseline && !violations.contains(path) {
            violations.push(path.clone());
        }
    }
    if let Some(base) = baseline {
        if let (Some(base_head), Some(head)) = (&base.head, &snapshot.head)
            && base_head != head
            && let Some(text) = git_output(
                cwd,
                &["diff", "--name-only", &format!("{base_head}..{head}")],
            )
        {
            for line in text.lines() {
                let path = line.trim();
                if !path.is_empty()
                    && is_protected(state, path)
                    && !violations.contains(&path.to_string())
                {
                    violations.push(path.to_string());
                }
            }
        }
        for old in &base.hashes {
            if file_fingerprint(&cwd.join(&old.path)).as_deref() != Some(old.fingerprint.as_str())
                && !violations.contains(&old.path)
            {
                violations.push(old.path.clone());
            }
        }
        for now in protected_hashes(state, cwd) {
            if !base.hashes.iter().any(|hash| hash.path == now.path)
                && !violations.contains(&now.path)
            {
                violations.push(now.path);
            }
        }
    }
    violations
}

/// 给辅助模型的 git 状态摘要（状态、差异）；没有 git 时写明“没有自动检查”。
pub(super) fn goal_git_summary(state: &SessionGoalState, cwd: &Path) -> String {
    let Some(snapshot) = goal_git_snapshot(cwd) else {
        return "没有自动检查：当前目录不是 git 仓库或 git 不可用，没有 git 状态可查。".to_string();
    };
    let mut out = String::new();
    out.push_str(&format!(
        "HEAD：{}\n工作区改动：{}\n",
        snapshot.head.as_deref().unwrap_or("（未知）"),
        if snapshot.changed.is_empty() {
            "（无）".to_string()
        } else {
            snapshot.changed.join("、")
        }
    ));
    if let Some(base) = &state.protected_baseline
        && let (Some(base_head), Some(head)) = (&base.head, &snapshot.head)
        && base_head != head
        && let Some(text) = git_output(cwd, &["diff", "--stat", &format!("{base_head}..{head}")])
    {
        out.push_str(&format!("相对启动时的提交差异：\n{text}\n"));
    }
    if let Some(text) = git_output(cwd, &["diff", "--stat"])
        && !text.trim().is_empty()
    {
        out.push_str(&format!("工作区差异：\n{text}\n"));
    }
    out
}
