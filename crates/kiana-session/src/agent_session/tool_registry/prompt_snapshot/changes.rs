//! Bounded line differences and delivery chunks for instruction updates.

fn line_range(start: usize, end: usize) -> String {
    if start == end {
        format!("line {start}")
    } else {
        format!("lines {start}-{end}")
    }
}

// LCS is bounded to avoid quadratic memory on very large files. The fallback
// reports one replacement; it still keeps every character in the pending queue.
pub(super) fn changed_lines(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    if a.len().saturating_mul(b.len()) > 1_000_000 {
        return format!("replace {} with:\n{}", line_range(1, a.len().max(1)), new);
    }
    let width = b.len() + 1;
    let mut lcs = vec![0usize; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i * width + j] = if a[i] == b[j] {
                1 + lcs[(i + 1) * width + j + 1]
            } else {
                lcs[(i + 1) * width + j].max(lcs[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut changes = Vec::new();
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (old_start, new_start) = (i, j);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                break;
            }
            if j < b.len() && (i == a.len() || lcs[i * width + j + 1] > lcs[(i + 1) * width + j]) {
                j += 1;
            } else {
                i += 1;
            }
        }
        if i > old_start {
            changes.push(format!("removed old {}", line_range(old_start + 1, i)));
        }
        if j > new_start {
            changes.push(format!(
                "new {}:\n{}",
                line_range(new_start + 1, j),
                b[new_start..j].join("\n")
            ));
        }
    }
    if changes.is_empty() && old != new {
        changes.push(format!(
            "file text changed (including line endings); current text:\n{new}"
        ));
    }
    changes.join("\n")
}

pub(super) fn instruction_chunks(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(4000)
        .map(|chunk| chunk.iter().collect())
        .collect()
}

pub(super) fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push_str("\n...(truncated)");
        out
    }
}
