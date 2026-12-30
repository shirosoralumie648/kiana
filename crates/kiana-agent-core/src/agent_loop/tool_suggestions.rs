//! 从本轮可见的工具中匹配名称或动作名，最多给出三个纠错建议。建议不会替换或执行原调用。

use crate::types::AgentTool;

pub(super) fn unknown_tool_message(requested: &str, tools: &[AgentTool]) -> String {
    let message = format!("Tool '{requested}' not found.");
    if tools.is_empty() {
        return format!("{message} No tools are available in this turn.");
    }

    let available = format!(
        " Available tools: {}",
        tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let normalized = requested.to_lowercase();
    let mut matches: Vec<_> = tools
        .iter()
        .filter_map(|tool| {
            let score = name_match_score(&normalized, &tool.name.to_lowercase())?;
            Some((score, tool.name.as_str()))
        })
        .collect();
    matches.sort_unstable();
    matches.dedup();
    if matches.is_empty() {
        return format!("{message}{available}");
    }

    let suggestions: Vec<_> = matches.into_iter().take(3).map(|(_, name)| name).collect();
    format!(
        "{message} Did you mean: {}?{available}",
        suggestions.join(", ")
    )
}

// The boolean breaks equal-distance ties in favor of a full name match.
fn name_match_score(requested: &str, candidate: &str) -> Option<(usize, bool)> {
    let requested_action = action_name(requested);
    let candidate_action = action_name(candidate);
    let suffix_match = requested_action.chars().count() >= 3
        && candidate
            .strip_suffix(requested_action)
            .is_some_and(|prefix| prefix.ends_with('_'));
    let both_have_actions = requested != requested_action && candidate != candidate_action;
    // A shared namespace alone does not make two different actions similar.
    let full_score = if both_have_actions && requested != candidate {
        None
    } else {
        similar_name_distance(requested, candidate).map(|distance| (distance, false))
    };
    let action_score = if requested == requested_action && candidate == candidate_action {
        None
    } else {
        similar_name_distance(requested_action, candidate_action).map(|distance| (distance, true))
    };
    [full_score, action_score, suffix_match.then_some((0, true))]
        .into_iter()
        .flatten()
        .min()
}

fn action_name(name: &str) -> &str {
    name.split_once("__")
        .and_then(|(_, namespace_and_action)| namespace_and_action.rsplit_once("__"))
        .map_or(name, |(_, action)| action)
}

fn similar_name_distance(left: &str, right: &str) -> Option<usize> {
    if left.is_empty() || right.is_empty() {
        return None;
    }
    if left == right {
        return Some(0);
    }

    let left_len = left.chars().count();
    let right_len = right.chars().count();
    let shortest = left_len.min(right_len);
    let length_difference = left_len.abs_diff(right_len);
    if shortest >= 2 && (left.starts_with(right) || right.starts_with(left)) {
        return Some(length_difference);
    }
    if shortest < 3 {
        return None;
    }

    let limit = if shortest < 6 { 1 } else { 2 };
    if length_difference > limit {
        return None;
    }
    let left: Vec<_> = left.chars().collect();
    let right: Vec<_> = right.chars().collect();
    let distance = edit_distance(&left, &right);
    (distance <= limit).then_some(distance)
}

// Insertions, removals, replacements, and adjacent transpositions each count as one edit.
fn edit_distance(left: &[char], right: &[char]) -> usize {
    let mut previous_two = vec![0; right.len() + 1];
    let mut previous: Vec<_> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];
    for (i, &left_char) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, &right_char) in right.iter().enumerate() {
            let replacement = previous[j] + usize::from(left_char != right_char);
            current[j + 1] = replacement.min(previous[j + 1] + 1).min(current[j] + 1);
            if i > 0 && j > 0 && left_char == right[j - 1] && right_char == left[i - 1] {
                current[j + 1] = current[j + 1].min(previous_two[j - 1] + 1);
            }
        }
        std::mem::swap(&mut previous_two, &mut previous);
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}
