from pathlib import Path
import subprocess
import tempfile
import unittest

import check_tests_wired as wired
import devloop

MANIFEST = '[package]\nname = "x"\nautotests = false\n\n[[test]]\nname = "suite"\n'


class Repository(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        subprocess.run(["git", "init", "-q", self.root], check=True)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def crate(self, manifest=MANIFEST, **tests):
        self.write("crates/x/Cargo.toml", manifest)
        for name, text in tests.items():
            self.write(f"crates/x/tests/{name}.rs", text)


class RustTests(Repository):
    def test_an_unmounted_file_is_reported_and_fix_mounts_it(self):
        self.crate(suite="mod common;\n\nmod alpha;\nmod beta;\n", alpha="#[test]\nfn a() {}\n",
                   beta="#[test]\nfn b() {}\n", alpine="#[test]\nfn c() {}\n")
        errors = wired.check_rust(self.root)
        self.assertEqual(len(errors), 1)
        self.assertIn("alpine.rs 没挂进入口", errors[0])
        self.assertEqual(wired.check_rust(self.root, fix=True), [])
        self.assertEqual((self.root / "crates/x/tests/suite.rs").read_text(encoding="utf-8"),
                         "mod common;\n\nmod alpha;\nmod alpine;\nmod beta;\n")
        self.assertEqual(wired.check_rust(self.root), [])

    def test_a_crate_may_not_go_back_to_one_program_per_file(self):
        self.crate('[package]\nname = "x"\n', alpha="#[test]\nfn a() {}\n")
        self.assertIn("autotests = false", wired.check_rust(self.root)[0])
        self.crate(MANIFEST + '\n[[test]]\nname = "alpha"\n', suite="mod beta;\n", beta="")
        self.assertIn("alpha 单独编成了一个程序", wired.check_rust(self.root)[0])

    def test_an_entry_file_that_cargo_does_not_build_is_reported(self):
        self.crate(suite="mod alpha;\n", alpha="", suite_new="mod beta;\n", beta="#[test]\nfn b() {}\n")
        self.assertTrue(any("suite_new.rs 没有写进" in e for e in wired.check_rust(self.root)))

    def test_shared_helpers_are_not_tests(self):
        self.crate(MANIFEST + '\n[[test]]\nname = "suite_b"\n', suite="mod helper;\n\nmod alpha;\n", alpha="",
                   suite_b='#[path = "tool.rs"]\nmod t;\nmod helper;\n\nmod beta;\n', beta="", helper="pub fn h() {}\n", tool="")
        self.assertEqual(wired.check_rust(self.root), [])
        self.write("crates/x/tests/helper.rs", "#[tokio::test]\nasync fn h() {}\n")
        self.assertIn("会重复跑", wired.check_rust(self.root)[0])


class ScriptTests(Repository):
    def test_a_script_test_needs_a_command_that_still_exists(self):
        flow = "run: python3 -B -m unittest discover -s scripts -p 'test_*.py'\nfor dir in evals/suites/a; do\n"
        self.write(".github/workflows/gate-check.yml", flow)
        for name in wired.BY_HAND:
            self.write(name, "")
        self.write("scripts/test_a.py", "")
        self.write("evals/suites/a/test_a.py", "")
        self.write("third_party/test_vendored.py", "")
        self.assertEqual(wired.check_scripts(self.root), [])
        self.write("evals/suites/a/deeper/test_b.py", "")
        self.write("tools/b.test.mjs", "")
        self.assertEqual([e.split()[0] for e in wired.check_scripts(self.root)],
                         ["evals/suites/a/deeper/test_b.py", "tools/b.test.mjs"])
        self.write(".github/workflows/gate-check.yml", "run: true\n")
        self.assertEqual(len(wired.check_scripts(self.root)), 4)

    def test_this_repository_is_wired(self):
        self.assertEqual(wired.check_rust(devloop.ROOT) + wired.check_scripts(devloop.ROOT), [])


if __name__ == "__main__":
    unittest.main()
