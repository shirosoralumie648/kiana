//! Side-by-side layout for the full-screen workspace diff.

use std::fmt::Write as _;

use kiana_tui::sanitizer::sanitize_single_line;
use kiana_tui::text::{strip_terminal_sequences, truncate_to_width, wrap_text_with_ansi};
use kiana_tui::theme::ThemeColor;
use kiana_tui::ui_kit::diff::{ConfigurableDiffOptions, render_diff_with_options};

use crate::cockpit::paint_fg;
use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::super::diff::{SessionDiff, render_session_diff};

const MIN_SPLIT_WIDTH: usize = 110;
const DIVIDER: &str = " │ ";

pub(super) fn render_cockpit_diff(
    diff: &SessionDiff,
    options: &ConfigurableDiffOptions,
    width: usize,
    locale: Locale,
) -> String {
    if diff.files.is_empty() {
        return locale.text(MessageKey::CockpitDiffEmpty);
    }
    if width < MIN_SPLIT_WIDTH {
        return render_session_diff(diff, options);
    }

    let total_added: usize = diff.files.iter().map(|file| file.added).sum();
    let total_removed: usize = diff.files.iter().map(|file| file.removed).sum();
    let mut output = locale.format(
        MessageKey::CockpitDiffSummary,
        &[
            &diff.baseline_label,
            &diff.files.len().to_string(),
            &total_added.to_string(),
            &total_removed.to_string(),
        ],
    );
    output.push('\n');
    let left_width = (width - 3) / 2;
    let right_width = width - 3 - left_width;
    let widths = (left_width, right_width);
    for file in &diff.files {
        let path = sanitize_single_line(&file.display_path());
        let heading = format!(
            "{path} · {} (+{} −{})",
            file.status.label(),
            file.added,
            file.removed
        );
        let _ = writeln!(output, "\n{}", paint_fg(ThemeColor::Accent, &heading));
        if file.binary {
            let _ = writeln!(output, "{}", locale.text(MessageKey::CockpitDiffBinary));
        } else if !file.patch.is_empty() {
            append_split_row(
                &mut output,
                &locale.text(MessageKey::CockpitDiffBefore),
                &locale.text(MessageKey::CockpitDiffAfter),
                widths,
            );
            let rendered = render_diff_with_options(
                file.patch.trim_end_matches('\n'),
                &ConfigurableDiffOptions {
                    file_path: Some(file.path.clone()),
                    ..options.clone()
                },
            );
            append_patch(&mut output, &rendered, widths);
        }
        if let Some(note) = &file.note {
            let _ = writeln!(output, "{}", sanitize_single_line(note));
        }
    }
    output.trim_end_matches('\n').to_owned()
}

fn append_patch(output: &mut String, patch: &str, widths: (usize, usize)) {
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for line in patch.lines() {
        match strip_terminal_sequences(line).as_bytes().first() {
            Some(b'-') => removed.push(line),
            Some(b'+') => added.push(line),
            _ => {
                append_change_run(output, &mut removed, &mut added, widths);
                // Context is shared because existing numbered patches carry its old line number.
                let _ = writeln!(output, "{line}");
            }
        }
    }
    append_change_run(output, &mut removed, &mut added, widths);
}

fn append_change_run(
    output: &mut String,
    removed: &mut Vec<&str>,
    added: &mut Vec<&str>,
    widths: (usize, usize),
) {
    for index in 0..removed.len().max(added.len()) {
        append_split_row(
            output,
            removed.get(index).copied().unwrap_or_default(),
            added.get(index).copied().unwrap_or_default(),
            widths,
        );
    }
    removed.clear();
    added.clear();
}

fn append_split_row(output: &mut String, left: &str, right: &str, widths: (usize, usize)) {
    let left = wrap_text_with_ansi(left, widths.0);
    let right = wrap_text_with_ansi(right, widths.1);
    let reset = |line: &str| if line.contains('\x1b') { "\x1b[0m" } else { "" };
    for index in 0..left.len().max(right.len()) {
        let left = truncate_to_width(
            left.get(index).map_or("", String::as_str),
            widths.0,
            "",
            true,
        );
        let right = right.get(index).map_or("", String::as_str);
        let _ = writeln!(
            output,
            "{left}{}{DIVIDER}{right}{}",
            reset(&left),
            reset(right)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_tui::text::visible_width;

    #[test]
    fn wraps_cjk_changes_and_keeps_unmatched_rows() {
        let mut output = String::new();
        append_patch(
            &mut output,
            " context\n-old\n-界界界界界界\n+new\n context",
            (8, 8),
        );
        let rows: Vec<_> = output.lines().collect();
        assert_eq!(rows[0], " context");
        assert_eq!(rows[1], "-old     │ +new");
        assert_eq!(rows.last(), Some(&" context"));
        assert_eq!(
            rows.iter()
                .flat_map(|row| row.chars())
                .filter(|&ch| ch == '界')
                .count(),
            6
        );
        assert!(rows.iter().all(|row| visible_width(row) <= 19));
    }
}
