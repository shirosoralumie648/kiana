"""合进 next 只编译、编过就合：编的总是最新的 next，没编过就不合。"""

import contextlib
import io
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

import devloop
import land_next


def git(root, *args):
    return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args], cwd=root, check=True,
                          capture_output=True, encoding="utf-8").stdout.strip()


class Landing(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.origin, self.work = Path(folder.name) / "origin", Path(folder.name) / "work"
        self.origin.mkdir()
        git(self.origin, "init", "-q", "-b", "next")
        for name in ("Cargo.toml", "cloud/Cargo.toml", "ide/native/Cargo.toml", "crates/a/Cargo.toml"):
            (self.origin / name).parent.mkdir(parents=True, exist_ok=True)
            (self.origin / name).write_text("")
        self.write(self.origin, "crates/a/lib.rs", "one\n")
        git(self.origin.parent, "clone", "-q", str(self.origin), str(self.work))
        for key, value in (("user.name", "t"), ("user.email", "t@example.com")):
            git(self.work, "config", key, value)
        git(self.work, "switch", "-q", "-c", "fix/1")
        self.head = self.write(self.work, "crates/a/new.rs", "mine\n")
        self.compiled, self.merged = [], 0
        self.manifests = []

    def write(self, root, name, text):
        (root / name).write_text(text)
        git(root, "add", "-A")
        git(root, "commit", "-q", "-m", f"change {name}")
        return git(root, "rev-parse", "HEAD")

    def merge(self):
        self.merged += 1
        return ""

    def land(self, on_compile=lambda count: True, on_manifest=lambda count: True):
        def runner(folder, command, root):
            if command == ["python3", "-B", "scripts/check_workspace_lints.py"]:
                self.manifests.append((root / "crates/a/Cargo.toml").read_text())
                return on_manifest(len(self.manifests))
            self.compiled.append(sorted(p.name for p in (root / "crates/a").glob("*.rs")))
            return on_compile(len(self.compiled))

        with contextlib.redirect_stderr(io.StringIO()):
            return land_next.land(self.head, self.merge, self.work, runner)

    def test_a_pull_request_that_compiles_is_merged_at_once(self):
        self.assertEqual(self.land(), "")
        self.assertEqual((self.compiled, self.merged), ([["lib.rs", "new.rs"]], 1))

    def test_a_pull_request_that_does_not_compile_is_not_merged(self):
        self.assertIn("编译没过", self.land(lambda count: False))
        self.assertEqual(self.merged, 0)

    def test_it_compiles_again_when_someone_else_merged_first(self):
        def someone_merges_during_the_first(count):
            if count == 1:
                self.write(self.origin, "crates/a/other.rs", "theirs\n")
            return True

        self.assertEqual(self.land(someone_merges_during_the_first), "")
        self.assertEqual(self.compiled, [["lib.rs", "new.rs"], ["lib.rs", "new.rs", "other.rs"]])
        self.assertEqual(self.merged, 1)

    def test_inheritance_is_checked_again_on_the_merged_tree(self):
        def move_next(count):
            if count == 1:
                self.write(self.origin, "crates/a/Cargo.toml", "[package]\n")
            return True

        result = self.land(move_next, on_manifest=lambda count: count == 1)
        self.assertEqual(self.manifests, ["", "[package]\n"])
        self.assertIn("check_workspace_lints.py", result)
        self.assertEqual(self.merged, 0)

    def test_a_newer_next_that_breaks_the_pull_request_stops_it(self):
        def breaks_together(count):
            if count == 1:
                self.write(self.origin, "crates/a/other.rs", "theirs\n")
            return count == 1

        self.assertIn("编译没过", self.land(breaks_together))
        self.assertEqual(self.merged, 0)

    def test_a_conflict_says_what_to_do(self):
        self.head = self.write(self.work, "crates/a/lib.rs", "mine\n")
        self.write(self.origin, "crates/a/lib.rs", "theirs\n")
        self.assertIn("把 origin/next 合进你的分支", self.land())
        self.assertEqual((self.compiled, self.merged), ([], 0))

    def test_it_gives_up_when_next_never_stops_moving(self):
        def always_moves(count):
            self.write(self.origin, "crates/a/other.rs", f"{count}\n")
            return True

        self.assertIn("重跑", self.land(always_moves))
        self.assertEqual((len(self.compiled), self.merged), (land_next.TRIES, 0))


class WhatCompiles(unittest.TestCase):
    def folders(self, *names):
        return [folder for folder, command in land_next.compiles(list(names)) if command[0] == "cargo"]

    def test_only_what_the_change_can_break_is_compiled(self):
        for names, folders in ((("docs/wiki/02-product-modes.md",), []),
                               (("crates/kiana-tools/src/bash.rs",), ["."]),
                               (("ide/extension/src/host.ts",), []),
                               (("ide/native/src/main.rs",), ["ide/native"]),
                               # The cloud worker and the IDE bridge build this package too.
                               (("crates/kiana-json/src/lib.rs",), [".", "cloud", "cloud", "ide/native"])):
            with self.subTest(names=names):
                self.assertEqual(self.folders(*names), folders)

    def test_the_cloud_is_compiled_the_way_it_is_deployed(self):
        commands = [" ".join(command) for folder, command in land_next.compiles(["cloud/src/lib.rs"])]
        self.assertTrue(any("wasm32-unknown-unknown" in command for command in commands), commands)

    def test_a_push_to_next_compiles_everything(self):
        self.assertEqual({folder for folder, _ in land_next.compiles(None)}, {".", "cloud", "ide", "ide/native"})


class Workflows(unittest.TestCase):
    def test_a_pull_request_into_next_starts_nothing_but_the_compile(self):
        for page in sorted((devloop.ROOT / ".github/workflows").glob("*.yml")):
            trigger = re.search(r"^  pull_request:\n((?:    .*\n)*)", page.read_text(encoding="utf-8"), re.M)
            if trigger:
                with self.subTest(page=page.name):
                    wanted = "    branches: [next]\n" if page.name == "next.yml" else "    branches-ignore: [next]\n"
                    self.assertIn(wanted, trigger[1])


if __name__ == "__main__":
    unittest.main()
