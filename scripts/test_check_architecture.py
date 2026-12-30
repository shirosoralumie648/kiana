"""Exercise the architecture guard through its command-line interface."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

import check_architecture as architecture
import rust_lex


SCRIPT = Path(__file__).with_name("check_architecture.py")
BASELINE_PATH = ".config/arch-ratchet.json"
RESULT_STRING_BASELINE_PATH = ".config/result-string-ratchet.json"
METADATA_DOCS = (
    "AGENTS.md",
    "CLAUDE.md",
    "README.md",
    "docs/wiki/reference/ARCHITECTURE.md",
    "docs/wiki/maintainer/onboarding.md",
    "docs/wiki/reference/ARCHITECTURE_OVERVIEW.md",
    "docs/wiki/14-glossary.md",
    "docs/wiki/maintainer/code-reading-guide.md",
)


class RustScannerTests(unittest.TestCase):
    def test_candidate_search_preserves_tokens_offsets_and_masks(self):
        fragments = (
            '普通 // 行尾\r\n/* 外部 /* " */ 注释 */ fn f() {}',
            'br##"a"## cr#"x"# r"raw" b"byte" c"C" "plain"',
            r"""'a 'static '💡' b'\x41' '\u{4E2D}' '\'' "a\\" "\\n" """,
            'nameb"abc" 名cr#"xyz"# 值b\'x\' r#ident //\n',
            'br#"one\r\ntwo"# "escaped\\\n  line" /*多\n行*/',
            '/* nested /* unterminated */',
            'r###"unterminated "##',
            '"unterminated\\',
            "'",
        )
        for source in (*fragments, "".join(fragments)):
            with self.subTest(source=source):
                with mock.patch.object(rust_lex, "_next_token", rust_lex.RUST_LITERAL_OR_COMMENT.search):
                    _, expected = rust_lex.lex_rust(source)
                mask = list(source)
                for token in expected:
                    mask[token.start:token.end] = rust_lex.NON_NEWLINES.sub(" ", source[token.start:token.end])
                self.assertEqual(rust_lex.lex_rust(source), ("".join(mask), expected))


class CheckArchitectureTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def write(self, relative_path, content):
        path = self.root / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")

    def run_guard(self, *options, expected_status=0):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.root), *options],
            capture_output=True,
            check=False,
            encoding="utf-8",
        )
        self.assertEqual(result.returncode, expected_status, result.stdout + result.stderr)
        return result

    def check(self, name, *, violations=False):
        result = self.run_guard(
            f"--check-{name.replace('_', '-')}", "--json", expected_status=int(violations)
        )
        report = json.loads(result.stdout)
        self.assertEqual(report["ok"], not violations)
        self.assertEqual(set(report["checks"]), {name})
        check = report["checks"][name]
        self.assertEqual(check["ok"], not violations)
        self.assertEqual(bool(check["errors"]), violations)
        return "\n".join(check["errors"])

    def baseline(self):
        return json.loads((self.root / BASELINE_PATH).read_text(encoding="utf-8"))

    def result_string_baseline(self):
        return json.loads(
            (self.root / RESULT_STRING_BASELINE_PATH).read_text(encoding="utf-8")
        )

    def write_workspace(self, *members, extra=""):
        paths = ",\n".join(f'    "crates/{member}"' for member in members)
        self.write("Cargo.toml", f"[workspace]\nmembers = [\n{paths}\n]\n{extra}")

    def write_member(self, name, extra="", *, library=True):
        self.write(
            f"crates/{name}/Cargo.toml",
            f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{extra}',
        )
        if library:
            self.write(f"crates/{name}/src/lib.rs", "pub fn run() {}\n")

    def write_docs(self, updates=None):
        updates = updates or {}
        for path in METADATA_DOCS:
            self.write(path, updates.get(path, "# Workspace\n"))

    def test_new_file_over_production_limit(self):
        path = "crates/example/src/nested/table.rs"
        self.write(path, "const _: u32 = 0;\n" * 601)

        errors = self.check("ratchet", violations=True)

        self.assertIn(path, errors)
        self.assertIn("prod_lines", errors)

    def test_desktop_shell_sources_are_checked_for_serde(self):
        path = "desktop/src-tauri/src/nested/serializer.rs"
        self.write(path, "fn encode() { serde_json::to_vec(&0).unwrap(); }\n")

        self.assertIn(path, self.check("serde", violations=True))

    def test_new_function_over_limit(self):
        path = "crates/example/src/lib.rs"
        self.write(path, "fn long() {\n" + "    let _ = 0;\n" * 119 + "}\n")

        errors = self.check("ratchet", violations=True)

        self.assertIn(path, errors)
        self.assertIn("max_fn_lines", errors)

    def test_function_span_ignores_return_type_macro_and_raw_string_braces(self):
        path = "crates/example/src/lib.rs"
        self.write(
            path,
            'macro_rules! make_type { () => { u32 } }\n'
            'fn long() -> make_type! {} {\n'
            '    let _ = r#"\n#[cfg(test)]\n}\n"#;\n'
            + '    let _ = 0;\n' * 115
            + '    0\n}\n',
        )

        errors = self.check("ratchet", violations=True)
        self.assertIn(f"{path}: max_fn_lines 122", errors)

    def test_inline_tests_over_limit(self):
        path = "crates/example/src/lib.rs"
        self.write(
            path,
            "fn run() {}\n#[cfg(test)]\nmod tests {\n"
            + "    const _: u32 = 0;\n" * 148
            + "}\n",
        )

        errors = self.check("ratchet", violations=True)

        self.assertIn(path, errors)
        self.assertIn("inline_test_lines", errors)

    def test_new_file_at_every_limit_passes(self):
        self.write(
            "crates/example/src/lib.rs",
            "fn longest() {\n"
            + "    let _ = 0;\n" * 118
            + "}\n"
            + "const _: u32 = 0;\n" * 480
            + "#[cfg(test)]\nmod tests {\n"
            + "    const _: u32 = 0;\n" * 147
            + "}\n",
        )

        self.check("ratchet")

    def test_data_table_marker_exempts_production_count(self):
        self.write(
            "crates/example/src/table.rs",
            "// data\n" * 4 + "// @arch-exempt: data-table\n" + "const _: u32 = 0;\n" * 601,
        )

        self.check("ratchet")

    def test_data_table_marker_after_five_lines_does_not_exempt_production(self):
        self.write(
            "crates/example/src/table.rs",
            "// data\n" * 5 + "// @arch-exempt: data-table\n" + "const _: u32 = 0;\n" * 601,
        )

        self.assertIn("prod_lines", self.check("ratchet", violations=True))

    def test_data_table_still_checks_function_limit(self):
        self.write(
            "crates/example/src/table.rs",
            "// @arch-exempt: data-table\nfn long() {\n"
            + "    let _ = 0;\n" * 119
            + "}\n",
        )

        self.assertIn("max_fn_lines", self.check("ratchet", violations=True))

    def test_clippy_config_leaves_function_length_to_architecture_guard(self):
        clippy = (SCRIPT.parent.parent / "clippy.toml").read_text(encoding="utf-8")
        config = tomllib.loads(clippy)
        self.assertEqual(set(config), {"disallowed-methods"})
        self.assertIn("scripts/check_architecture.py --check-ratchet", clippy)

    def test_ratchet_init_sorts_paths_and_records_separate_counts(self):
        last_path = "crates/z-example/src/lib.rs"
        first_path = "crates/a-example/src/lib.rs"
        self.write(last_path, "const _: u32 = 0;\n" * 601)
        self.write(
            first_path,
            "fn long() {\n" + "    let _ = 0;\n" * 119 + "}\n#[cfg(test)]\nmod tests {}\n",
        )

        self.run_guard("--init-ratchet")

        baseline = self.baseline()
        self.assertEqual(list(baseline), [first_path, last_path])
        self.assertEqual(
            baseline[first_path],
            {"max_prod_lines": 121, "max_fn_lines": 121, "max_inline_test_lines": 2},
        )
        self.check("ratchet")

    def test_ratchet_update_tightens_rejects_regrowth_and_removes_shrunken_entry(self):
        path = "crates/example/src/lib.rs"
        baseline_path = self.root / BASELINE_PATH
        self.write(path, "const _: u32 = 0;\n" * 605)
        self.run_guard("--init-ratchet")
        self.assertEqual(self.baseline()[path]["max_prod_lines"], 605)

        self.write(path, "const _: u32 = 0;\n" * 604)
        self.check("ratchet")
        self.run_guard("--update-ratchet")
        self.assertEqual(self.baseline()[path]["max_prod_lines"], 604)

        self.write(path, "const _: u32 = 0;\n" * 605)
        self.assertIn("prod_lines", self.check("ratchet", violations=True))
        baseline_contents = baseline_path.read_text(encoding="utf-8")
        self.run_guard("--update-ratchet", expected_status=1)
        self.assertEqual(baseline_path.read_text(encoding="utf-8"), baseline_contents)

        self.write(path, "const _: u32 = 0;\n" * 599)
        self.run_guard("--update-ratchet")
        self.assertEqual(self.baseline(), {})

    def test_ratchet_flags_limit_far_above_actual(self):
        path = "crates/example/src/lib.rs"
        self.write(path, "const _: u32 = 0;\n" * 500)
        self.write(
            BASELINE_PATH,
            json.dumps({path: {"max_prod_lines": 700, "max_fn_lines": 0, "max_inline_test_lines": 0}}),
        )

        errors = self.check("ratchet", violations=True)

        self.assertIn(f"{path}: prod_lines limit 700", errors)
        self.assertIn("--update-ratchet", errors)

    def test_ratchet_allows_limit_within_slack_or_ratio(self):
        path = "crates/example/src/lib.rs"
        for actual, limit in ((500, 600), (2000, 2200), (100, 110), (1000, 1099)):
            with self.subTest(actual=actual, limit=limit):
                self.write(path, "const _: u32 = 0;\n" * actual)
                self.write(
                    BASELINE_PATH,
                    json.dumps(
                        {path: {"max_prod_lines": limit, "max_fn_lines": 0, "max_inline_test_lines": 0}}
                    ),
                )
                self.check("ratchet")

    def test_ratchet_flags_missing_baseline_file_and_update_removes_it(self):
        path = "crates/example/src/gone.rs"
        self.write(
            BASELINE_PATH,
            json.dumps({path: {"max_prod_lines": 10, "max_fn_lines": 0, "max_inline_test_lines": 0}}),
        )

        errors = self.check("ratchet", violations=True)

        self.assertIn(f"{path}: listed in {BASELINE_PATH} but file does not exist", errors)
        self.assertIn("--update-ratchet", errors)

        self.run_guard("--update-ratchet")
        self.assertEqual(self.baseline(), {})
        self.check("ratchet")

    def test_ratchet_update_tightens_stale_limit(self):
        path = "crates/example/src/lib.rs"
        self.write(path, "const _: u32 = 0;\n" * 700)
        self.write(
            BASELINE_PATH,
            json.dumps({path: {"max_prod_lines": 900, "max_fn_lines": 0, "max_inline_test_lines": 0}}),
        )
        self.check("ratchet", violations=True)

        self.run_guard("--update-ratchet")

        self.assertEqual(self.baseline()[path]["max_prod_lines"], 700)
        self.check("ratchet")

    def test_ratchet_update_refuses_when_actual_exceeds_old_limit(self):
        path = "crates/example/src/lib.rs"
        self.write(path, "const _: u32 = 0;\n" * 800)
        self.write(
            BASELINE_PATH,
            json.dumps({path: {"max_prod_lines": 700, "max_fn_lines": 120, "max_inline_test_lines": 0}}),
        )
        before = (self.root / BASELINE_PATH).read_text(encoding="utf-8")

        self.run_guard("--update-ratchet", expected_status=1)

        self.assertEqual((self.root / BASELINE_PATH).read_text(encoding="utf-8"), before)

    def test_ratchet_stale_check_skips_data_table_prod_lines(self):
        path = "crates/example/src/table.rs"
        self.write(path, "// @arch-exempt: data-table\n" + "const _: u32 = 0;\n" * 500)
        self.write(
            BASELINE_PATH,
            json.dumps({path: {"max_prod_lines": 700, "max_fn_lines": 0, "max_inline_test_lines": 0}}),
        )

        self.check("ratchet")

    def test_result_string_ratchet_flags_new_public_result_string_function(self):
        path = "crates/example/src/lib.rs"
        self.write(path, "pub fn new_api() -> Result<(), String> { Ok(()) }\n")

        errors = self.check("ratchet", violations=True)

        self.assertIn("example", errors)
        self.assertIn("Result<_, String>", errors)

    def test_result_string_details_and_counts_share_one_pass_per_file(self):
        self.write("crates/demo/src/a.rs", "pub fn a() -> Res/* gap */ult<(), Str ing> {}\n")
        self.write("crates/demo/src/b.rs", "\npub fn b() -> Result<(), String> {}\n")
        self.write("crates/demo/src/c.rs", "fn private() -> Result<(), String> {}\n")
        self.write("crates/demo/src/d.rs", "pub fn no_return() {}\n")
        files = architecture.rust_files(self.root, ("crates/*/src/**/*.rs",))
        with mock.patch.object(architecture, "result_string_functions", wraps=architecture.result_string_functions) as scan:
            result = architecture.check_result_string_ratchet(self.root, files, None)
        self.assertEqual(scan.call_args_list, [mock.call(source) for source in files])
        self.assertEqual(result["result_string_counts"], {"demo": 2})
        self.assertEqual(result["errors"], [
            "demo: 2 public Result<_, String> functions exceeds limit 0: "
            "crates/demo/src/a.rs:1 a; crates/demo/src/b.rs:2 b"
        ])

    def test_result_string_ratchet_counts_only_public_production_functions(self):
        self.write(
            "crates/example/src/lib.rs",
            "fn private() -> Result<(), String> { Ok(()) }\n"
            "pub(crate) fn limited() -> Result<(), String> { Ok(()) }\n"
            "pub fn other() -> Result<(), Other> { todo!() }\n"
            "pub fn counted() -> Result<(), String> { Ok(()) }\n"
            "pub async fn counted_async() -> Result<u32, String> { Ok(1) }\n"
            "#[cfg(test)]\nmod tests {\n"
            "    pub fn helper() -> Result<(), String> { Ok(()) }\n"
            "}\n",
        )

        self.run_guard("--init-ratchet")

        self.assertEqual(self.result_string_baseline(), {"example": 2})
        self.check("ratchet")

    def test_result_string_ratchet_init_sorts_crates(self):
        self.write(
            "crates/z-example/src/lib.rs", "pub fn z() -> Result<(), String> { Ok(()) }\n"
        )
        self.write(
            "crates/a-example/src/lib.rs", "pub fn a() -> Result<(), String> { Ok(()) }\n"
        )

        self.run_guard("--init-ratchet")

        baseline = self.result_string_baseline()
        self.assertEqual(list(baseline), ["a-example", "z-example"])
        self.assertEqual(baseline, {"a-example": 1, "z-example": 1})

    def test_result_string_ratchet_update_tightens_and_rejects_growth(self):
        path = "crates/example/src/lib.rs"
        baseline_path = self.root / RESULT_STRING_BASELINE_PATH
        self.write(
            path,
            "pub fn a() -> Result<(), String> { Ok(()) }\n"
            "pub fn b() -> Result<(), String> { Ok(()) }\n",
        )
        self.run_guard("--init-ratchet")
        self.assertEqual(self.result_string_baseline(), {"example": 2})

        self.write(path, "pub fn a() -> Result<(), String> { Ok(()) }\n")
        self.check("ratchet")
        self.run_guard("--update-ratchet")
        self.assertEqual(self.result_string_baseline(), {"example": 1})

        self.write(
            path,
            "pub fn a() -> Result<(), String> { Ok(()) }\n"
            "pub fn b() -> Result<(), String> { Ok(()) }\n",
        )
        self.assertIn("example", self.check("ratchet", violations=True))
        contents = baseline_path.read_text(encoding="utf-8")
        self.run_guard("--update-ratchet", expected_status=1)
        self.assertEqual(baseline_path.read_text(encoding="utf-8"), contents)

    def test_result_string_ratchet_error_names_location_count_and_limit(self):
        path = "crates/example/src/lib.rs"
        self.write(path, "pub fn allowed() -> Result<(), String> { Ok(()) }\n")
        self.run_guard("--init-ratchet")
        self.write(
            path,
            "pub fn allowed() -> Result<(), String> { Ok(()) }\n"
            "pub fn added() -> Result<(), String> { Ok(()) }\n",
        )

        errors = self.check("ratchet", violations=True)

        self.assertIn(f"{path}:2 added", errors)
        self.assertIn("2 public Result<_, String> functions exceeds limit 1", errors)

    def test_result_string_ratchet_json_reports_counts_and_limits(self):
        self.write(
            "crates/example/src/lib.rs", "pub fn a() -> Result<(), String> { Ok(()) }\n"
        )
        self.run_guard("--init-ratchet")

        report = json.loads(self.run_guard("--check-ratchet", "--json").stdout)

        self.assertEqual(report["checks"]["ratchet"]["result_string_counts"], {"example": 1})
        self.assertEqual(report["checks"]["ratchet"]["result_string_limits"], {"example": 1})

    def test_result_string_ratchet_parses_multiline_and_modified_signatures(self):
        self.write(
            "crates/example/src/lib.rs",
            "// pub fn commented() -> Result<(), String> { Ok(()) }\n"
            "pub fn multi_line(\n"
            "    value: u32,\n"
            ") -> Result<u32, String> {\n"
            "    Ok(value)\n"
            "}\n"
            'pub extern "C" fn foreign() -> Result<(), String> { Ok(()) }\n'
            "pub fn mapped() -> Result<String, CloudError> { todo!() }\n"
            "pub fn callback() -> Result<Box<dyn Fn() -> ()>, String> { todo!() }\n",
        )

        self.run_guard("--init-ratchet")

        self.assertEqual(self.result_string_baseline(), {"example": 3})

    def test_result_string_ratchet_ignores_nested_test_modules_and_macro_bodies(self):
        self.write(
            "crates/example/src/lib.rs",
            "pub fn counted() -> Result<(), String> { Ok(()) }\n"
            "mod inner {\n"
            "    #[cfg(test)]\n"
            "    mod tests {\n"
            "        pub fn helper() -> Result<(), String> { Ok(()) }\n"
            "    }\n"
            "}\n"
            "macro_rules! generate {\n"
            "    () => { pub fn generated() -> Result<(), String> { Ok(()) } };\n"
            "}\n"
            "pub type R = Result<(), String>;\n"
            "pub fn via_alias() -> R { Ok(()) }\n",
        )

        self.run_guard("--init-ratchet")

        self.assertEqual(self.result_string_baseline(), {"example": 1})

    def test_update_ratchet_writes_nothing_when_either_check_fails(self):
        path = "crates/example/src/lib.rs"
        self.write(path, "pub fn a() -> Result<(), String> { Ok(()) }\n" + "const _: u32 = 0;\n" * 600)
        self.run_guard("--init-ratchet")
        arch_before = (self.root / BASELINE_PATH).read_text(encoding="utf-8")
        result_before = (self.root / RESULT_STRING_BASELINE_PATH).read_text(encoding="utf-8")

        self.write(
            path,
            "pub fn a() -> Result<(), String> { Ok(()) }\n"
            "pub fn b() -> Result<(), String> { Ok(()) }\n",
        )
        self.run_guard("--update-ratchet", expected_status=1)

        self.assertEqual((self.root / BASELINE_PATH).read_text(encoding="utf-8"), arch_before)
        self.assertEqual(
            (self.root / RESULT_STRING_BASELINE_PATH).read_text(encoding="utf-8"), result_before
        )

    def test_dag_detects_cycle_through_workspace_dependency_alias(self):
        self.write_workspace(
            "first",
            "second",
            extra='[workspace.dependencies]\nsecond_alias = { package = "second", path = "crates/second" }\n',
        )
        self.write_member("first", "[dependencies]\nsecond_alias.workspace = true\n")
        self.write_member("second", '[dependencies.first]\npath = "../first"\n')

        errors = self.check("dag", violations=True)

        for name in ("first", "second"):
            self.assertIn(name, errors)

    def test_dag_rejects_new_anyhow_in_a_library(self):
        self.write_workspace("example")
        self.write_member(
            "example",
            "[target.'cfg(windows)'.dependencies]\n"
            'error_library = { package = "anyhow", version = "1" }\n',
        )

        errors = self.check("dag", violations=True)

        self.assertIn("example", errors)
        self.assertIn("anyhow", errors)

    def test_dag_allows_anyhow_in_dev_dependencies_and_binary_packages(self):
        self.write_workspace("library", "runner")
        self.write_member("library", '[dev-dependencies]\nanyhow = "1"\n')
        self.write_member("runner", '[dependencies]\nanyhow = "1"\n', library=False)
        self.write("crates/runner/src/main.rs", "fn main() {}\n")

        self.check("dag")

    def test_dag_rejects_transitive_dependency_leaks(self):
        self.write_workspace("kiana-sdk", "kiana-protocol", "bridge", "kiana-tools")
        self.write_member("kiana-sdk", '[dependencies]\nbridge = { path = "../bridge" }\n')
        self.write_member(
            "kiana-protocol", '[dependencies]\nbridge = { path = "../bridge" }\n'
        )
        self.write_member(
            "bridge", '[dependencies]\nkiana-tools = { path = "../kiana-tools" }\n'
        )
        self.write_member("kiana-tools")

        errors = self.check("dag", violations=True)

        for name in ("kiana-sdk", "kiana-protocol", "kiana-tools"):
            self.assertIn(name, errors)

    def test_dag_rejects_test_support_as_regular_dependency(self):
        self.write_workspace("example", "kiana-test-support")
        self.write_member(
            "example",
            '[dependencies]\nkiana-test-support = { path = "../kiana-test-support" }\n',
        )
        self.write_member("kiana-test-support")

        errors = self.check("dag", violations=True)

        self.assertIn("example", errors)
        self.assertIn("只能被 dev-dependencies 引用", errors)

    def test_dag_rejects_transitive_test_support_dependency(self):
        self.write_workspace("example", "bridge", "kiana-test-support")
        self.write_member("example", '[dependencies]\nbridge = { path = "../bridge" }\n')
        self.write_member(
            "bridge",
            '[dependencies]\nkiana-test-support = { path = "../kiana-test-support" }\n',
        )
        self.write_member("kiana-test-support")

        errors = self.check("dag", violations=True)

        self.assertIn("example -> bridge -> kiana-test-support", errors)
        self.assertIn("只能被 dev-dependencies 引用", errors)

    def test_dag_allows_test_support_in_dev_dependencies(self):
        self.write_workspace("example", "kiana-test-support")
        self.write_member(
            "example",
            '[dev-dependencies]\nkiana-test-support = { path = "../kiana-test-support" }\n'
            "[target.'cfg(windows)'.dev-dependencies]\n"
            'kiana-test-support = { path = "../kiana-test-support" }\n',
        )
        self.write_member("kiana-test-support")

        self.check("dag")

    def test_dag_rejects_test_support_in_build_dependencies(self):
        self.write_workspace("example", "kiana-test-support")
        self.write_member(
            "example",
            '[build-dependencies]\nkiana-test-support = { path = "../kiana-test-support" }\n',
        )
        self.write_member("kiana-test-support")

        errors = self.check("dag", violations=True)

        self.assertIn("example", errors)
        self.assertIn("只能被 dev-dependencies 引用", errors)

    def test_dag_rejects_target_specific_test_support_dependency(self):
        self.write_workspace("example", "kiana-test-support")
        self.write_member(
            "example",
            "[target.'cfg(windows)'.dependencies]\n"
            'kiana-test-support = { path = "../kiana-test-support" }\n',
        )
        self.write_member("kiana-test-support")

        errors = self.check("dag", violations=True)

        self.assertIn("example", errors)
        self.assertIn("只能被 dev-dependencies 引用", errors)

    def test_dag_rejects_aliased_test_support_dependency(self):
        self.write_workspace("example", "kiana-test-support")
        self.write_member(
            "example",
            '[dependencies]\nts = { package = "kiana-test-support", '
            'path = "../kiana-test-support" }\n',
        )
        self.write_member("kiana-test-support")

        errors = self.check("dag", violations=True)

        self.assertIn("example", errors)
        self.assertIn("只能被 dev-dependencies 引用", errors)

    def test_dag_keeps_core_and_config_free_of_optional_tui_dependencies(self):
        self.write_workspace("kiana-core", "kiana-config", "kiana-tui")
        self.write_member(
            "kiana-core",
            '[dependencies]\nconfig = { package = "kiana-config", path = "../kiana-config" }\n',
        )
        self.write_member(
            "kiana-config",
            "[target.'cfg(windows)'.dependencies]\n"
            'ui = { package = "kiana-tui", path = "../kiana-tui", optional = true }\n',
        )
        self.write_member("kiana-tui")

        errors = self.check("dag", violations=True)

        self.assertIn("kiana-core -> kiana-config -> kiana-tui", errors)
        self.assertIn("kiana-config -> kiana-tui", errors)

    def test_dag_checks_host_dependency_defaults_and_direct_optional_declarations(self):
        self.write_workspace(
            "kiana-host", "kiana-server", "kiana-coding-agent",
            extra='[workspace.dependencies]\nserver = { package = "kiana-server", '
                  'path = "crates/kiana-server" }\n',
        )
        self.write_member(
            "kiana-host",
            '[dependencies]\nserver = { workspace = true, default-features = false }\n'
            "[target.'cfg(windows)'.dependencies]\ncli = { package = \"kiana-coding-agent\", "
            'path = "../kiana-coding-agent", optional = true }\n',
        )
        self.write_member("kiana-server")
        self.write_member("kiana-coding-agent")

        errors = self.check("dag", violations=True)

        self.assertIn("server must set default-features = false and omit tui", errors)
        self.assertIn("forbidden direct dependency: kiana-host -> kiana-coding-agent", errors)

    def test_dag_follows_host_default_and_forwarded_features(self):
        self.write_workspace("kiana-host", "kiana-session", "bridge", "kiana-selectors", "kiana-tui")
        host = '[dependencies]\nkiana-session = { path = "../kiana-session", default-features = false'
        self.write_member("kiana-host", host + ' }\n')
        self.write_member(
            "kiana-session",
            '[features]\ndefault = ["tui"]\ntui = ["bridge/visual"]\n'
            'runtime = ["dep:bridge", "bridge?/visual"]\n'
            '[dependencies]\nbridge = { path = "../bridge", optional = true }\n',
        )
        self.write_member(
            "bridge",
            '[features]\nvisual = ["ui"]\n'
            '[dependencies]\nui = { package = "kiana-selectors", '
            'path = "../kiana-selectors", optional = true }\n',
        )
        self.write_member(
            "kiana-selectors",
            '[dependencies]\nkiana-tui = { path = "../kiana-tui" }\n',
        )
        self.write_member("kiana-tui")
        self.check("dag")

        self.write_member("kiana-host", host + ', features = ["runtime"] }\n')
        errors = self.check("dag", violations=True)
        self.assertIn("kiana-host -> kiana-session -> bridge -> kiana-selectors -> kiana-tui", errors)

        self.write_member("kiana-host", host + ', features = ["tui"] }\n')
        errors = self.check("dag", violations=True)
        self.assertIn("kiana-session must set default-features = false and omit tui", errors)
        self.assertIn("kiana-host -> kiana-session -> bridge -> kiana-selectors", errors)

    def test_dag_allows_only_reserved_format_js_number_definition(self):
        self.write_workspace("kiana-json", "example")
        self.write_member("kiana-json")
        self.write_member("example")
        self.write("crates/kiana-json/src/js_num.rs", "pub(crate) fn format_js_number() {}\n")
        self.check("dag")

        duplicate = "crates/example/src/number.rs"
        self.write(duplicate, "pub(crate) fn format_js_number() {}\n")
        errors = self.check("dag", violations=True)

        self.assertIn(duplicate, errors)
        self.assertIn("format_js_number", errors)

    def test_dag_allows_paths_inside_the_owning_crate(self):
        self.write_workspace("example")
        self.write_member("example")
        self.write("crates/example/tests/support.rs", "pub fn run() {}\n")
        self.write(
            "crates/example/src/lib.rs",
            '#[path /* support */ = r#"../tests/support.rs"#]\nmod support;\n'
            'mod nested {\n    #[path = "../../tests/support.rs"]\n    mod support;\n}\n',
        )
        self.write("desktop/src-tauri/tests/helper.rs", "pub fn run() {}\n")
        self.write(
            "desktop/src-tauri/src/lib.rs",
            '#[path = "../tests/helper.rs"]\nmod helper;\n',
        )

        result = self.run_guard("--check-dag")
        self.assertIn("workspace_crates=1", result.stdout)

    def test_dag_ignores_paths_in_rust_comments_and_literals(self):
        self.write_workspace("example")
        self.write_member("example")
        self.write(
            "crates/example/src/lib.rs",
            '// #[path = "../../escape.rs"]\n'
            '/* /* nested */ #[path = "../../escape.rs"] */\n'
            r'const COOKED: &str = "#[path = \"../../escape.rs\"]";' "\n"
            'const RAW: &str = r##"\n#[path = "../../escape.rs"]\n"##;\n'
            '#[cfg_attr(path = "../../escape.rs", allow(dead_code))]\n'
            'fn local() {}\n',
        )

        self.check("dag")

    def test_dag_rejects_paths_outside_the_owning_crate(self):
        self.write_workspace("example", "sibling")
        self.write_member("example")
        self.write_member("sibling")
        test_path = "crates/example/tests/path_import.rs"
        desktop_path = "desktop/src-tauri/src/lib.rs"
        self.write(
            test_path,
            '# [\n    path = "../../sibling/src/lib.rs"\n]\nmod sibling;\n'
            r'#[cfg_attr(all(windows, test), path = r"..\..\sibling\src\lib.rs")]' "\n"
            'mod windows_sibling;\n',
        )
        self.write(
            desktop_path,
            '#[path = "../../../crates/example/src/lib.rs"]\nmod example;\n',
        )

        errors = self.check("dag", violations=True)

        self.assertIn(f"{test_path}:1: #[path]", errors)
        self.assertIn(f"{test_path}:5: #[path]", errors)
        self.assertIn(f"{desktop_path}:1: #[path]", errors)
        self.assertEqual(errors.count("escapes its owning crate"), 3)

    def test_serde_reports_both_production_serializers(self):
        path = "crates/example/src/lib.rs"
        self.write(
            path,
            "fn run() {\n"
            "    let _ = serde_json::to_string(&42);\n"
            "    let _ = serde_json::to_string_pretty(&42);\n"
            "}\n",
        )

        errors = self.check("serde", violations=True)

        self.assertIn(path, errors)
        self.assertIn("serde_json::to_string", errors.replace("serde_json::to_string_pretty", ""))
        self.assertIn("serde_json::to_string_pretty", errors)

    def test_serde_allows_test_code_comments_literals_and_display_exemption(self):
        self.write(
            "crates/example/src/lib.rs",
            'const URL: &str = "https://example.invalid/serde_json::to_string(0)";\n'
            'const DESCRIPTION: &str = r##"\nserde_json::to_string_pretty(0)\n"##;\n'
            "/* serde_json::to_string(0) */\n"
            "fn run() {\n"
            "    // serde_json::to_string(0)\n"
            "    let _ = serde_json::to_string(&42); // @arch-exempt: serde-display\n"
            "}\n"
            "#[cfg(test)]\n"
            "mod tests { fn run() { let _ = serde_json::to_string_pretty(&42); } }\n",
        )

        self.check("serde")

    def test_nested_test_attribute_does_not_end_production_region(self):
        self.write(
            "crates/example/src/lib.rs",
            "mod nested {\n"
            "    #[cfg(test)]\n"
            "    mod tests {}\n"
            "}\n"
            "fn run() { let _ = serde_json::to_string(&42); }\n",
        )

        self.assertIn("serde_json::to_string", self.check("serde", violations=True))

    def test_serde_detects_generic_calls_without_flagging_function_references(self):
        path = "crates/example/src/lib.rs"
        self.write(
            path,
            "fn run() {\n"
            "    let serialize = serde_json::to_string::<u32>;\n"
            "    let _ = serde_json :: r#to_string::<Option<u32>>(&Some(1));\n"
            "}\n",
        )

        errors = self.check("serde", violations=True)
        self.assertIn(f"{path}:3:", errors)
        self.assertNotIn(f"{path}:2:", errors)

    def test_serde_rejects_to_vec_and_to_writer_in_production_code(self):
        path = "crates/example/src/lib.rs"
        self.write(
            path,
            "fn run(mut out: Vec<u8>) {\n"
            "    let _ = serde_json::to_vec(&42);\n"
            "    let _ = serde_json::to_vec_pretty(&42);\n"
            "    let _ = serde_json::to_writer(&mut out, &42);\n"
            "    let _ = serde_json::to_writer_pretty(&mut out, &42);\n"
            "    let _ = serde_json::to_vec::<u32>(&42);\n"
            "    let _fn_ref = serde_json::to_vec::<u32>;\n"
            "    let _ = serde_json::to_vec(&42); // @arch-exempt: serde-display\n"
            "}\n"
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    fn run(mut out: Vec<u8>) {\n"
            "        let _ = serde_json::to_vec(&42);\n"
            "        let _ = serde_json::to_writer_pretty(&mut out, &42);\n"
            "    }\n"
            "}\n",
        )

        errors = self.check("serde", violations=True)
        self.assertIn(f"{path}:2: use kiana-json instead of serde_json::to_vec", errors)
        self.assertIn(f"{path}:3: use kiana-json instead of serde_json::to_vec_pretty", errors)
        self.assertIn(f"{path}:4: use kiana-json instead of serde_json::to_writer", errors)
        self.assertIn(f"{path}:5: use kiana-json instead of serde_json::to_writer_pretty", errors)
        self.assertIn(f"{path}:6: use kiana-json instead of serde_json::to_vec", errors)
        self.assertNotIn(f"{path}:7:", errors)
        self.assertNotIn(f"{path}:8:", errors)
        self.assertNotIn(f"{path}:13:", errors)
        self.assertNotIn(f"{path}:14:", errors)

    def test_docs_track_normal_dependency_depth_and_missing_members(self):
        self.write_workspace("kiana-base", "kiana-runtime")
        self.write_member("kiana-base")
        self.write_member("kiana-runtime", '[dependencies]\nkiana-base = { path = "../kiana-base" }')
        path = "docs/wiki/reference/ARCHITECTURE_OVERVIEW.md"
        self.write(path, "L0  kiana-runtime\n")
        errors = self.check("docs", violations=True)
        self.assertIn("kiana-runtime must appear once at layer 1", errors)
        self.assertIn("missing layer for kiana-base", errors)
        self.write(path, "L1  kiana-runtime\nL0  kiana-base\n")
        self.check("docs")

    def test_docs_track_local_links_but_skip_fences_and_urls(self):
        self.write_workspace("kiana-base")
        self.write_member("kiana-base")
        self.write("docs/wiki/user/index.md", (
            "# Title\n[guide](some%20page.md#title) [web](https://example.org) [here](#title)\n"
            "```md\n[example](example.md)\n```\n"
        ))
        self.assertIn("missing local link some%20page.md", self.check("docs", violations=True))
        self.write("docs/wiki/user/some page.md", "# Title")
        self.check("docs")

    def test_docs_track_translated_headings_and_readme_links(self):
        self.write_workspace("kiana-base")
        self.write_member("kiana-base")
        guide = "docs/wiki/user/guide.md"
        self.write(guide, (
            "# 安装 `CLI`\n## 小节\n## 小节\n<a id='manual'></a>\n"
            "[self](#小节-1) [manual](#manual) `[example](#invalid)`\n"
            "~~~\n## Example\n~~~\n"
        ))
        self.write("README.md", f"[open]({guide}#%E5%AE%89%E8%A3%85-cli)\n")
        self.check("docs")
        self.write("README.md", f"[open]({guide}#example)\n")
        self.assertIn(f"README.md:1: missing local heading {guide}#example", self.check("docs", violations=True))

    def test_docs_accepts_current_totals_and_historical_snapshots(self):
        self.write_workspace("example", "runner")
        self.write_member("example")
        self.write_member("runner", '[[bin]]\nname = "other"\npath = "src/other.rs"\n')
        self.write("crates/runner/src/main.rs", "fn main() {}\n")
        self.write("crates/runner/src/other.rs", "fn main() {}\n")
        self.write_docs(
            {
                "README.md": "现在有 2 个 crate 和 2 个可执行目标。\n",
                "docs/wiki/maintainer/onboarding.md": (
                    "骨架期为 30 个 crate。\n"
                    "2026-10-01 有 32 个 crate。\n"
                    "2026-11-01 有 35 个 crate。\n"
                    "统计时点有 36 个 crate。\n"
                    "历史记录有 5 个二进制目标。\n"
                ),
            }
        )

        self.check("docs")

    def test_docs_rejects_stale_crate_and_executable_counts(self):
        self.write_workspace("example")
        self.write_member("example", library=False)
        self.write("crates/example/src/main.rs", "fn main() {}\n")
        self.write_docs(
            {
                "README.md": "现在有 36 个 crate。\n",
                "docs/wiki/14-glossary.md": "现在有 5 个二进制目标。\n",
            }
        )

        errors = self.check("docs", violations=True)

        self.assertIn("README.md", errors)
        self.assertIn("36", errors)
        self.assertIn("docs/wiki/14-glossary.md", errors)
        self.assertIn("5", errors)

    def test_hygiene_rejects_nested_dirty_directories_and_empty_skeletons(self):
        dirty_directories = (".git", ".aws", ".codex", ".agents")
        for name in dirty_directories:
            (self.root / "docs" / "nested" / name).mkdir(parents=True)
        todo_path = "crates/example/src/todo.rs"
        docs_path = "crates/example/src/docs_only.rs"
        self.write(todo_path, "// TODO: 按 TS 源补齐\n")
        self.write(docs_path, "//! 占位说明\n\n//! 等待实现\n")

        errors = self.check("hygiene", violations=True)

        for name in dirty_directories:
            self.assertIn(f"docs/nested/{name}", errors)
        self.assertIn(todo_path, errors)
        self.assertIn(docs_path, errors)

    def test_hygiene_allows_real_source_and_regular_files(self):
        self.write("docs/nested/.git", "gitdir: reference\n")
        self.write("crates/example/src/lib.rs", "//! 模块说明\n\npub fn run() {}\n")

        self.check("hygiene")

    def test_default_runs_every_check(self):
        self.write_workspace("example")
        self.write_member("example")
        self.write_docs()

        report = json.loads(self.run_guard("--json").stdout)

        self.assertTrue(report["ok"])
        self.assertEqual(set(report["checks"]), {"ratchet", "dag", "serde", "docs", "hygiene", "test_length"})
        self.assertEqual(report["checks"]["test_length"]["scanned_files"], 0)
        self.assertEqual(report["checks"]["test_length"]["baseline_entries"], 0)

    def test_test_length_new_file_over_limit(self):
        path = "crates/example/tests/too_long.rs"
        self.write(path, "// line\n" * 2001)

        errors = self.check("test_length", violations=True)

        self.assertEqual(
            errors,
            f"{path}: 测试文件 2001 行，超过上限 2000 行（新测试文件上限 2000 行，已有文件只许变短）",
        )

    def test_test_length_allows_file_at_limit(self):
        self.write("crates/example/tests/at_limit.rs", "// line\n" * 2000)

        self.check("test_length")

    def test_test_length_baseline_only_allows_shrinking(self):
        path = "crates/example/tests/legacy.rs"
        self.write(path, "// line\n" * 2100)
        self.write(".config/test-length-ratchet.json", json.dumps({path: 2100}))

        self.check("test_length")

        self.write(path, "// line\n" * 2101)
        errors = self.check("test_length", violations=True)
        self.assertIn("2101", errors)
        self.assertIn("2100", errors)
        self.assertIn("已有文件只许变短", errors)

        self.write(path, "// line\n" * 2099)
        self.check("test_length")

    def test_init_test_ratchet_records_only_oversized_test_files(self):
        self.write("crates/example/tests/zz_long.rs", "// line\n" * 2001)
        self.write("crates/example/tests/aa_long.rs", "// line\n" * 2100)
        self.write("crates/example/tests/short.rs", "// line\n" * 2000)
        self.write("crates/example/src/big.rs", "// line\n" * 2001)

        self.run_guard("--init-test-ratchet")

        entries = json.loads((self.root / ".config/test-length-ratchet.json").read_text(encoding="utf-8"))
        self.assertEqual(
            entries,
            {"crates/example/tests/aa_long.rs": 2100, "crates/example/tests/zz_long.rs": 2001},
        )
        self.assertEqual(list(entries), sorted(entries))

    def test_ratchet_check_does_not_run_test_length(self):
        self.write("crates/example/tests/long.rs", "// line\n" * 2001)

        report = json.loads(self.run_guard("--check-ratchet", "--json").stdout)

        self.assertEqual(set(report["checks"]), {"ratchet"})
        self.assertTrue(report["ok"])

    def test_standalone_test_submodule_has_zero_production_lines(self):
        path = "crates/example/src/parser/tests.rs"
        self.write(path, "".join(f"#[test]\nfn case_{index}() {{}}\n" for index in range(301)))

        options = ("--check-ratchet", "--json")
        check = json.loads(self.run_guard(*options).stdout)["checks"]["ratchet"]
        self.assertEqual(check["scanned_files"], 1)
        self.assertTrue(check["ok"])

        self.write(
            BASELINE_PATH,
            json.dumps(
                {path: {"max_prod_lines": 0, "max_fn_lines": 0, "max_inline_test_lines": 0}}
            ),
        )
        self.check("ratchet")

    def test_inline_tests_in_ordinary_module_still_have_150_line_limit(self):
        path = "crates/example/src/foo.rs"
        test_line = "    const _: u32 = 0;\n"
        source = "fn run() {}\n#[cfg(test)]\nmod tests {\n" + test_line * 147
        self.write(path, source + "}\n")
        self.check("ratchet")

        self.write(path, source + test_line + "}\n")
        errors = self.check("ratchet", violations=True)
        self.assertEqual(errors, f"{path}: inline_test_lines 151 exceeds limit 150")


if __name__ == "__main__":
    unittest.main()
