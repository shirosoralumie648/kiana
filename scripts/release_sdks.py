#!/usr/bin/env python3
"""Publish the Python and TypeScript SDKs to PyPI and npm after a GitHub Release.

纯标准库；不联网的测试在 scripts/test_release_sdks.py。
"""

from __future__ import annotations

import argparse
from collections.abc import Mapping, Sequence
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
from typing import Callable
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))

import release

KINDS = ("pypi", "npm")
TOKEN_VARIABLES = {"pypi": "PYPI_TOKEN", "npm": "NPM_TOKEN"}
SKIP_MESSAGES = {
    "pypi": "未配置 PYPI_TOKEN，跳过 PyPI 发布",
    "npm": "未配置 NPM_TOKEN，跳过 npm 发布",
}
READY_MESSAGES = {
    "pypi": "将发布 PyPI 包 kiana-sdk",
    "npm": "将发布 npm 包 @kiana/sdk",
}

Runner = Callable[..., subprocess.CompletedProcess[str]]

_FORBIDDEN_PATH_WORDS = ("tests", "test_", "__pycache__", ".pyc", "node_modules", ".git", ".env", ".npmrc")
_FORBIDDEN_DIR_NAMES = {"build", "dist"}
_NPM_ALLOWED_FILES = {"README.md", "LICENSE", "package.json"}


def plan_publish(kind: str, token: str) -> tuple[bool, str]:
    """Decide whether this SDK should be published from the token alone."""
    if kind not in KINDS:
        raise ValueError(f"未知的 SDK 类型：{kind!r}")
    if not token.strip():
        return False, SKIP_MESSAGES[kind]
    return True, READY_MESSAGES[kind]


def check_versions(root: Path, tag: str) -> str:
    """Assert every SDK manifest and lockfile carries the version the tag names."""
    expected = release.version(tag)
    try:
        import tomllib
    except ImportError:
        raise ValueError("版本检查需要 Python 3.11 或更高版本") from None

    def check(name: str, actual: object) -> None:
        if actual != expected:
            raise ValueError(f"{name} 的版本应为 {expected}，实际是 {actual!r}")

    project = tomllib.loads((root / "sdks/python/pyproject.toml").read_text(encoding="utf-8"))
    check("sdks/python/pyproject.toml", project.get("project", {}).get("version"))
    package = json.loads((root / "sdks/typescript/package.json").read_text(encoding="utf-8"))
    check("sdks/typescript/package.json", package.get("version"))
    lock = json.loads((root / "sdks/typescript/package-lock.json").read_text(encoding="utf-8"))
    check("sdks/typescript/package-lock.json", lock.get("version"))
    check("sdks/typescript/package-lock.json packages['']", lock.get("packages", {}).get("", {}).get("version"))
    return expected


def _python_path_problem(name: str) -> bool:
    for part in name.replace("\\", "/").split("/"):
        lower = part.lower()
        if ".dist-info" in lower:
            continue
        if lower in _FORBIDDEN_DIR_NAMES or any(word in lower for word in _FORBIDDEN_PATH_WORDS):
            return True
    return False


def check_python_paths(names: Sequence[str], *, wheel: bool) -> None:
    """Reject tests, caches, secrets or build output from an sdist or wheel file list."""
    for name in names:
        if _python_path_problem(name):
            raise ValueError(f"Python 包不应包含 {name}")
    if not any("/kiana_sdk/" in "/" + name for name in names):
        raise ValueError("Python 包里没有 kiana_sdk/")
    if wheel and "kiana_sdk/py.typed" not in names:
        raise ValueError("wheel 里没有 kiana_sdk/py.typed")


def check_python_artifacts(outdir: Path, expected: str) -> list[Path]:
    """Require exactly one sdist and one wheel for the expected version and inspect both."""
    sdists = sorted(outdir.glob("*.tar.gz"))
    wheels = sorted(outdir.glob("*.whl"))
    if len(sdists) != 1 or len(wheels) != 1:
        raise ValueError(f"{outdir} 里应恰有一个 sdist 和一个 wheel，实际是 {len(sdists)} 和 {len(wheels)}")
    sdist, wheel = sdists[0], wheels[0]
    if sdist.name != f"kiana_sdk-{expected}.tar.gz" or not wheel.name.startswith(f"kiana_sdk-{expected}-"):
        raise ValueError(f"构建产物的文件名不是 {expected} 的 kiana_sdk：{sdist.name}、{wheel.name}")
    with tarfile.open(sdist, "r:gz") as archive:
        sdist_names = archive.getnames()
    with zipfile.ZipFile(wheel) as archive:
        wheel_names = archive.namelist()
    check_python_paths(sdist_names, wheel=False)
    check_python_paths(wheel_names, wheel=True)
    return [sdist, wheel]


def check_npm_files(paths: Sequence[str]) -> None:
    """Allow only the built dist files and the three files npm always packs."""
    if not paths:
        raise ValueError("npm 包的文件列表是空的")
    saw_dist = False
    for path in paths:
        normalized = path.replace("\\", "/")
        if normalized.startswith("/") or ".." in normalized.split("/"):
            raise ValueError(f"npm 包的文件路径不合法：{path}")
        if normalized in _NPM_ALLOWED_FILES:
            continue
        if normalized.startswith("dist/"):
            saw_dist = True
            continue
        raise ValueError(f"npm 包不应包含 {path}")
    if not saw_dist:
        raise ValueError("npm 包里没有 dist/ 产物")


