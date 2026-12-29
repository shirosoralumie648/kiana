#!/usr/bin/env python3
"""Offline tests for scripts/release_sdks.py and the SDK publish jobs in release.yml."""

from __future__ import annotations

import contextlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from unittest import mock
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_sdks

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/release.yml"


def current_version() -> str:
    return tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]


NPM_PACK_PATHS = (
    "LICENSE",
    "README.md",
    "dist/client.d.ts",
    "dist/client.js",
    "dist/errors.d.ts",
    "dist/errors.js",
    "dist/index.d.ts",
    "dist/index.js",
    "dist/protocol.d.ts",
    "dist/protocol.js",
    "package.json",
)


def write_sdk_versions(
    root: Path,
    *,
    python: str = "1.2.3",
    package: str = "1.2.3",
    lock: str = "1.2.3",
    lock_root: str = "1.2.3",
) -> None:
    (root / "sdks/python").mkdir(parents=True, exist_ok=True)
    (root / "sdks/typescript").mkdir(parents=True, exist_ok=True)
    (root / "sdks/python/pyproject.toml").write_text(
        f'[project]\nname = "kiana-sdk"\nversion = "{python}"\n', encoding="utf-8"
    )
    (root / "sdks/typescript/package.json").write_text(
        json.dumps({"name": "@kiana/sdk", "version": package}) + "\n", encoding="utf-8"
    )
    (root / "sdks/typescript/package-lock.json").write_text(
        json.dumps(
            {
                "name": "@kiana/sdk",
                "version": lock_root,
                "lockfileVersion": 3,
                "packages": {"": {"name": "@kiana/sdk", "version": lock}},
            }
        )
        + "\n",
        encoding="utf-8",
    )


def make_python_artifacts(
    outdir: Path,
    version: str,
    *,
    sdist_extra: tuple[str, ...] = (),
    wheel_extra: tuple[str, ...] = (),
) -> None:
    outdir.mkdir(parents=True, exist_ok=True)
    sdist_names = [
        f"kiana_sdk-{version}/PKG-INFO",
        f"kiana_sdk-{version}/kiana_sdk/__init__.py",
        f"kiana_sdk-{version}/kiana_sdk/py.typed",
        *sdist_extra,
    ]
    wheel_names = [
        "kiana_sdk/__init__.py",
        "kiana_sdk/py.typed",
        f"kiana_sdk-{version}.dist-info/METADATA",
        *wheel_extra,
    ]
    with tarfile.open(outdir / f"kiana_sdk-{version}.tar.gz", "w:gz") as archive:
        for name in sdist_names:
            info = tarfile.TarInfo(name)
            info.size = 0
            archive.addfile(info, io.BytesIO())
    with zipfile.ZipFile(outdir / f"kiana_sdk-{version}-py3-none-any.whl", "w") as archive:
        for name in wheel_names:
            archive.writestr(name, "")


def npm_pack_json(paths: tuple[str, ...] = NPM_PACK_PATHS) -> str:
    return json.dumps([{"name": "@kiana/sdk", "version": "1.2.3", "files": [{"path": path} for path in paths]}])


class PlanPublishTests(unittest.TestCase):
    def test_empty_or_blank_token_skips_with_chinese_message(self):
        for kind in ("pypi", "npm"):
            for token in ("", " ", "\t\n"):
                with self.subTest(kind=kind, token=token):
                    should_publish, message = release_sdks.plan_publish(kind, token)
                    self.assertFalse(should_publish)
                    self.assertEqual(message, release_sdks.SKIP_MESSAGES[kind])
        self.assertIn("PYPI_TOKEN", release_sdks.SKIP_MESSAGES["pypi"])
        self.assertIn("跳过", release_sdks.SKIP_MESSAGES["pypi"])
        self.assertIn("NPM_TOKEN", release_sdks.SKIP_MESSAGES["npm"])

    def test_present_token_plans_publish(self):
        self.assertEqual(release_sdks.plan_publish("pypi", "secret"), (True, "将发布 PyPI 包 kiana-sdk"))
        self.assertEqual(release_sdks.plan_publish("npm", "secret"), (True, "将发布 npm 包 @kiana/sdk"))

    def test_unknown_kind_is_rejected(self):
        with self.assertRaises(ValueError):
            release_sdks.plan_publish("cargo", "secret")


