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

/// Go 文件用 Tab 缩进，模型给的 oldText/newText 用 4 个空格：换算后整块仍是 Tab，
/// 相对缩进层级保持不变。
#[test]
fn fuzzy_replacement_converts_space_indentation_into_a_tab_indented_go_file() {
    let original = concat!(
        "package main\n",
        "\n",
        "func main() {\n",
        "\tif ready {\n",
        "\t\tgo run()\n",
        "\t}\n",
        "}\n",
    );
    let old = concat!("    if ready {\n", "        go run()\n", "    }",);
    let new = concat!("    if not ready {\n", "        stop()\n", "    }",);
    let FileEditOutcome::Applied(edit) = plan(original, old, new) else {
        panic!("should match the Go block written with spaces");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        concat!(
            "package main\n",
            "\n",
            "func main() {\n",
            "\tif not ready {\n",
            "\t\tstop()\n",
            "\t}\n",
            "}\n",
        ),
    );
}

/// Python 文件用 4 格缩进，模型给的 oldText/newText 用 2 格：换算后与全文 4 格一致。
#[test]
fn fuzzy_replacement_converts_two_space_text_into_a_four_space_python_file() {
    let original = concat!(
        "def run():\n",
        "    if ready:\n",
        "        start()\n",
        "    finish()\n",
    );
    let old = concat!("  if ready:\n", "    start()\n", "  finish()",);
    let new = concat!("  if not ready:\n", "    stop()\n", "  finish()",);
    let FileEditOutcome::Applied(edit) = plan(original, old, new) else {
        panic!("should match the Python block written with two spaces");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        concat!(
            "def run():\n",
            "    if not ready:\n",
            "        stop()\n",
            "    finish()\n",
        ),
    );
}

/// oldText 用 4 格、newText 用 2 格，文件本身是 4 格：按各自单位识别后再换算，
/// 相对层级不变，输出统一成文件的 4 格。
#[test]
fn fuzzy_replacement_converts_four_space_old_and_two_space_new_into_the_file_unit() {
    let original = concat!("def run():\n", "    if ready:   \n", "        start()  \n",);
    let old = concat!("    if ready:\n", "        start()",);
    let new = concat!("  if ready:\n", "    stop()",);
    let FileEditOutcome::Applied(edit) = plan(original, old, new) else {
        panic!("should match the Python block with mixed old/new indentation");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        concat!("def run():\n", "    if ready:\n", "        stop()\n",),
    );
}

/// 换掉整个嵌套块时，新旧两段的深度种类不同，不能各猜各的缩进单位：
/// 只剩一行 8 格的 newText 是两级，写成一级就跑出 `if` 之外了。
#[test]
fn fuzzy_replacement_keeps_nesting_when_the_block_gets_simpler_or_deeper() {
    let original = concat!(
        "def run():\n",
        "    if ready:\n",
        "        for item in items:   \n",
        "            work(item)\n",
        "    finish()\n",
    );
    let nested = "        for item in items:\n            work(item)";
    let single = "        work_all(items)";
    let FileEditOutcome::Applied(edit) = plan(original, nested, single) else {
        panic!("should match despite the trailing spaces");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        "def run():\n    if ready:\n        work_all(items)\n    finish()\n"
    );

    // #419 保留行内空格：用多一级的外部缩进触发模糊匹配。
    let flat = "def run():\n    if ready:\n        work_all(items)\n    finish()\n";
    let deeper_single = "            work_all(items)";
    let deeper_nested = "            for item in items:\n                work(item)";
    let FileEditOutcome::Applied(edit) = plan(flat, deeper_single, deeper_nested) else {
        panic!("should match despite the deeper indentation");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        "def run():\n    if ready:\n        for item in items:\n            work(item)\n    finish()\n"
    );

    // 模型少写了一层外部缩进时，仍按相对层级换算。
    let shifted = "    for item in items:\n        work(item)";
    let FileEditOutcome::Applied(edit) = plan(original, shifted, "    work_all(items)") else {
        panic!("should match a block written one level shallower");
    };
    assert_eq!(
        edit.new_content,
        "def run():\n    if ready:\n        work_all(items)\n    finish()\n"
    );
}