def check_npm_pack(output: str) -> None:
    """Parse the JSON from `npm pack --dry-run --json` and check its file list."""
    try:
        data = json.loads(output)
    except json.JSONDecodeError as error:
        raise ValueError(f"npm pack --dry-run --json 的输出不是 JSON：{error}") from None
    if not isinstance(data, list) or len(data) != 1 or not isinstance(data[0], dict):
        raise ValueError("npm pack --dry-run --json 的输出格式不对")
    files = data[0].get("files")
    if not isinstance(files, list):
        raise ValueError("npm pack --dry-run --json 的输出缺少 files")
    paths = []
    for entry in files:
        if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
            raise ValueError("npm pack --dry-run --json 的 files 条目格式不对")
        paths.append(entry["path"])
    check_npm_files(paths)


def _temp_base(environ: Mapping[str, str]) -> str:
    return environ.get("RUNNER_TEMP") or tempfile.gettempdir()


def _run(runner: Runner, argv: list[str], *, cwd: Path, env: Mapping[str, str]) -> subprocess.CompletedProcess[str]:
    return runner(argv, cwd=str(cwd), env=dict(env), capture_output=True, text=True, check=True)


def publish_python(
    root: Path,
    tag: str,
    token: str,
    *,
    runner: Runner = subprocess.run,
    environ: Mapping[str, str] = os.environ,
) -> int:
    """Build, check and upload the Python SDK; an empty token is a successful no-op."""
    if not token.strip():
        print(SKIP_MESSAGES["pypi"])
        return 0
    token = token.strip()
    expected = check_versions(root, tag)
    env = dict(environ)
    env.pop("PYPI_TOKEN", None)
    with tempfile.TemporaryDirectory(prefix="kiana-sdk-dist-", dir=_temp_base(env)) as directory:
        outdir = Path(directory)
        _run(
            runner,
            [sys.executable, "-m", "build", "--outdir", str(outdir), str(root / "sdks/python")],
            cwd=root,
            env=env,
        )
        artifacts = check_python_artifacts(outdir, expected)
        _run(runner, [sys.executable, "-m", "twine", "check", *map(str, artifacts)], cwd=root, env=env)
        upload = dict(env)
        upload["TWINE_USERNAME"] = "__token__"
        upload["TWINE_PASSWORD"] = token
        _run(
            runner,
            [sys.executable, "-m", "twine", "upload", "--non-interactive", *map(str, artifacts)],
            cwd=root,
            env=upload,
        )
    return 0


def publish_npm(
    root: Path,
    tag: str,
    token: str,
    *,
    runner: Runner = subprocess.run,
    environ: Mapping[str, str] = os.environ,
) -> int:
    """Test, build, check and upload the TypeScript SDK; an empty token is a successful no-op."""
    if not token.strip():
        print(SKIP_MESSAGES["npm"])
        return 0
    token = token.strip()
    check_versions(root, tag)
    env = dict(environ)
    cwd = root / "sdks/typescript"
    with tempfile.TemporaryDirectory(prefix="kiana-npmrc-", dir=_temp_base(env)) as directory:
        npmrc = Path(directory) / ".npmrc"
        npmrc.write_text("//registry.npmjs.org/:_authToken=${NODE_AUTH_TOKEN}\n", encoding="utf-8")
        npmrc.chmod(0o600)
        child = dict(env)
        child["NODE_AUTH_TOKEN"] = token
        child["NPM_CONFIG_USERCONFIG"] = str(npmrc)
        _run(runner, ["npm", "ci"], cwd=cwd, env=child)
        _run(runner, ["npm", "test"], cwd=cwd, env=child)
        _run(runner, ["npm", "run", "build"], cwd=cwd, env=child)
        packed = _run(runner, ["npm", "pack", "--dry-run", "--json"], cwd=cwd, env=child)
        check_npm_pack(packed.stdout or "")
        _run(runner, ["npm", "publish", "--access", "public"], cwd=cwd, env=child)
    return 0


def main(argv: Sequence[str] | None = None, root: Path | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    plan = commands.add_parser("plan", help="print whether this SDK will be published and record the decision")
    plan.add_argument("kind", choices=KINDS)
    publish = commands.add_parser("publish", help="build, check and upload one SDK")
    publish.add_argument("kind", choices=KINDS)
    publish.add_argument("--tag", required=True)
    check = commands.add_parser("check", help="only assert that the SDK versions match the tag")
    check.add_argument("--tag", required=True)
    args = parser.parse_args(argv)
    root = root or Path(__file__).resolve().parents[1]

    if args.operation == "plan":
        token = os.environ.get(TOKEN_VARIABLES[args.kind], "")
        should_publish, message = plan_publish(args.kind, token)
        print(message)
        output = os.environ.get("GITHUB_OUTPUT")
        if output:
            with open(output, "a", encoding="utf-8") as handle:
                handle.write(f"publish={'true' if should_publish else 'false'}\n")
        return 0
    if args.operation == "check":
        expected = check_versions(root, args.tag)
        print(f"SDK 包版本与 {args.tag} 一致：{expected}")
        return 0
    token = os.environ.get(TOKEN_VARIABLES[args.kind], "")
    if args.kind == "pypi":
        return publish_python(root, args.tag, token)
    return publish_npm(root, args.tag, token)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit(f"release_sdks: {error}")
