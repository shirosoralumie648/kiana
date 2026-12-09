use kiana_ext_api::tool_types::ReplaceEdit;
use kiana_tools::multi_edit::{EditStrategy, FileEditOutcome, plan_file_edits};

fn plan(original: &str, old: &str, new: &str) -> FileEditOutcome {
    plan_file_edits(
        "fixture.py",
        original,
        &[ReplaceEdit {
            old_text: old.to_owned(),
            new_text: new.to_owned(),
        }],
    )
}

#[test]
fn rejects_fuzzy_matches_that_would_delete_a_prefix_or_suffix() {
    let expected = "compute_very_long_name(first_arg, second_arg, third_arg)";
    let inexact = "compute_very_long_name(first_arg,second_arg, third_arg)";
    for original in [
        format!("result = {expected}\n"),
        format!("{expected}  # keep this comment\n"),
    ] {
        let FileEditOutcome::Rejected(rejection) = plan(&original, inexact, "replacement()") else {
            panic!("a fuzzy whole-line match would erase surrounding code: {original}");
        };
        assert_eq!(rejection.error.code(), "not_found");

        let FileEditOutcome::Applied(edit) = plan(&original, expected, "replacement()") else {
            panic!("exact subranges can be safely edited");
        };
        assert_eq!(
            edit.new_content,
            original.replace(expected, "replacement()")
        );
    }
}

#[test]
fn fuzzy_replacement_keeps_all_indentation_levels() {
    let original = concat!(
        "        if start_condition:   \n",
        "            for element in elements:\n",
        "                work_on(element)\n",
        "        keep_after()\n",
    );
    let old = concat!(
        "    if start_condition:\n",
        "        for element in elements:\n",
        "            work_on(element)",
    );
    let new = concat!(
        "    if new_condition:\n",
        "        for element in new_elements:\n",
        "            handle(element)",
    );
    let FileEditOutcome::Applied(edit) = plan(original, old, new) else {
        panic!("should match the block with different indentation");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        concat!(
            "        if new_condition:\n",
            "            for element in new_elements:\n",
            "                handle(element)\n",
            "        keep_after()\n",
        ),
    );
}

#[test]
fn fuzzy_replacement_keeps_a_dedent_relative_to_the_target_first_line() {
    let original = "\t\t\tprocess(old_value)  \n\t\tfinish(old_value)\n";
    let old = "\t\tprocess(old_value)\n\tfinish(old_value)";
    let new = "\t\tprocess(new_value)\n\tfinish(new_value)";
    let FileEditOutcome::Applied(edit) = plan(original, old, new) else {
        panic!("should match the tab-indented block");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        "\t\t\tprocess(new_value)\n\t\tfinish(new_value)\n"
    );
}