/// Makefile 的 recipe 行必须用 Tab；模型用空格写 oldText/newText 时也要换算回 Tab。
#[test]
fn fuzzy_replacement_converts_spaces_back_to_makefile_recipe_tabs() {
    let original = concat!(
        "all: build test\n",
        "\n",
        "build:\n",
        "\tgo build ./...\n",
        "\ttouch done\n",
        "\n",
        "test:\n",
        "\tgo test ./...\n",
    );
    let old = concat!("build:\n", "    go build ./...\n", "    touch done",);
    let new = concat!("build:\n", "    go build -o app ./...\n", "    touch done",);
    let FileEditOutcome::Applied(edit) = plan(original, old, new) else {
        panic!("should match the Makefile recipe written with spaces");
    };
    assert_eq!(edit.strategy, EditStrategy::Fuzzy);
    assert_eq!(
        edit.new_content,
        concat!(
            "all: build test\n",
            "\n",
            "build:\n",
            "\tgo build -o app ./...\n",
            "\ttouch done\n",
            "\n",
            "test:\n",
            "\tgo test ./...\n",
        ),
    );
}

/// 文件里 Tab 和空格混用、缩进单位无法确定时不写盘，错误里给出最接近的原文。
#[test]
fn fuzzy_replacement_refuses_when_the_file_indent_unit_is_uncertain() {
    let original = concat!(
        "def run():\n",
        "\tif ready:\n",
        "        start()\n",
        "\tfinish()\n",
    );
    let old = concat!("  if ready:\n", "      start()\n", "  finish()",);
    let new = concat!("  if not ready:\n", "      stop()\n", "  finish()",);
    let FileEditOutcome::Rejected(rejection) = plan(original, old, new) else {
        panic!("uncertain indentation must not be written");
    };
    assert_eq!(rejection.error.code(), "not_found");
    let message = rejection.message();
    assert!(message.contains("Nearest matches"), "{message}");
    assert!(message.contains("\tif ready:"), "{message}");
}

/// 宽松匹配只改目标词，原文的弯引号与破折号保持原样。
#[test]
fn loose_match_preserves_original_smart_quotes_and_dashes() {
    let original = concat!(
        "const msg = \u{201c}Hello World\u{201d};\n",
        "const range = 1\u{2013}5;\n",
    );
    let old = concat!("const msg = \"Hello World\";\n", "const range = 1-5;",);
    let new = concat!("const msg = \"Goodbye\";\n", "const range = 10-50;",);
    let FileEditOutcome::Applied(edit) = plan(original, old, new) else {
        panic!("should match the loose block");
    };
    assert_ne!(edit.strategy, EditStrategy::Exact);
    assert_eq!(
        edit.new_content,
        concat!(
            "const msg = \u{201c}Goodbye\u{201d};\n",
            "const range = 10\u{2013}50;\n",
        ),
    );
}

/// 弯引号只触发 QuoteNormalized 匹配时同样只改目标词。
#[test]
fn quote_normalized_match_preserves_original_smart_quotes() {
    let original = "console.log(\u{2018}hello\u{2019});\n";
    let FileEditOutcome::Applied(edit) =
        plan(original, "console.log('hello');", "console.log('world');")
    else {
        panic!("should match quotes loosely");
    };
    assert_eq!(edit.strategy, EditStrategy::QuoteNormalized);
    assert_eq!(edit.new_content, "console.log(\u{2018}world\u{2019});\n");
}

/// oldText 与 newText 完全相同时直接说明没有改动。
#[test]
fn identical_old_and_new_text_is_reported_without_changing_the_file() {
    let FileEditOutcome::Rejected(rejection) =
        plan("const value = 1;\n", "const value = 1;", "const value = 1;")
    else {
        panic!("identical text must be rejected");
    };
    assert_eq!(rejection.error.code(), "already_applied");
    let message = rejection.message();
    assert!(message.contains("两段内容相同，没有改动"), "{message}");
    assert!(
        message.contains("oldText and newText are identical"),
        "{message}"
    );
}
