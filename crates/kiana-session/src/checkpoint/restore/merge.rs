//! Reverse verified line edits while retaining disjoint current edits.

use std::ops::Range;

const MAX_DIFF_CELLS: usize = 1_000_000;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MergeError {
    Unproven,
    Conflict {
        current_line: usize,
        agent_lines: Vec<Range<usize>>,
    },
}

#[derive(Debug)]
struct Edit<'text> {
    base: Range<usize>,
    start: usize,
    replacement: Vec<&'text str>,
}

/// All three inputs are exact file bytes. Each line includes its terminator, so
/// neither mixed line endings nor an absent final newline are normalized.
pub(super) fn reverse(before: &str, after: &str, current: &str) -> Result<String, MergeError> {
    if current == after {
        return Ok(before.to_owned());
    }
    if before == after {
        return Ok(current.to_owned());
    }
    let base: Vec<_> = after.split_inclusive('\n').collect();
    let agent = edits(&base, before)?;
    let user = edits(&base, current)?;
    for user_edit in &user {
        if agent
            .iter()
            .any(|edit| overlaps(&edit.base, &user_edit.base))
        {
            return Err(MergeError::Conflict {
                current_line: user_edit.start + 1,
                agent_lines: agent.into_iter().map(|edit| edit.base).collect(),
            });
        }
    }
    let mut all: Vec<_> = agent.into_iter().chain(user).collect();
    all.sort_by_key(|edit| (edit.base.start, edit.base.end));
    let mut output = String::new();
    let mut cursor = 0;
    for edit in all {
        for line in &base[cursor..edit.base.start] {
            output.push_str(line);
        }
        for line in edit.replacement {
            output.push_str(line);
        }
        cursor = edit.base.end;
    }
    for line in &base[cursor..] {
        output.push_str(line);
    }
    Ok(output)
}

fn overlaps(left: &Range<usize>, right: &Range<usize>) -> bool {
    if left.is_empty() && right.is_empty() {
        return left.start == right.start;
    }
    left.start < right.end && right.start < left.end
}

/// One line insertion, deletion or substitution has unit cost. Multiple optimal
/// alignments give no reliable location for the change, so refuse the merge.
fn edits<'text>(base: &[&str], text: &'text str) -> Result<Vec<Edit<'text>>, MergeError> {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let width = lines.len() + 1;
    let cells = (base.len() + 1).saturating_mul(width);
    if cells > MAX_DIFF_CELLS {
        return Err(MergeError::Unproven);
    }
    let mut cost = vec![0u32; cells];
    for i in (0..=base.len()).rev() {
        for j in (0..width).rev() {
            let index = i * width + j;
            cost[index] = match (base.get(i), lines.get(j)) {
                (Some(a), Some(b)) => (cost[index + width + 1] + u32::from(a != b))
                    .min(cost[index + width] + 1)
                    .min(cost[index + 1] + 1),
                (None, _) => (lines.len() - j) as u32,
                (_, None) => (base.len() - i) as u32,
            };
        }
    }
    let mut result = Vec::<Edit<'text>>::new();
    let mut current: Option<Edit<'text>> = None;
    let (mut i, mut j) = (0, 0);
    while i < base.len() || j < lines.len() {
        let index = i * width + j;
        let equal = base.get(i) == lines.get(j);
        let pair = i < base.len()
            && j < lines.len()
            && cost[index] == cost[index + width + 1] + u32::from(!equal);
        let remove = i < base.len() && cost[index] == cost[index + width] + 1;
        let insert = j < lines.len() && cost[index] == cost[index + 1] + 1;
        if u8::from(pair) + u8::from(remove) + u8::from(insert) != 1 {
            return Err(MergeError::Unproven);
        }
        if pair && equal {
            result.extend(current.take());
        } else {
            let edit = current.get_or_insert_with(|| Edit {
                base: i..i,
                start: j,
                replacement: Vec::new(),
            });
            if pair || insert {
                edit.replacement.push(lines[j]);
            }
            if pair || remove {
                edit.base.end += 1;
            }
        }
        i += usize::from(pair || remove);
        j += usize::from(pair || insert);
    }
    result.extend(current);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverses_only_agent_changes_and_preserves_line_endings() {
        assert_eq!(
            reverse(
                "start\r\ntotal = 1\r\nx = 2\r\nend\n",
                "start\r\ntotal = 8\r\nx = 2\r\nend\n",
                "start\r\ntotal = 8\r\nx = 5\r\nend\n用户补充",
            ),
            Ok("start\r\ntotal = 1\r\nx = 5\r\nend\n用户补充".into())
        );
    }

    #[test]
    fn reports_current_line_and_all_remaining_agent_changes() {
        assert_eq!(
            reverse(
                "a\nold\nc\nprev\n",
                "a\nnew\nc\nnext\n",
                "a\nuser\nc\nnext\n"
            ),
            Err(MergeError::Conflict {
                current_line: 2,
                agent_lines: vec![1..2, 3..4],
            })
        );
    }

    #[test]
    fn refuses_ambiguous_repeated_line_alignment() {
        assert_eq!(
            reverse(
                "same\nend\n",
                "same\nsame\nend\n",
                "same\nsame\nend\nmore\n"
            ),
            Err(MergeError::Unproven)
        );
    }
}
