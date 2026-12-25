"""新工作树沿用编译结果时，不能用错代码。用一个小工程真的编译一遍。"""

import contextlib
import io
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

import lane

FILES = {
    ".gitignore": "target\n",
    "Cargo.toml": '[workspace]\nmembers = ["base", "app"]\nresolver = "3"\n',
    "note.txt": "note-1",
    # Like kiana-extensions: the build script writes code that names files by their full path.
    "base/Cargo.toml": '[package]\nname = "base"\nversion = "0.1.0"\nedition = "2024"\n',
    "base/build.rs": """fn main() {
        let data = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("data.txt");
        println!("cargo:rerun-if-changed={}", data.display());
        println!("cargo:rerun-if-changed=folder");
        let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("made.rs");
        std::fs::write(out, format!("pub const DATA: &str = include_str!({data:?});")).unwrap();
    }""",
    "base/data.txt": "data-1",
    "base/folder/one.txt": "",
    "base/src/lib.rs": 'include!(concat!(env!("OUT_DIR"), "/made.rs"));\npub fn code() -> &\'static str { "code-1" }\n',
    "app/Cargo.toml": '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2024"\n'
                      '[dependencies]\nbase = { path = "../base" }\n',
    "app/src/main.rs": 'fn main() { println!("{} {} {}", base::code(), base::DATA, include_str!("../../note.txt")); }\n',
    "app/tests/paths.rs": '#[test]\nfn paths() { println!("in {}\\nran {}", env!("CARGO_MANIFEST_DIR"), '
                          'env!("CARGO_BIN_EXE_app")); }\n',
}


