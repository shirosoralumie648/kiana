//! Local helpers for unattended Work runs. Re-queue a rejected brief with a
//! concrete reason, and pin a declared permission boundary into the brief
//! before dispatch. Neither helper grants access, runs a worker or rewrites
//! a receipt.

use super::*;

const MAX_OBJECTIVE: usize = 4096;
const MAX_NOTE: usize = 1024;

fn clean_note(note: &str) -> String {
    note.chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn truncate_bytes(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

const NOTE_MARKERS: [&str; 2] = ["\n退回原因：", "\n权限边界（派工前声明）："];

/// Split an objective into the original brief and the notes already appended.
fn split_notes(objective: &str) -> (&str, &str) {
    let start = NOTE_MARKERS
        .iter()
        .filter_map(|marker| objective.find(marker))
        .min()
        .unwrap_or(objective.len());
    (&objective[..start], &objective[start..])
}

fn keep_tail(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Append a bounded note to the objective while keeping the brief legal.
/// When the objective is already full, only the original brief is shortened:
/// the notes appended earlier stay in the tail.
fn with_note(objective: &str, note: &str) -> String {
    let cleaned = clean_note(note);
    let note = truncate_bytes(&cleaned, MAX_NOTE).trim_end();
    if note.is_empty() {
        return objective.trim_end().to_owned();
    }
    let objective = objective.trim_end();
    if objective.len() + 1 + note.len() <= MAX_OBJECTIVE {
        return format!("{objective}\n{note}");
    }
    let (brief, notes) = split_notes(objective);
    let combined = if notes.is_empty() {
        note.to_owned()
    } else {
        format!("{}\n{note}", notes.trim_start_matches('\n'))
    };
    let combined = keep_tail(&combined, MAX_OBJECTIVE);
    let room = MAX_OBJECTIVE.saturating_sub(combined.len() + 1);
    let brief = truncate_bytes(brief.trim_end(), room).trim_end();
    if brief.is_empty() {
        combined.to_owned()
    } else {
        format!("{brief}\n{combined}")
    }
}

/// Return a rejected handoff to the queue with the concrete reason attached
/// to its brief. Only a finished, non-accepted handoff can be reworked.
pub fn rework(root: &Path, id: &str, reason: &str) -> Result<()> {
    let note = format!("退回原因：{reason}");
    update(root, |state| {
        let ticket = state
            .tickets
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or("Unknown handoff.")?;
        if ticket.outdated {
            return Err("The handoff is outdated and cannot be reworked.".into());
        }
        if !matches!(ticket.state, State::NeedsReview | State::Failed) {
            return Err("Only a rejected handoff can be returned for rework.".into());
        }
        let objective = with_note(&ticket.objective, &note);
        validate_brief(&objective, &ticket.acceptance_criteria)?;
        ticket.archive_receipt(None);
        ticket.objective = objective;
        ticket.state = State::Queued;
        ticket.reserved_run_id = None;
        ticket.receipt = None;
        ticket.site_check = None;
        ticket.updated_at_ms = timestamp();
        Ok(())
    })
}

/// Pin the declared permission boundary into a queued brief before dispatch.
/// Repeating the same boundary is a no-op so a resumed run stays stable.
pub fn apply_boundary(root: &Path, id: &str, boundary: &str) -> Result<()> {
    let note = truncate_bytes(&clean_note(boundary), MAX_NOTE)
        .trim_end()
        .to_owned();
    if note.is_empty() {
        return Ok(());
    }
    update(root, |state| {
        let ticket = state
            .tickets
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or("Unknown handoff.")?;
        if ticket.outdated {
            return Err("The handoff is outdated and cannot receive a boundary.".into());
        }
        if ticket.state != State::Queued {
            return Err("A permission boundary can only be written before dispatch.".into());
        }
        if ticket.objective.contains(&note) {
            return Ok(());
        }
        let objective = with_note(&ticket.objective, &note);
        validate_brief(&objective, &ticket.acceptance_criteria)?;
        ticket.archive_receipt(None);
        ticket.receipt = None;
        ticket.site_check = None;
        ticket.objective = objective;
        ticket.updated_at_ms = timestamp();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_note_keeps_earlier_notes_when_the_objective_is_full() {
        let objective = format!("{}\n退回原因：第一次退回", "目".repeat(1360));
        let next = with_note(&objective, "退回原因：第二次退回");
        assert!(next.len() <= MAX_OBJECTIVE, "{}", next.len());
        assert!(next.contains("第一次退回"));
        assert!(next.contains("第二次退回"));
        assert!(next.contains("目"));
    }

    #[test]
    fn with_note_appends_to_a_short_objective() {
        assert_eq!(
            with_note("写 one.txt", "退回原因：缺验收"),
            "写 one.txt\n退回原因：缺验收"
        );
    }
}