class PlanCliTests(unittest.TestCase):
    def run_plan(self, kind: str, extra_env: dict[str, str], output: Path | None = None):
        env = dict(extra_env)
        if output is not None:
            env["GITHUB_OUTPUT"] = str(output)
        with mock.patch.dict(os.environ, env, clear=True):
            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                code = release_sdks.main(["plan", kind])
        return code, buffer.getvalue()

    def test_missing_token_exits_zero_and_writes_false(self):
        for kind in ("pypi", "npm"):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as directory:
                output = Path(directory) / "github-output"
                code, text = self.run_plan(kind, {}, output)
                self.assertEqual(code, 0)
                self.assertIn("跳过", text)
                self.assertEqual(output.read_text(encoding="utf-8"), "publish=false\n")

    def test_present_token_writes_true(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "github-output"
            code, text = self.run_plan("pypi", {"PYPI_TOKEN": "secret"}, output)
            self.assertEqual(code, 0)
            self.assertIn("将发布 PyPI 包 kiana-sdk", text)
            self.assertEqual(output.read_text(encoding="utf-8"), "publish=true\n")

    def test_plan_appends_to_existing_github_output(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "github-output"
            output.write_text("existing=1\n", encoding="utf-8")
            code, _ = self.run_plan("npm", {}, output)
            self.assertEqual(code, 0)
            self.assertEqual(output.read_text(encoding="utf-8"), "existing=1\npublish=false\n")

    def test_plan_without_github_output_still_succeeds(self):
        code, text = self.run_plan("pypi", {})
        self.assertEqual(code, 0)
        self.assertIn("未配置 PYPI_TOKEN", text)


class CheckVersionsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "repo"
        write_sdk_versions(self.root)

    def test_matching_versions_pass_for_release_and_prerelease_tags(self):
        self.assertEqual(release_sdks.check_versions(self.root, "v1.2.3"), "1.2.3")
        self.assertEqual(release_sdks.check_versions(self.root, "v1.2.3-rc.2"), "1.2.3")

    def test_repository_sdk_versions_match_current_tag(self):
        current = current_version()
        self.assertEqual(release_sdks.check_versions(ROOT, f"v{current}"), current)

    def test_each_manifest_mismatch_is_a_value_error_with_path_and_versions(self):
        cases = (
            ("python", {"python": "1.2.4"}, "sdks/python/pyproject.toml", "1.2.4"),
            ("package", {"package": "1.2.4"}, "sdks/typescript/package.json", "1.2.4"),
            ("lock top", {"lock_root": "1.2.4"}, "sdks/typescript/package-lock.json", "1.2.4"),
            ("lock root package", {"lock": "1.2.4"}, "sdks/typescript/package-lock.json", "1.2.4"),
        )
        for label, overrides, path, actual in cases:
            with self.subTest(label=label):
                write_sdk_versions(self.root)
                write_sdk_versions(self.root, **overrides)
                with self.assertRaises(ValueError) as caught:
                    release_sdks.check_versions(self.root, "v1.2.3")
                message = str(caught.exception)
                self.assertIn(path, message)
                self.assertIn("1.2.3", message)
                self.assertIn(actual, message)

    def test_invalid_tags_are_rejected(self):
        for tag in ("1.2.3", "v01.2.3", "v1.2.3+build", "v1.2"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release_sdks.check_versions(self.root, tag)


class PythonArtifactTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.out = Path(self.temp.name)

    def test_clean_sdist_and_wheel_pass(self):
        make_python_artifacts(self.out, "1.2.3")
        paths = release_sdks.check_python_artifacts(self.out, "1.2.3")
        self.assertEqual([path.name for path in paths], ["kiana_sdk-1.2.3.tar.gz", "kiana_sdk-1.2.3-py3-none-any.whl"])

    def test_forbidden_sdist_members_are_rejected(self):
        for name in (
            "kiana_sdk-1.2.3/tests/test_sdk.py",
            "kiana_sdk-1.2.3/kiana_sdk/__pycache__/x.pyc",
            "kiana_sdk-1.2.3/node_modules/x.js",
            "kiana_sdk-1.2.3/.env",
            "kiana_sdk-1.2.3/.npmrc",
            "kiana_sdk-1.2.3/build/lib/x.py",
        ):
            with self.subTest(name=name), self.assertRaises(ValueError):
                release_sdks.check_python_paths(["kiana_sdk-1.2.3/kiana_sdk/__init__.py", name], wheel=False)

    def test_wheel_must_carry_py_typed(self):
        with self.assertRaises(ValueError):
            release_sdks.check_python_paths(["kiana_sdk/__init__.py"], wheel=True)

    def test_wheel_with_test_file_is_rejected(self):
        with self.assertRaises(ValueError):
            release_sdks.check_python_paths(
                ["kiana_sdk/__init__.py", "kiana_sdk/py.typed", "tests/test_sdk.py"], wheel=True
            )

    def test_missing_package_is_rejected(self):
        with self.assertRaises(ValueError):
            release_sdks.check_python_paths(["README.md"], wheel=False)

    def test_artifact_check_rejects_wrong_version_filename(self):
        make_python_artifacts(self.out, "9.9.9")
        with self.assertRaises(ValueError):
            release_sdks.check_python_artifacts(self.out, "1.2.3")

    def test_artifact_check_rejects_version_with_same_prefix(self):
        make_python_artifacts(self.out, "1.2.30")
        with self.assertRaises(ValueError):
            release_sdks.check_python_artifacts(self.out, "1.2.3")

    def test_artifact_check_rejects_extra_test_member(self):
        make_python_artifacts(self.out, "1.2.3", sdist_extra=("kiana_sdk-1.2.3/tests/test_sdk.py",))
        with self.assertRaises(ValueError):
            release_sdks.check_python_artifacts(self.out, "1.2.3")


class NpmPackTests(unittest.TestCase):
    def test_clean_pack_list_passes(self):
        release_sdks.check_npm_files(["LICENSE", "README.md", "dist/index.js", "dist/index.d.ts", "package.json"])

    def test_extra_files_are_rejected(self):
        for bad in (
            "tests/sdk.test.ts",
            "node_modules/x/index.js",
            "src/client.ts",
            ".npmrc",
            "dist/../tests/x",
            "/abs/path.js",
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                release_sdks.check_npm_files(["LICENSE", "dist/index.js", bad])

    def test_missing_dist_is_rejected(self):
        with self.assertRaises(ValueError):
            release_sdks.check_npm_files(["LICENSE", "README.md", "package.json"])

    def test_check_npm_pack_parses_json(self):
        release_sdks.check_npm_pack(npm_pack_json())

    def test_check_npm_pack_rejects_bad_json(self):
        with self.assertRaises(ValueError):
            release_sdks.check_npm_pack("not json")

    def test_check_npm_pack_rejects_tests(self):
        with self.assertRaises(ValueError):
            release_sdks.check_npm_pack(npm_pack_json(("dist/index.js", "tests/a.ts")))


class PublishPythonTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "repo"
        write_sdk_versions(self.root)
        self.runner_dir = Path(self.temp.name) / "runner"
        self.runner_dir.mkdir()
        self.env = {"RUNNER_TEMP": str(self.runner_dir)}

    def make_runner(self, *, artifacts: bool = True):
        calls = []

        def run(argv, **kwargs):
            calls.append({"argv": list(argv), "cwd": kwargs.get("cwd"), "env": dict(kwargs.get("env", {}))})
            if "build" in argv and artifacts:
                outdir = Path(argv[argv.index("--outdir") + 1])
                make_python_artifacts(outdir, "1.2.3")
            return subprocess.CompletedProcess(argv, 0, stdout="", stderr="")

        return calls, run

    def test_successful_publish_builds_checks_and_uploads(self):
        calls, run = self.make_runner()
        token = "pypi-token-xyz"
        code = release_sdks.publish_python(self.root, "v1.2.3", token, runner=run, environ=self.env)
        self.assertEqual(code, 0)
        self.assertEqual(len(calls), 3)
        build, check, upload = calls
        self.assertEqual(build["argv"][1:4], ["-m", "build", "--outdir"])
        self.assertEqual(build["argv"][-1], str(self.root / "sdks/python"))
        self.assertEqual(check["argv"][1:4], ["-m", "twine", "check"])
        self.assertEqual(upload["argv"][1:4], ["-m", "twine", "upload"])
        self.assertIn("--non-interactive", upload["argv"])
        for call in calls:
            self.assertEqual(call["cwd"], str(self.root))
            self.assertNotIn(token, " ".join(call["argv"]))
        self.assertEqual(upload["env"]["TWINE_USERNAME"], "__token__")
        self.assertEqual(upload["env"]["TWINE_PASSWORD"], token)
        self.assertNotIn("TWINE_PASSWORD", check["env"])

    def test_empty_token_returns_zero_without_running_commands(self):
        calls, run = self.make_runner()
        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer):
            code = release_sdks.publish_python(self.root, "v1.2.3", "", runner=run, environ=self.env)
        self.assertEqual(code, 0)
        self.assertEqual(calls, [])
        self.assertIn("未配置 PYPI_TOKEN，跳过 PyPI 发布", buffer.getvalue())

    def test_version_mismatch_stops_before_running_commands(self):
        write_sdk_versions(self.root, python="1.2.4")
        calls, run = self.make_runner()
        with self.assertRaises(ValueError):
            release_sdks.publish_python(self.root, "v1.2.3", "token", runner=run, environ=self.env)
        self.assertEqual(calls, [])

    def test_artifact_with_tests_aborts_before_twine_check(self):
        calls = []

        def run(argv, **kwargs):
            calls.append(list(argv))
            if "build" in argv:
                outdir = Path(argv[argv.index("--outdir") + 1])
                make_python_artifacts(outdir, "1.2.3", sdist_extra=("kiana_sdk-1.2.3/tests/test_sdk.py",))
            return subprocess.CompletedProcess(argv, 0, stdout="", stderr="")

        with self.assertRaises(ValueError):
            release_sdks.publish_python(self.root, "v1.2.3", "token", runner=run, environ=self.env)
        self.assertEqual(len(calls), 1)

    def test_token_is_stripped_before_upload(self):
        calls, run = self.make_runner()
        code = release_sdks.publish_python(self.root, "v1.2.3", " pypi-token-xyz\n", runner=run, environ=self.env)
        self.assertEqual(code, 0)
        self.assertEqual(calls[-1]["env"]["TWINE_PASSWORD"], "pypi-token-xyz")

    def test_pypi_token_is_not_inherited_by_build_and_check(self):
        calls, run = self.make_runner()
        env = {**self.env, "PYPI_TOKEN": "env-token"}
        code = release_sdks.publish_python(self.root, "v1.2.3", "pypi-token-xyz", runner=run, environ=env)
        self.assertEqual(code, 0)
        for call in calls:
            self.assertNotIn("PYPI_TOKEN", call["env"])


class PublishNpmTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "repo"
        write_sdk_versions(self.root)
        self.runner_dir = Path(self.temp.name) / "runner"
        self.runner_dir.mkdir()
        self.env = {"RUNNER_TEMP": str(self.runner_dir)}

    def make_runner(self, *, pack: str | None = None):
        calls = []
        snapshots = []

        def run(argv, **kwargs):
            env = dict(kwargs.get("env", {}))
            npmrc = Path(env["NPM_CONFIG_USERCONFIG"]) if "NPM_CONFIG_USERCONFIG" in env else None
            snapshot: dict[str, object] = {
                "npmrc_exists": False,
                "npmrc_text": "",
                "npmrc_mode": None,
                "npmrc_path": str(npmrc) if npmrc else "",
            }
            if npmrc is not None and npmrc.is_file():
                snapshot["npmrc_exists"] = True
                snapshot["npmrc_text"] = npmrc.read_text(encoding="utf-8")
                snapshot["npmrc_mode"] = npmrc.stat().st_mode & 0o777
            snapshots.append(snapshot)
            calls.append({"argv": list(argv), "cwd": kwargs.get("cwd"), "env": env})
            if argv[:2] == ["npm", "pack"]:
                return subprocess.CompletedProcess(
                    argv, 0, stdout=pack if pack is not None else npm_pack_json(), stderr=""
                )
            return subprocess.CompletedProcess(argv, 0, stdout="", stderr="")

        return calls, snapshots, run

    def test_successful_publish_runs_ci_test_build_pack_and_publish(self):
        calls, snapshots, run = self.make_runner()
        token = "npm-token-xyz"
        code = release_sdks.publish_npm(self.root, "v1.2.3", token, runner=run, environ=self.env)
        self.assertEqual(code, 0)
        self.assertEqual(
            [call["argv"] for call in calls],
            [
                ["npm", "ci"],
                ["npm", "test"],
                ["npm", "run", "build"],
                ["npm", "pack", "--dry-run", "--json"],
                ["npm", "publish", "--access", "public"],
            ],
        )
        for call in calls:
            self.assertEqual(call["cwd"], str(self.root / "sdks/typescript"))
            self.assertEqual(call["env"]["NODE_AUTH_TOKEN"], token)
            self.assertNotIn(token, " ".join(call["argv"]))
        for snapshot in snapshots:
            self.assertTrue(snapshot["npmrc_exists"])
            self.assertEqual(snapshot["npmrc_mode"], 0o600)
            self.assertIn("${NODE_AUTH_TOKEN}", snapshot["npmrc_text"])
            self.assertNotIn(token, snapshot["npmrc_text"])
            self.assertFalse(Path(snapshot["npmrc_path"]).is_relative_to(self.root))
        self.assertFalse(Path(snapshots[0]["npmrc_path"]).exists())

    def test_empty_token_returns_zero_without_running_commands(self):
        calls, _, run = self.make_runner()
        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer):
            code = release_sdks.publish_npm(self.root, "v1.2.3", "", runner=run, environ=self.env)
        self.assertEqual(code, 0)
        self.assertEqual(calls, [])
        self.assertIn("未配置 NPM_TOKEN，跳过 npm 发布", buffer.getvalue())

    def test_version_mismatch_stops_before_running_commands(self):
        write_sdk_versions(self.root, package="1.2.4")
        calls, _, run = self.make_runner()
        with self.assertRaises(ValueError):
            release_sdks.publish_npm(self.root, "v1.2.3", "token", runner=run, environ=self.env)
        self.assertEqual(calls, [])

    def test_bad_pack_list_aborts_before_npm_publish(self):
        calls, snapshots, run = self.make_runner(pack=npm_pack_json(("dist/index.js", "tests/a.ts")))
        with self.assertRaises(ValueError):
            release_sdks.publish_npm(self.root, "v1.2.3", "token", runner=run, environ=self.env)
        self.assertEqual(
            [call["argv"] for call in calls],
            [
                ["npm", "ci"],
                ["npm", "test"],
                ["npm", "run", "build"],
                ["npm", "pack", "--dry-run", "--json"],
            ],
        )
        self.assertFalse(Path(snapshots[0]["npmrc_path"]).exists())

    def test_token_is_stripped_before_publish(self):
        calls, _, run = self.make_runner()
        code = release_sdks.publish_npm(self.root, "v1.2.3", " npm-token-xyz \n", runner=run, environ=self.env)
        self.assertEqual(code, 0)
        for call in calls:
            self.assertEqual(call["env"]["NODE_AUTH_TOKEN"], "npm-token-xyz")


class CliTests(unittest.TestCase):
    def run_cli(self, *args: str, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, "-B", str(ROOT / "scripts/release_sdks.py"), *args],
            capture_output=True,
            text=True,
            env=env,
        )

    def test_check_accepts_current_repository_version(self):
        current = current_version()
        result = self.run_cli("check", "--tag", f"v{current}")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(current, result.stdout)

    def test_check_rejects_wrong_tag_with_nonzero_exit(self):
        result = self.run_cli("check", "--tag", "v9.9.9")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("release_sdks:", result.stderr)

    def test_publish_cli_skips_successfully_without_token(self):
        env = dict(os.environ)
        env.pop("PYPI_TOKEN", None)
        result = self.run_cli("publish", "pypi", "--tag", f"v{current_version()}", env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("未配置 PYPI_TOKEN，跳过 PyPI 发布", result.stdout)


class WorkflowContractTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.workflow = WORKFLOW.read_text(encoding="utf-8")
        _, jobs = cls.workflow.split("\njobs:\n", 1)
        cls.blocks: dict[str, str] = {}
        current = None
        buffer: list[str] = []
        for line in jobs.splitlines(keepends=True):
            match = re.match(r"^  ([A-Za-z0-9_-]+):\n$", line)
            if match:
                if current is not None:
                    cls.blocks[current] = "".join(buffer)
                current = match.group(1)
                buffer = [line]
            else:
                buffer.append(line)
        if current is not None:
            cls.blocks[current] = "".join(buffer)

    def test_publish_jobs_share_the_release_gate(self):
        for name in ("publish-pypi", "publish-npm"):
            with self.subTest(name=name):
                block = self.blocks[name]
                self.assertIn("needs: [prepare, release]", block)
                self.assertIn(
                    "if: ${{ !cancelled() && needs.prepare.outputs.publish == 'true' && needs.release.result == 'success' }}",
                    block,
                )
                self.assertIn("environment:\n      name: release\n      deployment: false", block)
                self.assertIn("permissions:\n      contents: read\n", block)
                self.assertNotIn("contents: write", block)
                self.assertIn("persist-credentials: false", block)
                self.assertIn("timeout-minutes: 15", block)
                self.assertIn("runs-on: ubuntu-24.04", block)
                self.assertIn("cancel-in-progress: false", block)
                self.assertNotIn("continue-on-error", block)
                self.assertNotIn("|| true", block)
                self.assertNotIn("scripts/release_ci.py publish", block)

    def test_publish_jobs_call_release_sdks_behind_the_plan_output(self):
        pypi = self.blocks["publish-pypi"]
        self.assertIn("python3 -B scripts/release_sdks.py plan pypi", pypi)
        self.assertIn('python3 -B scripts/release_sdks.py publish pypi --tag "$TAG"', pypi)
        self.assertIn("id: plan", pypi)
        self.assertEqual(pypi.count("if: steps.plan.outputs.publish == 'true'"), 2)
        self.assertIn("PYPI_TOKEN: ${{ secrets.PYPI_TOKEN }}", pypi)
        self.assertIn('python-version: "3.12"', pypi)
        npm = self.blocks["publish-npm"]
        self.assertIn("python3 -B scripts/release_sdks.py plan npm", npm)
        self.assertIn('python3 -B scripts/release_sdks.py publish npm --tag "$TAG"', npm)
        self.assertIn("id: plan", npm)
        self.assertEqual(npm.count("if: steps.plan.outputs.publish == 'true'"), 1)
        self.assertIn("NPM_TOKEN: ${{ secrets.NPM_TOKEN }}", npm)
        self.assertIn('node-version: "24"', npm)

    def test_publish_jobs_pin_every_action_by_sha(self):
        for name in ("publish-pypi", "publish-npm"):
            for line in self.blocks[name].splitlines():
                stripped = line.strip()
                if stripped.startswith("uses: "):
                    ref = stripped.split()[1]
                    self.assertRegex(ref.split("@", 1)[1], r"^[0-9a-f]{40}$", ref)

    def test_secrets_are_only_passed_through_env(self):
        for name in ("publish-pypi", "publish-npm"):
            for line in self.blocks[name].splitlines():
                if "${{ secrets." in line:
                    self.assertNotIn("run:", line)

    def test_publish_jobs_are_appended_after_packages(self):
        self.assertLess(self.workflow.index("  packages:\n"), self.workflow.index("  publish-pypi:\n"))
        self.assertLess(self.workflow.index("  publish-pypi:\n"), self.workflow.index("  publish-npm:\n"))


class PackagingManifestTests(unittest.TestCase):
    def test_typescript_package_files_only_ship_dist_and_readme(self):
        package = json.loads((ROOT / "sdks/typescript/package.json").read_text(encoding="utf-8"))
        self.assertEqual(package["files"], ["dist", "README.md"])
        self.assertEqual(package["scripts"]["prepack"], "npm run build")

    def test_python_package_excludes_tests_from_sdist(self):
        manifest = (ROOT / "sdks/python/MANIFEST.in").read_text(encoding="utf-8")
        self.assertIn("prune tests", manifest)
        project = tomllib.loads((ROOT / "sdks/python/pyproject.toml").read_text(encoding="utf-8"))
        self.assertEqual(project["tool"]["setuptools"]["packages"]["find"]["include"], ["kiana_sdk*"])
        self.assertEqual(project["tool"]["setuptools"]["package-data"]["kiana_sdk"], ["py.typed"])


if __name__ == "__main__":
    unittest.main()
