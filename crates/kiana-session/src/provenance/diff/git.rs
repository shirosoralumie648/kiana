//! Parse Git patch headers, including escaped paths, without interpreting patch content.

use super::*;

/// Parses a Git unified diff (`git diff`, `git diff --binary`, or `git diff --no-index`)
/// into per-file change kinds and line-level [`ProvenanceHunk`]s.
pub fn parse_git_diff_hunks(patch: &[u8]) -> Vec<DiffFileHunks> {
    let text = String::from_utf8_lossy(patch);
    let mut files: Vec<DiffFileHunks> = Vec::new();
    let mut current: Option<DiffFileHunks> = None;

    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(entry) = current.take() {
                files.push(entry);
            }
            let (old_path, new_path) = parse_diff_git_paths(rest);
            let path = new_path
                .clone()
                .or_else(|| old_path.clone())
                .unwrap_or_default();
            let renamed = old_path.is_some()
                && new_path.is_some()
                && old_path.as_deref() != new_path.as_deref();
            current = Some(DiffFileHunks {
                path,
                old_path: renamed.then_some(old_path).flatten(),
                kind: if renamed {
                    FileChangeKind::Rename
                } else {
                    FileChangeKind::Modify
                },
                hunks: Vec::new(),
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        if line.starts_with("new file mode ") {
            entry.kind = FileChangeKind::Create;
            entry.old_path = None;
        } else if line.starts_with("deleted file mode ") {
            entry.kind = FileChangeKind::Delete;
            entry.old_path = None;
        } else if let Some(from) = line.strip_prefix("rename from ") {
            entry.old_path = Some(clean_diff_path(from));
            entry.kind = FileChangeKind::Rename;
        } else if let Some(to) = line.strip_prefix("rename to ") {
            entry.path = clean_diff_path(to);
            entry.kind = FileChangeKind::Rename;
        } else if line == "--- /dev/null" {
            entry.kind = FileChangeKind::Create;
            entry.old_path = None;
        } else if line == "+++ /dev/null" {
            entry.kind = FileChangeKind::Delete;
            entry.old_path = None;
        } else if let Some(new_side) = line.strip_prefix("+++ ") {
            if new_side != "/dev/null" {
                let cleaned = clean_diff_path(new_side);
                if !cleaned.is_empty() && entry.path.is_empty() {
                    entry.path = cleaned;
                }
            }
        } else if let Some(hunk) = parse_hunk_header(line) {
            entry.hunks.push(hunk);
        }
    }

    if let Some(entry) = current.take() {
        files.push(entry);
    }

    files.retain(|entry| !entry.path.is_empty());
    files
}

fn parse_diff_git_paths(rest: &str) -> (Option<String>, Option<String>) {
    let bytes = rest.as_bytes();
    if bytes.starts_with(b"\"")
        && let Some((consumed, first)) = unquote_git_path(bytes)
        && let Some(tail) = bytes.get(consumed..).and_then(|s| s.strip_prefix(b" "))
    {
        let left = strip_git_prefix(&String::from_utf8_lossy(&first));
        let left = (left != "dev/null" && left != "/dev/null").then_some(left);
        let right = if tail.starts_with(b"\"") {
            unquote_git_path(tail)
                .map(|(_, bytes)| strip_git_prefix(&String::from_utf8_lossy(&bytes)))
        } else {
            Some(strip_git_prefix(&String::from_utf8_lossy(tail)))
        };
        return (left, right);
    }
    if let Some((left_raw, right_quoted)) = rest.split_once(" \"") {
        let left = strip_git_prefix(left_raw);
        let left = (left != "dev/null" && left != "/dev/null").then_some(left);
        let quoted = format!("\"{right_quoted}");
        let right = unquote_git_path(quoted.as_bytes())
            .map(|(_, bytes)| strip_git_prefix(&String::from_utf8_lossy(&bytes)));
        return (left, right);
    }
    // Handle `diff --git a/dev/null b/<path>` or `diff --git a/<p> b/<p>`.
    let mut index = 0;
    let mut fallback: Option<(String, String)> = None;
    while let Some(offset) = rest[index..].find(" b/") {
        let split = index + offset;
        let left_raw = &rest[..split];
        let right_raw = &rest[split + 1..];
        let left = strip_git_prefix(left_raw);
        let right = strip_git_prefix(right_raw);
        if left == right {
            return (Some(left), Some(right));
        }
        if fallback.is_none() {
            fallback = Some((left, right));
        }
        index = split + 1;
    }
    match fallback {
        Some((left, right)) => {
            let left = (left != "dev/null" && left != "/dev/null").then_some(left);
            (left, Some(right))
        }
        None => (None, None),
    }
}

fn clean_diff_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = if trimmed.starts_with('"') {
        unquote_git_path(trimmed.as_bytes())
            .map(|(_, bytes)| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_else(|| trimmed.to_owned())
    } else {
        trimmed.to_owned()
    };
    strip_git_prefix(&unquoted)
}

fn strip_git_prefix(raw: &str) -> String {
    let stripped = raw
        .strip_prefix("a/")
        .or_else(|| raw.strip_prefix("b/"))
        .unwrap_or(raw);
    stripped.trim_start_matches("./").replace('\\', "/")
}

fn unquote_git_path(input: &[u8]) -> Option<(usize, Vec<u8>)> {
    if input.first() != Some(&b'"') {
        return None;
    }
    let mut output = Vec::new();
    let mut index = 1;
    while index < input.len() {
        match input[index] {
            b'"' => return Some((index + 1, output)),
            b'\\' => {
                index += 1;
                let escaped = *input.get(index)?;
                match escaped {
                    b'n' => output.push(b'\n'),
                    b't' => output.push(b'\t'),
                    b'r' => output.push(b'\r'),
                    b'"' => output.push(b'"'),
                    b'\\' => output.push(b'\\'),
                    b'0'..=b'7' => {
                        let mut value = 0u32;
                        let mut digits = 0;
                        while digits < 3 {
                            let Some(byte) = input.get(index) else { break };
                            if !(b'0'..=b'7').contains(byte) {
                                break;
                            }
                            value = value * 8 + u32::from(byte - b'0');
                            index += 1;
                            digits += 1;
                        }
                        output.push(u8::try_from(value).ok()?);
                        continue;
                    }
                    other => output.push(other),
                }
                index += 1;
            }
            byte => {
                output.push(byte);
                index += 1;
            }
        }
    }
    None
}