@unittest.skipUnless(shutil.which("cargo"), "没有 cargo，不能真的编译")
class Lane(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="lane test ")  # A space, as in many people's home folders.
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.seed = self.root / "main"
        clean = {name: value for name, value in os.environ.items() if not name.startswith(("CARGO_", "GIT_"))}
        clean |= {name: os.environ[name] for name in ("CARGO_HOME",) if name in os.environ}
        clean |= {f"GIT_{who}_{what}": "t@example.com" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")}
        for patch in (mock.patch.dict(os.environ, clean, clear=True), mock.patch.object(lane.devloop, "ROOT", self.seed)):
            patch.start()
            self.addCleanup(patch.stop)
        for name, text in FILES.items():
            self.write(self.seed, name, text)
        self.do(self.seed, "git", "init", "-q", "-b", "dev")
        self.do(self.seed, "cargo", "generate-lockfile", "--offline")
        self.commit(self.seed)

    def write(self, checkout, name, text):
        path = checkout / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def do(self, checkout, *command):
        done = subprocess.run(command, cwd=checkout, capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout + done.stderr

    def commit(self, checkout):
        self.do(checkout, "git", "add", "-A")
        self.do(checkout, "git", "commit", "-q", "-m", "x")

    def build(self, checkout):
        """Build everything and return the packages that were compiled."""
        said = self.do(checkout, "cargo", "build", "--offline") + self.do(checkout, "cargo", "test", "--no-run", "--offline")
        return set(re.findall(r"Compiling (\w+)", said))

    def output(self, checkout):
        return self.do(checkout, "cargo", "run", "-q", "--offline").strip()

    def open(self, *arguments, code=0):
        path, said = self.root / "task", io.StringIO()
        with contextlib.redirect_stdout(said), contextlib.redirect_stderr(said):
            self.assertEqual(lane.main([str(path), "-b", "task/1", *arguments]), code, said.getvalue())
        return path, said.getvalue()

    def test_same_code_is_not_built_again(self):
        self.build(self.seed)
        path, _ = self.open()
        self.assertEqual(self.do(path, "cargo", "build", "--offline").count("Compiling"), 0)
        self.assertEqual(self.output(path), "code-1 data-1 note-1")

    def test_a_branch_never_runs_the_code_it_was_copied_from(self):
        # The branch is older than the build. Cargo alone compares the times and would call that build up to date.
        self.do(self.seed, "git", "branch", "older")
        self.write(self.seed, "base/src/lib.rs", FILES["base/src/lib.rs"].replace("code-1", "code-2"))
        self.commit(self.seed)
        self.build(self.seed)
        path, _ = self.open("--from", "older")
        self.assertEqual(self.output(path), "code-1 data-1 note-1")
        self.assertEqual(self.output(self.seed), "code-2 data-1 note-1")

    def test_a_build_that_ends_while_the_copy_waits_is_not_newer_than_the_branch(self):
        self.do(self.seed, "git", "branch", "older")
        self.write(self.seed, "base/src/lib.rs", FILES["base/src/lib.rs"].replace("code-1", "code-2"))
        self.commit(self.seed)
        # The checkout is made first, and the build it will copy ends after that.
        with mock.patch.object(lane, "wait_for_cargo", side_effect=lambda _: self.build(self.seed) and []):
            (self.seed / "target/debug/build").mkdir(parents=True)
            path, _ = self.open("--from", "older")
        self.assertEqual(self.output(path), "code-1 data-1 note-1")

    def test_a_finished_program_of_the_old_checkout_is_left_behind(self):
        self.build(self.seed)
        path, _ = self.open()
        self.assertFalse((path / "target/debug/app").exists())
        self.do(path, "cargo", "build", "--offline")
        self.assertTrue((path / "target/debug/app").exists())

    def test_interrupted_work_goes_on_from_its_own_branch(self):
        self.build(self.seed)
        path, _ = self.open()
        self.write(path, "note.txt", "half-done")
        self.commit(path)
        self.assertIn("已经编过", self.open()[1])
        self.write(path, "note.txt", "not-committed")
        for lost in (["rm", "-r", path / "target"], ["git", "worktree", "remove", "--force", path]):
            with self.subTest(lost):
                self.do(self.seed, *lost)
                path, said = self.open()
                self.assertIn("接着已有的分支", said)
                self.assertIn("沿用了", said)
                self.assertEqual(self.output(path), f"code-1 data-1 {(path / 'note.txt').read_text()}")
        self.assertEqual((path / "note.txt").read_text(), "half-done")

    def test_a_folder_with_another_branch_is_left_alone(self):
        path, _ = self.open()
        self.do(path, "git", "switch", "-q", "-c", "other")
        self.assertIn("other", self.open(code=1)[1])

    def test_a_layout_that_cannot_be_checked_is_not_used(self):
        self.build(self.seed)
        with mock.patch.object(lane, "fingerprint", side_effect=lane.Stop("看不懂")):
            path, said = self.open()
        self.assertIn("看不懂", said)
        self.assertEqual(list((path / "target").iterdir()), [])
        self.assertEqual(self.output(path), "code-1 data-1 note-1")

    def test_only_the_crates_that_use_a_change_are_built(self):
        self.build(self.seed)
        path, _ = self.open()
        self.write(path, "app/src/main.rs", FILES["app/src/main.rs"] + "// changed\n")
        self.assertEqual(self.build(path), {"app"})

    def test_uncommitted_work_stays_where_it_is(self):
        self.write(self.seed, "base/src/lib.rs", FILES["base/src/lib.rs"].replace("code-1", "unsaved"))
        self.build(self.seed)
        path, _ = self.open()
        self.assertEqual(self.output(path), "code-1 data-1 note-1")

    def test_tests_use_the_program_and_files_of_their_own_checkout(self):
        self.build(self.seed)
        path, _ = self.open()
        said = self.do(path, "cargo", "test", "--offline", "--test", "paths", "--", "--nocapture")
        self.assertIn(f"in {path / 'app'}\n", said)
        self.assertIn(f"ran {path / 'target'}", said)

    def test_generated_code_follows_its_own_checkout(self):
        self.build(self.seed)
        path, _ = self.open()
        self.write(self.seed, "base/data.txt", "theirs")
        self.write(path, "base/src/lib.rs", FILES["base/src/lib.rs"] + "// built again\n")
        self.assertEqual(self.output(path), "code-1 data-1 note-1")
        self.write(path, "base/data.txt", "mine")
        self.write(path, "note.txt", "my-note")
        self.assertEqual(self.output(path), "code-1 mine my-note")

    def test_a_shared_build_folder_is_refused_before_anything_is_created(self):
        for shared in (self.root / "shared", self.seed / "target"):
            with self.subTest(shared), mock.patch.dict(os.environ, CARGO_TARGET_DIR=str(shared)):
                path, said = self.open(code=1)
                self.assertIn("CARGO_TARGET_DIR", said)
                self.assertFalse(path.exists())

    def test_without_a_build_or_room_the_checkout_is_still_made(self):
        path, said = self.open()
        self.assertIn("还没有编过", said)
        self.do(self.seed, "git", "worktree", "remove", path)
        self.build(self.seed)
        with mock.patch.object(lane.shutil, "disk_usage", return_value=mock.Mock(free=lane.SPARE)):
            path, said = self.open()
        self.assertIn("放不下", said)
        self.assertFalse((path / "target").exists())
        self.assertEqual(self.output(path), "code-1 data-1 note-1")


if __name__ == "__main__":
    unittest.main()
