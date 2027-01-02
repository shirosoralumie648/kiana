"""Walk the automatic release against a fake GitHub and a real throwaway Git history."""

import contextlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import auto_release as auto
import devloop
import gate_status
import release
import release_ci as ci

ROOT = Path(__file__).resolve().parents[1]
REPO = "example/kiana"
WORKFLOWS = ("gate-check.yml", "cloud.yml", "ide.yml")


class FakeGitHub:
    """Keeps refs and runs, and records every write in order."""

    def __init__(self, root):
        self.root, self.refs, self.runs, self.issues, self.writes = root, {}, [], [], []
        self.jobs = []
        self.checks = {name: {} for name in WORKFLOWS}
        self.documents_only = set()
        self.latest = "v0.1.0"

    def git(self, *args, check=True):
        return subprocess.run(["git", "-C", self.root, *args], capture_output=True, encoding="utf-8", check=check).stdout

    def api(self, path):
        path = path.partition("?")[0]
        if path == "releases/latest":
            return {"tag_name": self.latest}
        if path.startswith("git/matching-refs/"):
            name = "refs/" + path.removeprefix("git/matching-refs/")
            return [{"ref": ref, "object": {"sha": sha}} for ref, sha in self.refs.items() if ref.startswith(name)]
        if path.startswith("git/ref/"):
            return {"object": {"sha": self.refs["refs/" + path.removeprefix("git/ref/")]}}
        if path.startswith("compare/"):
            old, new = (self.refs.get("refs/heads/" + side, side) for side in path.removeprefix("compare/").split("..."))
            back, ahead = map(int, self.git("rev-list", "--left-right", "--count", f"{old}...{new}").split())
            return {"status": "diverged" if back and ahead else "behind" if back else "ahead" if ahead else "identical"}
        if path.startswith("check-runs/"):
            return [{"message": job["note"]} for job in self.jobs if job["id"] == int(path.split("/")[1])]
        if path.startswith("actions/runs/"):
            if path.endswith("/jobs"):
                return {"jobs": self.jobs}
            return next(run for run in self.runs if str(run["id"]) == path.split("/")[2])
        if path.endswith("/runs"):
            name = path.split("/")[-2]
            if name == "release.yml":
                return {"workflow_runs": self.runs}
            return {"workflow_runs": [dict(head_sha=sha, conclusion=end) for sha, end in self.checks[name].items()]}
        if path == "issues":
            return [item for item in self.issues if item["state"] == "open"]
        raise AssertionError(path)

    def send(self, path, method, **data):
        self.writes.append((method, path, data))
        if path == "git/refs":
            self.refs[data["ref"]] = data["sha"]
        elif path.startswith("git/refs/"):
            self.refs["refs/" + path.removeprefix("git/refs/")] = data["sha"]
        elif path == "git/tags":
            return {"sha": "tag:" + data["object"]}
        elif path == "issues":
            self.issues.append(dict(data, number=len(self.issues) + 1, state="open"))
        elif path.startswith("issues/") and method == "PATCH":
            self.issues[int(path.split("/")[1]) - 1].update(data)

    def dispatched(self):
        return [(path.split("/")[2], data["ref"], data["inputs"]) for method, path, data in self.writes
                if method == "POST" and path.endswith("/dispatches")]


