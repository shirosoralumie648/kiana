use super::*;

fn preview(path: &str, source: &str, target: Range<usize>, numbers: bool) -> AstTruncation {
    // These fixtures check outline structure independently of CPU contention.
    let result =
        truncate_source_with_time_limit(Path::new(path), source, target, 24, 768, numbers, None)
            .expect("the source produces a valid outline within the output budget");
    assert!(result.content.len() <= 768);
    assert!(result.content.lines().count() <= 24);
    result
}

#[test]
fn outlines_large_rust_and_copies_the_complete_requested_function() {
    let source = format!(
        "use std::fmt;\nstruct Container {{ data: u8 }}\nimpl Container {{\n    fn distant() {{\n{}    }}\n    fn exact(&self) -> u8 {{\n        self.data\n    }}\n}}\ntrait Named {{ fn name(&self); }}\n",
        "        let distant = 987654321_u64;\n".repeat(10_000),
    );
    assert!(source.len() > 300 * 1024);
    let line = source
        .lines()
        .position(|line| line.contains("self.data"))
        .unwrap();
    let result = preview("fixture.rs", &source, line..line + 1, true);
    assert!(result.content.contains("use std::fmt;"));
    assert!(result.content.contains("struct Container"));
    assert!(result.content.contains("impl Container {"));
    assert!(result.content.contains("fn distant() {"));
    assert!(result.content.contains("/* ... 10000 lines omitted ... */"));
    assert!(result.content.contains("trait Named"));
    assert!(!result.content.contains("987654321_u64"));
    assert!(
        result
            .content
            .contains(&format!("{}\t        self.data", line + 1))
    );
    let seen = |row| {
        result
            .complete_lines
            .iter()
            .any(|range| range.contains(&row))
    };
    assert!(seen(line - 1) && seen(line) && seen(line + 1));
    assert!(!seen(line - 3));
    // The one-line struct's replaced field must not be treated as read.
    assert!(!seen(1));
}

#[test]
fn outlines_large_typescript_with_exports_interfaces_and_arrow_functions() {
    let source = format!(
        "import {{ value }} from './other';\nexport interface Data {{ name: string; }}\nexport class Example {{\n  visible() {{\n    return value;\n  }}\n}}\nexport const distant = (amount: number): number => {{\n{}  return amount;\n}};\n",
        "  console.log('omit this line', amount);\n".repeat(10_000),
    );
    assert!(source.len() > 300 * 1024);
    let result = preview("fixture.ts", &source, 4..5, false);
    assert!(result.content.contains("import { value }"));
    assert!(result.content.contains("export interface Data"));
    assert!(result.content.contains("export class Example"));
    assert!(
        result
            .content
            .contains("  visible() {\n    return value;\n  }")
    );
    assert!(
        result
            .content
            .contains("export const distant = (amount: number): number => {")
    );
    assert!(result.content.contains("/* ... 10001 lines omitted ... */"));
    assert!(!result.content.contains("omit this line"));
}

#[test]
fn outlines_large_python_and_preserves_decorators_and_nested_target_indent() {
    let source = format!(
        "from pathlib import Path\n\nclass Holder:\n    @staticmethod\n    def distant() -> int:\n{}        return count\n\n    def focus(self):\n        return Path('value')\n",
        "        count = len('large distant source')\n".repeat(10_000),
    );
    assert!(source.len() > 300 * 1024);
    let line = source
        .lines()
        .position(|line| line.contains("return Path"))
        .unwrap();
    let result = preview("fixture.py", &source, line..line + 1, false);
    assert!(result.content.contains("from pathlib import Path"));
    assert!(result.content.contains("class Holder:"));
    assert!(
        result
            .content
            .contains("    @staticmethod\n    def distant() -> int:")
    );
    assert!(
        result
            .content
            .contains("        # ... 10001 lines omitted ...")
    );
    assert!(
        result
            .content
            .contains("    def focus(self):\n        return Path('value')")
    );
    assert!(!result.content.contains("large distant source"));
}

