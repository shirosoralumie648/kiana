use super::*;

#[test]
fn tracked_files_replace_both_model_sections_in_a_split_turn() {
    let input = "## Objective\n- Keep the plan\n## Files\n- old.rs\n\n---\n\n\
        **Turn Context (split turn):**\n\n## Active\n- Run tests\n## File Changes\n- bogus.rs";
    let summary = replace_summary_file_section(input, &["src/lib.rs (modified)".to_owned()]);
    assert!(summary.contains("- Keep the plan\n\n---"));
    assert!(summary.contains("**Turn Context (split turn):**\n\n## Active\n- Run tests"));
    assert!(!summary.contains("old.rs"));
    assert!(!summary.contains("bogus.rs"));
    assert_eq!(summary.matches("## Files").count(), 1);
    assert!(summary.ends_with("## Files\n- src/lib.rs (modified)\n"));
}

const NEW: &str = "\
## Objective
Ship week 6
## Details
- Uses artifact store
## Completed
- Added pruning
## Active
- Wire recovery
## Blocked
- None
## Next
- Run tests
## Files
- src/lib.rs (modified)
";

const OLD: &str = "\
## Objective
Old objective
## Details
- Uses artifact store
- Old detail
## Completed
- Old done
## Active
- Old active
- Wire recovery
## Blocked
- Waiting for API key
## Next
- Old next
## Files
- src/old.rs (read)
- src/lib.rs (modified)
";

#[test]
fn parse_and_render_roundtrip() {
    let parsed = StructuredSummary::parse(NEW).unwrap();
    assert_eq!(parsed.objective, "Ship week 6");
    assert_eq!(parsed.completed, vec!["Added pruning"]);
    assert_eq!(parsed.active, vec!["Wire recovery"]);
    assert_eq!(parsed.files, vec!["src/lib.rs (modified)"]);
    let roundtrip = StructuredSummary::parse(&parsed.render()).unwrap();
    assert_eq!(roundtrip, parsed);
}

#[test]
fn merge_takes_complete_replacement_without_adding_old_tasks() {
    let merged = merge_prior_summaries(OLD, NEW);
    assert_eq!(
        StructuredSummary::parse(&merged),
        StructuredSummary::parse(NEW)
    );
}

#[test]
fn parse_excludes_file_trailers_and_secondary_turn() {
    let trailer = "\n\n<READ-FILES>\nother.rs\n</READ-files>\n\n<modified-files>\nchanged.rs\n</modified-files>\n";
    let regular = format!("{NEW}{trailer}");
    let split = format!("{NEW}\n---\n\n**Turn Context (split turn):**\n\n{OLD}{trailer}");
    for text in [regular, split] {
        assert_eq!(
            StructuredSummary::parse(&text),
            StructuredSummary::parse(NEW)
        );
    }
}

#[test]
fn new_conversation_wins_on_conflicts() {
    let previous = "\
## Objective
x
## Active
- Fix bug A
## Blocked
- Fix bug B
## Completed
- Old item
";
    let new = "\
## Objective
y
## Completed
- Fix bug A
## Active
- Old item
";
    let parsed = StructuredSummary::parse(&merge_prior_summaries(previous, new)).unwrap();
    assert!(parsed.completed.contains(&"Fix bug A".to_string()));
    assert!(!parsed.active.contains(&"Fix bug A".to_string()));
    // 旧完成项被新对话重新激活 → 移动到 active，且不再出现在 completed。
    assert!(parsed.active.contains(&"Old item".to_string()));
    assert!(!parsed.completed.contains(&"Old item".to_string()));
    assert!(parsed.blocked.is_empty());
}

#[test]
fn prompt_defines_model_sections_and_preserves_previous_summary() {
    let prompt = structured_summary_prompt(Some("old summary"));
    for title in [
        "Objective",
        "Details",
        "Completed",
        "Active",
        "Blocked",
        "Next",
    ] {
        assert!(prompt.contains(&format!("## {title}")));
    }
    assert!(prompt.contains("Omit the Files section."));
    assert!(!prompt.contains("## Files"));
    assert!(prompt.contains("<previous-summary>\nold summary\n</previous-summary>"));
}

#[test]
fn unstructured_new_summary_is_not_dropped() {
    let merged = merge_prior_summaries(OLD, "plain prose summary without headings");
    assert!(merged.contains("Old objective"));
    assert!(merged.contains("plain prose summary without headings"));
    let merged = merge_prior_summaries("plain previous", "plain new");
    assert!(merged.contains("plain previous"));
    assert!(merged.contains("plain new"));
}