class AutoRelease(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        # An inherited GIT_DIR would aim every command below at the real repository.
        outside = patch.dict(os.environ, {name: value for name, value in os.environ.items()
                                          if not name.startswith("GIT_")}, clear=True)
        outside.start()
        self.addCleanup(outside.stop)
        self.hub = FakeGitHub(self.root)
        self.hub.git("init", "-q", "-b", "dev")
        real = devloop.git
        for change in (patch.object(auto, "api", self.hub.api), patch.object(auto, "send", self.hub.send),
                       patch.object(auto, "workflow_runs", lambda sha: [sha]),
                       patch.object(auto, "full_gate", lambda runs, sha: "" if sha in self.hub.documents_only else "9"),
                       patch.object(auto, "gh", lambda *args: self.hub.writes.append(("gh", args, {}))),
                       patch.object(auto, "gh_git_head", lambda: self.hub.git("rev-parse", "HEAD").strip()),
                       patch.object(devloop, "git", lambda *a, **k: real(*a, **dict(k, root=self.root))),
                       patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO, "GITHUB_RUN_ID": "70", "GITHUB_RUN_ATTEMPT": "1"})):
            change.start()
            self.addCleanup(change.stop)
        self.first = self.commit("0.1.0")
        self.hub.refs["refs/heads/master"] = self.first

    def commit(self, number, checks="success", name="file"):
        (self.root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{number}"\n')
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(str(len(self.hub.writes)) + self.hub.git("rev-parse", "-q", "--verify", "HEAD", check=False))
        self.hub.git("add", "-A")
        self.hub.git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", number)
        sha = self.hub.git("rev-parse", "HEAD").strip()
        self.hub.refs["refs/heads/dev"] = sha
        if checks is not None:
            for found in self.hub.checks.values():
                found[sha] = checks
        return sha

    def run_next(self, finished=""):
        with contextlib.redirect_stdout(io.StringIO()) as out:
            auto.next_release(finished)
        return out.getvalue()

    def ended(self, sha, tag, conclusion, status="completed", attempt=1):
        self.hub.runs.insert(0, dict(id=70, head_sha=sha, head_branch=f"release/{tag}", status=status, name="release",
                                     conclusion=conclusion, html_url="run", run_attempt=attempt,
                                     event="workflow_dispatch"))

    def test_a_document_commit_on_top_does_not_replace_the_tested_one(self):
        tested, page = self.commit("0.2.0"), self.commit("0.2.0")
        self.hub.documents_only.add(page)
        self.run_next()
        self.assertEqual(self.hub.refs["refs/heads/release/v0.2.0"], tested)
        self.hub.documents_only.add(tested)
        self.hub.writes.clear()
        self.assertIn("只改了文档", self.run_next())
        self.assertEqual(self.hub.writes, [])

    def test_ordinary_commits_release_nothing(self):
        self.commit("0.1.0")
        self.assertIn("不用发布", self.run_next())
        self.assertEqual(self.hub.writes, [])

    def test_builds_the_newest_green_commit_of_the_version(self):
        self.commit("0.2.0")
        green = self.commit("0.2.0")
        self.commit("0.2.0", checks="failure")
        self.commit("0.2.0", checks=None)
        with contextlib.redirect_stdout(io.StringIO()) as out:
            auto.next_release("", plan=True)
        self.assertIn(f"会构建 v0.2.0，提交 {green[:8]}", out.getvalue())
        self.assertIn("通过后自动公开", out.getvalue())
        self.assertEqual(self.hub.writes, [])
        self.assertIn("开始构建 v0.2.0", self.run_next())
        self.assertEqual(self.hub.refs["refs/heads/release/v0.2.0"], green)
        self.assertEqual(self.hub.dispatched(),
                         [("release.yml", "release/v0.2.0", {"automatic": "true", "publish": "false"})])

    def test_one_red_or_unfinished_workflow_holds_the_release(self):
        sha = self.commit("0.2.0")
        for name in WORKFLOWS:
            for end, said in (("failure", "没有检查全绿"), ("cancelled", "没有检查全绿"), ("", "还没跑完")):
                with self.subTest(workflow=name, end=end):
                    self.hub.checks[name][sha] = end
                    self.assertIn(said, self.run_next())
            self.hub.checks[name][sha] = "success"
        self.assertEqual(self.hub.writes, [])

    def test_versions_queue_in_order_and_never_build_together(self):
        first, second = self.commit("0.2.0"), self.commit("0.3.0")
        self.run_next()
        self.ended(first, "v0.2.0", None, status="in_progress")
        self.assertIn("先排队", self.run_next())
        self.hub.refs["refs/tags/v0.2.0"], self.hub.latest = first, "v0.2.0"

        # The finished run asks for the next version from its own last job, so it has to end first.
        def end(_):
            self.hub.runs[0].update(status="completed", conclusion="success")
        with patch.object(ci.time, "sleep", side_effect=end) as sleep:
            said = self.run_next(finished="70")
        sleep.assert_called_once()
        self.assertIn("开始构建 v0.3.0", said)
        self.assertEqual(self.hub.refs["refs/heads/release/v0.3.0"], second)

    def test_unfinished_older_version_is_not_overtaken(self):
        self.commit("0.2.0", checks="")
        self.commit("0.3.0")
        self.assertIn("v0.2.0 的检查还没跑完", self.run_next())
        self.assertEqual(self.hub.writes, [])

    def test_failed_commit_is_not_rebuilt_but_its_fix_is(self):
        self.ended(self.commit("0.2.0"), "v0.2.0", "failure")
        self.assertIn("构建失败过", self.run_next())
        self.assertEqual(self.hub.writes, [])
        fixed = self.commit("0.2.0")
        self.run_next()
        self.assertEqual(self.hub.refs["refs/heads/release/v0.2.0"], fixed)

    WAITED = dict(id=1, conclusion="cancelled", steps=[],
                  note="The job was not acquired by Runner of type hosted even after multiple attempts")
    FAILED = dict(id=2, conclusion="failure", steps=[{"name": "test"}], note="Process completed with exit code 1.")
    JOIN = dict(FAILED, id=4, steps=[dict(name=gate_status.JOIN_STEP, conclusion="failure"),
                                     dict(name="Write a CI-bound gate record (G0)", conclusion="skipped")])

    def test_only_jobs_that_never_got_a_machine_run_again(self):
        sha = self.commit("0.2.0", checks="failure")
        passed = dict(self.FAILED, conclusion="success")
        replaced = dict(self.WAITED, id=3, note="Canceling since a higher priority waiting request exists")
        for jobs, attempt, again in (([passed, self.WAITED], 1, True), ([passed, self.WAITED], auto.MAX_ATTEMPTS, False),
                                     ([self.WAITED, self.JOIN], 1, True), ([self.FAILED, self.JOIN], 1, False),
                                     ([self.WAITED, self.FAILED], 1, False), ([self.WAITED, replaced], 1, False), ([passed], 1, False)):
            with self.subTest(jobs=jobs, attempt=attempt):
                self.hub.jobs, self.hub.runs = jobs, []
                self.hub.writes.clear()
                self.ended(sha, "v0.2.0", "failure", attempt=attempt)
                self.run_next(finished="70")
                self.assertEqual([path for _, path, _ in self.hub.writes],
                                 ["actions/runs/70/rerun-failed-jobs"] if again else [])

    def test_an_outdated_pull_request_run_is_left_alone(self):
        sha = self.commit("0.1.0", checks=None)
        self.hub.jobs = [self.WAITED]
        self.ended(sha, "x", "cancelled")
        self.hub.runs[0].update(event="pull_request", head_branch="feat/x")
        self.hub.refs["refs/heads/feat/x"] = "c" * 40
        self.run_next(finished="70")
        self.assertEqual(self.hub.writes, [])
        self.hub.refs["refs/heads/feat/x"] = sha
        self.run_next(finished="70")
        self.assertEqual([path for _, path, _ in self.hub.writes], ["actions/runs/70/rerun-failed-jobs"])

    def test_waiting_for_a_machine_opens_no_issue_until_attempts_run_out(self):
        self.hub.jobs = [self.WAITED, dict(self.WAITED, conclusion=None)]
        self.record(build="cancelled")
        self.assertEqual(self.hub.issues, [])
        self.assertEqual(self.hub.dispatched(), [("release-auto.yml", "dev", {"finished_run": "70"})])
        with patch.dict(os.environ, {"GITHUB_RUN_ATTEMPT": str(auto.MAX_ATTEMPTS)}):
            self.record(build="cancelled")
        self.assertEqual(len(self.hub.issues), 1)

    def test_major_version_waits_for_the_user(self):
        sha = self.commit("1.0.0")
        self.assertIn("要用户确认", self.run_next())
        self.assertEqual(self.hub.writes, [])
        with self.at(sha, "v1.0.0"), patch.object(auto, "PUBLISH", True), self.assertRaisesRegex(ValueError, "cannot follow"):
            auto.promote("v1.0.0", sha)

    def at(self, sha, tag):
        self.hub.git("checkout", "-q", sha)
        return patch.dict(os.environ, {"GITHUB_REF": f"refs/heads/release/{tag}"})

    def promote(self, sha, tag="v0.2.0"):
        with self.at(sha, tag), contextlib.redirect_stdout(io.StringIO()):
            auto.promote(tag, sha)

    @patch.object(auto, "PUBLISH", False)
    def test_rehearsal_stops_before_anything_public(self):
        sha = self.commit("0.2.0")
        self.promote(sha)
        self.assertEqual(self.hub.writes, [])
        self.ended(sha, "v0.2.0", "success")
        self.assertIn("自动发布没有打开", self.run_next())
        self.assertEqual(self.hub.writes, [])

    def test_verified_candidate_without_tag_reports_missing_tag_and_never_rebuilds(self):
        self.ended(self.commit("0.2.0"), "v0.2.0", "success")
        self.assertIn("未找到标签", self.run_next())
        self.assertEqual(self.hub.writes, [])

    def test_promotion_moves_master_then_tags_then_publishes(self):
        sha = self.commit("0.2.0", name="crates/kiana-ai/data/openai.json")
        self.commit("0.2.0")
        self.promote(sha)
        self.assertEqual([path for _, path, _ in self.hub.writes],
                         ["git/refs/heads/master", "actions/workflows/catalog-publish.yml/dispatches", "git/tags",
                          "git/refs", "actions/workflows/release.yml/dispatches"])
        self.assertIs(self.hub.writes[0][2]["force"], False)
        self.assertEqual((self.hub.refs["refs/heads/master"], self.hub.refs["refs/tags/v0.2.0"]), (sha, "tag:" + sha))
        self.assertEqual(self.hub.dispatched()[-1], ("release.yml", "v0.2.0", {"automatic": "true", "publish": "true"}))
        # A second attempt after a lost response must not tag or move anything again.
        self.hub.writes.clear()
        self.promote(sha)
        self.assertEqual(self.hub.dispatched(), [("release.yml", "v0.2.0", {"automatic": "true", "publish": "true"})])
        self.assertEqual(len(self.hub.writes), 1)

    def test_promotion_refuses_a_diverged_master_or_a_commit_that_turned_red(self):
        self.hub.git("checkout", "-q", "-b", "hotfix")
        hotfix = self.commit("0.1.0")
        self.hub.git("checkout", "-q", "dev")
        sha = self.commit("0.2.0")
        self.hub.refs["refs/heads/master"] = hotfix
        with self.assertRaisesRegex(ValueError, "master has commits"):
            self.promote(sha)
        self.hub.refs["refs/heads/master"] = self.first
        self.hub.checks["cloud.yml"][sha] = "failure"
        with self.assertRaisesRegex(ValueError, "no longer green"):
            self.promote(sha)
        self.assertEqual(self.hub.writes, [])

    def record(self, **results):
        with contextlib.redirect_stdout(io.StringIO()):
            auto.record("v0.2.0", {name: {"result": end} for name, end in ({"release": "skipped"} | results).items()})

    def test_failure_keeps_one_issue_and_success_closes_it(self):
        self.hub.jobs = [self.FAILED]
        self.record(build="failure", verify="skipped")
        self.record(build="cancelled")
        self.assertEqual([item["title"] for item in self.hub.issues], ["v0.2.0 没能自动发布"])
        self.assertIn("`build`", self.hub.issues[0]["body"])
        self.hub.refs["refs/heads/release/v0.2.0"] = "a" * 40
        self.record(build="skipped", release="success")
        self.assertEqual(self.hub.issues[0]["state"], "closed")
        deleted = [path for method, path, _ in self.hub.writes if method == "gh"]
        self.assertEqual(deleted, [("api", "-X", "DELETE", f"repos/{REPO}/git/refs/heads/release/v0.2.0")])
        self.assertEqual(self.hub.dispatched(), [("release-auto.yml", "dev", {"finished_run": "70"})] * 3)


class Candidate(unittest.TestCase):
    def test_automatic_tag_run_waits_for_its_candidate_and_a_manual_one_does_not(self):
        sha, tag = "b" * 40, "v0.2.0"
        row = dict(head_sha=sha, head_repository={"full_name": REPO}, conclusion="success", head_branch=f"release/{tag}")
        gate = dict(row, path=".github/workflows/gate-check.yml", event="push", id=21, head_branch="dev")
        built = dict(row, path=".github/workflows/release.yml", event="workflow_dispatch", id=22)
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "output"
            env = {"GITHUB_REPOSITORY": REPO, "GITHUB_SHA": sha, "GITHUB_REF": f"refs/tags/{tag}", "PUBLISH": "true",
                   "GITHUB_EVENT_NAME": "workflow_dispatch", "PLATFORM_SIGNING": "false", "GITHUB_OUTPUT": str(output)}
            for automatic, found, pauses in (("true", "22", 2), ("false", "", 0)):
                replies = iter([[], [], [built]])

                def listed(_sha, event="push", replies=replies):
                    return [gate] if event == "push" else next(replies)

                output.write_text("")
                with (patch.dict(os.environ, dict(env, AUTOMATIC=automatic)), patch.object(ci.time, "sleep") as sleep,
                      patch.object(ci, "gh_git_head", return_value=sha), patch.object(ci, "tag_commit", return_value=sha),
                      patch.object(ci, "workflow_runs", listed), contextlib.redirect_stdout(io.StringIO()),
                      patch.object(ci, "api", return_value={"artifacts": [
                          {"name": name, "expired": False} for name in ("release-candidate", "verify-evidence")]})):
                    ci.resolve()
                self.assertIn(f"candidate={found}\n", output.read_text())
                self.assertEqual(sleep.call_count, pauses)


@unittest.skipIf(sys.version_info < (3, 11), "version checking uses Python 3.11 tomllib")
class Bump(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        names = devloop.git("ls-files", "*Cargo.toml", "*Cargo.lock", "*package.json", "*package-lock.json", "*README.md",
                            "*LICENSE", "sdks/python/pyproject.toml", "CHANGELOG.md", "docs/wiki", "third_party/codex/REVISION").splitlines()
        for name in names:
            if name.startswith(("third_party/", "crates/")) and not name.endswith(("REVISION", "Cargo.toml")):
                continue
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / name, self.root / name)
        # The real notes may be empty right after a release.
        path = self.root / "CHANGELOG.md"
        self.notes = path.read_text(encoding="utf-8")
        head, _, rest = self.notes.partition("## [Unreleased]\n")
        self.old = release.re.search(r"^## \[(\d+\.\d+\.\d+)", rest, release.re.M)[1]
        path.write_text(f"{head}## [Unreleased]\n\n- new thing\n\n" + rest[rest.index("## ["):], encoding="utf-8")

    def test_every_manifest_lock_and_note_moves_together(self):
        new = release.bump(self.root, "minor", "2027-01-02")
        self.assertEqual(new, release.next_version(self.old, "minor"))
        release.metadata(self.root, "v" + new)
        notes = (self.root / "CHANGELOG.md").read_text(encoding="utf-8")
        self.assertIn(f"## [Unreleased]\n\n## [{new}] - 2027-01-02\n\n- new thing\n\n## [{self.old}]", notes)
        self.assertIn(f"/releases/tag/v{new}\n", notes)
        for name in ("Cargo.lock", "cloud/Cargo.lock", "ide/native/Cargo.lock"):
            before, after = (json.dumps((base / name).read_text().split("[[package]]")) for base in (ROOT, self.root))
            self.assertNotIn(f'kiana-json\\"\\nversion = \\"{self.old}', after, name)
            self.assertEqual(before.count("source = "), after.count("source = "), name)

    def test_nothing_changes_without_release_notes(self):
        path = self.root / "CHANGELOG.md"
        path.write_text(path.read_text(encoding="utf-8").replace("- new thing\n\n", ""), encoding="utf-8")
        before = {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        with self.assertRaisesRegex(ValueError, "write what changed"):
            release.bump(self.root, "patch", "2027-01-02")
        self.assertEqual(before, {p: p.read_bytes() for p in before})

    def test_steps(self):
        self.assertEqual([release.next_version("0.9.3", step) for step in ("patch", "minor", "major")],
                         ["0.9.4", "0.10.0", "1.0.0"])


if __name__ == "__main__":
    unittest.main()