#[test]
fn uses_jsx_grammar_for_tsx_and_javascript_with_jsx() {
    let source = "import React from 'react';\nfunction UI() {\n  return <span>content</span>;\n}\n";
    for path in ["fixture.tsx", "fixture.js"] {
        let result = preview(path, source, 0..0, false);
        assert!(result.content.contains("function UI() {"));
        assert!(result.content.contains("/* ... 1 lines omitted ... */"));
        assert!(!result.content.contains("<span>"));
    }
}

#[test]
fn modified_rows_and_incomplete_statements_do_not_count_as_read() {
    let source = "use std::fmt; fn more() { todo!(\"内\"); }\npub fn empty() {}\n";
    let result = preview("fixture.rs", source, 0..0, true);
    assert!(result.content.contains("1\tuse std::fmt;"));
    assert!(
        result
            .content
            .contains("1\tfn more() { /* ... 1 lines omitted ... */ }")
    );
    assert!(result.content.contains("2\tpub fn empty() {}"));
    assert_eq!(result.complete_lines.len(), 1);
    assert_eq!(result.complete_lines[0], 1..2);
}

#[test]
fn malformed_unsupported_and_unrepresentable_source_use_line_fallback() {
    for (path, source) in [
        ("fixture.unknown", "fn valid() {}"),
        ("fixture.rs", "fn missing( {"),
        ("fixture.ts", "function missing( {"),
        ("fixture.py", "def missing( :"),
    ] {
        assert!(truncate_source(Path::new(path), source, 0..0, 24, 768, false).is_none());
    }
    let huge = " ".repeat(MAX_SOURCE_BYTES + 1);
    assert!(truncate_source(Path::new("huge.rs"), &huge, 0..0, 24, 768, false).is_none());
    assert!(truncate_source(Path::new("fixture.rs"), "fn f() {}", 0..0, 1, 2, false).is_none());
}

#[test]
fn expired_parser_time_limit_uses_line_fallback() {
    let source = "fn valid() { let _ = 1; }\n".repeat(128);
    assert!(
        truncate_source_with_time_limit(
            Path::new("fixture.rs"),
            &source,
            0..0,
            24,
            768,
            false,
            Some(Duration::ZERO),
        )
        .is_none()
    );
}

#[test]
fn overflowing_outline_marks_the_omitted_tail_instead_of_silently_stopping() {
    let source = (1..=40)
        .map(|index| {
            format!("pub fn declaration_{index}() {{\n    println!(\"body {index}\");\n}}\n")
        })
        .collect::<String>();
    let result = preview("many.rs", &source, 0..0, false);
    assert!(result.content.contains("pub fn declaration_1() {"));
    assert!(!result.content.contains("pub fn declaration_40() {"));
    assert!(
        result
            .content
            .lines()
            .last()
            .is_some_and(|line| line.contains("lines omitted")),
        "{}",
        result.content
    );
}

#[test]
fn overflowing_outline_compacts_by_level_and_keeps_every_middle_declaration() {
    let source = (1..=750)
        .map(|index| {
            format!(
                "pub fn declaration_{index:04}() {{\n    let value = {index};\n    println!(\"{index}\");\n    let _ = value;\n    // filler\n}}\n"
            )
        })
        .collect::<String>();
    assert_eq!(source.lines().count(), 4500);
    let result = truncate_source(Path::new("many.rs"), &source, 0..0, 2000, 50 * 1024, false)
        .expect("the compact outline fits");
    assert_eq!(result.content.matches("pub fn declaration_").count(), 750);
    assert!(result.content.len() <= 50 * 1024);
    assert!(result.content.lines().count() <= 2000);
    for index in [1, 375, 750] {
        assert!(
            result
                .content
                .contains(&format!("pub fn declaration_{index:04}() {{")),
            "missing declaration {index}"
        );
    }
}
