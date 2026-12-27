"""Exercise the CPO redline guard against standalone Rust source fixtures."""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from textwrap import dedent
import unittest


SCRIPT = Path(__file__).with_name("check_cpo_redlines.py")
BASELINE = ".config/cpo-redline-baseline.json"
LIBRARY = "crates/example/src/lib.rs"


class CheckCpoRedlinesTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.script = self.root / "scripts" / SCRIPT.name
        self.script.parent.mkdir()
        shutil.copyfile(SCRIPT, self.script)
        shutil.copyfile(SCRIPT.with_name("rust_lex.py"), self.script.parent / "rust_lex.py")
        self.write("crates/example/Cargo.toml", '[package]\nname = "example"\nversion = "0.1.0"\n')
        self.write(LIBRARY, "pub fn run() {}\n")

    def write(self, relative_path, content):
        path = self.root / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(dedent(content), encoding="utf-8")
        return path

    def run_guard(self, *options, expected_status=0):
        result = subprocess.run(
            [sys.executable, str(self.script), *options],
            cwd=self.root,
            capture_output=True,
            check=False,
            encoding="utf-8",
        )
        self.assertEqual(result.returncode, expected_status, result.stdout + result.stderr)
        return result.stdout

    def test_user_facing_strings_trigger_redlines(self):
        cases = {
            "node_warning": 'format!("(node:540) Warning: deprecated")',
            "type_error": 'format!("Cannot read properties of null")',
            "paste_placeholder": 'format!("[paste #1undefined]")',
            "schema_error": 'format!("schema is false")',
            "user_agent": 'format!("User-Agent: node")',
            "transport_name": 'format!(r#"Transport failed (undici)"#)',
            "build_path": 'format!("Resource missing under CARGO_MANIFEST_DIR")',
            "milestone": 'format!("WP21 status is ready")',
            "command_placeholder": 'format!("not connected")',
        }
        for name, expression in cases.items():
            with self.subTest(name=name):
                path = f"crates/example/src/ui/{name}.rs"
                self.write(path, f"pub fn message() -> String {{ {expression} }}\n")

        report = json.loads(self.run_guard("--check", "--strict", "--json", expected_status=1))
        self.assertFalse(report["ok"])
        self.assertEqual(
            {finding["path"] for finding in report["violations"]},
            {f"crates/example/src/ui/{name}.rs" for name in cases},
        )
        self.assertTrue(all(finding["line"] == 1 for finding in report["violations"]))

    def test_desktop_shell_sources_follow_strict_and_baseline_rules(self):
        path = "desktop/src-tauri/src/nested/report.rs"
        self.write(path, 'fn report() -> String { format!("schema is false") }\n')

        self.run_guard("--init-baseline")
        self.run_guard("--check")
        report = json.loads(self.run_guard("--strict", "--json", expected_status=1))
        self.assertEqual([finding["path"] for finding in report["violations"]], [path])

    def test_escaped_and_raw_literals_use_rust_string_semantics(self):
        self.write(LIBRARY, r'''
            const ROOT: &str = env!("CARGO_MANIFEST_DIR");
            const OPTIONAL: Option<&str> = option_env!(r#"CARGO_MANIFEST_DIR"#);
            fn escaped() -> &'static str { "\x28node:13) \"warning\"" }
            fn continued() -> &'static str { "Cannot read \
                properties of null" }
            fn raw_warning() -> &'static str { r##"(node:27) "quoted"# warning"## }
            fn raw_backslashes() -> &'static str { r"\x28node:26) literal" }
        '''.lstrip("\n"))

        report = json.loads(self.run_guard("--strict", "--json", expected_status=1))
        self.assertCountEqual(
            [(finding["path"], finding["line"]) for finding in report["violations"]],
            [(LIBRARY, 3), (LIBRARY, 4), (LIBRARY, 6)],
        )

    def test_comments_test_items_and_out_of_scope_paths_are_ignored(self):
        self.write(LIBRARY, '''\
            // println!("(node:11) warning");
            /// The old message was "Cannot read properties of null".
            /* eprintln!("undici"); /* nested comment */ println!("WP21"); */
            #[cfg(test)]
            mod tests {
                pub fn fake() { eprintln!(r#" } schema is false { "#); }
            }
            #[cfg(test)]
            mod fixture;
            mod embedded {
                #[cfg(test)]
                fn fixture() { println!("not connected"); }
            }
            #[cfg(test)]
            #[allow(dead_code)]
            const FIXTURE: &str = "[paste #1undefined]";
            fn released() -> &'static str { "socket is not connected" }
            fn macro_example() -> &'static str { r#"println!(\"example\");"# }
        ''')
        self.write("crates/example/src/fixture.rs", 'fn smoke() { println!("schema is false"); }\n')
        self.write("crates/example/tests/smoke.rs", 'fn main() { eprintln!("undici"); }\n')
        self.write("crates/example/build.rs", 'fn main() { println!("schema is false"); }\n')

        self.run_guard("--check", "--strict")

    def test_production_after_test_item_and_negated_test_cfg_is_still_scanned(self):
        self.write(LIBRARY, '''\
            #[cfg(test)]
            mod tests { fn fixture() { println!("ignored"); } }
            #[cfg(test)]
            macro_rules! during_tests {
                () => { println!("WP21 fixture") };
            }
            #[cfg(test)]
            during_tests! {}
            #[cfg(test)]
            fn generic<T: Dep<{ 3 }>>() { eprintln!("undici"); }
            fn live() -> String { format!("schema is false") }
        ''')
        negated = "crates/example/src/live.rs"
        self.write(negated, '''\
            #[cfg(not(test))]
            fn live() -> String { format!("not connected") }
        ''')

        report = json.loads(self.run_guard("--check", "--strict", "--json", expected_status=1))
        self.assertCountEqual(
            [(finding["path"], finding["line"]) for finding in report["violations"]],
            [(LIBRARY, 11), (negated, 2)],
        )

    def test_compound_cfg_and_multiple_inner_attributes(self):
        self.write(LIBRARY, '''\
            #[cfg(all(test, feature = "integration"))]
            fn fixture() -> &'static str { "schema is false" }
            #[cfg(any(test, feature = "integration"))]
            fn might_ship() -> &'static str { "not connected" }
            mod inline {
                #![allow(dead_code)]
                #![cfg(test)]
                fn fixture() { eprintln!("WP21 setup"); }
            }
            mod inner;
            fn after_inline() -> &'static str { "Cannot read properties of null" }
        ''')
        self.write("crates/example/src/inner.rs", '''\
            #![allow(dead_code)]
            #![cfg(test)]
            fn fixture() { println!("undici"); }
        ''')

        report = json.loads(self.run_guard("--strict", "--json", expected_status=1))
        self.assertCountEqual(
            [(finding["path"], finding["line"]) for finding in report["violations"]],
            [(LIBRARY, 4), (LIBRARY, 11)],
        )

    def test_explicit_module_path_is_audited_if_shared_by_production(self):
        self.write(LIBRARY, '''\
            #[cfg(test)]
            #[path = "fixture.rs"]
            mod test_only;
            #[cfg(test)]
            #[path = "shared_impl.rs"]
            mod test_support;
            #[path = "shared_impl.rs"]
            pub(crate) mod live;
        ''')
        self.write("crates/example/src/fixture.rs", 'fn smoke() { println!("undici"); }\n')
        shared = "crates/example/src/shared_impl.rs"
        self.write(shared, 'pub fn warning() -> &\'static str { "schema is false" }\n')

        report = json.loads(self.run_guard("--strict", "--json", expected_status=1))
        self.assertEqual([finding["path"] for finding in report["violations"]], [shared])

    def test_print_macros_in_a_library_and_reasoned_exemptions(self):
        self.write(LIBRARY, '''\
            pub fn output() {
                println!("stdout"); // cpo-allow: machine-readable result on owned stream
                // cpo-allow: no terminal has been opened yet
                eprintln!("fatal");
            }
        ''')
        safe_output = 'pub fn output() { println!("stdout"); eprintln!("stderr"); }\n'
        for path in ("main.rs", "bin/tool.rs", "nested/logging.rs", "output_guard.rs"):
            self.write(f"crates/example/src/{path}", safe_output)
        self.write(
            "crates/executable/Cargo.toml", '[package]\nname = "executable"\nversion = "0.1.0"\n'
        )
        self.write("crates/executable/src/main.rs", "fn main() { cli::output(); }\nmod cli;\n")
        self.write("crates/executable/src/cli.rs", safe_output)

        self.run_guard("--check", "--strict")

        denied = {
            "println!": 'println!("stdout"); // cpo-allow:',
            "eprintln!": 'std::eprintln!("stderr // cpo-allow: only a string");',
        }
        for macro, statement in denied.items():
            with self.subTest(macro=macro):
                self.write(LIBRARY, f"pub fn output() {{\n    {statement}\n}}\n")
                output = self.run_guard("--check", "--strict", expected_status=1)
                self.assertIn(macro, output)

    def test_literal_rules_still_apply_at_cli_entry_and_allowed_print(self):
        cli = "crates/example/src/main.rs"
        self.write(cli, 'fn main() { println!("schema is false"); }\n')
        self.write(LIBRARY, '''\
            pub fn output() {
                eprintln!("WP21 status"); // cpo-allow: explicitly owned stderr
            }
        ''')

        report = json.loads(self.run_guard("--strict", "--json", expected_status=1))
        self.assertCountEqual(
            [(finding["path"], finding["line"]) for finding in report["violations"]],
            [(LIBRARY, 2), (cli, 1)],
        )

    def test_cli_exemptions_preserve_custom_library_and_nested_main(self):
        self.write(
            "crates/hybrid/Cargo.toml",
            '[package]\nname = "hybrid"\nversion = "0.1.0"\n[lib]\npath = "src/core.rs"\n',
        )
        self.write("crates/hybrid/src/main.rs", 'fn main() { println!("allowed"); }\n')
        core = "crates/hybrid/src/core.rs"
        nested = "crates/example/src/widgets/main.rs"
        self.write(core, 'pub fn run() { eprintln!("library"); }\n')
        self.write(nested, 'pub fn run() { println!("library"); }\n')

        report = json.loads(self.run_guard("--strict", "--json", expected_status=1))
        self.assertCountEqual(
            [finding["path"] for finding in report["violations"]], [core, nested]
        )

    def test_ratchet_accepts_existing_violations_and_rejects_new_ones(self):
        existing = 'pub fn run() -> String { format!("(node:54) warning") }\n'
        self.write(LIBRARY, existing)
        self.run_guard("--init-baseline")
        baseline = self.root / BASELINE
        contents = baseline.read_bytes()
        self.run_guard()

        self.write(LIBRARY, "// The original violation moved by one line.\n" + existing)
        self.run_guard("--check")

        new_violation = 'pub fn status() -> String { format!("WP21 status") }\n'
        self.write(LIBRARY, '''\
            pub fn run() -> String {
                let _ = format!("(node:54) warning");
                format!("(node:54) warning")
            }
        ''')
        report = json.loads(self.run_guard("--check", "--json", expected_status=1))
        self.assertEqual(len(report["violations"]), 2)
        self.assertEqual(len(report["new_violations"]), 1)
        self.assertEqual(report["new_violations"][0]["path"], LIBRARY)

        self.write(LIBRARY, existing.replace("run()", "elsewhere()"))
        self.assertIn(LIBRARY, self.run_guard("--check", expected_status=1))

        self.write(LIBRARY, new_violation)
        self.assertIn(LIBRARY, self.run_guard("--check", expected_status=1))

        self.write(LIBRARY, existing)
        new_path = "crates/example/src/new.rs"
        self.write(new_path, existing)
        self.assertIn(new_path, self.run_guard("--check", expected_status=1))
        self.run_guard("--init-baseline", expected_status=1)
        self.assertEqual(baseline.read_bytes(), contents)

    def test_strict_requires_zero_and_normal_check_reports_cleared_file(self):
        self.write(LIBRARY, 'pub fn run() -> String { format!("not connected") }\n')
        self.run_guard("--init-baseline")
        self.run_guard("--check")
        self.assertIn(LIBRARY, self.run_guard("--strict", expected_status=1))

        self.write(LIBRARY, 'pub fn run() -> String { format!("Connect to a workspace first") }\n')
        report = json.loads(self.run_guard("--check", "--json"))
        self.assertEqual(report["cleared_files"], [LIBRARY])
        self.run_guard("--strict")
        self.run_guard("--init-baseline")

        self.write(LIBRARY, 'pub fn run() -> String { format!("not connected") }\n')
        self.run_guard("--check", expected_status=1)

    def test_invalid_baseline_fails_closed(self):
        self.write(BASELINE, "{malformed json\n")

        report = json.loads(self.run_guard("--check", "--json", expected_status=1))
        self.assertFalse(report["ok"])

    def test_rust_lexer_is_shared(self):
        architecture = Path(__file__).with_name("check_architecture.py").read_text(encoding="utf-8")
        cpo = SCRIPT.read_text(encoding="utf-8")
        for name, source in (("check_architecture.py", architecture), ("check_cpo_redlines.py", cpo)):
            with self.subTest(script=name):
                self.assertIn("rust_lex", source)
                self.assertNotIn("RUST_LITERAL_OR_COMMENT = re.compile", source)
                self.assertNotIn("def block_comment_end", source)


if __name__ == "__main__":
    unittest.main()
