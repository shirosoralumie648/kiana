"""Offline tests for package manager metadata generation and publication (#551).

Never contacts GitHub, Homebrew, Scoop or winget: HTTP helpers are patched with
in-memory fakes and tokens are synthetic.
"""

from __future__ import annotations

import base64
import contextlib
import copy
import hashlib
import http.client
from html.parser import HTMLParser
import io
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from urllib import error as urllib_error
from urllib import request as urllib_request
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))

import check_release_artifacts
import release
import release_packages as rp

ROOT = Path(__file__).resolve().parents[1]
TAG = "v0.2.0"
BASE = "0.2.0"
REPO = rp.DEFAULT_REPO
HEX = {name: (str(index) * 64) for index, name in enumerate(rp.release.PLATFORMS, start=1)}
WIN_HASH = HEX["windows-x86_64"]

CANONICAL_HOMEBREW_BLOCK = r"""(
  TAP_DIR="$(brew --repository)/Library/Taps/shirosoralumie648/homebrew-kiana" || exit 1
  REPO_URL="https://github.com/shirosoralumie648/kiana.git"
  TAP_URL="https://github.com/shirosoralumie648/kiana"
  backup_tap() {
    if [ -e "$TAP_DIR" ] || [ -L "$TAP_DIR" ]; then
      BACKUP="${TAP_DIR}.backup.$(date +%Y%m%d%H%M%S).$$"
      while [ -e "$BACKUP" ] || [ -L "$BACKUP" ]; do
        BACKUP="${BACKUP}.1"
      done
      mv "$TAP_DIR" "$BACKUP" || exit 1
      printf '%s\n' "原 tap 目录已完整备份到 $BACKUP（不会自动删除，确认无用后可自行删除该目录）"
    fi
  }
  clone_packages() {
    git clone --branch packages --single-branch "$REPO_URL" "$TAP_DIR" || exit 1
  }
  GIT_OK=0
  if [ -e "$TAP_DIR" ] || [ -L "$TAP_DIR" ]; then
    if git -C "$TAP_DIR" rev-parse --git-dir >/dev/null 2>/dev/null; then
      if git -C "$TAP_DIR" rev-parse --verify HEAD >/dev/null 2>/dev/null; then
        PHYS_DIR="$(cd "$TAP_DIR" 2>/dev/null || exit 1; pwd -P)" || PHYS_DIR=""
        TOP_DIR="$(git -C "$TAP_DIR" rev-parse --show-toplevel 2>/dev/null || exit 1)" || TOP_DIR=""
        GIT_DIR="$(git -C "$TAP_DIR" rev-parse --git-dir 2>/dev/null || exit 1)" || GIT_DIR=""
        COMMON_DIR="$(git -C "$TAP_DIR" rev-parse --git-common-dir 2>/dev/null || exit 1)" || COMMON_DIR=""
        if [ -n "$PHYS_DIR" ]; then
          if [ "$PHYS_DIR" = "$TOP_DIR" ]; then
            if [ -n "$GIT_DIR" ]; then
              if [ "$GIT_DIR" = "$COMMON_DIR" ]; then
                GIT_OK=1
              fi
            fi
          fi
        fi
      fi
    fi
  fi
  if [ "$GIT_OK" -eq 1 ]; then
    if git -C "$TAP_DIR" remote get-url origin >/dev/null 2>/dev/null; then
      git -C "$TAP_DIR" remote set-url origin "$REPO_URL" || exit 1
    else
      git -C "$TAP_DIR" remote add origin "$REPO_URL" || exit 1
    fi
    git -C "$TAP_DIR" config remote.origin.fetch '+refs/heads/packages:refs/remotes/origin/packages' || exit 1
    git -C "$TAP_DIR" fetch origin '+refs/heads/packages:refs/remotes/origin/packages' || exit 1
    if git -C "$TAP_DIR" checkout -B packages refs/remotes/origin/packages; then
      git -C "$TAP_DIR" branch --set-upstream-to=origin/packages packages || exit 1
    else
      backup_tap
      clone_packages
    fi
  else
    backup_tap
    clone_packages
  fi
  git -C "$TAP_DIR" symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/packages || exit 1
  git -C "$TAP_DIR" remote set-head origin packages || exit 1
  if ! brew trust --tap https://github.com/shirosoralumie648/kiana; then
    printf '%s\n' '提示：brew trust 未成功（旧版 Homebrew 可能没有该子命令）；若安装因信任检查被拒绝，请先手动执行 brew trust --tap https://github.com/shirosoralumie648/kiana。'
  fi
  if brew list --formula shirosoralumie648/kiana/kiana >/dev/null 2>/dev/null; then
    brew upgrade shirosoralumie648/kiana/kiana || exit 1
  else
    brew install shirosoralumie648/kiana/kiana || exit 1
  fi
)"""


def fake_sums(tag: str = TAG) -> str:
    lines = []
    for platform in release.PLATFORMS:
        lines.append(f"{HEX[platform]}  {release.archive_name(tag, platform)}")
    lines.append("f" * 64 + "  SHA256SUMS-extra.txt")
    return "\n".join(lines) + "\n"


def make_zip(path: Path, names: list[str]) -> Path:
    with zipfile.ZipFile(path, "w") as zf:
        for name in names:
            zf.writestr(name, b"")
    return path


def clean_env(**extra: str) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if k not in ("GITHUB_REPOSITORY", "GH_TOKEN", "GITHUB_TOKEN", "WINGET_TOKEN", "GITHUB_STEP_SUMMARY")}
    env.update(extra)
    return env


class TestRenderers(unittest.TestCase):
    def render(self, layout: str = "multicall", tag: str = TAG) -> tuple[dict[str, bytes], str]:
        with tempfile.TemporaryDirectory() as tmp:
            sums = Path(tmp) / "SHA256SUMS"
            sums.write_text(fake_sums(tag), encoding="ascii")
            with mock.patch.dict(os.environ, clean_env(), clear=True):
                return rp.build_artifacts(tag, sums, layout=layout)

    def test_formula_has_platform_hashes_arch_guard_and_no_windows(self):
        files, resolved = self.render("multicall")
        self.assertEqual(resolved, "multicall")
        formula = files["Formula/kiana.rb"].decode("utf-8")
        self.assertTrue(formula.startswith("class Kiana < Formula\n"))
        for needle in (
            'desc "Kiana terminal coding agent CLI"',
            f'homepage "https://github.com/{REPO}"',
            f'version "{BASE}"',
            'license "MIT"',
            "on_macos do",
            "if Hardware::CPU.arm?",
            "elsif Hardware::CPU.intel?",
            "on_linux do",
        ):
            self.assertIn(needle, formula)
        for platform in ("macos-aarch64", "macos-x86_64", "linux-x86_64"):
            url = f"https://github.com/{REPO}/releases/download/{TAG}/{release.archive_name(TAG, platform)}"
            self.assertIn(f'url "{url}"\n      sha256 "{HEX[platform]}"', formula)
        self.assertNotIn("windows", formula.lower())
        self.assertNotIn("aarch64-linux", formula)
        self.assertIn('odie "Kiana supports macOS arm64/x86_64 and Linux x86_64 only" unless', formula)
        self.assertIn('bin.install "kiana"', formula)
        self.assertIn('bin.install_symlink "kiana" => "kiana-rpc"', formula)
        self.assertIn('bin.install_symlink "kiana" => "kiana-host"', formula)
        self.assertNotIn('bin.install "kiana", "kiana-rpc", "kiana-host"', formula)
        self.assertIn('assert_equal version.to_s, shell_output("#{bin}/kiana --version").strip', formula)
        self.assertIn('assert_path_exists bin/"kiana-rpc"', formula)
        self.assertIn('assert_path_exists bin/"kiana-host"', formula)

    def test_formula_legacy_installs_three_binaries_without_symlink(self):
        files, resolved = self.render("legacy", tag="v0.1.0")
        self.assertEqual(resolved, "legacy")
        formula = files["Formula/kiana.rb"].decode("utf-8")
        self.assertIn('version "0.1.0"', formula)
        self.assertIn('bin.install "kiana", "kiana-rpc", "kiana-host"', formula)
        self.assertNotIn("install_symlink", formula)
        self.assertIn('assert_path_exists bin/"kiana-rpc"', formula)
        self.assertIn('assert_path_exists bin/"kiana-host"', formula)

    def test_formula_ruby_syntax_when_ruby_installed(self):
        if shutil.which("ruby") is None:
            self.assertIsNone(shutil.which("ruby"))
            return
        files, _ = self.render("multicall")
        with tempfile.TemporaryDirectory() as tmp:
            rb = Path(tmp) / "kiana.rb"
            rb.write_bytes(files["Formula/kiana.rb"])
            proc = subprocess.run(["ruby", "-c", str(rb)], capture_output=True, text=True)
            self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_scoop_json_uses_inner_dir_and_sha256_without_autoupdate(self):
        for layout in ("multicall", "legacy"):
            with self.subTest(layout=layout):
                files, _ = self.render(layout)
                raw = files["bucket/kiana.json"].decode("utf-8")
                data = json.loads(raw)
                self.assertEqual(data["version"], BASE)
                self.assertEqual(data["architecture"]["64bit"]["url"],
                                 f"https://github.com/{REPO}/releases/download/{TAG}/{release.archive_name(TAG, 'windows-x86_64')}")
                self.assertEqual(data["architecture"]["64bit"]["hash"], WIN_HASH)
                self.assertEqual(data["license"]["identifier"], "MIT")
                for forbidden in ("extract_dir", "checkver", "autoupdate", "persist", "depends"):
                    self.assertNotIn(forbidden, data)
                inner = f"kiana-{TAG}-windows-x86_64"
                if layout == "multicall":
                    self.assertEqual(data["bin"], [
                        [f"{inner}\\kiana.exe", "kiana"],
                        [f"{inner}\\kiana.exe", "kiana-rpc", "rpc"],
                        [f"{inner}\\kiana.exe", "kiana-host", "host"],
                    ])
                else:
                    self.assertEqual(data["bin"], [
                        f"{inner}\\kiana.exe",
                        f"{inner}\\kiana-rpc.exe",
                        f"{inner}\\kiana-host.exe",
                    ])
                if shutil.which("jq"):
                    proc = subprocess.run(["jq", "-e", ".version", "-"], input=raw.encode("utf-8"), capture_output=True)
                    self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_winget_three_files_and_target_paths(self):
        files, _ = self.render("multicall")
        rels = rp.winget_target_relpaths(BASE)
        self.assertEqual(len(rels), 3)
        self.assertTrue(all(r.startswith("manifests/s/Shirosoralumie648/Kiana/0.2.0/") for r in rels))
        version_name = "Shirosoralumie648.Kiana.yaml"
        installer_name = "Shirosoralumie648.Kiana.installer.yaml"
        locale_name = "Shirosoralumie648.Kiana.locale.en-US.yaml"
        self.assertEqual(sorted(Path(r).name for r in rels), sorted([version_name, installer_name, locale_name]))
        for rel in rels:
            raw = files["winget/" + rel]
            text = raw.decode("utf-8")
            self.assertFalse(raw.startswith(b"\xef\xbb\xbf"))
            self.assertNotIn("\r", text)
            self.assertNotIn("\t", text)
            self.assertTrue(text.endswith("\n") and not text.endswith("\n\n"))
            self.assertTrue(text.isascii())
            self.assertIn(f"PackageVersion: {BASE}", text)
            self.assertIn("PackageIdentifier: Shirosoralumie648.Kiana", text)
            self.assertIn("ManifestVersion: 1.10.0", text)
        win_yaml = files["winget/" + rels[1]].decode("utf-8")
        self.assertIn("InstallerType: zip", win_yaml)
        self.assertIn("NestedInstallerType: portable", win_yaml)
        self.assertIn("  - Architecture: x64", win_yaml)
        self.assertIn(f"    InstallerUrl: https://github.com/{REPO}/releases/download/{TAG}/{release.archive_name(TAG, 'windows-x86_64')}", win_yaml)
        self.assertRegex(win_yaml, rf"    InstallerSha256: {WIN_HASH}")
        self.assertIn(f"      - RelativeFilePath: 'kiana-{TAG}-windows-x86_64\\kiana.exe'", win_yaml)
        self.assertEqual(win_yaml.count("PortableCommandAlias:"), 1)
        self.assertIn("PortableCommandAlias: kiana", win_yaml)
        self.assertNotIn("kiana-rpc", win_yaml)
        self.assertNotIn("kiana-host", win_yaml)
        try:
            import yaml  # type: ignore
        except ImportError:
            return
        for rel in rels:
            parsed = yaml.safe_load(files["winget/" + rel].decode("utf-8"))
            self.assertEqual(str(parsed["PackageVersion"]), BASE)

    def test_output_refuses_to_overlap_sums_directory(self):
        with tempfile.TemporaryDirectory() as tmp:
            sums_dir = Path(tmp) / "sums"
            sums_dir.mkdir()
            sums = sums_dir / "SHA256SUMS"
            sums.write_text(fake_sums(), encoding="ascii")
            before = sorted(p.name for p in sums_dir.iterdir())
            files, _ = rp.build_artifacts(TAG, sums, layout="multicall")
            for out in (sums_dir, sums_dir / "out", Path(tmp)):
                with self.assertRaises(ValueError):
                    rp.write_output_files(files, out, sums)
            self.assertEqual(sorted(p.name for p in sums_dir.iterdir()), before)
            self.assertFalse((sums_dir / "out").exists())

    def test_cli_generate_writes_files_and_rejects_overlap(self):
        with tempfile.TemporaryDirectory() as tmp:
            sums_dir = Path(tmp) / "sums"
            sums_dir.mkdir()
            sums = sums_dir / "SHA256SUMS"
            sums.write_text(fake_sums(), encoding="ascii")
            out = Path(tmp) / "out"
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                rc = rp.main(["generate", "--tag", TAG, "--checksums", str(sums), "--out", str(sums_dir / "sub"), "--layout", "multicall"])
            self.assertEqual(rc, 2)
            self.assertFalse((sums_dir / "sub").exists())
            rc = rp.main(["generate", "--tag", TAG, "--checksums", str(sums), "--out", str(out), "--layout", "multicall"])
            self.assertEqual(rc, 0)
            self.assertTrue((out / "Formula/kiana.rb").is_file())
            self.assertTrue((out / "bucket/kiana.json").is_file())
            rc = rp.main(["generate", "--tag", "not-a-tag", "--checksums", str(sums), "--out", str(Path(tmp) / "bad")])
            self.assertEqual(rc, 2)
            self.assertFalse((Path(tmp) / "bad").exists())


class TestGenerateValidation(unittest.TestCase):
    def test_cli_hashes_requires_all_four_platform_archives(self):
        with tempfile.TemporaryDirectory() as tmp:
            sums = Path(tmp) / "SHA256SUMS"
            sums.write_text(fake_sums(), encoding="ascii")
            self.assertEqual(rp.cli_hashes(sums, TAG), HEX)
            for platform in release.PLATFORMS:
                missing = Path(tmp) / f"missing-{platform}"
                lines = [line for line in fake_sums().splitlines() if release.archive_name(TAG, platform) not in line]
                missing.write_text("\n".join(lines) + "\n", encoding="ascii")
                with self.assertRaises(ValueError) as ctx:
                    rp.cli_hashes(missing, TAG)
                self.assertIn(release.archive_name(TAG, platform), str(ctx.exception))
            # Uppercase hex in SHA256SUMS is normalized to lowercase by read_checksums.
            upper_lines = ["  ".join([line.split("  ", 1)[0].upper(), line.split("  ", 1)[1]]) for line in fake_sums().splitlines()]
            upper = Path(tmp) / "upper"
            upper.write_text("\n".join(upper_lines) + "\n", encoding="ascii")
            self.assertEqual(rp.cli_hashes(upper, TAG), HEX)
            empty = Path(tmp) / "empty"
            empty.write_text("", encoding="ascii")
            with self.assertRaises(ValueError):
                rp.cli_hashes(empty, TAG)
            bad = Path(tmp) / "bad"
            bad.write_text("zzzz  kiana-v0.2.0-linux-x86_64.tar.gz\n", encoding="ascii")
            with self.assertRaises(ValueError):
                rp.cli_hashes(bad, TAG)

    def test_extra_files_and_prerelease_tags_allowed(self):
        tag = "v1.2.3-rc.1"
        with tempfile.TemporaryDirectory() as tmp:
            sums = Path(tmp) / "SHA256SUMS"
            sums.write_text(fake_sums(tag) + "a" * 64 + "  kiana-vscode-1.2.3.vsix\n", encoding="ascii")
            self.assertEqual(rp.release.version(tag), "1.2.3")
            self.assertEqual(set(rp.cli_hashes(sums, tag)), set(release.PLATFORMS))

# Verified against the real v0.1.0 release asset SHA256SUMS (sha256 of SHA256SUMS itself:
# 5c99e90b4961327b34547a277cb5ad7e198210c3bdf7063bb2221a6aafe5943e).
V010_SHA256 = {
    "macos-aarch64": "504336ae2c2959de04ac134754b4835890b559fe3ed3f4c9f94d8a8cc207e0ca",
    "macos-x86_64": "38b285998cdde3bd14348bea6bb4fcdb349c5e9e63ce6cf5d51f66ea998d1a77",
    "linux-x86_64": "e48cc5b88d075c8ce2ab4739adb3f6e13b9983f10a115e9be5e198b8ff40cd62",
    "windows-x86_64": "1d48b45362f20098f98c8a9211412fa86e315c40e6a7e2499aed3d2e78020b2a",
}


def v010_sums_text() -> str:
    return "".join(f"{V010_SHA256[p]}  {release.archive_name('v0.1.0', p)}\n" for p in release.PLATFORMS)


def assert_seed_manifests(testcase: unittest.TestCase, root: Path) -> None:
    formula = (root / "Formula/kiana.rb").read_text(encoding="utf-8")
    scoop_text = (root / "bucket/kiana.json").read_text(encoding="utf-8")
    scoop = json.loads(scoop_text)
    testcase.assertEqual(scoop.get("version"), "0.1.0")
    testcase.assertIn('version "0.1.0"', formula)
    testcase.assertIn('  version "0.1.0"\n', formula)
    testcase.assertIn('    bin.install "kiana", "kiana-rpc", "kiana-host"', formula)
    testcase.assertNotIn("install_symlink", formula)
    urls = re.findall(r'url "([^"]+)"\n      sha256 "([0-9a-f]{64})"', formula)
    expected_urls = {}
    for platform in ("macos-aarch64", "macos-x86_64", "linux-x86_64"):
        url = f"https://github.com/{REPO}/releases/download/v0.1.0/{release.archive_name('v0.1.0', platform)}"
        expected_urls[url] = V010_SHA256[platform]
    testcase.assertEqual(len(urls), 3)
    testcase.assertEqual(dict(urls), expected_urls)
    win_url = f"https://github.com/{REPO}/releases/download/v0.1.0/{release.archive_name('v0.1.0', 'windows-x86_64')}"
    testcase.assertEqual(scoop["architecture"]["64bit"]["url"], win_url)
    testcase.assertEqual(scoop["architecture"]["64bit"]["hash"], V010_SHA256["windows-x86_64"])
    inner = "kiana-v0.1.0-windows-x86_64"
    testcase.assertEqual(scoop["bin"], [f"{inner}\\kiana.exe", f"{inner}\\kiana-rpc.exe", f"{inner}\\kiana-host.exe"])
    testcase.assertEqual(scoop_text, json.dumps(scoop, indent=2, ensure_ascii=True) + "\n")


class TestSeedManifests(unittest.TestCase):
    def test_seeds_in_repository_are_valid_and_paired(self):
        assert_seed_manifests(self, ROOT)

    def test_seeds_regenerate_byte_identical_from_v010_sums(self):
        with tempfile.TemporaryDirectory() as tmp:
            sums = Path(tmp) / "SHA256SUMS"
            sums.write_text(v010_sums_text(), encoding="ascii")
            with mock.patch.dict(os.environ, clean_env(), clear=True):
                files, resolved = rp.build_artifacts("v0.1.0", sums, layout="legacy")
            self.assertEqual(resolved, "legacy")
            self.assertEqual(files["Formula/kiana.rb"], (ROOT / "Formula/kiana.rb").read_bytes())
            self.assertEqual(files["bucket/kiana.json"], (ROOT / "bucket/kiana.json").read_bytes())

    def test_seed_validator_rejects_swapped_hashes_or_urls(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for rel in ("Formula/kiana.rb", "bucket/kiana.json"):
                dest = root / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / rel, dest)
            formula_path = root / "Formula/kiana.rb"
            orig = formula_path.read_text(encoding="utf-8")
            swapped = orig.replace(V010_SHA256["macos-aarch64"], "x" * 64).replace(
                V010_SHA256["macos-x86_64"], V010_SHA256["macos-aarch64"]).replace(
                "x" * 64, V010_SHA256["macos-x86_64"])
            self.assertNotEqual(swapped, orig)
            formula_path.write_text(swapped, encoding="utf-8")
            with self.assertRaises(AssertionError):
                assert_seed_manifests(self, root)
            formula_path.write_text(orig, encoding="utf-8")
            scoop_path = root / "bucket/kiana.json"
            bad_scoop = json.loads(scoop_path.read_text(encoding="utf-8"))
            bad_scoop["architecture"]["64bit"]["hash"], bad_scoop["version"] = "0" * 64, "0.1.0"
            scoop_path.write_text(json.dumps(bad_scoop, indent=2) + "\n", encoding="utf-8")
            with self.assertRaises(AssertionError):
                assert_seed_manifests(self, root)
            # Scoop shim target (bin) tamper: pointing kiana at wrong entry must fail exact bin check.
            scoop_orig = json.loads((ROOT / "bucket/kiana.json").read_text(encoding="utf-8"))
            bad_bin = copy.deepcopy(scoop_orig)
            bad_bin["bin"] = ["wrong\\kiana.exe"]
            scoop_path.write_text(json.dumps(bad_bin, indent=2) + "\n", encoding="utf-8")
            with self.assertRaises(AssertionError):
                assert_seed_manifests(self, root)
            # Scoop URL pointing to a different tag while version field still says 0.1.0 must fail.
            bad_url = copy.deepcopy(scoop_orig)
            bad_url["architecture"]["64bit"]["url"] = bad_url["architecture"]["64bit"]["url"].replace("v0.1.0", "v9.9.9")
            scoop_path.write_text(json.dumps(bad_url, indent=2) + "\n", encoding="utf-8")
            with self.assertRaises(AssertionError):
                assert_seed_manifests(self, root)


class TestLayoutResolution(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)
        self.sums = self.dir / "SHA256SUMS"
        self.sums.write_text(fake_sums(), encoding="ascii")
        inner = f"kiana-{TAG}-windows-x86_64"

        multicall_zip = make_zip(self.dir / "multi.zip", [f"{inner}/kiana.exe", f"{inner}/KIANA-MULTICALL"])
        legacy_zip = make_zip(self.dir / "legacy.zip", [f"{inner}/kiana.exe", f"{inner}/kiana-rpc.exe", f"{inner}/kiana-host.exe"])
        broken_zip = make_zip(self.dir / "broken.zip", [f"{inner}/readme.txt"])
        self.zips = {"multicall": multicall_zip, "legacy": legacy_zip, "broken": broken_zip}
        self.inner = inner

    def test_detect_zip_layout(self):
        self.assertEqual(rp.detect_zip_layout(self.zips["multicall"]), "multicall")
        self.assertEqual(rp.detect_zip_layout(self.zips["legacy"]), "legacy")
        with self.assertRaises(ValueError):
            rp.detect_zip_layout(self.zips["broken"])
        not_zip = self.dir / "not.zip"
        not_zip.write_bytes(b"not a zip")
        with self.assertRaises(ValueError):
            rp.detect_zip_layout(not_zip)

    def test_explicit_layout_never_touches_zip_or_network(self):
        with mock.patch.object(rp, "detect_zip_layout", side_effect=AssertionError("must not read zip")), \
                mock.patch.object(rp, "_http_text", side_effect=AssertionError("must not fetch")):
            self.assertEqual(rp.resolve_layout(TAG, self.sums, layout="legacy"), "legacy")
            self.assertEqual(rp.resolve_layout(TAG, self.sums, layout="multicall", zip_path=self.zips["broken"]), "multicall")

    def test_auto_prefers_explicit_zip_then_sibling_windows_zip(self):
        sibling = self.sums.parent / release.archive_name(TAG, "windows-x86_64")
        shutil.copyfile(self.zips["legacy"], sibling)
        with mock.patch.object(rp, "_http_text", side_effect=AssertionError("local zip available")), \
                mock.patch.object(rp, "_fetch_tag_layout_source", side_effect=AssertionError("local zip available")):
            self.assertEqual(rp.resolve_layout(TAG, self.sums), "legacy")
        self.assertEqual(rp.resolve_layout(TAG, self.sums, zip_path=self.zips["multicall"]), "multicall")
        sibling.unlink()
        self.assertEqual(rp.resolve_layout(TAG, self.sums, zip_path=self.zips["multicall"]), "multicall")

    def test_auto_falls_back_to_tag_checker_source(self):
        multi_source = 'MULTICALL_MARKER = "KIANA-MULTICALL"\nBINARIES = ("kiana",)\n'
        legacy_source = 'BINARIES = ("kiana", "kiana-rpc", "kiana-host")\n'
        with mock.patch.object(rp, "_fetch_tag_layout_source", return_value=multi_source) as fetch:
            self.assertEqual(rp.resolve_layout(TAG, self.sums), "multicall")
            self.assertEqual(fetch.call_args[0][1], TAG)
        with mock.patch.object(rp, "_fetch_tag_layout_source", return_value=legacy_source):
            self.assertEqual(rp.resolve_layout(TAG, self.sums), "legacy")
        with mock.patch.object(rp, "_fetch_tag_layout_source", return_value="nothing"):
            with self.assertRaises(ValueError):
                rp.resolve_layout(TAG, self.sums)


from urllib import parse as urllib_parse


def git_blob_sha(raw: bytes) -> str:
    return hashlib.sha1(b"blob " + str(len(raw)).encode("ascii") + b"\0" + raw).hexdigest()


class _FakeHttpResponse:
    def __init__(self, status: int, body: bytes):
        self.status = status
        self._body = body

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False

    def read(self):
        return self._body


def _real_api_via_fake(fake: FakeGitHub, req, timeout=30):
    """Bridge real urllib requests into FakeGitHub so _http_json's HTTP layer is exercised."""
    url = req.full_url
    parts = urllib_parse.urlsplit(url)
    if parts.netloc != "api.github.com":
        raise AssertionError(f"unexpected non-API url: {url}")
    payload = None
    if req.data is not None:
        payload = json.loads(req.data.decode("utf-8"))
    token = (req.headers.get("Authorization") or "").removeprefix("Bearer ") or None
    status, data = fake(req.get_method(), url, token=token, payload=payload, timeout=timeout)
    return _FakeHttpResponse(status, json.dumps(data).encode("utf-8"))


class FakeGitHub:
    """Stateful in-memory subset of the GitHub REST + Git Data + Pulls APIs."""

    def __init__(self, login: str = "tester"):
        self.login = login
        self.repos: dict[str, dict] = {}
        self.pulls: list[dict] = []
        self.calls: list[tuple[str, str, object, str | None]] = []
        self.commit_payloads: list[tuple[str, dict]] = []
        self.tree_payloads: list[tuple[str, dict]] = []
        self.conflict_ref_creates = 0
        self.conflict_ref_updates = 0
        self.fail_all = False
        self.fail_paths: dict[str, rp.GitHubApiError] = {}
        self.fail_post_pulls: rp.GitHubApiError | None = None
        self.create_pr_on_failed_post = False
        self._next_commit = 0
        self._next_tree = 0
        self._next_pr = 100
        self.ensure_repo("microsoft/winget-pkgs")
        self.ensure_repo(REPO)

    def ensure_repo(self, full_name: str, default_branch: str = "master") -> None:
        if full_name in self.repos:
            return
        self.repos[full_name] = {
            "default_branch": default_branch, "refs": {}, "commits": {}, "trees": {}, "blobs": {},
            "fork": False, "parent": None,
        }
        self.set_branch_file(full_name, default_branch, "README.md", b"initial\n", parents=[])

    def make_fork(self, upstream_full: str, fork_full: str) -> None:
        src = self.repos[upstream_full]
        # Real GitHub forks share the git object network with upstream.
        self.repos[fork_full] = {
            "default_branch": src["default_branch"],
            "refs": dict(src["refs"]),
            "commits": src["commits"],
            "trees": src["trees"],
            "blobs": src["blobs"],
            "fork": True,
            "parent": {"full_name": upstream_full},
        }

    def _put_tree(self, full_name: str, mapping: dict[str, str]) -> str:
        self._next_tree += 1
        sha = f"tree{self._next_tree:08d}"
        self.repos[full_name]["trees"][sha] = dict(mapping)
        return sha

    def _put_commit(self, full_name: str, message: str, tree_sha: str, parents: list[str]) -> str:
        self._next_commit += 1
        sha = f"commit{self._next_commit:08d}"
        self.repos[full_name]["commits"][sha] = {"message": message, "tree": tree_sha, "parents": list(parents)}
        return sha

    def set_branch_file(self, full_name: str, branch: str, path: str, raw: bytes, parents: list[str] | None = None) -> str:
        repo = self.repos[full_name]
        head = repo["refs"].get(branch)
        base_tree = repo["commits"][head]["tree"] if head else None
        mapping = dict(repo["trees"][base_tree]) if base_tree else {}
        bsha = git_blob_sha(raw)
        repo["blobs"][bsha] = raw
        mapping[path] = bsha
        tree_sha = self._put_tree(full_name, mapping)
        if parents is None:
            parents = [head] if head else []
        commit_sha = self._put_commit(full_name, f"update {path}", tree_sha, parents)
        repo["refs"][branch] = commit_sha
        return commit_sha

    def read_branch_files(self, full_name: str, branch: str) -> dict[str, bytes]:
        repo = self.repos[full_name]
        head = repo["refs"][branch]
        tree_sha = repo["commits"][head]["tree"]
        return {p: repo["blobs"][b] for p, b in repo["trees"][tree_sha].items()}

    def remove_branch_file(self, full_name: str, branch: str, path: str) -> None:
        repo = self.repos[full_name]
        head = repo["refs"][branch]
        mapping = dict(repo["trees"][repo["commits"][head]["tree"]])
        del mapping[path]
        tree_sha = self._put_tree(full_name, mapping)
        repo["refs"][branch] = self._put_commit(full_name, f"remove {path}", tree_sha, [head])

    def __call__(self, method: str, url: str, token: str | None = None, payload: object = None, timeout: int = 30):
        parts = urllib_parse.urlsplit(url)
        if parts.scheme != "https" or parts.netloc != "api.github.com":
            raise AssertionError(f"unexpected non-API URL: {url}")
        self.calls.append((method, parts.path + (("?" + parts.query) if parts.query else ""), payload, token))
        query = {k: v[0] for k, v in urllib_parse.parse_qs(parts.query).items()}
        path = parts.path
        if self.fail_all:
            raise rp.GitHubApiError(500, f"simulated outage token={token}")
        for prefix, err in self.fail_paths.items():
            if prefix in path:
                raise err

        def body() -> dict:
            assert isinstance(payload, dict), f"{method} {path} expected dict payload, got {payload!r}"
            return payload

        if method == "GET" and path == "/user":
            return 200, {"login": self.login}

        assert path.startswith("/repos/"), path
        rest = path[len("/repos/"):]
        if method == "POST" and rest == "microsoft/winget-pkgs/forks":
            fork_name = f"{self.login}/winget-pkgs"
            self.make_fork("microsoft/winget-pkgs", fork_name)
            return 202, {"full_name": fork_name}

        bits = rest.split("/")
        full_name = "/".join(bits[:2])
        if full_name not in self.repos:
            raise rp.GitHubApiError(404, "Not Found repository")
        repo = self.repos[full_name]
        sub = "/".join(bits[2:])

        if method == "GET" and not sub:
            return 200, {
                "full_name": full_name, "default_branch": repo["default_branch"],
                "fork": repo.get("fork", False), "parent": repo.get("parent"),
            }

        if sub.startswith("git/ref/heads/") and method == "GET":
            branch = urllib_parse.unquote(sub[len("git/ref/heads/"):])
            if branch not in repo["refs"]:
                raise rp.GitHubApiError(404, "Not Found ref")
            return 200, {"ref": f"refs/heads/{branch}", "object": {"sha": repo["refs"][branch]}}

        if sub.startswith("git/commits/") and method == "GET":
            sha = sub[len("git/commits/"):]
            if sha not in repo["commits"]:
                raise rp.GitHubApiError(404, "Not Found commit")
            c = repo["commits"][sha]
            return 200, {"sha": sha, "message": c["message"], "tree": {"sha": c["tree"]}, "parents": [{"sha": p} for p in c["parents"]]}

        if sub.startswith("git/trees/") and method == "GET":
            sha = sub[len("git/trees/"):]
            if sha not in repo["trees"]:
                raise rp.GitHubApiError(404, "Not Found tree")
            entries = [{"path": p, "type": "blob", "mode": "100644", "sha": b} for p, b in sorted(repo["trees"][sha].items())]
            return 200, {"sha": sha, "tree": entries, "truncated": False}

        if sub.startswith("git/blobs/") and method == "GET":
            sha = sub[len("git/blobs/"):]
            if sha not in repo["blobs"]:
                raise rp.GitHubApiError(404, "Not Found blob")
            raw = repo["blobs"][sha]
            return 200, {"sha": sha, "encoding": "base64", "content": base64.b64encode(raw).decode("ascii")}

        if sub == "git/blobs" and method == "POST":
            p = body()
            assert "content" in p and isinstance(p["content"], str), "blob payload requires string content"
            raw = base64.b64decode(p["content"], validate=True) if p.get("encoding") == "base64" else p["content"].encode("utf-8")
            sha = git_blob_sha(raw)
            repo["blobs"][sha] = raw
            return 201, {"sha": sha}

        if sub == "git/trees" and method == "POST":
            p = body()
            assert "tree" in p and isinstance(p["tree"], list), "tree payload requires tree list"
            assert "base_tree" in p, "tree payload must explicitly include base_tree (None only for orphan branches)"
            if p["base_tree"] is None:
                mapping = {}
            else:
                assert isinstance(p["base_tree"], str) and p["base_tree"] in repo["trees"], (
                    f"base_tree {p['base_tree']!r} is not a known tree in {full_name}"
                )
                mapping = dict(repo["trees"][p["base_tree"]])
            for item in p["tree"]:
                if item.get("sha") is None:
                    mapping.pop(item["path"], None)
                else:
                    assert item["sha"] in repo["blobs"], f"unknown blob sha {item['sha']!r}"
                    mapping[item["path"]] = item["sha"]
            self.tree_payloads.append((full_name, dict(p)))
            sha = self._put_tree(full_name, mapping)
            return 201, {"sha": sha}

        if sub == "git/commits" and method == "POST":
            p = body()
            assert "tree" in p and isinstance(p["tree"], str) and p["tree"] in repo["trees"], "commit requires known tree sha"
            assert "parents" in p and isinstance(p["parents"], list), "commit payload must include explicit parents list"
            for parent in p["parents"]:
                assert isinstance(parent, str) and parent in repo["commits"], f"unknown parent commit {parent!r}"
            self.commit_payloads.append((full_name, dict(p)))
            sha = self._put_commit(full_name, p["message"], p["tree"], p["parents"])
            return 201, {"sha": sha}

        if sub == "git/refs" and method == "POST":
            p = body()
            ref = p["ref"]
            assert ref.startswith("refs/heads/")
            branch = ref[len("refs/heads/"):]
            assert isinstance(p.get("sha"), str) and p["sha"] in repo["commits"], "ref target must be a known commit"
            assert "force" not in p, "POST /git/refs must not carry force"
            if self.conflict_ref_creates > 0:
                self.conflict_ref_creates -= 1
                raise rp.GitHubApiError(422, "Reference update failed")
            if branch in repo["refs"]:
                raise rp.GitHubApiError(422, "Reference already exists")
            repo["refs"][branch] = p["sha"]
            return 201, {"ref": ref, "object": {"sha": p["sha"]}}

        if sub.startswith("git/refs/heads/") and method == "PATCH":
            branch = urllib_parse.unquote(sub[len("git/refs/heads/"):])
            p = body()
            assert p.get("force") is False or p.get("force") is True, "PATCH ref must specify boolean force explicitly"
            assert isinstance(p.get("sha"), str) and p["sha"] in repo["commits"], "ref target must be a known commit"
            if self.conflict_ref_updates > 0:
                self.conflict_ref_updates -= 1
                raise rp.GitHubApiError(409, "Conflict updating ref")
            if branch not in repo["refs"]:
                raise rp.GitHubApiError(422, "Reference does not exist")
            repo["refs"][branch] = p["sha"]
            return 200, {"ref": f"refs/heads/{branch}", "object": {"sha": p["sha"]}}

        if sub.startswith("contents/") and method == "GET":
            rel_path = urllib_parse.unquote(sub[len("contents/"):])
            ref = query.get("ref", repo["default_branch"])
            branch = ref[len("refs/heads/"):] if ref.startswith("refs/heads/") else ref
            if branch not in repo["refs"]:
                raise rp.GitHubApiError(404, "Not Found branch")
            tree_sha = repo["commits"][repo["refs"][branch]]["tree"]
            mapping = repo["trees"][tree_sha]
            if rel_path in mapping:
                bsha = mapping[rel_path]
                raw = repo["blobs"][bsha]
                return 200, {"type": "file", "path": rel_path, "sha": bsha, "encoding": "base64", "content": base64.b64encode(raw).decode("ascii")}
            prefix = rel_path.rstrip("/") + "/"
            children = [p for p in mapping if p.startswith(prefix)]
            if children:
                return 200, [{"type": "file", "path": p, "name": p[len(prefix):]} for p in children]
            raise rp.GitHubApiError(404, "Not Found contents")

        if sub == "pulls" and method == "GET":
            state = query.get("state", "open")
            head = query.get("head")
            out = []
            for pr in self.pulls:
                if state != "all" and pr["state"] != state:
                    continue
                if head is not None and pr["head"]["label"] != head:
                    continue
                out.append(pr)
            return 200, out

        if sub == "pulls" and method == "POST":
            p = body()
            if self.fail_post_pulls is not None:
                if self.create_pr_on_failed_post:
                    self._append_pr(p)
                raise self.fail_post_pulls
            pr = self._append_pr(p)
            return 201, pr

        raise AssertionError(f"unhandled fake GitHub route: {method} {path}")

    def _append_pr(self, p: dict) -> dict:
        self._next_pr += 1
        owner_branch = p["head"]
        branch = owner_branch.split(":", 1)[1]
        pr = {
            "number": self._next_pr,
            "state": "open",
            "html_url": f"https://github.com/microsoft/winget-pkgs/pull/{self._next_pr}",
            "title": p["title"],
            "head": {"label": owner_branch, "ref": branch},
            "base": {"ref": p["base"]},
        }
        self.pulls.append(pr)
        return pr

    def mutating_calls(self) -> list[tuple[str, str, object, str | None]]:
        return [c for c in self.calls if c[0] not in ("GET", "HEAD")]


class _PublishBase(unittest.TestCase):
    def setUp(self):
        self._real_http_json = rp._http_json
        self._real_http_text = rp._http_text
        self._real_urlopen = rp.urllib_request.urlopen
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)
        self.fake = FakeGitHub()
        patcher = mock.patch.object(rp, "_http_json", side_effect=self.fake)
        patcher.start()
        self.addCleanup(patcher.stop)
        sleeper = mock.patch.object(rp, "_sleep", return_value=None)
        self.sleep_mock = sleeper.start()
        self.addCleanup(sleeper.stop)
        net = mock.patch.object(rp.urllib_request, "urlopen", side_effect=AssertionError("real network forbidden in unit tests"))
        net.start()
        self.addCleanup(net.stop)

    def make_manifests(self, tag: str = TAG, layout: str = "legacy", subdir: str = "manifests") -> Path:
        sums_dir = self.dir / f"sums-{subdir}"
        sums_dir.mkdir(parents=True, exist_ok=True)
        sums = sums_dir / "SHA256SUMS"
        sums.write_text(fake_sums(tag), encoding="ascii")
        files, _ = rp.build_artifacts(tag, sums, layout=layout)
        out = self.dir / subdir
        rp.write_output_files(files, out, sums)
        return out

    def run_cli(self, argv: list[str], env: dict[str, str] | None = None) -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        e = clean_env(**(env or {}))
        with mock.patch.dict(os.environ, e, clear=True), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = rp.main(argv)
        return rc, out.getvalue(), err.getvalue()



class HomebrewSandbox:
    """Isolated local git + stub brew environment for executing the Homebrew block."""

    def __init__(self, testcase: unittest.TestCase, seeded: bool = True, block: str = CANONICAL_HOMEBREW_BLOCK):
        self.testcase = testcase
        self.block = block
        self.tmp = tempfile.TemporaryDirectory(prefix="kiana-brew-test-")
        testcase.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        self.brew_repo = self.root / "brew"
        self.brew_repo.mkdir()
        self.stub = self.root / "stub"
        self.stub.mkdir()
        self.bare = self.root / "bare.git"
        self.git_raw("init", "--bare", "-b", "master", str(self.bare))
        self.work = self.root / "work"
        self.env = {
            "PATH": f"{self.stub}:{os.environ.get('PATH', '/usr/bin:/bin')}",
            "HOME": str(self.home),
            "GIT_CONFIG_GLOBAL": str(self.root / "gitconfig"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_TERMINAL_PROMPT": "0",
        }
        self.git_raw("clone", str(self.bare), str(self.work))
        (self.work / "Formula").mkdir()
        (self.work / "Formula" / "kiana.rb").write_text('class Kiana < Formula\n  version "0.1.0"\nend\n', encoding="utf-8")
        self._commit_work("master seed")
        self.git("fetch", str(self.work), "+refs/heads/master:refs/heads/master", cwd=self.bare)
        if seeded:
            self._seed_packages("0.2.0")
        cfg = self.root / "gitconfig"
        cfg.write_text(
            f'[url "file://{self.bare}"]\n\tinsteadOf = https://github.com/shirosoralumie648/kiana.git\n'
            '[user]\n\tname = Test\n\temail = test@example.com\n'
            '[protocol "file"]\n\tallow = always\n',
            encoding="utf-8",
        )
        self.brew_log = self.root / "brew.log"
        self.marker = self.root / "installed-marker"
        stub_brew = self.stub / "brew"
        stub_brew.write_text(f"""#!/usr/bin/env bash
echo "$@" >> "{self.brew_log}"
cmd="$1"
if [ "$cmd" = "--repository" ]; then
  echo "{self.brew_repo}"
  exit 0
fi
if [ "$cmd" = "trust" ]; then
  if [ -f "{self.root}/trust-fails" ]; then exit 1; fi
  exit 0
fi
if [ "$cmd" = "list" ]; then
  if [ -f "{self.marker}" ]; then exit 0; else exit 1; fi
fi
if [ "$cmd" = "install" ]; then
  if [ -f "{self.root}/install-fails" ]; then exit 1; fi
  touch "{self.marker}"
  exit 0
fi
if [ "$cmd" = "upgrade" ]; then
  if [ -f "{self.marker}" ] && [ ! -f "{self.root}/upgrade-fails" ]; then echo "upgraded" >> "{self.root}/upgrade.log"; exit 0; fi
  exit 1
fi
exit 0
""", encoding="utf-8")
        stub_brew.chmod(0o755)

    def git_raw(self, *args, cwd=None, check=True):
        env = dict(os.environ)
        for k in ("http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "all_proxy"):
            env.pop(k, None)
        env["GIT_CONFIG_NOSYSTEM"] = "1"
        env["GIT_TERMINAL_PROMPT"] = "0"
        proc = subprocess.run(["git", *[str(a) for a in args]], cwd=cwd, env=env, capture_output=True, text=True, timeout=60)
        if check and proc.returncode != 0:
            raise AssertionError(f"git {args} failed ({proc.returncode}): {proc.stderr}")
        return proc

    def git(self, *args, cwd=None, check=True):
        proc = subprocess.run(["git", *[str(a) for a in args]], cwd=cwd, env=self.env, capture_output=True, text=True, timeout=60)
        if check and proc.returncode != 0:
            raise AssertionError(f"git {args} failed ({proc.returncode}): {proc.stderr}\n{proc.stdout}")
        return proc

    def _commit_work(self, msg: str) -> None:
        self.git("add", ".", cwd=self.work)
        self.git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-m", msg, cwd=self.work)

    def _seed_packages(self, ver: str) -> None:
        self.git("checkout", "--orphan", "packages", cwd=self.work)
        self.git("rm", "-rf", ".", cwd=self.work)
        (self.work / "Formula").mkdir(exist_ok=True)
        (self.work / "Formula" / "kiana.rb").write_text(f'class Kiana < Formula\n  version "{ver}"\nend\n', encoding="utf-8")
        self._commit_work(f"packages {ver}")
        # Fetch into bare (not push) so this helper never issues a push command.
        self.git("fetch", str(self.work), "+refs/heads/packages:refs/heads/packages", cwd=self.bare)
        self.git("checkout", "master", cwd=self.work)

    def advance_packages(self, ver: str) -> None:
        self.git("checkout", "packages", cwd=self.work)
        (self.work / "Formula/kiana.rb").write_text(f'class Kiana < Formula\n  version "{ver}"\nend\n', encoding="utf-8")
        self._commit_work(f"packages {ver}")
        self.git("fetch", str(self.work), "+refs/heads/packages:refs/heads/packages", cwd=self.bare)
        self.git("checkout", "master", cwd=self.work)

    def tap_dir(self) -> Path:
        return self.brew_repo / "Library/Taps/shirosoralumie648/homebrew-kiana"

    def run_block(self, block: str | None = None, cwd: Path | None = None):
        text = self.block if block is None else block
        check = subprocess.run(["bash", "--noprofile", "--norc", "-n"], input=text, env=self.env,
                               capture_output=True, text=True, timeout=30)
        self.testcase.assertEqual(check.returncode, 0, f"bash -n failed: {check.stderr}")
        return subprocess.run(["bash", "--noprofile", "--norc", "-c", text], cwd=cwd, env=self.env,
                              capture_output=True, text=True, timeout=90)


    def logs(self) -> list[str]:
        if not self.brew_log.exists():
            return []
        return self.brew_log.read_text(encoding="utf-8").splitlines()

    def brew_install_count(self) -> int:
        return sum(1 for line in self.logs() if line.startswith("install "))

    def brew_upgrade_count(self) -> int:
        return sum(1 for line in self.logs() if line.startswith("upgrade "))

    def formula_text(self) -> str:
        return (self.tap_dir() / "Formula/kiana.rb").read_text(encoding="utf-8")

    def backups(self) -> list[Path]:
        return sorted(self.tap_dir().parent.glob("homebrew-kiana.backup.*"))


class TestHomebrewBlockBehavior(unittest.TestCase):
    def sandbox(self, seeded: bool = True, block: str = CANONICAL_HOMEBREW_BLOCK) -> HomebrewSandbox:
        return HomebrewSandbox(self, seeded=seeded, block=block)

    def assert_on_packages(self, env: HomebrewSandbox) -> None:
        tap = env.tap_dir()
        self.assertEqual(env.git("rev-parse", "--abbrev-ref", "HEAD", cwd=tap).stdout.strip(), "packages")
        self.assertEqual(env.git("symbolic-ref", "refs/remotes/origin/HEAD", cwd=tap).stdout.strip(),
                         "refs/remotes/origin/packages")
        self.assertEqual(env.git("rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}", cwd=tap).stdout.strip(),
                         "origin/packages")

    def test_block_text_safety_and_quoted_arguments(self):
        for bad in ("<", "&", "rm -rf", "brew untap", "git remote set-head origin --auto"):
            self.assertNotIn(bad, CANONICAL_HOMEBREW_BLOCK)
        self.assertIn("brew upgrade shirosoralumie648/kiana/kiana || exit 1", CANONICAL_HOMEBREW_BLOCK)
        self.assertIn("brew install shirosoralumie648/kiana/kiana || exit 1", CANONICAL_HOMEBREW_BLOCK)
        # Every git fetch/clone/checkout failure must abort via explicit || exit 1, not rely on set -e.
        for needle in ("git clone --branch packages --single-branch \"$REPO_URL\" \"$TAP_DIR\" || exit 1",
                       "git -C \"$TAP_DIR\" fetch origin '+refs/heads/packages:refs/remotes/origin/packages' || exit 1"):
            self.assertIn(needle, CANONICAL_HOMEBREW_BLOCK)

    def test_fresh_install_and_upgrade_rerun(self):
        env = self.sandbox()
        r = env.run_block()
        self.assertEqual(r.returncode, 0, r.stderr + r.stdout)
        self.assert_on_packages(env)
        self.assertIn('0.2.0', env.formula_text())
        self.assertEqual(env.brew_install_count(), 1)
        self.assertEqual(env.brew_upgrade_count(), 0)
        env.advance_packages("0.3.0")
        r2 = env.run_block()
        self.assertEqual(r2.returncode, 0, r2.stderr + r2.stdout)
        self.assertIn('0.3.0', env.formula_text())
        self.assertEqual(env.brew_install_count(), 1)
        self.assertEqual(env.brew_upgrade_count(), 1)

    def test_master_tap_converted_and_brew_update_stays_on_packages(self):
        env = self.sandbox()
        tap = env.tap_dir()
        tap.parent.mkdir(parents=True)
        env.git("clone", f"file://{env.bare}", str(tap))
        self.assertEqual(env.git("rev-parse", "--abbrev-ref", "HEAD", cwd=tap).stdout.strip(), "master")
        self.assertIn('0.1.0', (tap / "Formula/kiana.rb").read_text(encoding="utf-8"))
        r = env.run_block()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assert_on_packages(env)
        self.assertIn('0.2.0', env.formula_text())
        self.assertEqual(env.backups(), [])
        env.advance_packages("0.4.0")
        # Simulate what `brew update` does on a tap.
        env.git("fetch", "origin", cwd=tap)
        env.git("reset", "--hard", "refs/remotes/origin/HEAD", cwd=tap)
        self.assertEqual(env.git("rev-parse", "--abbrev-ref", "HEAD", cwd=tap).stdout.strip(), "packages")
        self.assertIn('0.4.0', env.formula_text())

    def test_non_git_dir_and_two_distinct_non_nested_backups(self):
        env = self.sandbox()
        tap = env.tap_dir()
        tap.mkdir(parents=True)
        (tap / "important-notes.txt").write_text("keep me", encoding="utf-8")
        r = env.run_block()
        self.assertEqual(r.returncode, 0, r.stderr)
        b1 = env.backups()
        self.assertEqual(len(b1), 1)
        self.assertEqual((b1[0] / "important-notes.txt").read_text(encoding="utf-8"), "keep me")
        shutil.rmtree(tap)
        tap.mkdir()
        (tap / "second-notes.txt").write_text("keep me 2", encoding="utf-8")
        r2 = env.run_block()
        self.assertEqual(r2.returncode, 0, r2.stderr)
        b2 = env.backups()
        self.assertEqual(len(b2), 2)
        for b in b2:
            for other in b2:
                if b != other:
                    self.assertNotIn(other, b.parents)
                    self.assertNotIn(b, other.parents)
        self.assertEqual({p.name for b in b2 for p in b.iterdir()}, {"important-notes.txt", "second-notes.txt"})

    def test_broken_git_dir_is_backed_up_and_recloned(self):
        env = self.sandbox()
        tap = env.tap_dir()
        (tap / ".git").mkdir(parents=True)
        (tap / "junk.txt").write_text("partial", encoding="utf-8")
        r = env.run_block()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('0.2.0', env.formula_text())
        b = env.backups()
        self.assertEqual(len(b), 1)
        self.assertTrue((b[0] / "junk.txt").exists())
        self.assertTrue((b[0] / ".git").is_dir())

    def test_git_worktree_dotgit_file_is_not_reused_in_place(self):
        env = self.sandbox()
        other_clone = env.root / "otherclone"
        env.git("clone", f"file://{env.bare}", str(other_clone))
        tap = env.tap_dir()
        tap.parent.mkdir(parents=True)
        env.git("-C", str(other_clone), "worktree", "add", "--detach", str(tap), "master")
        (tap / "uncommitted.txt").write_text("unsaved work", encoding="utf-8")
        self.assertTrue((tap / ".git").is_file())
        r = env.run_block()
        self.assertEqual(r.returncode, 0, r.stderr + r.stdout)
        self.assertTrue((tap / ".git").is_dir())
        self.assert_on_packages(env)
        b = env.backups()
        self.assertEqual(len(b), 1)
        self.assertEqual((b[0] / "uncommitted.txt").read_text(encoding="utf-8"), "unsaved work")

    def test_unseeded_remote_never_runs_brew_and_preserves_files(self):
        env = self.sandbox(seeded=False)
        tap = env.tap_dir()
        tap.mkdir(parents=True)
        (tap / "sentinel.txt").write_text("do not lose", encoding="utf-8")
        r = env.run_block()
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertEqual(env.brew_install_count(), 0)
        self.assertEqual(env.brew_upgrade_count(), 0)
        b = env.backups()
        self.assertEqual(len(b), 1)
        self.assertEqual((b[0] / "sentinel.txt").read_text(encoding="utf-8"), "do not lose")
        # Also when caller wraps block in `if ( ... ); then` (bash disables set -e there).
        env2 = self.sandbox(seeded=False)
        r_if = subprocess.run(["bash", "--noprofile", "--norc", "-c", "if " + CANONICAL_HOMEBREW_BLOCK + "; then echo RAN; fi"],
                              env=env2.env, capture_output=True, text=True, timeout=90)
        self.assertNotIn("\nRAN", r_if.stdout)
        self.assertEqual(env2.brew_install_count(), 0)
        self.assertEqual(env2.brew_upgrade_count(), 0)
        # Fresh empty tap path on unseeded remote: non-zero, no brew install.
        shutil.rmtree(env.tap_dir(), ignore_errors=True)
        r2 = env.run_block()
        self.assertNotEqual(r2.returncode, 0)
        self.assertEqual(env.brew_install_count(), 0)

    def test_symlink_tap_dir_backed_up_as_symlink_target_untouched(self):
        env = self.sandbox()
        real_dir = env.root / "user-real-dir"
        real_dir.mkdir()
        (real_dir / "data.txt").write_text("precious", encoding="utf-8")
        tap = env.tap_dir()
        tap.parent.mkdir(parents=True)
        tap.symlink_to(real_dir)
        r = env.run_block()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse(tap.is_symlink())
        self.assertTrue(tap.is_dir())
        self.assertEqual((real_dir / "data.txt").read_text(encoding="utf-8"), "precious")
        b = env.backups()
        self.assertEqual(len(b), 1)
        self.assertTrue(b[0].is_symlink())

    def test_trust_failure_tolerated_install_and_upgrade_failures_fatal(self):
        env = self.sandbox()
        (env.root / "trust-fails").touch()
        r = env.run_block()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("brew trust", r.stdout)
        self.assertEqual(env.brew_install_count(), 1)
        (env.root / "install-fails").touch()
        env2 = self.sandbox()
        (env2.root / "install-fails").touch()
        r2 = env2.run_block()
        self.assertNotEqual(r2.returncode, 0)
        (env.root / "upgrade-fails").touch()
        r3 = env.run_block()
        self.assertNotEqual(r3.returncode, 0)

    def test_blocks_extracted_from_readme_gs_and_html_all_execute(self):
        parser = _PageParser()
        parser.feed((ROOT / "docs/download.html").read_text(encoding="utf-8"))
        html_block = parser.pres["cmd-homebrew"]
        self.assertEqual(html_block, CANONICAL_HOMEBREW_BLOCK)
        blocks = [("html", html_block)]
        for name, rel in (("README.md", "README.md"), ("getting-started.md", "docs/wiki/user/getting-started.md")):
            text = (ROOT / rel).read_text(encoding="utf-8")
            exact = [b for b in re.findall(r"```[^\n]*\n(.*?)```", text, flags=re.S)
                     if b.strip() == CANONICAL_HOMEBREW_BLOCK]
            self.assertEqual(len(exact), 1, f"{name} must contain exactly one exact canonical Homebrew fence")
            blocks.append((name, exact[0].strip()))
        for label, block in blocks:
            with self.subTest(source=label):
                env = self.sandbox(block=block)
                r = env.run_block()
                self.assertEqual(r.returncode, 0, r.stderr + r.stdout)
                self.assertEqual(env.brew_install_count(), 1)

class TestScoopUpstreamContract(unittest.TestCase):
    def test_wiki_fenced_blocks_use_url_install_not_tree_branch_bucket_add(self):
        text = (ROOT / "docs/wiki/13-release-and-compatibility.md").read_text(encoding="utf-8")
        fences = re.findall(r"```[^\n]*\n(.*?)```", text, flags=re.S)
        self.assertTrue(fences)
        for block in fences:
            self.assertNotIn("scoop bucket add kiana", block)
        joined = "\n".join(fences)
        self.assertIn("scoop install https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json", joined)


class TestPublishPackages(_PublishBase):
    def cmd(self, manifest_dir: Path, tag: str = TAG) -> list[str]:
        return ["publish-packages", "--tag", tag, "--manifest-dir", str(manifest_dir)]

    def test_validation_errors_exit_zero_without_network_or_traceback(self):
        manifest_dir = self.make_manifests()
        summary = self.dir / "summary-pub-validation.md"
        for argv in (
            self.cmd(manifest_dir, tag="not-a-tag"),
            self.cmd(manifest_dir, tag="v9.9.9"),
            self.cmd(self.dir / "does-not-exist"),
        ):
            before = len(self.fake.calls)
            if summary.exists():
                summary.unlink()
            with mock.patch.object(rp, "_http_json", wraps=self.fake) as http:
                rc, _, err = self.run_cli(argv, {"GH_TOKEN": "ghp_PubValidationToken12345",
                                                 "GITHUB_STEP_SUMMARY": str(summary)})
            self.assertEqual(rc, 0, argv)
            self.assertIn("::warning::", err)
            self.assertIn("参数或清单校验失败", err)
            self.assertIn("publish-packages --tag", err)
            self.assertIn("--manifest-dir", err)
            self.assertNotIn("Traceback", err)
            self.assertNotIn("ghp_PubValidationToken12345", err + summary.read_text(encoding="utf-8"))
            self.assertEqual(len(self.fake.calls), before)
            http.assert_not_called()

    def test_prerelease_skips_before_any_network(self):
        manifest_dir = self.make_manifests(tag="v0.3.0-rc.1")
        before = len(self.fake.calls)
        rc, out, err = self.run_cli(self.cmd(manifest_dir, "v0.3.0-rc.1"), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        self.assertEqual(self.fake.calls[before:], [])
        self.assertIn("预发布", out + err)

    def test_missing_token_skips_with_chinese_guide_and_zero_network(self):
        manifest_dir = self.make_manifests()
        before = len(self.fake.calls)
        rc, out, err = self.run_cli(self.cmd(manifest_dir), {})
        text = out + err
        self.assertEqual(rc, 0)
        self.assertEqual(self.fake.calls[before:], [])
        for needle in ("GH_TOKEN", "packages", "release_packages.py", "跳过"):
            self.assertIn(needle, text)

    def test_orphan_branch_created_without_base_tree_and_no_parents(self):
        manifest_dir = self.make_manifests(layout="multicall")
        rc, _, _ = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(sorted(files), ["Formula/kiana.rb", "bucket/kiana.json"])
        self.assertEqual(files["Formula/kiana.rb"], (manifest_dir / "Formula/kiana.rb").read_bytes())
        self.assertEqual(files["bucket/kiana.json"], (manifest_dir / "bucket/kiana.json").read_bytes())
        commits = [p for full, p in self.fake.commit_payloads if full == REPO]
        self.assertTrue(commits)
        self.assertEqual(commits[-1]["parents"], [])
        trees = [p for full, p in self.fake.tree_payloads if full == REPO]
        self.assertTrue(trees)
        self.assertIsNone(trees[-1]["base_tree"])
        branch_ref = self.fake.repos[REPO]["refs"]["packages"]
        self.assertNotIn("master", [b for b in self.fake.repos[REPO]["refs"] if b == "packages" and self.fake.repos[REPO]["refs"]["master"] == branch_ref])

    def test_existing_branch_update_uses_base_tree_parents_and_nonforce_patch(self):
        old_dir = self.make_manifests(tag="v0.1.0", subdir="old")
        old_sha = self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", (old_dir / "Formula/kiana.rb").read_bytes(), parents=[])
        self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", (old_dir / "bucket/kiana.json").read_bytes())
        self.fake.set_branch_file(REPO, "packages", "legacy-extra.txt", b"keep?\n")
        head_before = self.fake.repos[REPO]["refs"]["packages"]
        base_tree_before = self.fake.repos[REPO]["commits"][head_before]["tree"]
        self.assertNotEqual(head_before, old_sha)

        manifest_dir = self.make_manifests(layout="multicall")
        rc, _, _ = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        head_after = self.fake.repos[REPO]["refs"]["packages"]
        self.assertNotEqual(head_after, head_before)
        commit = self.fake.repos[REPO]["commits"][head_after]
        self.assertEqual(commit["parents"], [head_before])
        self.assertEqual(commit["tree"] and self.fake.tree_payloads[-1][1].get("base_tree"), base_tree_before)
        patch_payloads = [p for m, path, p, _ in self.fake.calls if m == "PATCH" and path.endswith("/git/refs/heads/packages")]
        self.assertTrue(patch_payloads)
        self.assertTrue(all(p.get("force") is False for p in patch_payloads))
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["Formula/kiana.rb"], (manifest_dir / "Formula/kiana.rb").read_bytes())
        self.assertEqual(files["bucket/kiana.json"], (manifest_dir / "bucket/kiana.json").read_bytes())
        for m, path, p, _ in self.fake.calls:
            if isinstance(p, dict) and p.get("force"):
                self.fail(f"force=true not allowed for packages branch: {m} {path}")

    def test_anti_downgrade_skips_older_release(self):
        newer = self.make_manifests(tag="v0.3.0", subdir="newer")
        self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", (newer / "Formula/kiana.rb").read_bytes(), parents=[])
        self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", (newer / "bucket/kiana.json").read_bytes())
        head_before = self.fake.repos[REPO]["refs"]["packages"]
        manifest_dir = self.make_manifests(tag="v0.2.0")
        rc, out, err = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        self.assertEqual(self.fake.repos[REPO]["refs"]["packages"], head_before)
        self.assertEqual(self.fake.mutating_calls(), [])
        self.assertIn("跳过", out + err)

    def test_idempotent_rerun_performs_zero_writes(self):
        manifest_dir = self.make_manifests()
        rc, _, _ = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        self.fake.calls.clear()
        rc, _, _ = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        self.assertEqual(self.fake.mutating_calls(), [])

    def test_corrupted_remote_same_version_self_heals(self):
        manifest_dir = self.make_manifests(tag=TAG)
        original = (manifest_dir / "Formula/kiana.rb").read_bytes()
        corrupted = original.replace(HEX["linux-x86_64"].encode(), b"0" * 64)
        self.assertNotEqual(corrupted, original)
        self.assertIn(b'version "0.2.0"', corrupted)
        self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", corrupted, parents=[])
        self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", (manifest_dir / "bucket/kiana.json").read_bytes())
        head_before = self.fake.repos[REPO]["refs"]["packages"]
        rc, _, _ = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        self.assertNotEqual(self.fake.repos[REPO]["refs"]["packages"], head_before)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["Formula/kiana.rb"], (manifest_dir / "Formula/kiana.rb").read_bytes())

    def test_ref_conflict_retries_via_sleep_and_succeeds(self):
        self.fake.conflict_ref_creates = 1
        manifest_dir = self.make_manifests()
        rc, _, _ = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        self.assertTrue(self.sleep_mock.called)
        self.assertIn("packages", self.fake.repos[REPO]["refs"])

        manifest2 = self.make_manifests(tag="v0.2.1", subdir="next")
        self.fake.conflict_ref_updates = 1
        self.sleep_mock.reset_mock()
        rc, _, _ = self.run_cli(self.cmd(manifest2, "v0.2.1"), {"GH_TOKEN": "gh-token-1"})
        self.assertEqual(rc, 0)
        self.assertTrue(self.sleep_mock.called)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["Formula/kiana.rb"], (manifest2 / "Formula/kiana.rb").read_bytes())

    def test_api_failure_warns_redacts_token_and_never_fails_release(self):
        secret = "ghp_SuperSecretTokenForTest1234567890"
        self.fake.fail_all = True
        manifest_dir = self.make_manifests()
        rc, out, err = self.run_cli(self.cmd(manifest_dir), {"GH_TOKEN": secret})
        text = out + err
        self.assertEqual(rc, 0)
        self.assertIn("::warning::", text)
        self.assertNotIn(secret, text)

    def seed_branch_manifests(self, tag: str = "v0.2.0") -> tuple[dict[str, bytes], str]:
        d = self.make_manifests(tag=tag, subdir=f"seed-{tag}-{len(self.fake.calls)}")
        files = {rel: (d / rel).read_bytes() for rel in ("Formula/kiana.rb", "bucket/kiana.json")}
        for rel, raw in files.items():
            self.fake.set_branch_file(REPO, "packages", rel, raw)
        return files, self.fake.repos[REPO]["refs"]["packages"]

    def test_four_self_heal_scenarios_write_both_manifests_non_force_with_parent(self):
        local_dir = self.make_manifests()
        local_formula = (local_dir / "Formula/kiana.rb").read_bytes()
        local_scoop = (local_dir / "bucket/kiana.json").read_bytes()

        def break_missing_scoop():
            self.fake.remove_branch_file(REPO, "packages", "bucket/kiana.json")

        def break_missing_formula():
            self.fake.remove_branch_file(REPO, "packages", "Formula/kiana.rb")

        def break_scoop_json():
            self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", b"{not json!!")

        def break_formula_version_line():
            self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", local_formula.replace(b'version "0.2.0"\n', b""))

        for name, breaker in (
            ("scoop 404", break_missing_scoop),
            ("formula 404", break_missing_formula),
            ("broken scoop json", break_scoop_json),
            ("formula missing version", break_formula_version_line),
        ):
            with self.subTest(case=name):
                # Reset packages branch each iteration.
                if "packages" in self.fake.repos[REPO]["refs"]:
                    del self.fake.repos[REPO]["refs"]["packages"]
                self.seed_branch_manifests()
                breaker()
                head_before = self.fake.repos[REPO]["refs"]["packages"]
                base_tree_before = self.fake.repos[REPO]["commits"][head_before]["tree"]
                self.fake.calls.clear()
                rc, out, err = self.run_cli(self.cmd(local_dir), {"GH_TOKEN": "ghp_PublishSelfHealToken123456"})
                self.assertEqual(rc, 0, err)
                head_after = self.fake.repos[REPO]["refs"]["packages"]
                self.assertNotEqual(head_after, head_before)
                commit = self.fake.repos[REPO]["commits"][head_after]
                self.assertEqual(commit["parents"], [head_before])
                self.assertEqual(commit["tree"], head_after and commit["tree"])
                self.assertNotEqual(commit["tree"], base_tree_before)
                patch_calls = [p for m, pth, p, _ in self.fake.calls if m == "PATCH" and pth.endswith("/git/refs/heads/packages")]
                self.assertEqual(len(patch_calls), 1)
                self.assertIs(patch_calls[0]["force"], False)
                tree_posts = [p for full, p in self.fake.tree_payloads if full == REPO][-1:]
                self.assertEqual(tree_posts[0]["base_tree"], base_tree_before)
                files = self.fake.read_branch_files(REPO, "packages")
                self.assertEqual(files["Formula/kiana.rb"], local_formula)
                self.assertEqual(files["bucket/kiana.json"], local_scoop)

    def test_formula_single_quotes_and_trailing_comment_and_malformed_versions(self):
        self.assertEqual(rp._extract_formula_version("  version '0.5.0'\n"), "0.5.0")
        self.assertEqual(rp._extract_formula_version('  version "0.5.0" # 注释\n'), "0.5.0")
        self.assertEqual(rp._extract_formula_version("  version '0.5.0' # 注释\n"), "0.5.0")
        self.assertIsNone(rp._extract_formula_version('  version "0.5.0\n'))
        self.assertIsNone(rp._extract_formula_version('version ""\n'))
        for bad in ("0.2", "latest", "0.2.0-rc.1", "٠.٢.٠", "0.2.0 ", "v0.2.0"):
            self.assertIsNone(rp._try_version_tuple(bad), bad)
            with self.assertRaises(ValueError):
                rp._version_tuple(bad)
        self.assertEqual(rp._version_tuple("0.10.0"), (0, 10, 0))
        self.assertGreater(rp._version_tuple("0.10.0"), rp._version_tuple("0.2.0"))

    def test_remote_versions_single_quote_comment_and_tuple_compare(self):
        newer_f = self.make_manifests(tag="v0.10.0", subdir="f10")
        _, base_sha = self.seed_branch_manifests("v0.10.0")
        # Single version line variant with comment + single quotes.
        f_bytes = (newer_f / "Formula/kiana.rb").read_bytes().replace(b'version "0.10.0"', b"version '0.10.0' # comment")
        s_bytes = (newer_f / "bucket/kiana.json").read_bytes()
        self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", f_bytes)
        self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", s_bytes)
        before = self.fake.repos[REPO]["refs"]["packages"]
        local_dir = self.make_manifests(tag="v0.2.0", subdir="f02")
        self.fake.calls.clear()
        rc, out, err = self.run_cli(self.cmd(local_dir, "v0.2.0"), {"GH_TOKEN": "ghp_TokenForAntiDowngrade12345"})
        self.assertEqual(rc, 0)
        self.assertIn("跳过", out + err)
        self.assertEqual(self.fake.repos[REPO]["refs"]["packages"], before)
        self.assertEqual(self.fake.mutating_calls(), [])
        self.assertEqual(self.fake.repos[REPO]["commits"][base_sha] is not None, True)

    def test_scaffold_numerical_0_10_vs_0_2_and_scoop_higher_not_downgraded(self):
        # 1) Scoop 0.5.0 (higher) + Formula 0.2.0, local 0.2.0: heal Formula to 0.5.0, never downgrade Scoop.
        old_dir = self.make_manifests(tag="v0.2.0", subdir="old02")
        self.seed_branch_manifests("v0.2.0")
        higher_s = self.make_manifests(tag="v0.5.0", subdir="s05")
        higher_scoop_bytes = (higher_s / "bucket/kiana.json").read_bytes()
        self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", higher_scoop_bytes)
        before = self.fake.repos[REPO]["refs"]["packages"]
        self.fake.calls.clear()
        with self._remote_release_texts("v0.5.0", "legacy"):
            rc, out, err = self.run_cli(self.cmd(old_dir, "v0.2.0"), {"GH_TOKEN": "ghp_TokenForScoopHigher123456"})
        self.assertEqual(rc, 0, err)
        self.assertNotEqual(self.fake.repos[REPO]["refs"]["packages"], before)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["bucket/kiana.json"], higher_scoop_bytes)
        self.assertEqual(rp._extract_formula_version(files["Formula/kiana.rb"].decode("utf-8")), "0.5.0")
        self.assertIn("0.5.0", files["Formula/kiana.rb"].decode("utf-8"))

        # 1b) Numeric tuple ordering: remote 0.10.0 > local 0.2.0 (string compare would say 0.2.0 > 0.10.0).
        #     Both sides healthy at 0.10.0 -> skip entirely, no writes.
        ten_dir = self.make_manifests(tag="v0.10.0", subdir="s10")
        self.seed_branch_manifests("v0.10.0")
        before = self.fake.repos[REPO]["refs"]["packages"]
        self.fake.calls.clear()
        rc, out, err = self.run_cli(self.cmd(old_dir, "v0.2.0"), {"GH_TOKEN": "ghp_TokenForNumericTuple123456"})
        self.assertEqual(rc, 0, err)
        self.assertIn("跳过", out + err)
        self.assertEqual(self.fake.repos[REPO]["refs"]["packages"], before)
        self.assertEqual(self.fake.mutating_calls(), [])
        self.assertTrue(ten_dir.is_dir())

        # 2) Remote 0.2.0, local 0.10.0 -> MUST upgrade (catches string-compare "0.2.0" > "0.10.0").
        self.seed_branch_manifests("v0.2.0")
        before = self.fake.repos[REPO]["refs"]["packages"]
        dir10 = self.make_manifests(tag="v0.10.0", subdir="new10")
        rc, out, err = self.run_cli(self.cmd(dir10, "v0.10.0"), {"GH_TOKEN": "ghp_TokenForUpgrade10Token123456"})
        self.assertEqual(rc, 0, err)
        self.assertNotEqual(self.fake.repos[REPO]["refs"]["packages"], before)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["Formula/kiana.rb"], (dir10 / "Formula/kiana.rb").read_bytes())
        self.assertEqual(files["bucket/kiana.json"], (dir10 / "bucket/kiana.json").read_bytes())

    def _remote_release_texts(self, tag: str, layout: str = "legacy", fail_fetch: bool = False):
        sums_body = fake_sums(tag)
        script_body = ('MULTICALL_MARKER = "KIANA-MULTICALL"\n' if layout == "multicall"
                       else 'REQUIRED = ("kiana", "kiana-rpc", "kiana-host")\n')

        def fake_text(url: str, timeout: int = 30) -> str:
            if fail_fetch:
                raise rp.GitHubApiError(503, "release asset temporarily unavailable")
            if url.endswith("/SHA256SUMS") and f"/releases/download/{tag}/" in url:
                return sums_body
            if url.endswith("/scripts/check_release_artifacts.py") and f"/{tag}/" in url:
                return script_body
            raise AssertionError(f"unexpected _http_text URL: {url}")

        return mock.patch.object(rp, "_http_text", side_effect=fake_text)

    def test_formula_missing_version_with_newer_scoop_heals_formula_at_remote_version(self):
        old_f_dir = self.make_manifests(tag="v0.2.0", subdir="oldf")
        self.seed_branch_manifests("v0.2.0")
        f_bytes = (old_f_dir / "Formula/kiana.rb").read_bytes().replace(b'version "0.2.0"\n', b"")
        newer_s_dir = self.make_manifests(tag="v0.3.0", subdir="news3")
        newer_scoop = (newer_s_dir / "bucket/kiana.json").read_bytes()
        self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", f_bytes)
        self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", newer_scoop)
        before = self.fake.repos[REPO]["refs"]["packages"]
        base_tree_before = self.fake.repos[REPO]["commits"][before]["tree"]
        self.fake.calls.clear()
        with self._remote_release_texts("v0.3.0", "multicall"):
            rc, out, err = self.run_cli(self.cmd(old_f_dir, "v0.2.0"), {"GH_TOKEN": "ghp_TokenNoScoopDowngrade12345"})
        self.assertEqual(rc, 0, err)
        self.assertNotEqual(self.fake.repos[REPO]["refs"]["packages"], before)
        commit = self.fake.repos[REPO]["commits"][self.fake.repos[REPO]["refs"]["packages"]]
        self.assertEqual(commit["parents"], [before])
        tree_posts = [p for full, p in self.fake.tree_payloads if full == REPO]
        self.assertEqual(tree_posts[-1]["base_tree"], base_tree_before)
        patch_calls = [p for m, pth, p, _ in self.fake.calls if m == "PATCH" and pth.endswith("/git/refs/heads/packages")]
        self.assertEqual(len(patch_calls), 1)
        self.assertIs(patch_calls[0]["force"], False)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["bucket/kiana.json"], newer_scoop)
        self.assertEqual(json.loads(files["bucket/kiana.json"])["version"], "0.3.0")
        self.assertEqual(rp._extract_formula_version(files["Formula/kiana.rb"].decode("utf-8")), "0.3.0")

    def test_newer_remote_side_heals_missing_or_corrupt_other_side_without_downgrade(self):
        token = "ghp_TokenMismatchSecret1234567"
        for case, corrupt in (("scoop-404", None), ("scoop-bad-json", b"\xff\xfe not json {"),
                              ("scoop-bad-ver", b'{"version": "bad"}')):
            with self.subTest(case=case):
                if "packages" in self.fake.repos[REPO]["refs"]:
                    del self.fake.repos[REPO]["refs"]["packages"]
                self.seed_branch_manifests("v0.5.0")
                formula_05 = (self.fake.read_branch_files(REPO, "packages")["Formula/kiana.rb"])
                if corrupt is None:
                    self.fake.remove_branch_file(REPO, "packages", "bucket/kiana.json")
                else:
                    self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", corrupt)
                before = self.fake.repos[REPO]["refs"]["packages"]
                summary = self.dir / f"summary-heal-{case}.md"
                local_dir = self.make_manifests(tag="v0.2.0", subdir=f"loc-heal-{case}")
                self.fake.calls.clear()
                with self._remote_release_texts("v0.5.0", "legacy"):
                    rc, out, err = self.run_cli(
                        self.cmd(local_dir, "v0.2.0"),
                        {"GH_TOKEN": token, "GITHUB_STEP_SUMMARY": str(summary)},
                    )
                self.assertEqual(rc, 0, err)
                files = self.fake.read_branch_files(REPO, "packages")
                self.assertEqual(files["Formula/kiana.rb"], formula_05)
                self.assertEqual(rp._extract_formula_version(files["Formula/kiana.rb"].decode("utf-8")), "0.5.0")
                self.assertEqual(json.loads(files["bucket/kiana.json"].decode("utf-8"))["version"], "0.5.0")
                self.assertIn("0.5.0", out)
                self.assertNotIn(token, out + err + (summary.read_text(encoding="utf-8") if summary.exists() else ""))
                commits = [p for full, p in self.fake.commit_payloads if full == REPO]
                self.assertEqual(commits[-1]["parents"], [before])

        # Mirror case: newer Scoop 0.5.0 healthy, Formula corrupt/missing -> heal Formula only.
        for case, f_corrupt in (("formula-404", None), ("formula-bad-ver", b'class Kiana < Formula\n  version "bad"\nend\n')):
            with self.subTest(case=case):
                if "packages" in self.fake.repos[REPO]["refs"]:
                    del self.fake.repos[REPO]["refs"]["packages"]
                self.seed_branch_manifests("v0.5.0")
                scoop_05 = self.fake.read_branch_files(REPO, "packages")["bucket/kiana.json"]
                if f_corrupt is None:
                    self.fake.remove_branch_file(REPO, "packages", "Formula/kiana.rb")
                else:
                    self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", f_corrupt)
                before = self.fake.repos[REPO]["refs"]["packages"]
                local_dir = self.make_manifests(tag="v0.2.0", subdir=f"loc-heal-f-{case}")
                with self._remote_release_texts("v0.5.0", "multicall"):
                    rc, out, err = self.run_cli(self.cmd(local_dir, "v0.2.0"), {"GH_TOKEN": token})
                self.assertEqual(rc, 0, err)
                files = self.fake.read_branch_files(REPO, "packages")
                self.assertEqual(files["bucket/kiana.json"], scoop_05)
                self.assertEqual(rp._extract_formula_version(files["Formula/kiana.rb"].decode("utf-8")), "0.5.0")
                self.assertNotEqual(self.fake.repos[REPO]["refs"]["packages"], before)
                self.assertIn("bin.install_symlink \"kiana\" => \"kiana-rpc\"", files["Formula/kiana.rb"].decode("utf-8"))

    def test_newer_remote_heal_fetch_failure_warns_with_full_guide_and_zero_writes(self):
        token = "ghp_HealFetchFailureSecretToken1234"
        self.seed_branch_manifests("v0.5.0")
        self.fake.remove_branch_file(REPO, "packages", "bucket/kiana.json")
        before = self.fake.repos[REPO]["refs"]["packages"]
        summary = self.dir / "summary-heal-fetch-fail.md"
        local_dir = self.make_manifests(tag="v0.2.0", subdir="loc-heal-fetch-fail")
        self.fake.calls.clear()
        with self._remote_release_texts("v0.5.0", "legacy", fail_fetch=True):
            rc, out, err = self.run_cli(
                self.cmd(local_dir, "v0.2.0"),
                {"GH_TOKEN": token, "GITHUB_STEP_SUMMARY": str(summary)},
            )
        summary_text = summary.read_text(encoding="utf-8")
        self.assertEqual(rc, 0)
        for text in (err, summary_text):
            self.assertIn("::warning::", text)
            for needle in ("release_packages.py generate", "publish-packages --tag v0.2.0 --manifest-dir"):
                self.assertIn(needle, text)
            self.assertNotIn(token, text)
        self.assertEqual(self.fake.repos[REPO]["refs"]["packages"], before)
        self.assertEqual(self.fake.mutating_calls(), [])

    def test_both_remote_versions_unparseable_self_heals_to_local(self):
        self.seed_branch_manifests("v0.2.0")
        self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", b'class Kiana < Formula\nend\n')
        self.fake.set_branch_file(REPO, "packages", "bucket/kiana.json", b'{"version": "not-a-version"}')
        local_dir = self.make_manifests(tag="v0.2.0", subdir="both-bad-local")
        rc, out, err = self.run_cli(self.cmd(local_dir), {"GH_TOKEN": "ghp_BothBadVersionsToken123456"})
        self.assertEqual(rc, 0, err)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["Formula/kiana.rb"], (local_dir / "Formula/kiana.rb").read_bytes())
        self.assertEqual(files["bucket/kiana.json"], (local_dir / "bucket/kiana.json").read_bytes())

    def test_unparseable_side_with_lower_other_side_updates_normally(self):
        self.seed_branch_manifests("v0.1.0")
        self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", b'class Kiana < Formula\nend\n')
        local_dir = self.make_manifests(tag="v0.2.0", subdir="lower-other-local")
        rc, out, err = self.run_cli(self.cmd(local_dir), {"GH_TOKEN": "ghp_LowerOtherSideToken123456"})
        self.assertEqual(rc, 0, err)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["Formula/kiana.rb"], (local_dir / "Formula/kiana.rb").read_bytes())
        self.assertEqual(files["bucket/kiana.json"], (local_dir / "bucket/kiana.json").read_bytes())

    def test_local_scoop_non_dict_json_returns_2_not_crash(self):
        local_dir = self.make_manifests()
        (local_dir / "bucket/kiana.json").write_text('["not", "a", "dict"]', encoding="utf-8")
        before = len(self.fake.calls)
        summary = self.dir / "summary-bad-scoop.md"
        rc, out, err = self.run_cli(
            self.cmd(local_dir),
            {"GH_TOKEN": "ghp_LocalBadScoopToken123456", "GITHUB_STEP_SUMMARY": str(summary)},
        )
        self.assertEqual(rc, 0)
        self.assertIn("::warning::", err)
        self.assertIn("参数或清单校验失败", err)
        self.assertIn("publish-packages --tag v0.2.0 --manifest-dir", err)
        self.assertIn("publish-packages --tag v0.2.0 --manifest-dir", summary.read_text(encoding="utf-8"))
        self.assertEqual(self.fake.calls[before:], [])

    def test_publish_failure_outputs_full_untruncated_guide_in_stderr_and_summary(self):
        token = "ghp_PublishGuideSecretToken123456789"
        manifest_dir = self.make_manifests()
        summary = self.dir / "summary-publish-guide.md"
        filler = "Validation Failed: " + "x" * 420

        def raise_422(method, url, token=None, payload=None, timeout=30):
            raise rp.GitHubApiError(422, f"{filler} {token}")

        with mock.patch.object(rp, "_http_json", side_effect=raise_422):
            rc, out, err = self.run_cli(
                self.cmd(manifest_dir),
                {"GH_TOKEN": token, "GITHUB_STEP_SUMMARY": str(summary)},
            )
        summary_text = summary.read_text(encoding="utf-8")
        self.assertEqual(rc, 0)
        self.assertGreater(len(err), 1200)
        self.assertGreater(len(summary_text), 1200)
        for text in (err, summary_text):
            self.assertIn("::warning::", text)
            self.assertIn("python3 scripts/release_packages.py generate --tag v0.2.0 --checksums", text)
            self.assertIn("publish-packages --tag {tag} --manifest-dir <临时目录>/out".replace("{tag}", "v0.2.0"), text)
            self.assertIn("也可以让下一次正式 Release", text)
            self.assertNotIn(token, text)
            self.assertIn("<redacted>", text)

    def test_remote_bad_base64_and_malformed_sha_self_heal_via_non_force_commit(self):
        local_dir = self.make_manifests()
        self.seed_branch_manifests("v0.1.0")
        real_http = self.fake

        def bad_base64(method, url, token=None, payload=None, timeout=30):
            status, data = real_http(method, url, token=token, payload=payload, timeout=timeout)
            if method == "GET" and "/contents/bucket/kiana.json" in url and isinstance(data, dict) and "content" in data:
                data = dict(data, content="a!!notbase64")
            return status, data

        with mock.patch.object(rp, "_http_json", side_effect=bad_base64):
            rc, _, err = self.run_cli(self.cmd(local_dir), {"GH_TOKEN": "ghp_BadBase64Token1234567890"})
        self.assertEqual(rc, 0, err)
        files = self.fake.read_branch_files(REPO, "packages")
        self.assertEqual(files["bucket/kiana.json"], (local_dir / "bucket/kiana.json").read_bytes())

        # Malformed sha in branch ref payload -> warning + full guide, rc 0, no traceback.
        def bad_ref_sha(method, url, token=None, payload=None, timeout=30):
            if "/git/ref/heads/packages" in url and method == "GET":
                return 200, {"object": {"sha": None}}
            return real_http(method, url, token=token, payload=payload, timeout=timeout)

        summary = self.dir / "summary-badsha.md"
        with mock.patch.object(rp, "_http_json", side_effect=bad_ref_sha):
            rc, out, err = self.run_cli(self.cmd(local_dir), {"GH_TOKEN": "ghp_BadShaToken1234567890ABC", "GITHUB_STEP_SUMMARY": str(summary)})
        self.assertEqual(rc, 0)
        combined = out + err + summary.read_text(encoding="utf-8")
        self.assertIn("::warning::", combined)
        self.assertIn("publish-packages --tag v0.2.0 --manifest-dir", err)
        self.assertIn("publish-packages --tag v0.2.0 --manifest-dir", summary.read_text(encoding="utf-8"))
        self.assertNotIn("ghp_BadShaToken1234567890ABC", combined)

    def test_real_http_transport_exceptions_never_fail_release_or_leak_token(self):
        secret = "ghp_TransportSecretToken123456789"
        manifest_dir = self.make_manifests()

        class _RaisingResp:
            def __init__(self, fn):
                self._fn = fn
                self.status = 200

            def __enter__(self):
                return self

            def __exit__(self, *a):
                return False

            def read(self):
                return self._fn()

        cases = {
            "IncompleteRead": lambda: (_ for _ in ()).throw(http.client.IncompleteRead(b"partial")),
            "RemoteDisconnected": lambda: (_ for _ in ()).throw(http.client.RemoteDisconnected("server closed")),
            "ConnectionResetError": lambda: (_ for _ in ()).throw(ConnectionResetError("reset by peer")),
            "invalid utf8": lambda: b"\xff\xfe\xfa",
            "invalid json": lambda: b"{broken json",
        }
        for idx, (name, body_fn) in enumerate(cases.items()):
            with self.subTest(transport=name):
                summary = self.dir / f"summary-http-{idx}.md"
                if summary.exists():
                    summary.unlink()
                with mock.patch.object(rp, "_http_json", self._real_http_json), \
                        mock.patch.object(rp, "_http_text", self._real_http_text), \
                        mock.patch.object(rp.urllib_request, "urlopen", side_effect=lambda req, timeout=30, f=body_fn: _RaisingResp(f)):
                    rc, out, err = self.run_cli(
                        self.cmd(manifest_dir),
                        {"GH_TOKEN": secret, "GITHUB_STEP_SUMMARY": str(summary)},
                    )
                summary_text = summary.read_text(encoding="utf-8")
                self.assertEqual(rc, 0, out + err)
                for needle in ("release_packages.py generate", "publish-packages --tag v0.2.0 --manifest-dir"):
                    self.assertIn(needle, err)
                    self.assertIn(needle, summary_text)
                self.assertIn("::warning::", err)
                self.assertNotIn(secret, err + summary_text)

                # After publish fails softly, submit-winget must still be reachable and return 0.
                summary2 = self.dir / f"summary-http-winget-{idx}.md"
                if summary2.exists():
                    summary2.unlink()
                with mock.patch.object(rp, "_http_json", self._real_http_json), \
                        mock.patch.object(rp.urllib_request, "urlopen", side_effect=lambda req, timeout=30, f=body_fn: _RaisingResp(f)):
                    rc2, out2, err2 = self.run_cli(
                        ["submit-winget", "--tag", TAG, "--manifest-dir", str(manifest_dir)],
                        {"WINGET_TOKEN": secret, "GITHUB_STEP_SUMMARY": str(summary2)},
                    )
                summary2_text = summary2.read_text(encoding="utf-8")
                self.assertEqual(rc2, 0, out2 + err2)
                self.assertIn("::warning::", err2)
                for text in (err2, summary2_text):
                    for needle in ("wingetcreate update", "方式二", "wingetcreate new"):
                        self.assertIn(needle, text)
                    self.assertNotIn(secret, text)

    def test_unwritable_step_summary_never_raises(self):
        manifest_dir = self.make_manifests()
        rc, out, err = self.run_cli(self.cmd(manifest_dir), {"GITHUB_STEP_SUMMARY": str(self.dir)})
        self.assertEqual(rc, 0)
        self.assertIn("GH_TOKEN", out)
        self.assertIn("GITHUB_STEP_SUMMARY", err)

    def test_real_local_http_server_truncated_body_never_raises_or_leaks_token(self):
        import http.server
        import threading

        secret = "ghp_LocalHttpServerSecretToken123456"
        manifest_dir = self.make_manifests()
        hits: list[str] = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                hits.append(self.path)
                body = b'{"object": {"sha": "abcdef1234567890"}}'
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body) + 500))
                self.end_headers()
                self.wfile.write(body[:10])
                self.wfile.flush()
                self.close_connection = True

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def cleanup():
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

        self.addCleanup(cleanup)
        def rewrite_urlopen(req, timeout=30):
            import http.client
            path = req.full_url.replace("https://api.github.com", "")
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
            try:
                conn.request(req.get_method(), path, body=req.data)
                resp = conn.getresponse()
                return _FakeHttpResponse(resp.status, resp.read())
            finally:
                conn.close()

        summary = self.dir / "summary-local-http-truncated.md"
        with mock.patch.object(rp, "_http_json", self._real_http_json), \
                mock.patch.object(rp.urllib_request, "urlopen", side_effect=rewrite_urlopen):
            rc, out, err = self.run_cli(
                self.cmd(manifest_dir),
                {"GH_TOKEN": secret, "GITHUB_STEP_SUMMARY": str(summary)},
            )
        self.assertEqual(rc, 0)
        self.assertTrue(hits)
        summary_text = summary.read_text(encoding="utf-8")
        for text in (err, summary_text):
            self.assertIn("::warning::", text)
            self.assertIn("release_packages.py generate", text)
            self.assertIn("publish-packages --tag v0.2.0 --manifest-dir", text)
            self.assertNotIn(secret, text)

    def test_malformed_remote_versions_and_non_dict_user_payloads_never_crash(self):
        token = "ghp_MalformedPayloadSecretToken12345"
        local_dir = self.make_manifests(tag="v0.2.0")
        for bad_ver in ("0.2", "latest", "0.2.0-rc.1", "branch-name"):
            with self.subTest(kind="formula-version", bad_ver=bad_ver):
                self.seed_branch_manifests("v0.2.0")
                self.fake.set_branch_file(
                    REPO, "packages", "Formula/kiana.rb",
                    f'class Kiana < Formula\n  version "{bad_ver}"\nend\n'.encode("utf-8"),
                )
                rc, out, err = self.run_cli(self.cmd(local_dir), {"GH_TOKEN": token})
                self.assertEqual(rc, 0, err)
                files = self.fake.read_branch_files(REPO, "packages")
                self.assertEqual(rp._extract_formula_version(files["Formula/kiana.rb"].decode("utf-8")), "0.2.0")

        self.seed_branch_manifests("v0.10.0")
        f10 = (self.fake.read_branch_files(REPO, "packages")["Formula/kiana.rb"].decode("utf-8")
               .replace('version "0.10.0"', "version '0.10.0' # manual"))
        self.fake.set_branch_file(REPO, "packages", "Formula/kiana.rb", f10.encode("utf-8"))
        before = self.fake.repos[REPO]["refs"]["packages"]
        rc, out, err = self.run_cli(self.cmd(local_dir, "v0.2.0"), {"GH_TOKEN": token})
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.fake.repos[REPO]["refs"]["packages"], before)


class TestSubmitWinget(_PublishBase):
    WINGET_ENV = {"WINGET_TOKEN": "ghp_WingetTokenSecret9876543210"}

    def cmd(self, manifest_dir: Path, tag: str = TAG) -> list[str]:
        return ["submit-winget", "--tag", tag, "--manifest-dir", str(manifest_dir)]

    def seed_upstream_master(self) -> None:
        # Microsoft/winget-pkgs default branch is master; ensure the fake mirrors that.
        self.fake.repos["microsoft/winget-pkgs"]["default_branch"] = "master"

    def test_validation_errors_exit_2_zero_network(self):
        manifest_dir = self.make_manifests()
        summary = self.dir / "summary-winget-validation.md"
        for argv in (self.cmd(manifest_dir, "bad-tag"), self.cmd(manifest_dir, "v0.9.0"), ["submit-winget", "--tag", TAG, "--manifest-dir", str(self.dir / "empty")]):
            before = len(self.fake.calls)
            if summary.exists():
                summary.unlink()
            rc, _, err = self.run_cli(argv, dict(self.WINGET_ENV, GITHUB_STEP_SUMMARY=str(summary)))
            self.assertEqual(rc, 0, err)
            self.assertIn("::warning::", err)
            self.assertIn("参数或清单校验失败", err)
            self.assertIn("wingetcreate update", err)
            summary_text = summary.read_text(encoding="utf-8")
            self.assertIn("wingetcreate update", summary_text)
            self.assertIn("方式二", summary_text)
            self.assertNotIn(self.WINGET_ENV["WINGET_TOKEN"], err + summary_text)
            self.assertEqual(len(self.fake.calls), before)

    def test_prerelease_skips_zero_network_even_with_token(self):
        manifest_dir = self.make_manifests(tag="v0.2.0-beta.1")
        before = len(self.fake.calls)
        rc, _, _ = self.run_cli(self.cmd(manifest_dir, "v0.2.0-beta.1"), dict(self.WINGET_ENV))
        self.assertEqual(rc, 0)
        self.assertEqual(self.fake.calls[before:], [])

    def test_missing_winget_token_guide_and_step_summary(self):
        self.seed_upstream_master()
        summary_path = self.dir / "summary.md"
        summary_path.write_text("", encoding="utf-8")
        manifest_dir = self.make_manifests()
        before = len(self.fake.calls)
        rc, out, err = self.run_cli(self.cmd(manifest_dir), {"GITHUB_STEP_SUMMARY": str(summary_path)})
        self.assertEqual(rc, 0)
        self.assertEqual(self.fake.calls[before:], [])
        summary_text = summary_path.read_text(encoding="utf-8")
        for text in (out + err, summary_text):
            for needle in (
                "WINGET_TOKEN",
                "WINGET_CREATE_GITHUB_TOKEN",
                "wingetcreate",
                "winget install --id Microsoft.WingetCreate -e",
                "CLA",
                "microsoft/winget-pkgs",
                "上架后可用",
                "wingetcreate new",
                "wingetcreate update",
                "manifests/s/Shirosoralumie648/Kiana/0.2.0/",
            ):
                self.assertIn(needle, text)

    def test_upstream_version_directory_already_exists_skips_pr(self):
        self.seed_upstream_master()
        rel = rp.winget_target_relpaths(BASE)[0]
        self.fake.set_branch_file("microsoft/winget-pkgs", "master", rel, b"PackageIdentifier: Shirosoralumie648.Kiana\n", parents=[])
        manifest_dir = self.make_manifests()
        rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV))
        self.assertEqual(rc, 0)
        self.assertEqual([c for c in self.fake.calls if c[0] == "POST"], [])
        self.assertEqual(self.fake.pulls, [])
        self.assertIn("已存在", out + err)

    def test_happy_path_opens_pr_only_force_on_own_fork_topic_branch(self):
        self.seed_upstream_master()
        sentinel_rel = "manifests/s/Other/Keep/1.0.0/keep.yaml"
        sentinel_bytes = b"PackageIdentifier: Other.Keep\n"
        self.fake.set_branch_file("microsoft/winget-pkgs", "master", sentinel_rel, sentinel_bytes)
        up_head = self.fake.repos["microsoft/winget-pkgs"]["refs"]["master"]
        up_tree = self.fake.repos["microsoft/winget-pkgs"]["commits"][up_head]["tree"]
        manifest_dir = self.make_manifests()
        rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV))
        self.assertEqual(rc, 0, err)
        self.assertEqual(len(self.fake.pulls), 1)
        pr = self.fake.pulls[0]
        self.assertEqual(pr["base"]["ref"], "master")
        self.assertEqual(pr["head"]["label"], f"{self.fake.login}:kiana-{BASE}")

        post_pulls = [c for c in self.fake.calls if c[0] == "POST" and c[1] == "/repos/microsoft/winget-pkgs/pulls"]
        self.assertEqual(len(post_pulls), 1)
        pr_payload = post_pulls[0][2]
        self.assertEqual(pr_payload["head"], f"{self.fake.login}:kiana-{BASE}")
        self.assertEqual(pr_payload["base"], "master")
        self.assertIn("Shirosoralumie648.Kiana", pr_payload["title"])
        self.assertIn(BASE, pr_payload["title"])
        self.assertIs(pr_payload.get("maintainer_can_modify"), True)

        fork = f"{self.fake.login}/winget-pkgs"
        self.assertNotEqual(fork in self.fake.repos and self.fake.repos[fork]["refs"].get("master"), None, "fork master must exist")
        # Fork master ref must remain untouched; only the topic branch moves.
        self.assertEqual(self.fake.repos[fork]["refs"]["master"], up_head)

        commits = [p for full, p in self.fake.commit_payloads if full == fork]
        self.assertEqual(len(commits), 1)
        self.assertEqual(commits[0]["parents"], [up_head])

        topic_head = self.fake.repos[fork]["refs"][f"kiana-{BASE}"]
        commit_tree_sha = self.fake.repos[fork]["commits"][topic_head]["tree"]
        tree_posts = [p for full, p in self.fake.tree_payloads if full == fork]
        self.assertTrue(tree_posts)
        self.assertEqual(tree_posts[-1]["base_tree"], up_tree)
        self.assertIsNotNone(tree_posts[-1]["base_tree"])
        self.assertTrue(commit_tree_sha)
        self.assertIn(commit_tree_sha, self.fake.repos[fork]["trees"])

        files = self.fake.read_branch_files(fork, f"kiana-{BASE}")
        self.assertEqual(files[sentinel_rel], sentinel_bytes)
        self.assertEqual(files["README.md"], b"initial\n")
        for rel in rp.winget_target_relpaths(BASE):
            self.assertEqual(files[rel], (manifest_dir / "winget" / rel).read_bytes())

        force_true_calls = [(m, path) for m, path, p, _ in self.fake.calls if isinstance(p, dict) and p.get("force") is True]
        self.assertEqual(force_true_calls, [])  # fresh topic branch uses POST /git/refs without force

    def test_existing_topic_branch_force_patches_only_fork_topic_ref(self):
        self.seed_upstream_master()
        fork = f"{self.fake.login}/winget-pkgs"
        self.fake.make_fork("microsoft/winget-pkgs", fork)
        up_head = self.fake.repos["microsoft/winget-pkgs"]["refs"]["master"]
        up_tree = self.fake.repos["microsoft/winget-pkgs"]["commits"][up_head]["tree"]
        stale = self.fake.set_branch_file(fork, f"kiana-{BASE}", "stale.txt", b"stale\n")
        manifest_dir = self.make_manifests()
        rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV))
        self.assertEqual(rc, 0, err)
        force_true_calls = [(m, path, p) for m, path, p, _ in self.fake.calls if isinstance(p, dict) and p.get("force") is True]
        self.assertEqual(len(force_true_calls), 1)
        m, path, _ = force_true_calls[0]
        self.assertEqual(m, "PATCH")
        self.assertEqual(path, f"/repos/{fork}/git/refs/heads/kiana-{BASE}")
        self.assertNotEqual(self.fake.repos[fork]["refs"][f"kiana-{BASE}"], stale)
        commits = [p for full, p in self.fake.commit_payloads if full == fork][-1:]
        self.assertEqual(len(commits), 1)
        self.assertEqual(commits[0]["parents"], [up_head])
        tree_posts = [p for full, p in self.fake.tree_payloads if full == fork]
        self.assertEqual(tree_posts[-1]["base_tree"], up_tree)
        files = self.fake.read_branch_files(fork, f"kiana-{BASE}")
        self.assertIn("README.md", files)
        self.assertNotIn("stale.txt", files)

    def test_fake_github_strictness_rejects_missing_base_tree_and_parents(self):
        token = "ghp_StrictnessToken1234567890"
        repo_path = f"{rp.API}/repos/{self.fake.login}/winget-pkgs"
        self.fake.ensure_repo(f"{self.fake.login}/winget-pkgs")
        head = self.fake.repos[f"{self.fake.login}/winget-pkgs"]["refs"]["master"]
        base_tree = self.fake.repos[f"{self.fake.login}/winget-pkgs"]["commits"][head]["tree"]
        with self.assertRaises(AssertionError):
            self.fake("POST", f"{repo_path}/git/trees", token, {"tree": []})  # missing base_tree key
        with self.assertRaises(AssertionError):
            self.fake("POST", f"{repo_path}/git/trees", token, {"base_tree": "tree-does-not-exist", "tree": []})
        status, orphan_tree = self.fake("POST", f"{repo_path}/git/trees", token, {"base_tree": None, "tree": []})
        self.assertEqual(status, 201)
        self.assertIn("sha", orphan_tree)
        with self.assertRaises(AssertionError):
            self.fake("POST", f"{repo_path}/git/commits", token,
                      {"message": "x", "tree": base_tree})  # missing parents key
        with self.assertRaises(AssertionError):
            self.fake("POST", f"{repo_path}/git/commits", token,
                      {"message": "x", "tree": base_tree, "parents": ["commit99999999"]})
        with self.assertRaises(AssertionError):
            self.fake("POST", f"{repo_path}/git/blobs", token, {})  # missing content

        # Mutation check end-to-end: if writer drops base_tree, FakeGitHub catches it
        # and submit_winget turns it into a warning (never a bogus orphan tree push).
        manifest_dir = self.make_manifests()
        real_http = self.fake

        def drop_base_tree(method, url, token=None, payload=None, timeout=30):
            if method == "POST" and url.endswith("/git/trees") and isinstance(payload, dict):
                payload = {k: v for k, v in payload.items() if k != "base_tree"}
            return real_http(method, url, token=token, payload=payload, timeout=timeout)

        with mock.patch.object(rp, "_http_json", side_effect=drop_base_tree):
            rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV))
        self.assertEqual(rc, 0)
        self.assertIn("::warning::", err)
        self.assertEqual(self.fake.pulls, [])

    def test_non_fork_winget_pkgs_repo_is_never_pushed(self):
        self.seed_upstream_master()
        login = self.fake.login
        topic = f"kiana-{BASE}"
        for parent_full in (None, "someone-else/winget-pkgs"):
            full_name = f"{login}/winget-pkgs"
            self.fake.repos.pop(full_name, None)
            self.fake.ensure_repo(full_name)
            self.fake.repos[full_name]["fork"] = parent_full is not None
            self.fake.repos[full_name]["parent"] = {"full_name": parent_full} if parent_full else None
            self.fake.set_branch_file(full_name, topic, "sentinel.txt", b"do not touch\n")
            before_head = self.fake.repos[full_name]["refs"][topic]
            summary_path = self.dir / f"summary-nonfork-{parent_full is not None}.md"
            manifest_dir = self.make_manifests()
            self.fake.calls.clear()
            rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV, GITHUB_STEP_SUMMARY=str(summary_path)))
            self.assertEqual(rc, 0)
            self.assertIn("::warning::", err)
            self.assertIn("不是", err)
            self.assertIn("wingetcreate update", err)
            summary_text = summary_path.read_text(encoding="utf-8")
            self.assertIn("wingetcreate update", summary_text)
            self.assertIn("NestedInstallerType: portable", summary_text)
            self.assertNotIn(self.WINGET_ENV["WINGET_TOKEN"], out + err + summary_text)
            self.assertEqual(self.fake.repos[full_name]["refs"][topic], before_head)
            self.assertEqual(self.fake.read_branch_files(full_name, topic)["sentinel.txt"], b"do not touch\n")
            touching = [c for c in self.fake.mutating_calls() if f"/repos/{full_name}" in c[1]]
            self.assertEqual(touching, [])
            self.assertEqual(self.fake.pulls, [])

    def test_winget_id_drives_generate_guide_and_submit_paths(self):
        self.seed_upstream_master()
        with mock.patch.object(rp, "WINGET_ID", "Acme.FooBar"):
            manifest_dir = self.make_manifests()
            expected_dir = "manifests/a/Acme/FooBar/0.2.0"
            sums_path = self._sums_for(manifest_dir)
            files, _ = rp.build_artifacts(TAG, sums_path, layout="legacy")
            self.assertEqual(sorted(p for p in files if p.startswith("winget/")), sorted("winget/" + r for r in rp.winget_target_relpaths(BASE)))
            guide = rp.winget_manual_guide(TAG, BASE, REPO)
            self.assertIn(expected_dir + "/", guide)
            self.assertNotIn("manifests/s/Shirosoralumie648", guide)
            rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV))
            self.assertEqual(rc, 0, err)
            self.assertEqual(len(self.fake.pulls), 1)
            paths_seen = [c[1] for c in self.fake.calls]
            self.assertTrue(any(p.startswith(f"/repos/microsoft/winget-pkgs/contents/{expected_dir}?") for p in paths_seen), paths_seen)
            self.assertFalse(any("Shirosoralumie648" in p and "/contents/" in p for p in paths_seen))
            fork_files = self.fake.read_branch_files(f"{self.fake.login}/winget-pkgs", f"kiana-{BASE}")
            for rel in rp.winget_target_relpaths(BASE):
                self.assertTrue(rel.startswith(expected_dir + "/"))
                self.assertIn(rel, fork_files)

    def _sums_for(self, manifest_dir: Path) -> Path:
        for p in self.dir.glob("sums-*/SHA256SUMS"):
            return p
        raise AssertionError("sums dir missing")

    def test_manual_guide_separates_three_token_purposes(self):
        guide = rp.winget_manual_guide(TAG, BASE, REPO)
        for needle in ("GH_TOKEN", "GITHUB_TOKEN", "WINGET_TOKEN", "WINGET_CREATE_GITHUB_TOKEN", "publish-packages", "submit-winget"):
            self.assertIn(needle, guide)
        self.assertIn("它不用于本仓库 `packages` 分支", guide)
        self.assertNotIn("WINGET_TOKEN` 是用于本仓库 `packages` 分支", guide)
        self.assertIn("${{ github.token }}", guide)
        self.assertNotIn("${ github.token }", guide)

    def test_invalid_winget_id_generate_returns_2_without_traceback(self):
        manifest_dir = self.make_manifests()
        sums_path = self._sums_for(manifest_dir)
        for bad_id in ("BadID", "Bad.Owner/Extra", ""):
            with self.subTest(bad_id=bad_id):
                with mock.patch.object(rp, "WINGET_ID", bad_id):
                    with self.assertRaises(ValueError):
                        rp.winget_target_dir(BASE)
                    err_buf = io.StringIO()
                    with contextlib.redirect_stderr(err_buf):
                        rc = rp.main(["generate", "--tag", TAG, "--checksums", str(sums_path),
                                      "--out", str(self.dir / f"bad-id-out-{len(bad_id)}"), "--layout", "legacy"])
                    self.assertEqual(rc, 2)
                    self.assertIn("生成包管理器清单失败", err_buf.getvalue())
                    self.assertNotIn("Traceback", err_buf.getvalue())

    def test_winget_payload_and_transport_failures_return_zero_with_untruncated_guide(self):
        secret = "ghp_WingetPayloadSecretToken123456789"
        env = {"WINGET_TOKEN": secret}
        manifest_dir = self.make_manifests()
        full_guide = rp.winget_manual_guide(TAG, BASE, REPO)
        guide_needles = ("wingetcreate new", "wingetcreate update", "NestedInstallerType: portable", "方式二", f"package-manifests-{TAG}", "manifests/s/Shirosoralumie648/Kiana/0.2.0/")

        malformed_user_payloads = ([], {"id": 123}, {"login": None}, {"login": "bad login!!"}, "nope")
        for bad in malformed_user_payloads:
            summary = self.dir / "summary-payload.md"
            if summary.exists():
                summary.unlink()

            def fake_http(method, url, token=None, payload=None, timeout=30, _bad=bad):
                if url.endswith("/user"):
                    return 200, _bad
                raise AssertionError(f"unexpected call after bad /user: {method} {url}")

            with mock.patch.object(rp, "_http_json", side_effect=fake_http):
                rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(env, GITHUB_STEP_SUMMARY=str(summary)))
            combined = out + err + summary.read_text(encoding="utf-8")
            self.assertEqual(rc, 0, bad)
            self.assertIn("::warning::", combined)
            for needle in guide_needles:
                self.assertIn(needle, err)
                self.assertIn(needle, summary.read_text(encoding="utf-8"))
            self.assertNotIn(secret, combined)

        # Realistic ~400 char 422 body on POST /pulls containing the token; closed PR URL must not appear.
        self.fake.pulls.append({
            "number": 12, "state": "closed",
            "html_url": "https://github.com/microsoft/winget-pkgs/pull/12",
            "title": "closed old",
            "head": {"label": f"{self.fake.login}:kiana-{BASE}", "ref": f"kiana-{BASE}"},
            "base": {"ref": "master"},
        })
        filler = "x" * 320
        err_body = (filler + f" token={secret} " + "y" * 120).encode("utf-8")
        summary = self.dir / "summary-422.md"

        pull_post_attempts: list[str] = []

        def raise_422(req, timeout=30):
            url = req.full_url
            if url.endswith("/pulls") and req.get_method() == "POST":
                pull_post_attempts.append(url)
                raise urllib_error.HTTPError(url, 422, "Unprocessable Entity", hdrs=None, fp=io.BytesIO(err_body))
            return _real_api_via_fake(self.fake, req, timeout)

        with mock.patch.object(rp, "_http_json", self._real_http_json), \
                mock.patch.object(rp.urllib_request, "urlopen", side_effect=raise_422):
            rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(env, GITHUB_STEP_SUMMARY=str(summary)))
        summary_text = summary.read_text(encoding="utf-8")
        combined = out + err + summary_text
        self.assertEqual(rc, 0)
        self.assertIn("::warning::", combined)
        for needle in guide_needles:
            self.assertIn(needle, err)
            self.assertIn(needle, summary_text)
        self.assertIn("https://github.com/microsoft/winget-pkgs/compare/master...tester:kiana-0.2.0?expand=1", err)
        self.assertIn("https://github.com/microsoft/winget-pkgs/compare/master...tester:kiana-0.2.0?expand=1", summary_text)
        self.assertNotIn("pull/12", err)
        self.assertNotIn("pull/12", summary_text)
        self.assertNotIn(secret, combined)
        self.assertEqual(len(pull_post_attempts), 1)
        self.assertEqual(pull_post_attempts[0], "https://api.github.com/repos/microsoft/winget-pkgs/pulls")

    def test_existing_open_pr_not_duplicated(self):
        self.seed_upstream_master()
        self.fake.pulls.append({
            "number": 55,
            "state": "open",
            "html_url": "https://github.com/microsoft/winget-pkgs/pull/55",
            "title": "existing",
            "head": {"label": f"{self.fake.login}:kiana-{BASE}", "ref": f"kiana-{BASE}"},
            "base": {"ref": "master"},
        })
        manifest_dir = self.make_manifests()
        rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV))
        self.assertEqual(rc, 0)
        post_pulls = [c for c in self.fake.calls if c[0] == "POST" and c[1].endswith("/pulls")]
        self.assertEqual(post_pulls, [])
        self.assertEqual(len(self.fake.pulls), 1)
        self.assertIn("https://github.com/microsoft/winget-pkgs/pull/55", out + err)

    def test_post_pulls_failure_never_retries_post_and_finds_new_open_pr(self):
        self.seed_upstream_master()
        self.fake.fail_post_pulls = rp.GitHubApiError(500, "Internal Server Error")
        self.fake.create_pr_on_failed_post = True
        manifest_dir = self.make_manifests()
        rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV))
        self.assertEqual(rc, 0)
        post_pulls = [c for c in self.fake.calls if c[0] == "POST" and c[1].endswith("/pulls")]
        self.assertEqual(len(post_pulls), 1)
        self.assertEqual(len(self.fake.pulls), 1)
        self.assertIn(self.fake.pulls[0]["html_url"], out + err)

    def test_post_pulls_failure_ignores_closed_prs_warns_and_never_fails(self):
        self.seed_upstream_master()
        self.fake.pulls.append({
            "number": 12,
            "state": "closed",
            "html_url": "https://github.com/microsoft/winget-pkgs/pull/12",
            "title": "closed old",
            "head": {"label": f"{self.fake.login}:kiana-{BASE}", "ref": f"kiana-{BASE}"},
            "base": {"ref": "master"},
        })
        self.fake.fail_post_pulls = rp.GitHubApiError(403, f"forbidden {self.WINGET_ENV['WINGET_TOKEN']}")
        manifest_dir = self.make_manifests()
        summary_path = self.dir / "summary-post-pulls-closed.md"
        rc, out, err = self.run_cli(self.cmd(manifest_dir), dict(self.WINGET_ENV, GITHUB_STEP_SUMMARY=str(summary_path)))
        self.assertEqual(rc, 0)
        post_pulls = [c for c in self.fake.calls if c[0] == "POST" and c[1].endswith("/pulls")]
        self.assertEqual(len(post_pulls), 1)
        summary_text = summary_path.read_text(encoding="utf-8")
        self.assertIn("::warning::", err)
        for text in (err, summary_text):
            for needle in ("wingetcreate new", "wingetcreate update", "NestedInstallerType: portable", "方式二",
                           f"package-manifests-{TAG}", "WINGET_CREATE_GITHUB_TOKEN",
                           "manifests/s/Shirosoralumie648/Kiana/0.2.0/"):
                self.assertIn(needle, text)
            self.assertNotIn(self.WINGET_ENV["WINGET_TOKEN"], text)
            self.assertNotIn("pull/12", text)

    def test_real_local_http_server_truncated_winget_body_never_raises(self):
        import http.server
        import threading

        secret = "ghp_LocalWingetHttpSecretToken1234567"
        manifest_dir = self.make_manifests()
        hits: list[str] = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                hits.append(self.path)
                body = b'{"login": "tester"}'
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body) + 400))
                self.end_headers()
                self.wfile.write(body[:5])
                self.wfile.flush()
                self.close_connection = True

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def cleanup():
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

        self.addCleanup(cleanup)
        def rewrite_urlopen(req, timeout=30):
            import http.client
            path = req.full_url.replace("https://api.github.com", "")
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
            try:
                conn.request(req.get_method(), path, body=req.data)
                resp = conn.getresponse()
                return _FakeHttpResponse(resp.status, resp.read())
            finally:
                conn.close()

        summary = self.dir / "summary-local-http-winget-truncated.md"
        with mock.patch.object(rp, "_http_json", self._real_http_json), \
                mock.patch.object(rp.urllib_request, "urlopen", side_effect=rewrite_urlopen):
            rc, out, err = self.run_cli(
                self.cmd(manifest_dir),
                {"WINGET_TOKEN": secret, "GITHUB_STEP_SUMMARY": str(summary)},
            )
        self.assertEqual(rc, 0)
        self.assertTrue(hits)
        summary_text = summary.read_text(encoding="utf-8")
        for text in (err, summary_text):
            self.assertIn("::warning::", text)
            self.assertIn("wingetcreate update", text)
            self.assertNotIn(secret, text)

    def test_submit_winget_user_list_and_seq_non_interference_with_publish(self):
        secret = "ghp_SeqTransportSecretToken123456789"
        manifest_dir = self.make_manifests()

        real_http = self.fake

        def user_list(method, url, token=None, payload=None, timeout=30):
            if url.endswith("/user"):
                return 200, []
            return real_http(method, url, token=token, payload=payload, timeout=timeout)

        summary1 = self.dir / "summary-user-list.md"
        with mock.patch.object(rp, "_http_json", side_effect=user_list):
            rc, out, err = self.run_cli(
                ["submit-winget", "--tag", TAG, "--manifest-dir", str(manifest_dir)],
                {"WINGET_TOKEN": secret, "GITHUB_STEP_SUMMARY": str(summary1)},
            )
        self.assertEqual(rc, 0)
        self.assertIn("::warning::", err)
        self.assertIn("wingetcreate update", summary1.read_text(encoding="utf-8"))
        self.assertNotIn(secret, err + summary1.read_text(encoding="utf-8"))

        # Sequential execution under transport failure: publish fails softly, submit-winget still runs and returns 0.
        summary2 = self.dir / "summary-seq-transport.md"
        with mock.patch.object(rp, "_http_json", side_effect=http.client.IncompleteRead(b"short", 100)):
            rc1, out1, err1 = self.run_cli(
                ["publish-packages", "--tag", TAG, "--manifest-dir", str(manifest_dir)],
                {"GH_TOKEN": secret, "GITHUB_STEP_SUMMARY": str(summary2)},
            )
            rc2, out2, err2 = self.run_cli(
                ["submit-winget", "--tag", TAG, "--manifest-dir", str(manifest_dir)],
                {"WINGET_TOKEN": secret, "GITHUB_STEP_SUMMARY": str(summary2)},
            )
        self.assertEqual((rc1, rc2), (0, 0))
        summary_text = summary2.read_text(encoding="utf-8")
        self.assertIn("publish-packages --tag v0.2.0 --manifest-dir", err1)
        self.assertIn("wingetcreate update", err2)
        self.assertIn("publish-packages --tag v0.2.0 --manifest-dir", summary_text)
        self.assertIn("wingetcreate update", summary_text)
        self.assertNotIn(secret, err1 + err2 + summary_text)

    def test_api_outage_does_not_fail_release_or_leak_token(self):
        self.seed_upstream_master()
        manifest_dir = self.make_manifests()
        summary_path = self.dir / "summary.md"
        self.fake.fail_all = True
        env = dict(self.WINGET_ENV, GITHUB_STEP_SUMMARY=str(summary_path))
        rc, out, err = self.run_cli(self.cmd(manifest_dir), env)
        self.assertEqual(rc, 0)
        combined = out + err + summary_path.read_text(encoding="utf-8")
        self.assertIn("::warning::", combined)
        self.assertNotIn(self.WINGET_ENV["WINGET_TOKEN"], combined)


class TestWorkflowAndRepoContract(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        header, cls.jobs = cls.workflow.split("\njobs:\n", 1)
        cls.header = header
        cls.blocks: dict[str, str] = {}
        current = None
        buf: list[str] = []
        for line in cls.jobs.splitlines(keepends=True):
            m = re.match(r"^  ([A-Za-z0-9_-]+):\n$", line)
            if m:
                if current is not None:
                    cls.blocks[current] = "".join(buf)
                current = m.group(1)
                buf = [line]
            else:
                buf.append(line)
        if current is not None:
            cls.blocks[current] = "".join(buf)

    def test_packages_job_permissions_and_triggers(self):
        self.assertNotIn("permissions: write-all", self.workflow)
        self.assertNotIn("contents: write", self.header)
        self.assertIn("packages", self.blocks)
        pkg = self.blocks["packages"]
        self.assertIn("needs: [prepare, release]", pkg)
        self.assertIn("if: ${{ !cancelled() && needs.prepare.outputs.publish == 'true' && needs.release.result == 'success' }}", pkg)
        self.assertIn("group: kiana-packages-publish", pkg)
        self.assertIn("cancel-in-progress: false", pkg)
        self.assertIn("environment:\n", pkg)
        self.assertIn("deployment: false", pkg)
        self.assertIn("permissions:\n      actions: read\n      contents: write\n", pkg)
        self.assertIn("persist-credentials: false", pkg)
        self.assertIn('python-version: "3.12"', pkg)
        self.assertIn("scripts/release_packages.py generate", pkg)
        self.assertIn("publish-packages", pkg)
        self.assertIn("submit-winget", pkg)
        self.assertIn("WINGET_TOKEN: ${{ secrets.WINGET_TOKEN }}", pkg)
        self.assertIn("package-manifests-${{ needs.prepare.outputs.tag }}", pkg)
        self.assertIn("if-no-files-found: warn", pkg)
        self.assertNotIn("if-no-files-found: error", pkg)
        self.assertIn("retention-days: 14", pkg)
        self.assertNotIn("scripts/test_release_packages.py", pkg)
        self.assertIn("test_release*.py", self.blocks["gates"])
        self.assertNotIn("continue-on-error", self.workflow)
        self.assertNotIn("continue-on-error", pkg)
        self.assertNotIn("|| true", pkg)
        self.assertIsNone(re.search(r"\|\|[ \t]*true\s*$", self.workflow, flags=re.M))
        self.assertNotIn("scripts/release_ci.py publish", pkg)

    @staticmethod
    def _run_commands(job_block: str) -> list[str]:
        lines = job_block.splitlines()
        cmds: list[str] = []
        i = 0
        while i < len(lines):
            m = re.match(r"^(\s*)(?:-\s+)?run:\s*\|\s*$", lines[i])
            if m:
                indent = len(m.group(1)) + 2
                i += 1
                body_lines = []
                while i < len(lines) and (not lines[i].strip() or len(lines[i]) - len(lines[i].lstrip()) >= indent):
                    body_lines.append(lines[i][indent:])
                    i += 1
                text = re.sub(r"\\\s*\n", " ", "\n".join(body_lines))
                for logical in text.splitlines():
                    if logical.strip():
                        cmds.append(logical.strip())
                continue
            i += 1
        return cmds

    def _check_packages_job_commands(self, pkg: str) -> tuple[list[str], list[str], list[str]]:
        self.assertNotIn("continue-on-error", pkg)
        self.assertNotIn("|| true", pkg)
        self.assertIsNone(re.search(r"\|\|[ \t]*true\s*$", pkg, flags=re.M))
        self.assertIsNone(re.search(r"(?m)^\s*continue-on-error\s*:", pkg))
        cmds = self._run_commands(pkg)
        generate_cmds = [c for c in cmds if "release_packages.py" in c and "generate" in shlex.split(c)]
        publish_cmds = [c for c in cmds if "publish-packages" in c]
        winget_cmds = [c for c in cmds if "submit-winget" in c]
        self.assertEqual(len(generate_cmds), 1, cmds)
        self.assertEqual(len(publish_cmds), 1, cmds)
        self.assertEqual(len(winget_cmds), 1, cmds)

        gen_argv = shlex.split(generate_cmds[0])
        pub_argv = shlex.split(publish_cmds[0])
        win_argv = shlex.split(winget_cmds[0])
        self.assertEqual(gen_argv[0], "python3")
        self.assertIn("-B", gen_argv)
        for flag in ("--tag", "--checksums", "--out"):
            self.assertIn(flag, gen_argv)
            self.assertEqual(gen_argv.count(flag), 1)
        self.assertEqual(gen_argv[gen_argv.index("--tag") + 1], "$TAG")
        self.assertEqual(gen_argv[gen_argv.index("--checksums") + 1], "$RUNNER_TEMP/pkg-sums/SHA256SUMS")
        out_raw = gen_argv[gen_argv.index("--out") + 1]
        self.assertEqual(out_raw, "$RUNNER_TEMP/pkg-out")
        self.assertIn("--non-blocking", gen_argv)
        self.assertEqual(gen_argv.count("--non-blocking"), 1)
        for argv in (pub_argv, win_argv):
            self.assertIn("--manifest-dir", argv)
            self.assertEqual(argv.count("--manifest-dir"), 1)
            self.assertNotIn("--out", argv)
            self.assertNotIn("--dir", argv)
            self.assertEqual(argv[argv.index("--manifest-dir") + 1], out_raw)
            self.assertEqual(argv[argv.index("--tag") + 1], "$TAG")
        return gen_argv, pub_argv, win_argv

    def test_packages_job_argument_and_shell_mutations_are_caught(self):
        pkg = self.blocks["packages"]
        self._check_packages_job_commands(pkg)

        mutants = [
            pkg.replace('--manifest-dir "$RUNNER_TEMP/pkg-out"', '--dir "$RUNNER_TEMP/pkg-out"'),
            pkg.replace('--out "$RUNNER_TEMP/pkg-out"', '--out "$RUNNER_TEMP/elsewhere"'),
            pkg.replace("    runs-on:", "    continue-on-error: true\n    runs-on:", 1),
            pkg.replace('            --tag "$TAG" --manifest-dir "$RUNNER_TEMP/pkg-out"',
                        '            --tag "$TAG" --manifest-dir "$RUNNER_TEMP/pkg-out" || true'),
        ]
        # Continuation-line variant of || true:
        cont_mutant = pkg.replace(
            'python3 -B scripts/release_packages.py publish-packages \\\n            --tag "$TAG" --manifest-dir "$RUNNER_TEMP/pkg-out"',
            'python3 -B scripts/release_packages.py publish-packages \\\n            || true \\\n            --tag "$TAG" --manifest-dir "$RUNNER_TEMP/pkg-out"',
        )
        mutants.append(cont_mutant)
        for i, m in enumerate(mutants):
            if m == pkg:
                self.fail(f"mutation {i} did not alter the workflow text")
            with self.subTest(mutation=i):
                with self.assertRaises(AssertionError):
                    self._check_packages_job_commands(m)

        noblock_mutant = pkg.replace(" " + chr(92) + chr(10) + "            --non-blocking", "", 1)
        self.assertNotEqual(noblock_mutant, pkg)
        mutants.append(noblock_mutant)

        # Argparse itself rejects --dir for publish-packages and submit-winget.
        for subcmd in ("publish-packages", "submit-winget"):
            with self.assertRaises(SystemExit) as ctx, contextlib.redirect_stderr(io.StringIO()):
                rp.main([subcmd, "--tag", TAG, "--dir", "/tmp/nonexistent"])
            self.assertEqual(ctx.exception.code, 2)

    def test_packages_steps_flags_paths_and_argparse_end_to_end(self):
        pkg = self.blocks["packages"]
        gen_argv, pub_argv, win_argv = self._check_packages_job_commands(pkg)

        # Execute the exact argv strings through rp.main with real files on disk:
        # proves argparse accepts every flag and publish/submit read what generate wrote.
        with tempfile.TemporaryDirectory() as tmp:
            runner_temp = Path(tmp)
            sums_dir = runner_temp / "pkg-sums"
            sums_dir.mkdir(parents=True)
            (sums_dir / "SHA256SUMS").write_text(fake_sums(TAG), encoding="ascii")
            env = clean_env(TAG=TAG, RUNNER_TEMP=str(runner_temp), GH_TOKEN="gh-token-e2e",
                            WINGET_TOKEN="ghp_WingetEndToEndToken123456", GITHUB_STEP_SUMMARY="")

            def expand(argv: list[str]) -> list[str]:
                return [a.replace("$RUNNER_TEMP", str(runner_temp)).replace("$TAG", TAG) for a in argv]

            fake = FakeGitHub()
            with mock.patch.dict(os.environ, env, clear=True), \
                    mock.patch.object(rp, "_http_json", side_effect=fake), \
                    mock.patch.object(rp, "_http_text", return_value='MULTICALL_MARKER = "KIANA-MULTICALL"\n'), \
                    mock.patch.object(rp, "_sleep", return_value=None):
                self.assertEqual(rp.main(expand(gen_argv[gen_argv.index("generate"):])), 0)
                self.assertEqual(rp.main(expand(pub_argv[pub_argv.index("publish-packages"):])), 0)
                self.assertEqual(rp.main(expand(win_argv[win_argv.index("submit-winget"):])), 0)
            self.assertIn("packages", fake.repos[REPO]["refs"])
            self.assertEqual(len(fake.pulls), 1)

    def test_ci_generate_non_blocking_never_fails_release_and_keeps_default_strict(self):
        with tempfile.TemporaryDirectory() as tmp:
            runner = Path(tmp)
            sd = runner / "sums"
            sd.mkdir()
            (sd / "SHA256SUMS").write_text(fake_sums(TAG), encoding="ascii")
            out_ok = runner / "out-ok"
            rc = rp.main(["generate", "--tag", TAG, "--checksums", str(sd / "SHA256SUMS"),
                          "--out", str(out_ok), "--layout", "multicall"])
            self.assertEqual(rc, 0)
            self.assertTrue((out_ok / "bucket/kiana.json").is_file())

            summary = runner / "summary.md"
            env = clean_env(TAG=TAG, GITHUB_STEP_SUMMARY=str(summary))
            with mock.patch.dict(os.environ, env, clear=True):
                out1, err1 = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(out1), contextlib.redirect_stderr(err1):
                    rc_nb = rp.main(["generate", "--tag", "not-a-tag", "--checksums", str(sd / "SHA256SUMS"),
                                     "--out", str(runner / "o1"), "--non-blocking"])
                self.assertEqual(rc_nb, 0)
                self.assertIn("::warning::", err1.getvalue())
                self.assertIn("publish-packages --tag not-a-tag --manifest-dir", err1.getvalue())
                summary_text = summary.read_text(encoding="utf-8")
                self.assertIn("::warning::", summary_text)
                self.assertIn("publish-packages --tag not-a-tag --manifest-dir", summary_text)

                out2, err2 = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(out2), contextlib.redirect_stderr(err2):
                    rc_default = rp.main(["generate", "--tag", "not-a-tag", "--checksums", str(sd / "SHA256SUMS"),
                                          "--out", str(runner / "o2"), "--layout", "legacy"])
                self.assertEqual(rc_default, 2)

            pkg = self.blocks["packages"]
            gen_cmds = [c for c in self._run_commands(pkg) if " generate " in f" {c} "]
            self.assertEqual(len(gen_cmds), 1)
            self.assertIn("--non-blocking", shlex.split(gen_cmds[0]))
            pkg_no_nb = pkg.replace("--non-blocking", "", 1)
            self.assertNotEqual(pkg_no_nb, pkg)
            with self.assertRaises(AssertionError):
                self._check_packages_job_commands(pkg_no_nb)

    def test_only_expected_jobs_have_contents_write_or_publish(self):
        writers = []
        publishers = []
        current = None
        for line in self.jobs.splitlines():
            m = re.match(r"^  ([A-Za-z0-9_-]+):$", line)
            if m:
                current = m.group(1)
            if "contents: write" in line:
                self.assertIsNotNone(current)
                writers.append(current)
            if not line.lstrip().startswith("#") and "scripts/release_ci.py publish" in line:
                publishers.append(current)
        self.assertEqual(sorted(writers), ["packages", "promote", "record", "release"])
        self.assertEqual(publishers, ["release"])

    def test_promote_and_record_guards_and_needs_match_approved_workflow(self):
        # record.needs 加入 cloud 是协调者 2026-12-28 批准的例外扩展：
        # 让 scripts/auto_release.py 的自动失败记录能看到 cloud 构建失败。
        self.assertIn("needs: [prepare, gates, desktop, ide, build, cloud, verify, attest, release, promote]", self.blocks["record"])
        self.assertIn("needs: [prepare, verify]", self.blocks["promote"])
        for name in ("promote", "record"):
            cond = [l for l in self.blocks[name].splitlines() if l.startswith("    if: ")]
            self.assertTrue(cond and cond[0].startswith("    if: ${{ inputs.automatic && "), cond)

    def test_wave_d1_and_rust_doc_invariants_still_hold(self):
        self.assertEqual(self.workflow.count("name: release-vscode"), 2)
        self.assertNotIn("desktop/src-tauri", self.workflow)
        self.assertNotIn("desktop/ui/", self.workflow)
        self.assertIn("needs: [prepare, build, desktop, ide, cloud]", self.workflow)
        self.assertIn("pattern: kiana-ide-package-*", self.workflow)
        doc = (ROOT / "docs/wiki/13-release-and-compatibility.md").read_text(encoding="utf-8")
        for needle in ("## 构建证明、签名和自更新", "KIANA_RELEASE_UPDATE_KEYS",
                       "scripts/check_release_artifacts.py", "SHA256SUMS"):
            self.assertIn(needle, doc)
        rust = (ROOT / "crates/kiana-coding-agent/tests/release_artifacts.rs").read_text(encoding="utf-8")
        self.assertIn('assert_eq!(writers, ["packages", "promote", "record", "release"]);', rust)

    def test_external_actions_pinned_by_sha(self):
        for line in self.workflow.splitlines():
            line = line.strip()
            if line.startswith("uses: "):
                ref = line.split()[1]
                if ref.startswith("./"):
                    continue
                sha = ref.split("@", 1)[1]
                self.assertRegex(sha, r"^[0-9a-f]{40}$", ref)


POSIX_INSTALL_BLOCK = 'if (\n  KIANA_INSTALL_TMP="$(mktemp "${TMPDIR:-/tmp}/kiana-install.XXXXXX")" || exit 1\n  trap \'rm -f "$KIANA_INSTALL_TMP"\' EXIT\n  curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh -o "$KIANA_INSTALL_TMP" || exit 1\n  bash "$KIANA_INSTALL_TMP" || exit 1\n); then\n  export PATH="${KIANA_INSTALL_ROOT:-$HOME/.kiana}/bin:$PATH"\n  hash -r\n  kiana --version\nelse\n  printf \'%s\\n\' \'Kiana 安装失败：未修改当前会话 PATH，也未执行版本验证。\'\n  false\nfi'

POWERSHELL_INSTALL_BLOCK = '$kianaInstaller = Join-Path $env:TEMP ("kiana-install-" + [Guid]::NewGuid().ToString("N") + ".ps1")\ntry {\n  Invoke-WebRequest -Uri \'https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1\' -OutFile $kianaInstaller -ErrorAction Stop\n  powershell -NoProfile -ExecutionPolicy Bypass -File $kianaInstaller\n  if ($LASTEXITCODE -ne 0) { throw "Kiana 安装失败（退出码 $LASTEXITCODE），未修改会话 PATH" }\n} finally {\n  Remove-Item -LiteralPath $kianaInstaller -Force -ErrorAction SilentlyContinue\n}\n$kianaRoot = if ($env:KIANA_INSTALL_ROOT) { $env:KIANA_INSTALL_ROOT } else { Join-Path $HOME \'.kiana\' }\n$env:Path = (Join-Path $kianaRoot \'bin\') + \';\' + $env:Path\nkiana --version'

MANUAL_POSIX_BLOCK = '(\n  : "${TAG:?请先执行 export TAG=vX.Y.Z 指定发布标签（不要把旧版写死）}" || exit 1\n  PLATFORM="${PLATFORM:-linux-x86_64}"\n  BIN_DIR="${KIANA_MANUAL_BIN_DIR:-$HOME/.local/bin}"\n  BASE_URL="${KIANA_RELEASE_BASE_URL:-https://github.com/shirosoralumie648/kiana/releases/download/$TAG}"\n  WORK="$(mktemp -d "${TMPDIR:-/tmp}/kiana-manual.XXXXXX")" || exit 1\n  trap \'rm -r -- "$WORK"\' EXIT\n  ARCHIVE="kiana-${TAG}-${PLATFORM}.tar.gz"\n  curl -fsSL "$BASE_URL/SHA256SUMS" -o "$WORK/SHA256SUMS" || exit 1\n  curl -fsSL "$BASE_URL/$ARCHIVE" -o "$WORK/$ARCHIVE" || exit 1\n  awk -v file="$ARCHIVE" \'$2 == file { line=$0; count++ } END { if (count != 1) exit 1; print line }\' "$WORK/SHA256SUMS" > "$WORK/selected.sha256" || exit 1\n  ( cd "$WORK" || exit 1\n    if command -v sha256sum >/dev/null 2>/dev/null; then\n      sha256sum --strict -c selected.sha256 || exit 1\n    else\n      shasum -a 256 -c selected.sha256 || exit 1\n    fi\n  ) || exit 1\n  mkdir -p "$WORK/src" || exit 1\n  tar -xzf "$WORK/$ARCHIVE" -C "$WORK/src" || exit 1\n  SRC="$WORK/src/kiana-${TAG}-${PLATFORM}"\n  if [ ! -d "$SRC" ]; then SRC="$WORK/src"; fi\n  [ -f "$SRC/kiana" ] || exit 1\n  mkdir -p "$WORK/stage" || exit 1\n  install -m 755 "$SRC/kiana" "$WORK/stage/kiana" || exit 1\n  if [ -f "$SRC/KIANA-MULTICALL" ]; then\n    printf \'kiana-rpc\\nkiana-host\\n\' | cmp -s - "$SRC/KIANA-MULTICALL" || exit 1\n    ln "$SRC/kiana" "$WORK/stage/kiana-rpc" || exit 1\n    ln "$SRC/kiana" "$WORK/stage/kiana-host" || exit 1\n  else\n    install -m 755 "$SRC/kiana-rpc" "$WORK/stage/kiana-rpc" || exit 1\n    install -m 755 "$SRC/kiana-host" "$WORK/stage/kiana-host" || exit 1\n  fi\n  if [ -f "$SRC/kiana-codex" ]; then install -m 755 "$SRC/kiana-codex" "$WORK/stage/kiana-codex" || exit 1; fi\n  mkdir -p "$BIN_DIR" || exit 1\n  install -m 755 "$WORK/stage/kiana" "$BIN_DIR/kiana" || exit 1\n  install -m 755 "$WORK/stage/kiana-rpc" "$BIN_DIR/kiana-rpc" || exit 1\n  install -m 755 "$WORK/stage/kiana-host" "$BIN_DIR/kiana-host" || exit 1\n  if [ -f "$WORK/stage/kiana-codex" ]; then install -m 755 "$WORK/stage/kiana-codex" "$BIN_DIR/kiana-codex" || exit 1; fi\n  "$BIN_DIR/kiana" --version || exit 1\n)'

MANUAL_PS_BLOCK = '$Tag = $env:TAG\nif (-not $Tag) { throw "请先执行 `$env:TAG = \'vX.Y.Z\'` 指定发布标签" }\n$Platform = if ($env:PLATFORM) { $env:PLATFORM } else { \'windows-x86_64\' }\n$BinDir = if ($env:KIANA_MANUAL_BIN_DIR) { $env:KIANA_MANUAL_BIN_DIR } else { Join-Path $HOME \'.local\\bin\' }\n$BaseUrl = if ($env:KIANA_RELEASE_BASE_URL) { $env:KIANA_RELEASE_BASE_URL } else { "https://github.com/shirosoralumie648/kiana/releases/download/$Tag" }\n$Work = Join-Path $env:TEMP ("kiana-manual-" + [Guid]::NewGuid().ToString("N"))\nNew-Item -ItemType Directory -Path $Work -ErrorAction Stop | Out-Null\ntry {\n  $Archive = "kiana-$Tag-$Platform.zip"\n  Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS" -OutFile (Join-Path $Work \'SHA256SUMS\') -ErrorAction Stop\n  Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile (Join-Path $Work $Archive) -ErrorAction Stop\n  $Expected = @(Get-Content (Join-Path $Work \'SHA256SUMS\') | Where-Object { $_ -cmatch (\'^[a-f0-9]{64}  \' + [regex]::Escape($Archive) + \'$\') })\n  $ZipPath = Join-Path $Work $Archive\n  $Actual = (Get-FileHash $ZipPath -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()\n  if ($Expected.Count -ne 1 -or $Expected[0] -cne "$Actual  $Archive") { throw "SHA-256 mismatch or entry count != 1" }\n  $SrcRoot = Join-Path $Work \'src\'\n  Expand-Archive -LiteralPath $ZipPath -DestinationPath $SrcRoot -ErrorAction Stop\n  $Src = Join-Path $SrcRoot "kiana-$Tag-$Platform"\n  if (-not (Test-Path -LiteralPath $Src)) { $Src = $SrcRoot }\n  $KianaExe = Join-Path $Src \'kiana.exe\'\n  if (-not (Test-Path -LiteralPath $KianaExe)) { throw "archive missing kiana.exe" }\n  $Stage = Join-Path $Work \'stage\'\n  New-Item -ItemType Directory -Path $Stage -ErrorAction Stop | Out-Null\n  Copy-Item -LiteralPath $KianaExe -Destination (Join-Path $Stage \'kiana.exe\') -ErrorAction Stop\n  if (Test-Path -LiteralPath (Join-Path $Src \'KIANA-MULTICALL\')) {\n    if ([IO.File]::ReadAllText((Join-Path $Src \'KIANA-MULTICALL\')) -cne "kiana-rpc`nkiana-host`n") { throw "Invalid KIANA-MULTICALL" }\n    New-Item -ItemType HardLink -Path (Join-Path $Stage \'kiana-rpc.exe\') -Target (Join-Path $Stage \'kiana.exe\') -ErrorAction Stop | Out-Null\n    New-Item -ItemType HardLink -Path (Join-Path $Stage \'kiana-host.exe\') -Target (Join-Path $Stage \'kiana.exe\') -ErrorAction Stop | Out-Null\n  } else {\n    Copy-Item -LiteralPath (Join-Path $Src \'kiana-rpc.exe\') -Destination (Join-Path $Stage \'kiana-rpc.exe\') -ErrorAction Stop\n    Copy-Item -LiteralPath (Join-Path $Src \'kiana-host.exe\') -Destination (Join-Path $Stage \'kiana-host.exe\') -ErrorAction Stop\n  }\n  $CodexExe = Join-Path $Src \'kiana-codex.exe\'\n  if (Test-Path -LiteralPath $CodexExe) { Copy-Item -LiteralPath $CodexExe -Destination (Join-Path $Stage \'kiana-codex.exe\') -ErrorAction Stop }\n  New-Item -ItemType Directory -Path $BinDir -Force -ErrorAction Stop | Out-Null\n  Copy-Item -LiteralPath (Join-Path $Stage \'kiana.exe\') -Destination (Join-Path $BinDir \'kiana.exe\') -Force -ErrorAction Stop\n  Copy-Item -LiteralPath (Join-Path $Stage \'kiana-rpc.exe\') -Destination (Join-Path $BinDir \'kiana-rpc.exe\') -Force -ErrorAction Stop\n  Copy-Item -LiteralPath (Join-Path $Stage \'kiana-host.exe\') -Destination (Join-Path $BinDir \'kiana-host.exe\') -Force -ErrorAction Stop\n  if (Test-Path -LiteralPath (Join-Path $Stage \'kiana-codex.exe\')) { Copy-Item -LiteralPath (Join-Path $Stage \'kiana-codex.exe\') -Destination (Join-Path $BinDir \'kiana-codex.exe\') -Force -ErrorAction Stop }\n  & (Join-Path $BinDir \'kiana.exe\') --version\n  if ($LASTEXITCODE -ne 0) { throw "kiana --version failed" }\n} finally {\n  Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue\n}'

UNINSTALL_POSIX_BLOCK = '(\n  KIANA_UNINSTALL_TMP="$(mktemp "${TMPDIR:-/tmp}/kiana-uninstall.XXXXXX")" || exit 1\n  trap \'rm -f "$KIANA_UNINSTALL_TMP"\' EXIT\n  curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh -o "$KIANA_UNINSTALL_TMP" || exit 1\n  bash "$KIANA_UNINSTALL_TMP" --uninstall --dry-run || exit 1\n)'

UNINSTALL_PS_BLOCK = '$kianaUninstallScript = Join-Path $env:TEMP ("kiana-uninstall-" + [Guid]::NewGuid().ToString("N") + ".ps1")\ntry {\n  Invoke-WebRequest -Uri \'https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1\' -OutFile $kianaUninstallScript -ErrorAction Stop\n  powershell -NoProfile -ExecutionPolicy Bypass -File $kianaUninstallScript -Uninstall -DryRun\n  if ($LASTEXITCODE -ne 0) { throw "Kiana 卸载试运行失败（退出码 $LASTEXITCODE）" }\n} finally {\n  Remove-Item -LiteralPath $kianaUninstallScript -Force -ErrorAction SilentlyContinue\n}'

SCOOP_INSTALL_URL = "https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json"
LATEST_RELEASE_URL = "https://github.com/shirosoralumie648/kiana/releases/latest"
CLI_STATUS_INITIAL = "当前为静态模式：点击平台按钮前往最新发布页下载对应文件；联网且 GitHub API 未限流时会自动变成直链。"
CLI_STATUS_CATCH = "未能自动获取最新版本号（GitHub API 匿名额度限流、离线或超时）。下方按钮仍可前往最新发布页手动下载，全部安装命令与说明可直接使用。"
IDE_MISSING_TEXT = "未附带 IDE 安装包，请查看下方三种替代获取方式"
ARCH_LABEL_TO_PLATFORM = {
    "下载 Linux x86_64": "linux-x86_64",
    "下载 macOS arm64": "macos-aarch64",
    "下载 macOS x86_64": "macos-x86_64",
    "下载 Windows x64": "windows-x86_64",
}
SECTION_IDS = (
    "choose", "direct-download", "script-install", "package-managers", "ide-download",
    "vscode-ext", "checksums", "upgrade-uninstall-troubleshoot", "how-it-works",
)
POSIX_ONE_LINER = 'curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh | bash'
WINDOWS_ONE_LINER_SCRIPT = (
    "$p=Join-Path $env:TEMP ('kiana-install-'+[Guid]::NewGuid().ToString('N')+'.ps1'); "
    "Invoke-WebRequest 'https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1' -OutFile $p; "
    "& $p; Remove-Item $p -Force -ErrorAction SilentlyContinue"
)
WINDOWS_ONE_LINER = (
    "powershell -NoProfile -ExecutionPolicy Bypass -Command "
    "'$p=Join-Path $env:TEMP (''kiana-install-''+[Guid]::NewGuid().ToString(''N'')+''.ps1''); "
    "Invoke-WebRequest ''https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1'' -OutFile $p; "
    "& $p; Remove-Item $p -Force -ErrorAction SilentlyContinue'"
)


def _decode_windows_one_liner_command(one_liner: str) -> str:
    """Simulate how a caller PowerShell parses the -Command argument of the Windows one-liner.

    A single-quoted argument is a literal (doubled '' becomes one '), so variables
    like $p reach the child process untouched. A double-quoted argument lets the
    calling shell expand unescaped $variables (backtick-escaped `$ stays literal).
    """
    prefix = "powershell -NoProfile -ExecutionPolicy Bypass -Command "
    if not one_liner.startswith(prefix):
        raise AssertionError(f"unexpected Windows one-liner prefix: {one_liner!r}")
    arg = one_liner[len(prefix):]
    if len(arg) >= 2 and arg[0] == "'" and arg[-1] == "'":
        inner = arg[1:-1]
        out = []
        i = 0
        while i < len(inner):
            ch = inner[i]
            if ch == "'":
                if i + 1 < len(inner) and inner[i + 1] == "'":
                    out.append("'")
                    i += 2
                    continue
                raise AssertionError(f"unescaped single quote inside -Command literal: {inner!r}")
            out.append(ch)
            i += 1
        return "".join(out)
    if len(arg) >= 2 and arg[0] == '"' and arg[-1] == '"':
        inner = arg[1:-1]
        out = []
        i = 0
        while i < len(inner):
            ch = inner[i]
            if ch == "`":
                if i + 1 >= len(inner):
                    raise AssertionError(f"dangling backtick escape inside -Command literal: {inner!r}")
                out.append(inner[i + 1])
                i += 2
                continue
            if ch == "$":
                raise AssertionError(
                    "double-quoted -Command lets the calling PowerShell expand $ variables "
                    f"before the child starts: {inner!r}"
                )
            out.append(ch)
            i += 1
        return "".join(out)
    raise AssertionError(f"-Command argument must be a quoted string literal: {arg!r}")
GH_API_ARTIFACTS_CMD = (
    "gh api --paginate 'repos/shirosoralumie648/kiana/actions/artifacts?per_page=100' --jq "
    "'.artifacts[] | select((.name | startswith(\"kiana-ide-package-\")) and (.expired | not)) | "
    "\"\\(.name)\\t到期 \\(.expires_at)\\t分支 \\(.workflow_run.head_branch)\\t提交 \\(.workflow_run.head_sha[0:8])\\t"
    "https://github.com/shirosoralumie648/kiana/actions/runs/\\(.workflow_run.id)\"'"
)
GH_API_RUN_ARTIFACTS_CMD = (
    "gh api --paginate 'repos/shirosoralumie648/kiana/actions/runs/{run_id}/artifacts?per_page=100' --jq "
    "'.artifacts[] | select(.expired | not) | \"\\(.name)\\t到期 \\(.expires_at)\"'"
)


_VOID_TAGS = frozenset({
    "area", "base", "br", "col", "embed", "hr", "img", "input",
    "link", "meta", "param", "source", "track", "wbr",
})
_NON_VISIBLE_TAGS = frozenset({"script", "style", "head", "template", "noscript"})


class _DomNode:
    def __init__(self, tag: str, attrs: dict, parent: "_DomNode | None") -> None:
        self.tag = tag
        self.attrs = dict(attrs)
        self.parent = parent
        self.children: list = []

    def text(self) -> str:
        out: list[str] = []
        stack = list(reversed(self.children))
        while stack:
            item = stack.pop()
            if isinstance(item, str):
                out.append(item)
            else:
                stack.extend(reversed(item.children))
        return "".join(out)

    def iter_elements(self):
        yield self
        for child in self.children:
            if isinstance(child, _DomNode):
                yield from child.iter_elements()

    def to_json_tree(self) -> dict:
        return {
            "tag": self.tag,
            "attrs": self.attrs,
            "children": [c.to_json_tree() if isinstance(c, _DomNode) else {"text": c}
                         for c in self.children],
        }


class _PageParser(HTMLParser):
    """DOM-tree parser mirroring browser semantics: comments dropped, getElementById is first-wins."""

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.root = _DomNode("#document", {}, None)
        self.stack: list[_DomNode] = [self.root]

    def handle_starttag(self, tag, attrs):
        node = _DomNode(tag, {k: ("" if v is None else v) for k, v in attrs}, self.stack[-1])
        self.stack[-1].children.append(node)
        if tag not in _VOID_TAGS:
            self.stack.append(node)

    def handle_startendtag(self, tag, attrs):
        node = _DomNode(tag, {k: ("" if v is None else v) for k, v in attrs}, self.stack[-1])
        self.stack[-1].children.append(node)

    def handle_endtag(self, tag):
        for idx in range(len(self.stack) - 1, 0, -1):
            if self.stack[idx].tag == tag:
                del self.stack[idx:]
                return

    def handle_data(self, data):
        if data:
            self.stack[-1].children.append(data)

    # handle_comment intentionally NOT overridden: comments never enter the tree.

    def dom_tree(self) -> dict:
        return self.root.to_json_tree()

    @property
    def _elements(self) -> list[_DomNode]:
        return list(self.root.iter_elements())

    @property
    def link_elements(self) -> list[_DomNode]:
        return [e for e in self._elements if e.tag == "a"]

    @property
    def links(self) -> list[dict[str, str]]:
        return [e.attrs for e in self.link_elements]

    @property
    def link_texts(self) -> list[str]:
        return [e.text().strip() for e in self.link_elements]

    @property
    def pres(self) -> dict[str, str]:
        out: dict[str, str] = {}
        for i, e in enumerate(el for el in self._elements if el.tag == "pre"):
            out[e.attrs.get("id") or f"pre-{i}"] = e.text()
        return out

    @property
    def all_ids(self) -> list[str]:
        return [e.attrs["id"] for e in self._elements if e.attrs.get("id")]

    @property
    def id_elements(self) -> dict[str, _DomNode]:
        out: dict[str, _DomNode] = {}
        for e in self._elements:
            eid = e.attrs.get("id")
            if eid and eid not in out:
                out[eid] = e
        return out

    @property
    def ids(self) -> dict[str, str]:
        return {eid: el.text().strip() for eid, el in self.id_elements.items()}

    @property
    def scripts(self) -> list[str]:
        return [e.text() for e in self._elements if e.tag == "script"]

    @property
    def imgs(self) -> int:
        return sum(1 for e in self._elements if e.tag == "img")

    @property
    def external_scripts(self) -> int:
        return sum(1 for e in self._elements if e.tag == "script" and e.attrs.get("src"))

    @property
    def links_tags(self) -> list[dict[str, str]]:
        return [e.attrs for e in self._elements if e.tag == "link"]

    @property
    def visible_text(self) -> str:
        out: list[str] = []

        def walk(node: _DomNode, hidden: bool) -> None:
            hid = hidden or node.tag in _NON_VISIBLE_TAGS
            if not hid:
                for ch in node.children:
                    if isinstance(ch, str):
                        out.append(ch)
                    else:
                        walk(ch, hid)

        walk(self.root, False)
        return "".join(out)


REQUIRED_VISIBLE_FACTS = (
    "GitHub Pages", "raw.githubusercontent.com", "text/plain", "源码",
    "python3 -m http.server 8000", "http://127.0.0.1:8000/docs/download.html", "file://",
    ".backup.", "Gatekeeper", "SmartScreen", "VCRUNTIME140.dll", "glibc",
    "type -a", "Get-Command", "~/.kiana", "--dry-run", "-DryRun",
    "不含", "1.85", "不会替换系统上已有的 kiana 命令", "上架后可用", "Shirosoralumie648.Kiana",
    "WINGET_TOKEN", "WINGET_CREATE_GITHUB_TOKEN", "wingetcreate new", "wingetcreate update",
    "winget install --id Microsoft.WingetCreate -e", "CLA", "microsoft/winget-pkgs",
    "kiana-{tag}-{platform}", "kiana-ide-{版本}-", "kiana-vscode-{版本}.vsix",
    "workflow_dispatch", "retention-days", "90 天", "默认保留期", "7 天",
    "kiana-ide-ui-", "kiana-ide-package-", "packages", "Formula/kiana.rb", "bucket/kiana.json",
    "IDE 截图", "agent-tui-chat.png", "work-tui-home.png", "glibc 2.35",
    "macOS arm64", "x86_64", "brew trust --tap", "scoop update kiana",
)

FORBIDDEN_RAW_SUBSTRINGS = (
    "javascript:", ".innerHTML", "outerHTML", "document.write", "setInterval", "eval(",
    "releases/tag/", "scoop bucket add", "brew untap", "git remote set-head origin --auto",
    "continue-on-error", "<tag>", "<platform>", "<base>", "<版本>", "<平台>", "<run_id>",
    "which -a", "command -v -a", "「显示源码」",
)

ALLOWED_HREF_HOSTS = frozenset({
    "github.com", "api.github.com", "raw.githubusercontent.com", "scoop.sh",
    "learn.microsoft.com", "aka.ms",
})

LATEST_DOWNLOAD_PREFIX = "https://github.com/shirosoralumie648/kiana/releases/latest/download/"
ALLOWED_LATEST_DOWNLOAD_FILES = frozenset({"install.sh", "install.ps1", "SHA256SUMS"})

class TestDownloadPageHtml(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.path = ROOT / "docs/download.html"
        cls.raw = cls.path.read_text(encoding="utf-8")
        cls.parser = _PageParser()
        cls.parser.feed(cls.raw)
        cls.script = cls.parser.scripts[0] if len(cls.parser.scripts) == 1 else ""

    def _check_page_facts(self, raw_text: str, parser: _PageParser) -> None:
        self.assertTrue(raw_text.startswith("<!DOCTYPE html>"))
        self.assertIn('lang="zh-CN"', raw_text)
        self.assertIn('charset="utf-8"', raw_text)
        self.assertIn("<title>", raw_text)
        self.assertEqual(parser.imgs, 0, "download.html must not use images (no fake IDE screenshots)")
        self.assertEqual(parser.external_scripts, 0)
        self.assertEqual(parser.links_tags, [], "styles must be inline, no external <link>")
        self.assertEqual(len(parser.scripts), 1)
        for bad in FORBIDDEN_RAW_SUBSTRINGS:
            self.assertNotIn(bad, raw_text)
        self.assertLessEqual(raw_text.count("setTimeout("), 2)

        # #41b: id uniqueness and browser-like getElementById first-wins semantics.
        all_ids = parser.all_ids
        self.assertEqual(len(all_ids), len(set(all_ids)),
                         f"duplicate id attributes: {sorted({x for x in all_ids if all_ids.count(x) > 1})}")
        self.assertEqual(parser.ids.get("status-cli"), CLI_STATUS_INITIAL)
        self.assertIn(IDE_MISSING_TEXT, parser.ids.get("status-ide", ""))

        # #41c: facts must appear as visible text / real <pre> text, never inside HTML comments.
        for needle in REQUIRED_VISIBLE_FACTS:
            self.assertIn(needle, parser.visible_text, f"missing visible fact (not in HTML comment): {needle}")
        self.assertTrue(parser.pres)
        for pid, content in parser.pres.items():
            for ch in ("<", "&"):
                self.assertNotIn(ch, content, f"{pid} must not contain unescaped HTML tag/entity chars")
        expected_pres = {
            "cmd-homebrew": CANONICAL_HOMEBREW_BLOCK,
            "cmd-posix": POSIX_INSTALL_BLOCK,
            "cmd-powershell": POWERSHELL_INSTALL_BLOCK,
            "cmd-manual-posix": MANUAL_POSIX_BLOCK,
            "cmd-uninstall-dry": UNINSTALL_POSIX_BLOCK,
            "cmd-uninstall-ps": UNINSTALL_PS_BLOCK,
            "cmd-scoop": f"scoop install {SCOOP_INSTALL_URL}",
            "cmd-scoop-update": "scoop update kiana",
            "cmd-gh-artifacts": GH_API_ARTIFACTS_CMD,
            "cmd-gh-download": "gh run download {run_id} -R shirosoralumie648/kiana -n kiana-ide-package-{平台}",
        }
        for pid, want in expected_pres.items():
            self.assertEqual(parser.pres.get(pid), want, f"pre #{pid} missing or altered (commented out?)")

        # Static hrefs stay on latest release page; archive labels match their platform (#35).
        link_pairs = list(zip(parser.links, parser.link_texts))
        asset_pairs = [(l, t) for l, t in link_pairs if "data-asset-platform" in l or "data-asset-kind" in l]
        self.assertGreaterEqual(len(asset_pairs), 8)
        for link, _ in asset_pairs:
            self.assertEqual(link.get("href"), LATEST_RELEASE_URL, link)
        archive_pairs = [(l, t) for l, t in asset_pairs if l.get("data-asset-kind") == "archive"]
        self.assertEqual(len(archive_pairs), 4, f"expected 4 archive buttons, got {len(archive_pairs)}")
        plats = [l.get("data-asset-platform") for l, _ in archive_pairs]
        self.assertEqual(sorted(plats), sorted(ARCH_LABEL_TO_PLATFORM.values()),
                         f"archive platforms must be the 4 supported targets once each, got {plats}")
        labels = [t for _, t in archive_pairs]
        self.assertEqual(sorted(labels), sorted(ARCH_LABEL_TO_PLATFORM.keys()),
                         f"archive button labels unexpected: {labels}")
        for link, label in archive_pairs:
            self.assertEqual(link.get("data-asset-platform"), ARCH_LABEL_TO_PLATFORM[label],
                             f"label {label!r} points at platform {link.get('data-asset-platform')!r}")

        # #41d: non-asset <a> links must not hardcode old tags or nonexistent download filenames.
        for link, _ in link_pairs:
            if "data-asset-platform" in link or "data-asset-kind" in link:
                continue
            href = link.get("href", "")
            self.assertNotIn("releases/tag/", href, f"non-asset link pins tag: {href}")
            self.assertNotIn("releases/download/", href, f"non-asset link pins download path: {href}")
            if "/releases/latest/download/" in href:
                self.assertTrue(href.startswith(LATEST_DOWNLOAD_PREFIX), href)
                self.assertIn(href[len(LATEST_DOWNLOAD_PREFIX):], ALLOWED_LATEST_DOWNLOAD_FILES, href)
            if href.startswith("https://"):
                host = href.split("/", 3)[2].split(":")[0].lower()
                self.assertIn(host, ALLOWED_HREF_HOSTS, href)
            elif "://" not in href:
                url, _, frag = href.partition("#")
                target = (self.path.parent / url).resolve() if url else self.path
                self.assertTrue(target.exists(), f"missing local link {href}")
                if frag and target.suffix == ".md":
                    import check_architecture
                    self.assertIn(frag, check_architecture.guide_anchors(target), href)
                elif frag and target.suffix == ".html":
                    self.assertIn(frag, all_ids, f"fragment #{frag} has no matching id in page")

        # Keyboard-accessible TOC jumping to all 9 sections.
        navs = [e for e in parser.root.iter_elements()
                if e.tag == "nav" and e.attrs.get("aria-label") == "本页目录"]
        self.assertTrue(navs, "missing <nav aria-label='本页目录'>")
        toc_frags = []
        for el in navs[0].iter_elements():
            href = el.attrs.get("href", "")
            if el.tag == "a" and href.startswith("#"):
                toc_frags.append(href[1:])
        for sid in SECTION_IDS:
            self.assertIn(sid, toc_frags, f"TOC missing link to #{sid}")
            self.assertIn(sid, all_ids, f"section id #{sid} missing")

    def test_self_contained_offline_structure(self):
        self._check_page_facts(self.raw, self.parser)

    def test_pre_blocks_plain_and_canonical(self):
        self._check_page_facts(self.raw, self.parser)

    def test_static_asset_links_and_url_allowlist(self):
        self._check_page_facts(self.raw, self.parser)

    def test_initial_status_and_required_facts(self):
        self._check_page_facts(self.raw, self.parser)

    def test_page_facts_reject_hidden_duplicate_and_mislabelled_mutations(self):
        base = self.raw

        def parse_mut(mut_raw: str) -> tuple[str, _PageParser]:
            p = _PageParser()
            p.feed(mut_raw)
            return mut_raw, p

        self._check_page_facts(base, self.parser)

        def expect_rejected(name: str, mut_raw: str) -> None:
            mraw, mp = parse_mut(mut_raw)
            try:
                self._check_page_facts(mraw, mp)
            except AssertionError:
                return
            self.fail(f"mutant {name!r} was NOT rejected by _check_page_facts")

        # (a) Commenting out a required <pre> block must fail (both uninstall and gh-api blocks).
        for pid in ("cmd-uninstall-dry", "cmd-gh-artifacts"):
            m = re.search(rf'<pre id="{re.escape(pid)}">.*?</pre>', base, flags=re.S)
            self.assertIsNotNone(m, pid)
            expect_rejected(f"commented {pid}", base[:m.start()] + "<!-- " + m.group(0) + " -->" + base[m.end():])

        # (b) Fact present ONLY inside an HTML comment must not count as visible fact.
        mut_b = base.replace("VCRUNTIME140.dll", "VC 运行库").replace("</body>", "<!-- VCRUNTIME140.dll -->\n</body>")
        self.assertIn("VCRUNTIME140.dll", mut_b)
        expect_rejected("VCRUNTIME140.dll only in comment", mut_b)

        # (c1) First-wins semantics itself: first #status-cli wins in ids, just like getElementById.
        first_wrong = base.replace(
            '<p id="status-cli" class="status">当前为静态模式：',
            '<p id="status-cli" class="status">错误的旧状态提示：',
            1,
        )
        self.assertNotEqual(first_wrong, base)
        first_wrong += '<div style="display:none"><p id="status-cli">' + CLI_STATUS_INITIAL + "</p></div>\n</body>"
        _, p_first = parse_mut(first_wrong)
        self.assertNotEqual(p_first.ids["status-cli"], CLI_STATUS_INITIAL)
        expect_rejected("duplicate status-cli wrong first hidden right last", first_wrong)

        # (c2) Even two identical copies of status-cli violate id uniqueness.
        expect_rejected("two status-cli elements", base + '<p id="status-cli">x</p>')

        # (c3) Commenting out uninstall block while duplicating VCRUNTIME text outside comment is caught too.
        mut_dup_pre = base.replace("</body>", '<pre id="cmd-uninstall-dry">echo fake</pre></body>')
        expect_rejected("duplicate cmd-uninstall-dry pre id", mut_dup_pre)

        # (d) Button label says macOS arm64 but data-asset-platform switched to macos-x86_64.
        arm_tag = '<a class="btn" data-asset-kind="archive" data-asset-platform="macos-aarch64"'
        self.assertIn(arm_tag, base)
        expect_rejected("arm64 label points at macos-x86_64",
                        base.replace(arm_tag, arm_tag.replace("macos-aarch64", "macos-x86_64"), 1))

        # (e) Non-asset <a> with old-version direct download, nonexistent latest download, or releases/tag/.
        for name, href in (
            ("old-tag direct download",
             "https://github.com/shirosoralumie648/kiana/releases/download/v0.2.0/kiana-v0.2.0-linux-x86_64.tar.gz"),
            ("nonexistent latest zip filename",
             "https://github.com/shirosoralumie648/kiana/releases/latest/download/kiana-macos-arm64.zip"),
            ("old release tag page",
             "https://github.com/shirosoralumie648/kiana/releases/tag/v0.2.0"),
            ("latest download under evil host",
             "https://evil.example.com/shirosoralumie648/kiana/releases/latest/download/install.sh"),
        ):
            mut_e = base.replace("</main>", f'<a class="btn" href="{href}">点击下载最新版</a>\n</main>')
            expect_rejected(name, mut_e)

    def test_js_contract_strings(self):
        s = self.script
        self.assertEqual(s.count("fetch("), 1)
        self.assertIn('fetch("https://api.github.com/repos/shirosoralumie648/kiana/releases/latest"', s)
        self.assertIn("AbortController", s)
        self.assertIn("8000", s)
        self.assertGreaterEqual(s.count("clearTimeout("), 2)
        self.assertIn(".textContent", s)
        self.assertIn('setAttribute("href"', s)
        self.assertIn('u.indexOf("https://github.com/") === 0', s)
        self.assertIn("navigator.clipboard", s)
        self.assertIn("execCommand", s)
        self.assertIn(CLI_STATUS_CATCH, s)
        self.assertIn(IDE_MISSING_TEXT, s)
        self.assertIn("navigator.userAgent", s)
        self.assertIn("navigator.platform", s)
        self.assertIn("aria-current", s)

    def test_script_and_blocks_parse_in_node(self):
        node = shutil.which("node")
        if node is None:
            self.skipTest("node not installed")
        with tempfile.TemporaryDirectory() as td:
            js = Path(td) / "page.js"
            js.write_text(self.script, encoding="utf-8")
            proc = subprocess.run([node, "--check", str(js)], capture_output=True, text=True, timeout=30)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(self.parser.pres["cmd-powershell"], POWERSHELL_INSTALL_BLOCK)
            for idx, content in enumerate(self.parser.pres.values()):
                if content.startswith(("if (", "(" + chr(10), "bash ")):
                    sh = Path(td) / f"pre-{idx}.sh"
                    sh.write_text(content + "\n", encoding="utf-8")
                    proc = subprocess.run(["bash", "-n", str(sh)], capture_output=True, text=True, timeout=30)
                    self.assertEqual(proc.returncode, 0, f"{content[:60]}: {proc.stderr}")
            for doc_name, doc_text in (("README", (ROOT / "README.md").read_text(encoding="utf-8")),
                                       ("gs", (ROOT / "docs/wiki/user/getting-started.md").read_text(encoding="utf-8"))):
                for j, block in enumerate(re.findall(r"```(?:bash|sh)\n(.*?)```", doc_text, flags=re.S)):
                    sh = Path(td) / f"{doc_name}-{j}.sh"
                    sh.write_text(block + "\n", encoding="utf-8")
                    proc = subprocess.run(["bash", "-n", str(sh)], capture_output=True, text=True, timeout=30)
                    self.assertEqual(proc.returncode, 0, f"{doc_name} #{j}: {proc.stderr}")
            homebrew = Path(td) / "homebrew.sh"
            homebrew.write_text(self.parser.pres["cmd-homebrew"] + "\n", encoding="utf-8")
            proc = subprocess.run(["bash", "-n", str(homebrew)], capture_output=True, text=True, timeout=30)
            self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_js_behavior_with_node_vm(self):
        node = shutil.which("node")
        if node is None:
            self.skipTest("node not installed")

        ide_label_to_plat_ext = {
            "kiana-ide Linux .deb": ("linux-x86_64", "deb"),
            "kiana-ide macOS arm64 .dmg": ("macos-aarch64", "dmg"),
            "kiana-ide macOS x86_64 .dmg": ("macos-x86_64", "dmg"),
            "kiana-ide Windows .exe": ("windows-x86_64", "exe"),
        }
        file_label_to_name = {
            "SHA256SUMS（哈希清单）": "SHA256SUMS",
            "install.sh（POSIX 安装脚本）": "install.sh",
            "install.ps1（Windows 安装脚本）": "install.ps1",
        }
        vsix_label = "VS Code 扩展 VSIX"
        plat_to_label = {v: k for k, v in ARCH_LABEL_TO_PLATFORM.items()}
        expected_labels = set(ARCH_LABEL_TO_PLATFORM) | set(ide_label_to_plat_ext) | set(file_label_to_name) | {vsix_label}

        page_labels = set()
        copy_button_label = None
        for el in self.parser._elements:
            if "data-asset-kind" in el.attrs:
                page_labels.add(el.text().strip())
            if el.tag == "button" and el.attrs.get("data-copy") == "cmd-scoop-update" and copy_button_label is None:
                copy_button_label = el.text()
        self.assertEqual(page_labels, expected_labels, "asset link labels must match the independent label oracle")
        self.assertIsNotNone(copy_button_label)

        def expected_hrefs(case_name: str) -> dict[str, str]:
            out: dict[str, str] = {}
            if case_name == "full":
                tag, base = "v0.2.0", "0.2.0"
            elif case_name == "no-ide-with-traps":
                tag, base = "v0.1.0", "0.1.0"
            else:
                tag = base = None
            dl = "https://github.com/shirosoralumie648/kiana/releases/download/"
            for label, plat in ARCH_LABEL_TO_PLATFORM.items():
                if tag is None:
                    out[label] = LATEST_RELEASE_URL
                else:
                    ext = ".zip" if plat == "windows-x86_64" else ".tar.gz"
                    out[label] = f"{dl}{tag}/kiana-{tag}-{plat}{ext}"
            for label, name in file_label_to_name.items():
                out[label] = f"{dl}{tag}/{name}" if tag else LATEST_RELEASE_URL
            if case_name == "full":
                out[vsix_label] = f"{dl}{tag}/kiana-vscode-{base}.vsix"
                for label, (plat, ext) in ide_label_to_plat_ext.items():
                    out[label] = f"{dl}{tag}/kiana-ide-{base}-{plat}.{ext}"
            else:
                out[vsix_label] = LATEST_RELEASE_URL
                for label in ide_label_to_plat_ext:
                    out[label] = LATEST_RELEASE_URL
            return out

        profiles = {
            "win": {
                "ua": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
                "navPlatform": "Win32", "arch": "x86",
                "plat": "windows-x86_64", "oneLiner": WINDOWS_ONE_LINER, "hintNeedles": ["Windows"],
            },
            "linux": {
                "ua": "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
                "navPlatform": "Linux x86_64", "arch": "x86_64",
                "plat": "linux-x86_64", "oneLiner": POSIX_ONE_LINER, "hintNeedles": ["Linux"],
            },
            "mac-arm": {
                "ua": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
                "navPlatform": "MacIntel", "arch": "arm",
                "plat": "macos-aarch64", "oneLiner": POSIX_ONE_LINER, "hintNeedles": ["arm64"],
            },
            "mac-intel": {
                "ua": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
                "navPlatform": "MacIntel", "arch": "x86",
                "plat": "macos-x86_64", "oneLiner": POSIX_ONE_LINER, "hintNeedles": ["Intel", "x86_64"],
            },
            "mac-safari": {
                "ua": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15",
                "navPlatform": "MacIntel", "arch": None,
                "plat": "macos-aarch64", "oneLiner": POSIX_ONE_LINER, "hintNeedles": ["MacIntel", "Intel Mac"],
            },
        }
        ua_only_cases = ("win-ua-only", "linux-ua-only")
        profiles["win-ua-only"] = dict(profiles["win"], navPlatform="", arch=None)
        profiles["linux-ua-only"] = dict(profiles["linux"], navPlatform="", arch=None)
        fetch_cases = (
            [(name, "full") for name in ("win", "linux", "mac-arm", "mac-intel", "mac-safari") + ua_only_cases]
            + [(pname, cname) for cname in ("no-ide-with-traps", "rate-limit", "offline", "timeout")
               for pname in ("win", "mac-arm")]
        )
        fetch_runs = []
        for pname, cname in fetch_cases:
            p = profiles[pname]
            fetch_runs.append({
                "name": f"{pname}/{cname}", "fetchCase": cname, "script": self.script,
                "dom": self.parser.dom_tree(), "ua": p["ua"], "navPlatform": p["navPlatform"], "arch": p["arch"],
            })

        copy_target_id = "cmd-scoop-update"
        copy_text = self.parser.pres[copy_target_id]
        copy_cases = [
            {"name": "clipboard-ok", "hasClipboard": True, "clipboardReject": False, "execResult": True, "execThrow": False},
            {"name": "file-fallback-ok", "hasClipboard": False, "clipboardReject": False, "execResult": True, "execThrow": False},
            {"name": "fallback-false", "hasClipboard": False, "clipboardReject": False, "execResult": False, "execThrow": False},
            {"name": "fallback-throws", "hasClipboard": False, "clipboardReject": False, "execResult": True, "execThrow": True},
            {"name": "reject-fallback-ok", "hasClipboard": True, "clipboardReject": True, "execResult": True, "execThrow": False},
            {"name": "reject-fallback-false", "hasClipboard": True, "clipboardReject": True, "execResult": False, "execThrow": False},
            {"name": "double-click-reset", "hasClipboard": True, "clipboardReject": False, "execResult": True, "execThrow": False, "doubleClick": True},
        ]
        for c in copy_cases:
            c.update({
                "script": self.script, "dom": self.parser.dom_tree(),
                "ua": profiles["linux"]["ua"], "navPlatform": profiles["linux"]["navPlatform"], "arch": "x86_64",
                "copyTargetId": copy_target_id, "originalLabel": copy_button_label,
            })

        payload = {
            "latestUrl": LATEST_RELEASE_URL, "cliCatch": CLI_STATUS_CATCH, "ideMissing": IDE_MISSING_TEXT,
            "fetchRuns": fetch_runs, "copyRuns": copy_cases,
        }
        with tempfile.TemporaryDirectory() as td:
            harness = Path(td) / "harness.cjs"
            harness.write_text(NODE_BEHAVIOR_HARNESS, encoding="utf-8")
            proc = subprocess.run(
                [node, str(harness)], input=json.dumps(payload),
                capture_output=True, text=True, timeout=90,
            )
        self.assertEqual(proc.returncode, 0, f"harness crashed:\n{proc.stderr}\n{proc.stdout[-2000:]}")
        result = json.loads(proc.stdout)
        self.assertEqual(len(result["fetch"]), len(fetch_cases))

        expected_platforms_sorted = sorted(ARCH_LABEL_TO_PLATFORM.values())
        for spec, (pname, cname), r in zip(fetch_runs, fetch_cases, result["fetch"]):
            p = profiles[pname]
            expect_plat = p["plat"]
            expect_label = plat_to_label[expect_plat]
            with self.subTest(case=r["name"]):
                sync, after = r["sync"], r["after"]
                self.assertTrue(r["unsupportedSelectorThrew"], "unknown selector syntax must throw, not return []")
                self.assertEqual(r["archiveCountViaSelector"], 4)
                self.assertEqual(r["nonexistentAttrCount"], 0)
                self.assertEqual(r["fetchCount"], 1)
                self.assertEqual(r["fetchUrl"], "https://api.github.com/repos/shirosoralumie648/kiana/releases/latest")
                self.assertEqual(r["fetchMethod"], "GET")
                self.assertTrue(r["hasSignal"])
                self.assertEqual(r["timeouts8000"], 1)
                self.assertEqual(r["active8000Sync"], 1)

                # Synchronous recommendation must run before fetch resolves and leave static hrefs intact.
                self.assertEqual(sync["primaryCount"], 1)
                self.assertEqual(sync["primaryPlatforms"], [expect_plat])
                self.assertEqual(sync["primaryKinds"], ["archive"])
                self.assertEqual(sync["primaryLabels"], [expect_label])
                self.assertEqual(sorted(pl for pl, _ in sync["archiveAria"]), expected_platforms_sorted)
                for plat, aria in sync["archiveAria"]:
                    self.assertEqual(aria, "true" if plat == expect_plat else None)
                self.assertEqual(sync["oneLiner"], p["oneLiner"])
                self.assertNotIn("\n", sync["oneLiner"])
                for needle in p["hintNeedles"]:
                    self.assertIn(needle, sync["hint"])
                is_win = expect_plat == "windows-x86_64"
                self.assertEqual(sync["psHighlighted"], is_win)
                self.assertEqual(sync["posixHighlighted"], not is_win)
                self.assertEqual(sync["assetLinkCount"], len(expected_labels))
                self.assertEqual(len(sync["hrefByLabel"]), len(expected_labels))
                self.assertEqual(sync["hrefByLabel"], {k: LATEST_RELEASE_URL for k in expected_labels})
                self.assertEqual(sync["statusCli"], self.parser.ids["status-cli"])
                self.assertEqual(sync["statusIde"], self.parser.ids["status-ide"])

                if cname == "timeout":
                    self.assertTrue(r["abortedAfterTimer"], "firing the 8000ms timer must abort fetch signal")
                else:
                    self.assertIsNone(r["abortedAfterTimer"])

                self.assertEqual(after["hrefByLabel"], expected_hrefs(cname))
                self.assertFalse(after["anyEvilHref"], "untrusted or trap asset URL reached an href")
                if cname == "full":
                    self.assertIn("v0.2.0", after["statusCli"])
                    self.assertIn("v0.2.0", after["statusIde"])
                    self.assertNotIn(IDE_MISSING_TEXT, after["statusIde"])
                elif cname == "no-ide-with-traps":
                    self.assertIn("v0.1.0", after["statusCli"])
                    self.assertIn(IDE_MISSING_TEXT, after["statusIde"])
                    self.assertIn("v0.1.0", after["statusIde"])
                else:
                    self.assertEqual(after["statusCli"], CLI_STATUS_CATCH)
                    self.assertEqual(after["statusIde"], self.parser.ids["status-ide"])
                self.assertEqual(after["primaryCount"], 1)
                self.assertEqual(after["primaryPlatforms"], [expect_plat])
                self.assertEqual(after["primaryLabels"], [expect_label])
                self.assertEqual(after["oneLiner"], p["oneLiner"])
                self.assertEqual(after["hint"], sync["hint"])
                self.assertEqual(after["psHighlighted"], is_win)
                self.assertEqual(after["posixHighlighted"], not is_win)
                self.assertEqual(r["active8000After"], 0)
                self.assertTrue(r["timer8000Cleared"])

        self.assertEqual(len(result["copy"]), len(copy_cases))
        for spec, r in zip(copy_cases, result["copy"]):
            name = spec["name"]
            clicks = 2 if spec.get("doubleClick") else 1
            expect_clipboard = [copy_text] * clicks if spec["hasClipboard"] else []
            expect_exec = ["copy"] * clicks if (not spec["hasClipboard"] or spec["clipboardReject"]) else []
            with self.subTest(copy=name):
                self.assertGreater(r["copyButtonsTotal"], 10)
                self.assertEqual(r["copyButtonsBound"], r["copyButtonsTotal"])
                self.assertEqual(r["uncaught"], "")
                self.assertEqual(r["unhandledRejections"], [])
                self.assertEqual(r["clipboardWrites"], expect_clipboard)
                self.assertEqual(r["execCalls"], expect_exec)
                self.assertEqual(r["textareaCount"], 0, "temporary textarea must be removed")
                self.assertTrue(r["activeElementIsBtn"], "keyboard focus must return to the copy button")
                expected_selects = [copy_text] * clicks if expect_exec else []
                self.assertEqual(r["selectedValues"], expected_selects)
                self.assertNotEqual(r["label"], "")
                if "doubleClick" in spec:
                    self.assertEqual(r["labelMid"], "已复制")
                    self.assertEqual(r["active1500Mid"], 1)
                    self.assertEqual(r["active1500"], 1, "second click must reset rather than stack reset timers")
                    self.assertGreaterEqual(r["cleared1500"], 1)
                else:
                    self.assertEqual(r["active1500"], 1)
                if name in ("clipboard-ok", "file-fallback-ok", "reject-fallback-ok", "double-click-reset"):
                    if "doubleClick" in spec:
                        self.assertEqual(r["labelMid"], "已复制")
                    else:
                        self.assertEqual(r["label"], "已复制")
                else:
                    self.assertIn("失败", r["label"])
                    self.assertNotIn("已复制", r["label"])
                    self.assertNotEqual(r["label"], copy_button_label)
                self.assertEqual(r["labelAfterReset"], copy_button_label)
                self.assertEqual(r["active1500AfterReset"], 0)


NODE_BEHAVIOR_HARNESS = r"""
const fs = require("node:fs");
const vm = require("node:vm");
const cfg = JSON.parse(fs.readFileSync(0, "utf8"));
const globalUnhandled = [];
process.on("unhandledRejection", err => { globalUnhandled.push(String((err && err.stack) || err)); });

class TextNode {
  constructor(data, doc) {
    this.nodeType = 3;
    this.data = String(data);
    this.parentNode = null;
    this.ownerDocument = doc;
  }
  get textContent() { return this.data; }
  set textContent(v) { this.data = String(v); }
}

class El {
  constructor(tag, attrs, doc) {
    this.nodeType = 1;
    this.tag = String(tag).toLowerCase();
    this.tagName = this.tag.toUpperCase();
    this.attrs = Object.assign({}, attrs || {});
    this.children = [];
    this.parentNode = null;
    this.ownerDocument = doc;
    this.style = {};
    this.listeners = {};
    this._value = "";
    const self = this;
    this.classList = {
      _list() { return (self.attrs["class"] || "").split(/\s+/).filter(Boolean); },
      _save(list) { self.attrs["class"] = list.join(" "); },
      contains(c) { return this._list().indexOf(c) !== -1; },
      add(c) { const l = this._list(); if (l.indexOf(c) === -1) { l.push(c); this._save(l); } },
      remove(c) { this._save(this._list().filter(x => x !== c)); },
      toggle(c) { if (this.contains(c)) { this.remove(c); return false; } this.add(c); return true; },
    };
  }
  get textContent() {
    let out = "";
    for (const ch of this.children) out += ch.textContent;
    return out;
  }
  set textContent(v) {
    for (const ch of this.children) ch.parentNode = null;
    this.children = [];
    const s = String(v);
    if (s !== "") {
      const t = new TextNode(s, this.ownerDocument);
      t.parentNode = this;
      this.children.push(t);
    }
  }
  get value() { return this._value; }
  set value(v) { this._value = String(v); }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  getAttribute(k) {
    return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null;
  }
  hasAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k); }
  removeAttribute(k) { delete this.attrs[k]; }
  appendChild(node) {
    if (node.parentNode) node.parentNode.removeChild(node);
    node.parentNode = this;
    this.children.push(node);
    return node;
  }
  removeChild(node) {
    const i = this.children.indexOf(node);
    if (i === -1) throw new Error("removeChild: node is not a child");
    this.children.splice(i, 1);
    node.parentNode = null;
    return node;
  }
  addEventListener(type, fn) {
    if (!this.listeners[type]) this.listeners[type] = [];
    this.listeners[type].push(fn);
  }
  dispatch(type) {
    const fns = (this.listeners[type] || []).slice();
    const ev = { type, target: this, currentTarget: this };
    for (const fn of fns) fn.call(this, ev);
  }
  focus() { this.ownerDocument.activeElement = this; }
  select() {
    if (this.tag === "textarea") this.ownerDocument.selectedValues.push(this.value);
  }
}

function parseGroup(g, fullSel) {
  const parts = [];
  let pos = 0;
  while (pos < g.length) {
    let tag = null;
    const tm = /^(\*|[A-Za-z][\w-]*)/.exec(g.slice(pos));
    if (tm) { tag = tm[1].toLowerCase(); pos += tm[0].length; }
    let curId = null;
    const classes = [];
    const attrs = [];
    let matchedAny = tag !== null;
    while (pos < g.length) {
      const rest = g.slice(pos);
      let m;
      if ((m = /^#([\w-]+)/.exec(rest))) {
        curId = m[1]; pos += m[0].length; matchedAny = true;
      } else if ((m = /^\.([\w-]+)/.exec(rest))) {
        classes.push(m[1]); pos += m[0].length; matchedAny = true;
      } else if ((m = /^\[\s*([\w-]+)\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([^\]\s]+)))?\s*\]/.exec(rest))) {
        const val = m[2] !== undefined ? m[2] : (m[3] !== undefined ? m[3] : (m[4] !== undefined ? m[4] : null));
        attrs.push({ k: m[1], v: val });
        pos += m[0].length; matchedAny = true;
      } else {
        break;
      }
    }
    if (!matchedAny || pos !== g.length) {
      throw new Error("Unsupported selector: " + fullSel);
    }
    parts.push({ tag, id: curId, classes, attrs });
  }
  return parts;
}

function compileSelector(sel) {
  const groups = String(sel).split(",").map(s => s.trim()).filter(Boolean);
  if (!groups.length) throw new Error("Empty selector: " + sel);
  return groups.map(g => {
    const parsed = parseGroup(g, sel);
    if (parsed.length !== 1) throw new Error("Unsupported selector: " + sel);
    return parsed[0];
  });
}

function matchesPart(el, part) {
  if (!el || el.nodeType !== 1) return false;
  if (part.tag && part.tag !== "*" && el.tag !== part.tag) return false;
  if (part.id !== null && el.attrs.id !== part.id) return false;
  const cls = (el.attrs["class"] || "").split(/\s+/).filter(Boolean);
  for (const c of part.classes) { if (cls.indexOf(c) === -1) return false; }
  for (const a of part.attrs) {
    if (!Object.prototype.hasOwnProperty.call(el.attrs, a.k)) return false;
    if (a.v !== null && el.attrs[a.k] !== a.v) return false;
  }
  return true;
}

class Doc {
  constructor(domJson) {
    this.selectedValues = [];
    this.execCalls = [];
    this.execResult = false;
    this.execThrow = false;
    this.activeElement = null;
    this.roots = [];
    for (const child of domJson.children || []) {
      if (child.tag || child.text !== undefined) {
        const built = this._build(child, null);
        if (built) this.roots.push(built);
      }
    }
    const all = this._allElements();
    this.documentElement = all.find(e => e.tag === "html") || null;
    this.body = all.find(e => e.tag === "body") || null;
    this.activeElement = this.body;
  }
  _build(j, parent) {
    if (j.text !== undefined) {
      const t = new TextNode(j.text, this);
      t.parentNode = parent;
      return t;
    }
    if (j.tag === "#document") {
      const kids = [];
      for (const ch of j.children || []) {
        const b = this._build(ch, parent);
        if (b) kids.push(b);
      }
      return { nodeType: 11, children: kids, _frag: true };
    }
    const el = new El(j.tag, j.attrs, this);
    el.parentNode = parent;
    for (const ch of j.children || []) {
      const b = this._build(ch, el);
      if (b) el.children.push(b);
    }
    return el;
  }
  _allElements() {
    const out = [];
    const walk = n => {
      if (!n) return;
      if (n.nodeType === 1) out.push(n);
      for (const ch of (n.children || [])) walk(ch);
    };
    for (const r of this.roots) {
      if (r._frag) { for (const ch of r.children) walk(ch); } else { walk(r); }
    }
    return out;
  }
  getElementById(id) {
    for (const el of this._allElements()) { if (el.attrs.id === id) return el; }
    return null;
  }
  querySelectorAll(sel) {
    const groups = compileSelector(sel);
    return this._allElements().filter(el => groups.some(g => matchesPart(el, g)));
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
  createElement(tag) { return new El(tag, {}, this); }
  execCommand(cmd) {
    this.execCalls.push(cmd);
    if (this.execThrow) throw new Error("execCommand blocked");
    return this.execResult;
  }
}

function makeTimers() {
  const timers = [];
  let seq = 1;
  const api = {
    timers,
    setTimeout(cb, ms) {
      const e = { id: seq++, ms: Number(ms), cb, cleared: false, fired: false };
      timers.push(e);
      return e.id;
    },
    clearTimeout(id) {
      for (const e of timers) { if (e.id === id) e.cleared = true; }
    },
    runTimer(ms) {
      for (const e of timers) {
        if (e.ms === ms && !e.cleared && !e.fired) { e.fired = true; e.cb(); return true; }
      }
      return false;
    },
    active(ms) { return timers.filter(e => e.ms === ms && !e.cleared && !e.fired).length; },
    delays() { return timers.map(e => e.ms); },
  };
  return api;
}

async function flush() {
  for (let i = 0; i < 20; i++) await new Promise(r => setImmediate(r));
}

function buildAssets(caseName) {
  const tag = caseName === "full" ? "v0.2.0" : "v0.1.0";
  const base = tag.slice(1).split("-")[0];
  const urlFor = n => "https://github.com/shirosoralumie648/kiana/releases/download/" + tag + "/" + n;
  const asset = (name, url) => ({ name, browser_download_url: url || urlFor(name) });
  const assets = [
    asset("kiana-" + tag + "-linux-x86_64.tar.gz"),
    asset("kiana-" + tag + "-macos-aarch64.tar.gz"),
    asset("kiana-" + tag + "-macos-x86_64.tar.gz"),
    asset("kiana-" + tag + "-windows-x86_64.zip"),
    asset("SHA256SUMS"), asset("install.sh"), asset("install.ps1"),
  ];
  if (caseName === "full") {
    assets.push(asset("kiana-vscode-" + base + ".vsix"));
    for (const [p, ext] of [["linux-x86_64", "deb"], ["macos-aarch64", "dmg"], ["macos-x86_64", "dmg"], ["windows-x86_64", "exe"]]) {
      assets.push(asset("kiana-ide-" + base + "-" + p + "." + ext));
    }
    assets.push(asset("kiana-vscode-" + base + ".vsix.sig", "https://evil.example.com/sig"));
  } else {
    assets.push(asset("kiana-vscode-" + base + ".vsix", "https://evil.example.com/vsix"));
    assets.push(asset("kiana-ide-" + base + "-linux-x86_64.deb.exe", "https://evil.example.com/ide"));
    assets.push(asset("extra-kiana-" + tag + "-linux-x86_64.tar.gz", "https://evil.example.com/cli"));
    assets.push(asset("kiana-ide-" + base + "-macos-aarch64.dmg", "https://evil.example.com/fake-ide.dmg"));
  }
  return { tag, assets };
}

function makeEnv(r, fetchMode) {
  const doc = new Doc(r.dom);
  const timers = makeTimers();
  const fetchCalls = [];
  const clipboardWrites = [];
  const nav = { userAgent: r.ua, platform: r.navPlatform };
  if (r.arch) nav.userAgentData = { architecture: r.arch };
  if (!fetchMode && r.hasClipboard) {
    nav.clipboard = {
      writeText(t) {
        clipboardWrites.push(t);
        return r.clipboardReject ? Promise.reject(new Error("denied")) : Promise.resolve();
      },
    };
  }
  const sandbox = {
    console,
    AbortController,
    document: doc,
    navigator: nav,
    setTimeout: (cb, ms) => timers.setTimeout(cb, ms),
    clearTimeout: id => timers.clearTimeout(id),
    fetch(url, opts) {
      fetchCalls.push({ url, method: opts && opts.method, signal: (opts && opts.signal) || null });
      const mode = fetchMode ? r.fetchCase : "copy";
      if (mode === "rate-limit") return Promise.resolve({ ok: false, status: 403, json: () => Promise.resolve({}) });
      if (mode === "offline" || mode === "copy") return Promise.reject(new Error("network down"));
      if (mode === "timeout") {
        return new Promise((resolve, reject) => {
          opts.signal.addEventListener("abort", () => reject(new Error("aborted")));
        });
      }
      const payload = buildAssets(mode);
      return Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ tag_name: payload.tag, assets: payload.assets }) });
    },
  };
  vm.createContext(sandbox);
  return { sandbox, doc, timers, fetchCalls, clipboardWrites };
}

function snapshot(doc) {
  const all = doc._allElements();
  const primary = all.filter(e => e.classList.contains("primary"));
  const archives = doc.querySelectorAll('a[data-asset-kind="archive"]');
  const assetEls = doc.querySelectorAll("[data-asset-kind]");
  const hrefByLabel = {};
  for (const el of assetEls) hrefByLabel[el.textContent.trim()] = el.getAttribute("href");
  const anyEvilHref = all.some(e => {
    const h = e.getAttribute("href");
    return typeof h === "string" && h.indexOf("https://evil.example.com") === 0;
  });
  const hintEl = doc.getElementById("platform-hint");
  const oneEl = doc.getElementById("recommended-install");
  const posix = doc.getElementById("cmd-posix");
  const ps = doc.getElementById("cmd-powershell");
  return {
    primaryCount: primary.length,
    primaryPlatforms: primary.map(e => e.getAttribute("data-asset-platform")),
    primaryKinds: primary.map(e => e.getAttribute("data-asset-kind")),
    primaryLabels: primary.map(e => e.textContent.trim()),
    archiveAria: archives.map(a => [a.getAttribute("data-asset-platform"), a.getAttribute("aria-current")]),
    assetLinkCount: assetEls.length,
    hrefByLabel,
    anyEvilHref,
    hint: hintEl ? hintEl.textContent : null,
    oneLiner: oneEl ? oneEl.textContent : null,
    posixHighlighted: posix ? posix.classList.contains("recommended-cmd") : false,
    psHighlighted: ps ? ps.classList.contains("recommended-cmd") : false,
    statusCli: doc.getElementById("status-cli") ? doc.getElementById("status-cli").textContent : null,
    statusIde: doc.getElementById("status-ide") ? doc.getElementById("status-ide").textContent : null,
  };
}

async function runFetch(r) {
  const env = makeEnv(r, true);
  vm.runInContext(r.script, env.sandbox);
  const sync = snapshot(env.doc);
  const active8000Sync = env.timers.active(8000);
  const timeouts8000 = env.timers.delays().filter(x => x === 8000).length;
  let unsupportedSelectorThrew = false;
  try { env.doc.querySelectorAll("a >> b"); } catch (e) { unsupportedSelectorThrew = true; }
  const archiveCountViaSelector = env.doc.querySelectorAll('a[data-asset-kind="archive"]').length;
  const nonexistentAttrCount = env.doc.querySelectorAll("a[data-nonexistent-attr]").length;
  let abortedAfterTimer = null;
  if (r.fetchCase === "timeout") {
    const ran = env.timers.runTimer(8000);
    if (!ran) throw new Error("8000ms timer did not fire");
    abortedAfterTimer = !!(env.fetchCalls[0] && env.fetchCalls[0].signal && env.fetchCalls[0].signal.aborted);
  }
  await flush();
  const after = snapshot(env.doc);
  return {
    name: r.name,
    sync,
    after,
    abortedAfterTimer,
    unsupportedSelectorThrew,
    archiveCountViaSelector,
    nonexistentAttrCount,
    fetchCount: env.fetchCalls.length,
    fetchUrl: env.fetchCalls[0] ? env.fetchCalls[0].url : null,
    fetchMethod: env.fetchCalls[0] ? env.fetchCalls[0].method : null,
    hasSignal: !!(env.fetchCalls[0] && env.fetchCalls[0].signal),
    timeouts8000,
    active8000Sync,
    active8000After: env.timers.active(8000),
    timer8000Cleared: env.timers.timers.filter(e => e.ms === 8000).every(e => e.cleared),
  };
}

async function runCopy(r) {
  const env = makeEnv(r, false);
  env.doc.execResult = r.execResult;
  env.doc.execThrow = r.execThrow;
  vm.runInContext(r.script, env.sandbox);
  await flush();
  env.clipboardWrites.length = 0;
  env.doc.execCalls.length = 0;
  env.doc.selectedValues.length = 0;
  globalUnhandled.length = 0;

  const allBtns = env.doc.querySelectorAll("button[data-copy]");
  const boundBtns = allBtns.filter(b => (b.listeners.click || []).length > 0).length;
  const btn = env.doc.querySelectorAll('button[data-copy="' + r.copyTargetId + '"]')[0];
  if (!btn) throw new Error("copy target button missing: " + r.copyTargetId);
  env.doc.activeElement = env.doc.body;

  let uncaught = "";
  const out = {
    copyButtonsTotal: allBtns.length,
    copyButtonsBound: boundBtns,
  };
  try {
    btn.dispatch("click");
    await flush();
    if (r.doubleClick) {
      out.labelMid = btn.textContent;
      out.active1500Mid = env.timers.active(1500);
      btn.dispatch("click");
      await flush();
    }
    out.label = btn.textContent;
    out.active1500 = env.timers.active(1500);
    out.cleared1500 = env.timers.timers.filter(e => e.ms === 1500 && e.cleared).length;
    env.timers.runTimer(1500);
    await flush();
    out.labelAfterReset = btn.textContent;
    out.active1500AfterReset = env.timers.active(1500);
  } catch (e) {
    uncaught = String((e && e.stack) || e);
  }
  await flush();
  out.uncaught = uncaught;
  out.unhandledRejections = globalUnhandled.slice();
  out.clipboardWrites = env.clipboardWrites.slice();
  out.execCalls = env.doc.execCalls.slice();
  out.selectedValues = env.doc.selectedValues.slice();
  out.textareaCount = env.doc.querySelectorAll("textarea").length;
  out.activeElementIsBtn = env.doc.activeElement === btn;
  return out;
}

(async () => {
  const fetchOut = [];
  for (const r of cfg.fetchRuns) fetchOut.push(await runFetch(r));
  const copyOut = [];
  for (const r of cfg.copyRuns) copyOut.push(await runCopy(r));
  process.stdout.write(JSON.stringify({ fetch: fetchOut, copy: copyOut }));
})().catch(err => {
  process.stderr.write(String((err && err.stack) || err) + "\n");
  process.exit(1);
});
"""


class TestCrossDocumentContracts(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.readme = (ROOT / "README.md").read_text(encoding="utf-8")
        cls.gs = (ROOT / "docs/wiki/user/getting-started.md").read_text(encoding="utf-8")
        cls.ide = (ROOT / "docs/wiki/user/ide.md").read_text(encoding="utf-8")
        cls.kide = (ROOT / "docs/wiki/user/kiana-ide.md").read_text(encoding="utf-8")
        cls.rel = (ROOT / "docs/wiki/13-release-and-compatibility.md").read_text(encoding="utf-8")
        cls.html = (ROOT / "docs/download.html").read_text(encoding="utf-8")
        parser = _PageParser()
        parser.feed(cls.html)
        cls.pres = parser.pres

    @staticmethod
    def fenced_blocks(text: str) -> list[str]:
        return re.findall(r"```[^\n]*\n(.*?)```", text, flags=re.S)

    def test_homebrew_block_identical_everywhere(self):
        for name, text in (("README.md", self.readme), ("getting-started.md", self.gs)):
            blocks = self.fenced_blocks(text)
            exact = [b for b in blocks if b.strip() == CANONICAL_HOMEBREW_BLOCK]
            self.assertEqual(len(exact), 1, f"{name} must contain exactly one exact canonical Homebrew fence")
        self.assertEqual(self.pres.get("cmd-homebrew"), CANONICAL_HOMEBREW_BLOCK)
        self.assertIn("brew trust --tap https://github.com/shirosoralumie648/kiana", CANONICAL_HOMEBREW_BLOCK)
        for name, text in (("README.md", self.readme), ("getting-started.md", self.gs),
                           ("13-release-and-compatibility.md", self.rel), ("download.html", self.html)):
            self.assertNotIn('mv "$TAP_DIR" "$TAP_DIR.bak"', text, name)
            self.assertNotIn("cmd-tap-bak", text, name)
            self.assertNotIn('rm -rf "$TAP_DIR"', text, name)
        self.assertNotIn("cmd-tap-bak", self.html)
        for bad in ("重跑同一条 `scoop install", "升级重跑同一条命令", "重跑第 4.2 节的", "直接重跑上面第一行", "最稳妥的方式是直接重跑"):
            self.assertNotIn(bad, self.readme + self.gs + self.html + self.rel, bad)
        self.assertEqual(self.pres.get("cmd-scoop"), f"scoop install {SCOOP_INSTALL_URL}")
        self.assertEqual(self.pres.get("cmd-scoop-update"), "scoop update kiana")
        for name, text in (("README.md", self.readme), ("getting-started.md", self.gs),
                           ("download.html", self.html), ("13-release-and-compatibility.md", self.rel)):
            self.assertIn("scoop update kiana", text, name)
            self.assertIn("首次播种后可用", text, name)
            self.assertIn("packages", text, name)

    def test_install_scripts_blocks_identical_and_no_modify_flags(self):
        for name, text in (("README.md", self.readme), ("getting-started.md", self.gs)):
            fences = self.fenced_blocks(text)
            for label, canonical in (
                ("POSIX_INSTALL_BLOCK", POSIX_INSTALL_BLOCK),
                ("POWERSHELL_INSTALL_BLOCK", POWERSHELL_INSTALL_BLOCK),
            ):
                exact = [b for b in fences if b.strip("\n") == canonical]
                self.assertEqual(len(exact), 1, f"{name} must contain {label} exactly once verbatim, got {len(exact)}")
        self.assertEqual(self.pres.get("cmd-posix"), POSIX_INSTALL_BLOCK)
        self.assertEqual(self.pres.get("cmd-powershell"), POWERSHELL_INSTALL_BLOCK)
        manual_exact = [b for b in self.fenced_blocks(self.gs) if b.strip("\n") == MANUAL_POSIX_BLOCK]
        self.assertEqual(len(manual_exact), 1, "getting-started.md 1.2 must contain MANUAL_POSIX_BLOCK verbatim once")
        self.assertEqual(self.pres.get("cmd-manual-posix"), MANUAL_POSIX_BLOCK)

        # PowerShell blocks are compared verbatim against constants (#38c) and carry execution policy / temp / exit-code handling.
        for label, text_block in (("README PS", self.pres["cmd-powershell"]), ("gs PS", self.pres["cmd-powershell"])):
            self.assertEqual(text_block, POWERSHELL_INSTALL_BLOCK, label)
        for label, block in (("cmd-powershell", self.pres["cmd-powershell"]), ("cmd-uninstall-ps", self.pres["cmd-uninstall-ps"])):
            self.assertIn("$env:TEMP", block, label)
            self.assertIn("-ExecutionPolicy Bypass", block, label)
            self.assertIn("NewGuid", block, label)
            self.assertNotIn(".\\install.ps1", block, label)
            self.assertNotIn("\n.\\", "\n" + block, label)
        self.assertIn("$LASTEXITCODE", self.pres["cmd-powershell"])
        self.assertIn("KIANA_INSTALL_ROOT", self.pres["cmd-powershell"])

        # Modify flags must never appear in any fence or <pre> mentioning install.sh / install.ps1 (#38).
        for name, blocks in (
            ("README.md fences", self.fenced_blocks(self.readme)),
            ("getting-started.md fences", self.fenced_blocks(self.gs)),
            ("download.html <pre>", list(self.pres.values())),
        ):
            for block in blocks:
                if "install.sh" in block or "install.ps1" in block:
                    for flag in ("--modify-path", "-ModifyPath", "--no-modify-path", "-NoModifyPath"):
                        self.assertNotIn(flag, block, f"{name}: forbidden {flag}")
                    self.assertNotIn("curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh | bash\n", block + "\n",
                                     f"{name}: bare curl|bash followed by unguarded lines is not allowed in copy blocks")
                    if "curl -fsSL" in block and "install.sh -o" not in block and "install.sh\"" not in block and "install.sh'" not in block:
                        self.assertIn('KIANA_INSTALL_TMP="$KIANA_INSTALL_TMP"', block if "install.sh" in block else "")

        # Uninstall blocks must be self-contained (download to temp first), have real executable Windows lines, and never touch cwd scripts.
        self.assertEqual(self.pres.get("cmd-uninstall-dry"), UNINSTALL_POSIX_BLOCK)
        self.assertEqual(self.pres.get("cmd-uninstall-ps"), UNINSTALL_PS_BLOCK)
        for pid in ("cmd-uninstall-dry", "cmd-uninstall-ps"):
            b = self.pres[pid]
            self.assertNotIn("bash install.sh", b, pid)
            self.assertNotIn("bash ./install.sh", b, pid)
            for line in b.splitlines():
                self.assertFalse(line.startswith("#"), f"{pid} has commented executable line: {line}")
        self.assertIn("--uninstall --dry-run", self.pres["cmd-uninstall-dry"])
        self.assertIn("-Uninstall -DryRun", self.pres["cmd-uninstall-ps"])
        self.assertIn("powershell -NoProfile -ExecutionPolicy Bypass -File", self.pres["cmd-uninstall-ps"])

        # Absolute no-startup-file promises must not appear without nuance (#48).
        for name, text in (("README.md", self.readme), ("download.html", self.html), ("getting-started.md", self.gs)):
            self.assertNotIn("下面两段命令不修改任何启动文件", text, name)
            self.assertNotIn("（不修改启动文件，因此对新旧安装器都适用）", text, name)
            self.assertNotIn("（同样只改当前窗口的会话 PATH）", text, name)
            self.assertIn("/dev/tty", text, name)
            self.assertIn("Read-Host", text, name)

        # Manual block invariants: strict unique SHA256 entry, no shasum fallback on sha256sum failure, multicall hardlinks, staged before touching BIN_DIR.
        mblock = self.pres["cmd-manual-posix"]
        self.assertNotIn("|| shasum", mblock)
        self.assertNotIn("TAG=v0.1.0", mblock)
        self.assertNotIn("if [ -f \"$SRC/${bin}\" ]", mblock)
        self.assertIn('count != 1', mblock)
        self.assertIn("sha256sum --strict -c selected.sha256 || exit 1", mblock)
        self.assertIn("KIANA-MULTICALL", mblock)
        self.assertIn('ln "$SRC/kiana" "$WORK/stage/kiana-rpc" || exit 1', mblock)
        self.assertIn('ln "$SRC/kiana" "$WORK/stage/kiana-host" || exit 1', mblock)
        self.assertLess(mblock.index('install -m 755 "$SRC/kiana" "$WORK/stage/kiana"'),
                        mblock.index('mkdir -p "$BIN_DIR"'))
        self.assertIn('"$BIN_DIR/kiana" --version || exit 1', mblock)

    def test_install_blocks_reject_mutated_ps_and_manual_fences(self):
        # #38c counter-check: breaking gs PS fence PATH line or args must be caught by exact equality.
        mutated_ps = self.gs.replace("$env:Path = (Join-Path $kianaRoot 'bin') + ';' + $env:Path", "$env:Path = 'C:\\broken'", 1)
        self.assertNotEqual(mutated_ps, self.gs)
        exact_after = [b for b in self.fenced_blocks(mutated_ps) if b.strip("\n") == POWERSHELL_INSTALL_BLOCK]
        self.assertEqual(exact_after, [])
        mutated_arg = self.gs.replace("powershell -NoProfile -ExecutionPolicy Bypass -File $kianaInstaller",
                                      "powershell -NoProfile -ExecutionPolicy Bypass -File $kianaInstaller -UnknownFlag", 1)
        exact_arg = [b for b in self.fenced_blocks(mutated_arg) if b.strip("\n") == POWERSHELL_INSTALL_BLOCK]
        self.assertEqual(exact_arg, [])
        # #38b: type -a replaces unsupported `command -v -a` / missing `which -a` on POSIX minimal systems.
        gs_clean = (ROOT / "docs/wiki/user/getting-started.md").read_text(encoding="utf-8")
        self.assertNotIn("which -a", gs_clean)
        self.assertNotIn("command -v -a", gs_clean)
        self.assertIn("type -a kiana", gs_clean)

    def test_windows_one_liner_preserves_child_variables_under_powershell_caller(self):
        self.assertIn(WINDOWS_ONE_LINER, self.html)
        script = _decode_windows_one_liner_command(WINDOWS_ONE_LINER)
        self.assertEqual(script, WINDOWS_ONE_LINER_SCRIPT)
        for needle in ("$p=Join-Path $env:TEMP", "install.ps1", "-OutFile $p", "& $p", "Remove-Item $p"):
            self.assertIn(needle, script)
        m = re.search(r'^\s*var WINDOWS_ONE_LINER = ("(?:[^"\\]|\\.)*");\s*$', self.html, flags=re.M)
        self.assertIsNotNone(m, "download.html must define WINDOWS_ONE_LINER")
        self.assertEqual(json.loads(m.group(1)), WINDOWS_ONE_LINER)
        # Counter-check: the previous double-quoted -Command form lets the caller expand $p in a fresh session.
        broken = 'powershell -NoProfile -ExecutionPolicy Bypass -Command "' + WINDOWS_ONE_LINER_SCRIPT + '"'
        with self.assertRaises(AssertionError):
            _decode_windows_one_liner_command(broken)

    def test_scoop_url_and_winget_status_consistent(self):
        scoop_cmd = f"scoop install {SCOOP_INSTALL_URL}"
        for name, text in (("README.md", self.readme), ("getting-started.md", self.gs), ("wiki", self.rel)):
            for block in self.fenced_blocks(text):
                self.assertNotIn("scoop bucket add", block, name)
            self.assertIn(scoop_cmd, text, name)
        self.assertIn(scoop_cmd, self.html)
        for text in (self.readme, self.gs, self.html):
            self.assertIn("上架后可用", text)
            self.assertIn("Shirosoralumie648.Kiana", text)

    def test_readme_first_screen_and_crate_count(self):
        self.assertNotIn("releases/tag/", self.readme)
        lines = self.readme.splitlines()
        link_rows = [l for l in lines[:8] if "releases/latest" in l]
        self.assertTrue(link_rows, "first screen must link to releases/latest")
        self.assertNotIn("v0.1.0", link_rows[0])
        self.assertIn("](docs/download.html)", self.readme)
        self.assertIn("](docs/wiki/user/kiana-ide.md)", self.readme)
        self.assertIn("](docs/wiki/user/ide.md)", self.readme)
        for term in ("Kiana IDE", "VS Code", "终端", "不含"):
            self.assertIn(term, self.readme)
        self.assertIn("agent-tui-chat.png", self.readme)
        self.assertIn("work-tui-home.png", self.readme)
        self.assertNotIn("desk-desktop.png", self.readme)
        cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        ws = cargo.split("[workspace]", 1)[1].split("\n[", 1)[0]
        members_m = re.search(r"members\s*=\s*\[(.*?)\]", ws, flags=re.S)
        self.assertIsNotNone(members_m)
        count = len(re.findall(r'"[^"]+"', members_m.group(1)))
        self.assertIn(f"{count} 个 crate", self.readme)

    def test_user_pages_links_and_ide_facts(self):
        for name, text in (("getting-started.md", self.gs), ("ide.md", self.ide), ("kiana-ide.md", self.kide)):
            self.assertNotIn("releases/tag/", text, name)
            self.assertIn("](../../download.html)", text, name)
            self.assertNotIn("brew untap", text, name)
            self.assertNotIn("git remote set-head origin --auto", text, name)
        for heading in ("## 1. 安装", "## 2. 首次启动", "## 3. 模型认证与凭据"):
            self.assertIn(heading, self.gs)
        for sub in ("### 1.4 ", "### 1.5 ", "### 1.6 "):
            self.assertIn(sub, self.gs)
        for needle in ("1.85", "kiana.executablePath", "不含"):
            self.assertIn(needle, self.ide)
        for needle in (GH_API_ARTIFACTS_CMD,
                       "gh run download {run_id} -R shirosoralumie648/kiana -n kiana-ide-package-{平台}",
                       "kiana-ide-package-", "kiana-ide-ui-", "7 天", "默认保留期", "90 天",
                       "不会替换系统上已有的 kiana 命令", "](../13-release-and-compatibility.md)"):
            self.assertIn(needle, self.kide)
        self.assertIn("](kiana-ide.md)", self.ide)

    def test_ide_windows_executable_path_docs_match_installer_layout(self):
        self.assertIn("kiana.cmd", self.ide)
        self.assertIn("current", self.ide)
        self.assertIn("releases", self.ide)
        self.assertIn("/Users/你的用户名/.kiana/bin/kiana", self.ide)
        self.assertIn("/home/你的用户名/.kiana/bin/kiana", self.ide)
        self.assertIn("releases/{版本}/bin/kiana.exe", self.ide)
        self.assertNotIn("`/你的用户名/.kiana", self.ide)
        for doc_name, doc in (("ide.md", self.ide), ("download.html", self.html)):
            for m in re.finditer(r"\.kiana[\\/]bin[\\/]kiana\.exe", doc):
                ctx = doc[max(0, m.start() - 30):m.start()]
                self.assertTrue("不要" in ctx or "不会" in ctx or "不在" in ctx,
                                f"{doc_name} presents nonexistent bin/kiana.exe as a usable path: {ctx!r}")
        for needle in ("kiana.cmd", "releases", "current", "kiana.executablePath"):
            self.assertIn(needle, self.html)
        ext_js = (ROOT / "desktop/extension.js").read_text(encoding="utf-8")
        self.assertIn("kiana.cmd", ext_js)
        self.assertIn("'releases'", ext_js)
        self.assertIn("resolveCmdLauncher", ext_js)

    def test_pages_off_raw_save_guidance_and_gh_artifacts_pagination(self):
        desk = (ROOT / "desktop/README.md").read_text(encoding="utf-8")
        raw_url = "https://raw.githubusercontent.com/shirosoralumie648/kiana/dev/docs/download.html"
        for name, text, link_part in (
            ("README.md", self.readme, "](docs/download.html)"),
            ("desktop/README.md", desk, "](../docs/download.html)"),
            ("getting-started.md", self.gs, "](../../download.html)"),
            ("ide.md", self.ide, "](../../download.html)"),
            ("kiana-ide.md", self.kide, "](../../download.html)"),
            ("download.html", self.html, None),
        ):
            with self.subTest(doc=name):
                if link_part is not None:
                    self.assertIn(link_part, text)
                for needle in (raw_url, "Ctrl+S", "Cmd+S", "kiana-download.html",
                               "Pages", "源码", "text/plain", "nosniff", "本地"):
                    self.assertIn(needle, text, f"{name}: missing {needle}")
                self.assertNotIn("「显示源码」", text)
        # Every Markdown link site must carry an inline warning right on the link line, not only far away.
        for name, text in (("README.md", self.readme), ("desktop/README.md", desk),
                           ("getting-started.md", self.gs), ("ide.md", self.ide), ("kiana-ide.md", self.kide)):
            link_lines = [ln for ln in text.splitlines()
                          if "](docs/download.html)" in ln or "](../docs/download.html)" in ln or "](../../download.html)" in ln]
            self.assertTrue(link_lines, name)
            for ln in link_lines:
                self.assertIn("源码", ln, f"{name}: link line lacks source-view warning: {ln[:80]}")
                self.assertIn("本地", ln, f"{name}: link line lacks local-save hint: {ln[:80]}")
                self.assertIn("另存", ln, f"{name}: link line lacks save-as instruction: {ln[:80]}")

        self.assertIn("--paginate", GH_API_ARTIFACTS_CMD)
        self.assertIn("repos/shirosoralumie648/kiana/actions/artifacts?per_page=100",
                      GH_API_ARTIFACTS_CMD)
        self.assertIn("repos/shirosoralumie648/kiana/actions/artifacts?per_page=100", self.html)
        self.assertIn("repos/shirosoralumie648/kiana/actions/artifacts?per_page=100", self.kide)
        self.assertIn("repos/shirosoralumie648/kiana/actions/artifacts?per_page=100", self.rel)
        self.assertNotIn("workflows/ide.yml/artifacts", self.html)
        self.assertNotIn("workflows/ide.yml/artifacts", self.kide)
        self.assertNotIn("workflows/ide.yml/artifacts", self.rel)
        self.assertNotRegex(self.html, r"actions/workflows/[^/\s'\"]+/artifacts")
        self.assertNotRegex(self.kide, r"actions/workflows/[^/\s'\"]+/artifacts")
        self.assertNotRegex(self.rel, r"actions/workflows/[^/\s'\"]+/artifacts")
        self.assertIn("--paginate", self.html)
        self.assertIn("--paginate", self.kide)
        self.assertIn("workflow_run.head_branch", GH_API_ARTIFACTS_CMD)
        self.assertIn("workflow_run.head_sha", GH_API_ARTIFACTS_CMD)
        self.assertIn("workflow_run.head_branch", self.html)
        self.assertIn("workflow_run.head_branch", self.kide)
        self.assertIn("repos/shirosoralumie648/kiana/actions/runs/{run_id}/artifacts", self.html)
        self.assertIn(GH_API_RUN_ARTIFACTS_CMD, self.kide)
        self.assertIn(GH_API_ARTIFACTS_CMD, self.kide)
        self.assertEqual(self.pres.get("cmd-gh-artifacts"), GH_API_ARTIFACTS_CMD)
        self.assertEqual(self.pres.get("cmd-save-local"), f"curl -fsSL {raw_url} -o kiana-download.html")
        self.assertIn(POSIX_ONE_LINER, self.html)

    def test_gh_artifacts_command_uses_supported_endpoint_and_filters_fixture(self):
        # GitHub REST API exposes repo-level actions/artifacts and run-level actions/runs/{id}/artifacts,
        # never a workflow-level actions/workflows/{wf}/artifacts endpoint.
        for doc_name, text in (("download.html", self.html), ("kiana-ide.md", self.kide),
                               ("13-release-and-compatibility.md", self.rel)):
            with self.subTest(doc=doc_name):
                gh_paths = re.findall(r"gh api[^\n'\"]*'([^']+)'", text)
                self.assertTrue(gh_paths, doc_name)
                for path in gh_paths:
                    self.assertFalse(
                        re.match(r"^repos/[^/]+/[^/]+/actions/workflows/[^/]+/artifacts(?:\?|$)", path),
                        f"{doc_name} uses nonexistent workflow-level artifacts endpoint: {path}",
                    )
        argv = shlex.split(GH_API_ARTIFACTS_CMD)
        self.assertEqual(argv[:2], ["gh", "api"])
        self.assertIn("--paginate", argv)
        endpoint = next(a for a in argv if a.startswith("repos/"))
        self.assertEqual(endpoint, "repos/shirosoralumie648/kiana/actions/artifacts?per_page=100")
        jq_prog = argv[argv.index("--jq") + 1]

        pages = [
            {"total_count": 6, "artifacts": [
                {"name": "gate-check-log", "expired": False,
                 "expires_at": "2027-01-01T00:00:00Z",
                 "workflow_run": {"id": 101, "head_branch": "dev", "head_sha": "a" * 40}},
                {"name": "kiana-ide-ui-linux-x86_64", "expired": False,
                 "expires_at": "2026-12-31T00:00:00Z",
                 "workflow_run": {"id": 102, "head_branch": "dev", "head_sha": "b" * 40}},
                {"name": "kiana-ide-package-linux-x86_64", "expired": True,
                 "expires_at": "2026-10-01T00:00:00Z",
                 "workflow_run": {"id": 103, "head_branch": "dev", "head_sha": "c" * 40}},
            ]},
            {"total_count": 6, "artifacts": [
                {"name": "kiana-ide-package-linux-x86_64", "expired": False,
                 "expires_at": "2027-03-01T00:00:00Z",
                 "workflow_run": {"id": 104, "head_branch": "dev", "head_sha": "d" * 40}},
            ]},
            {"total_count": 6, "artifacts": [
                {"name": "kiana-ide-package-macos-aarch64", "expired": False,
                 "expires_at": "2027-03-02T00:00:00Z",
                 "workflow_run": {"id": 105, "head_branch": "feat/x", "head_sha": "e" * 40}},
            ]},
        ]
        jq_bin = shutil.which("jq")
        if jq_bin is not None:
            out_lines = []
            for page in pages:
                proc = subprocess.run([jq_bin, "-r", jq_prog], input=json.dumps(page),
                                      capture_output=True, text=True, timeout=10)
                self.assertEqual(proc.returncode, 0, proc.stderr)
                out_lines.extend(line for line in proc.stdout.splitlines() if line)
        else:
            # Minimal equivalent for the documented jq expression when jq is absent in CI.
            out_lines = []
            for page in pages:
                for a in page["artifacts"]:
                    if a["name"].startswith("kiana-ide-package-") and not a["expired"]:
                        wr = a["workflow_run"]
                        out_lines.append(
                            f"{a['name']}\t到期 {a['expires_at']}\t分支 {wr['head_branch']}\t"
                            f"提交 {wr['head_sha'][:8]}\thttps://github.com/shirosoralumie648/kiana/actions/runs/{wr['id']}"
                        )
        self.assertEqual(len(out_lines), 2)
        self.assertTrue(out_lines[0].startswith("kiana-ide-package-linux-x86_64\t到期 2027-03-01T00:00:00Z\t分支 dev\t提交 dddddddd\t"))
        self.assertTrue(out_lines[0].endswith("/actions/runs/104"))
        self.assertIn("分支 feat/x\t提交 eeeeeeee", out_lines[1])
        self.assertTrue(out_lines[1].endswith("/actions/runs/105"))

    def test_manual_seeding_layout_runs_generate_with_sibling_out(self):
        blocks = [b for b in self.fenced_blocks(self.rel) if "release_packages.py generate" in b]
        self.assertEqual(len(blocks), 1)
        block = blocks[0]
        curl_targets = re.findall(r'-o "([^"]+)"', block)
        self.assertEqual(len(curl_targets), 2, block)
        gen_lines = [line for line in block.splitlines() if "release_packages.py generate" in line]
        self.assertEqual(len(gen_lines), 1, block)
        argv = shlex.split(gen_lines[0])
        self.assertEqual(argv[:3], ["python3", "scripts/release_packages.py", "generate"])
        checksums = argv[argv.index("--checksums") + 1]
        out = argv[argv.index("--out") + 1]
        self.assertIn(checksums, curl_targets)
        self.assertEqual(Path(checksums).parent, Path(curl_targets[0]).parent)
        self.assertEqual(Path(checksums).parent.parent, Path(out).parent)
        self.assertNotEqual(Path(checksums).parent, Path(out))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for target in curl_targets:
                dest = root / target.removeprefix("$WORK/").replace("${TAG}", TAG)
                dest.parent.mkdir(parents=True, exist_ok=True)
                if dest.name == "SHA256SUMS":
                    dest.write_text(fake_sums(), encoding="ascii")
                else:
                    inner = f"kiana-{TAG}-windows-x86_64"
                    make_zip(dest, [f"{inner}/kiana.exe", f"{inner}/KIANA-MULTICALL"])
            expanded = [arg.replace("${TAG}", TAG).replace("$TAG", TAG).replace("$WORK", str(root))
                        for arg in argv[2:]]
            with mock.patch.dict(os.environ, clean_env(), clear=True), \
                    mock.patch.object(rp, "_http_text", side_effect=AssertionError("local zip must suffice")), \
                    mock.patch.object(rp, "_http_json", side_effect=AssertionError("no network")):
                rc = rp.main(expanded)
            self.assertEqual(rc, 0)
            self.assertTrue((root / "pkg-out/Formula/kiana.rb").is_file())
            self.assertTrue((root / "pkg-out/bucket/kiana.json").is_file())

    def test_no_leftover_551_wip_marker_and_links_resolve(self):
        docs = [ROOT / "README.md", ROOT / "desktop/README.md", ROOT / "docs/download.html"]
        docs.extend((ROOT / "docs/wiki").rglob("*.md"))
        for path in docs:
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("**在做**（#551", text, str(path))
        sys.path.insert(0, str(ROOT / "scripts"))
        import check_architecture
        for path in (ROOT / "README.md", ROOT / "desktop/README.md",
                     ROOT / "docs/wiki/user/getting-started.md",
                     ROOT / "docs/wiki/user/ide.md",
                     ROOT / "docs/wiki/user/kiana-ide.md",
                     ROOT / "docs/wiki/13-release-and-compatibility.md"):
            for number, target in check_architecture.guide_links(path):
                if target.startswith("/") or ":" in target:
                    continue
                url, _, frag = target.partition("#")
                linked = (path.parent / url).resolve() if url else path.resolve()
                self.assertTrue(linked.exists(), f"{path.name}:{number} broken link {target}")
                if frag and linked.suffix == ".md":
                    self.assertIn(frag, check_architecture.guide_anchors(linked), f"{path.name}:{number} {target}")


if __name__ == "__main__":
    unittest.main()


class _BashBlockSandbox:
    """Isolated bash environment with stub curl and decoy binaries on PATH."""

    def __init__(self, root: Path):
        self.root = root
        self.tmpdir = root / "tmp"
        self.tmpdir.mkdir(parents=True)
        self.home = root / "home"
        (self.home / ".kiana" / "bin").mkdir(parents=True)
        self.stubbin = root / "stubbin"
        self.stubbin.mkdir()
        self.oldbin = root / "oldbin"
        self.oldbin.mkdir()
        self.cwd = root / "cwd"
        self.cwd.mkdir()
        self.log = root / "installer-calls.log"
        self.curl_log = root / "curl-calls.log"
        self.shasum_log = root / "shasum-calls.log"
        self.old_log = root / "old-kiana-runs.log"
        self.fixture = root / "fixture"
        self.fixture.mkdir()

        # Old kiana earlier on PATH and pre-existing old kiana in ~/.kiana/bin.
        old_script = f'#!/usr/bin/env bash\nprintf "OLD_VERSION\\n" >> "{self.old_log}"\necho OLD_VERSION\n'
        for d in (self.oldbin, self.home / ".kiana" / "bin"):
            f = d / "kiana"
            f.write_text(old_script, encoding="utf-8")
            f.chmod(0o755)

        # shasum stub logs invocation and would exit 0 to reveal forbidden fallback.
        shasum_stub = self.stubbin / "shasum"
        shasum_stub.write_text(
            f'#!/usr/bin/env bash\nprintf "%s\\n" "$*" >> "{self.shasum_log}"\necho "shasum-stub-ok"\nexit 0\n',
            encoding="utf-8",
        )
        shasum_stub.chmod(0o755)

        # curl stub: supports -fsSL <url> -o <dest> (also -o before URL). Serves from FAKE_RELEASE_DIR if URL path not kiana install script,
        # or writes the fake installer script when FAKE_INSTALLER_SRC is set and URL matches install.sh / install.ps1.
        curl_stub = self.stubbin / "curl"
        curl_stub.write_text(
            "#!/usr/bin/env bash\n"
            f'printf "%s\\n" "$*" >> "{self.curl_log}"\n'
            'if [ -n "${CURL_FAIL:-}" ]; then exit 22; fi\n'
            'dest=""\nurl=""\n'
            'while [ "$#" -gt 0 ]; do\n'
            '  case "$1" in\n'
            '    -o) dest="$2"; shift 2;;\n'
            '    -*) shift;;\n'
            '    *) url="$1"; shift;;\n'
            '  esac\n'
            'done\n'
            '[ -n "$dest" ] || exit 2\n'
            'case "$url" in\n'
            '  */install.sh|*/install.ps1)\n'
            '    if [ -n "${FAKE_INSTALLER_SRC:-}" ]; then\n'
            '      cp "$FAKE_INSTALLER_SRC" "$dest" || exit 1\n'
            '      chmod 755 "$dest" || exit 1\n'
            '      exit 0\n'
            '    fi\n'
            '    ;;\n'
            'esac\n'
            'case "$url" in\n'
            '  file://*) src="${url#file://}" ;;\n'
            '  *) src="${FAKE_RELEASE_DIR:-}" ; base="${url##*/}" ; src="${src}/$base" ;;\n'
            'esac\n'
            'if [ -z "$src" ] || [ ! -f "$src" ]; then exit 22; fi\n'
            'cp "$src" "$dest" || exit 1\n'
            'exit 0\n',
            encoding="utf-8",
        )
        curl_stub.chmod(0o755)

        env = {
            "PATH": f"{self.stubbin}:{self.oldbin}:/usr/bin:/bin",
            "HOME": str(self.home),
            "TMPDIR": str(self.tmpdir),
            "GIT_CONFIG_NOSYSTEM": "1",
        }
        for k in ("http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"):
            env.pop(k, None)
        self.env = env

    def make_fake_installer(self, fail=False, body_extra=""):
        script = self.root / "fake-installer.sh"
        lines = [
            "#!/usr/bin/env bash",
            f'printf "%s\\n" "$*" >> "{self.log}"',
            f'printf "RUN_DIR=%s\\n" "$PWD" >> "{self.log}"',
        ]
        if fail:
            lines.append("exit 7")
        lines += [
            f'root="${{KIANA_INSTALL_ROOT:-$HOME/.kiana}}"',
            'mkdir -p "$root/bin" || exit 1',
            f'cat > "$root/bin/kiana" <<\'EOF_K\'\n#!/usr/bin/env bash\necho FAKE_KIANA_OK "$@"\nEOF_K',
            'chmod 755 "$root/bin/kiana" || exit 1',
        ]
        if body_extra:
            lines.append(body_extra)
        lines.append("exit 0")
        script.write_text("\n".join(lines) + "\n", encoding="utf-8")
        script.chmod(0o755)
        return script

    def run(self, block, extra_env=None, cwd=None, timeout=30):
        env = dict(self.env)
        if extra_env:
            for k, v in extra_env.items():
                if v is None:
                    env.pop(k, None)
                else:
                    env[k] = v
        return subprocess.run(
            ["bash", "--noprofile", "--norc", "-c", block + '\n__BLOCK_RC__=$?\nprintf "__AFTER_BLOCK_RC__%s\\n" "$__BLOCK_RC__"\nexit "$__BLOCK_RC__"\n'],
            cwd=str(cwd or self.cwd), env=env, capture_output=True, text=True, timeout=timeout,
        )

    def assert_tmp_clean(self, testcase):
        leftover = list(self.tmpdir.iterdir())
        testcase.assertEqual(leftover, [], f"temp files not cleaned: {leftover}")


class TestInstallAndManualBlocksBehavior(unittest.TestCase):
    def setUp(self):
        self._td = tempfile.TemporaryDirectory()
        self.addCleanup(self._td.cleanup)
        self.sb = _BashBlockSandbox(Path(self._td.name))

    def _assert_install_failed_cleanly(self, proc):
        self.assertNotEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("__AFTER_BLOCK_RC__", proc.stdout, "parent shell must survive failed block")
        self.assertNotIn("FAKE_KIANA_OK", proc.stdout)
        self.assertNotIn("OLD_VERSION", proc.stdout)
        self.assertEqual(Path(self.sb.old_log).exists(), False, "old kiana must never be invoked")

    def test_posix_install_curl_failure_aborts_without_path_or_version(self):
        before_path = self.sb.env["PATH"]
        proc = self.sb.run(POSIX_INSTALL_BLOCK, extra_env={"CURL_FAIL": "1"})
        self._assert_install_failed_cleanly(proc)
        self.assertIn("未修改当前会话 PATH", proc.stdout)
        self.assertIn("AFTER_BLOCK", proc.stdout.replace("__", ""))
        self.assertFalse(self.sb.log.exists(), "installer must never run when download fails")
        self.sb.assert_tmp_clean(self)
        self.assertEqual(before_path, self.sb.env["PATH"])

    def test_posix_install_installer_failure_aborts_and_cleans_temp(self):
        installer = self.sb.make_fake_installer(fail=True)
        proc = self.sb.run(POSIX_INSTALL_BLOCK, extra_env={"FAKE_INSTALLER_SRC": str(installer)})
        self._assert_install_failed_cleanly(proc)
        self.assertTrue(self.sb.log.exists())
        self.sb.assert_tmp_clean(self)

    def test_posix_install_success_updates_path_and_runs_new_version(self):
        installer = self.sb.make_fake_installer()
        for custom_root in (None, str(self.sb.root / "custom-kiana-root")):
            self.sb.log.unlink(missing_ok=True)
            extra = {"FAKE_INSTALLER_SRC": str(installer)}
            if custom_root:
                extra["KIANA_INSTALL_ROOT"] = custom_root
            proc = self.sb.run(POSIX_INSTALL_BLOCK, extra_env=extra)
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            self.assertIn("FAKE_KIANA_OK", proc.stdout)
            self.assertNotIn("OLD_VERSION", proc.stdout)
            self.assertEqual(Path(self.sb.old_log).exists(), False)
            self.sb.assert_tmp_clean(self)

    def test_posix_install_in_if_condition_still_stops_on_curl_failure(self):
        # Reproduces interactive paste / if-context behavior (bash disables set -e in condition subshells).
        block = f"if {POSIX_INSTALL_BLOCK}; then echo THEN_OK; else echo ELSE_RAN; fi\n"
        proc = self.sb.run(block, extra_env={"CURL_FAIL": "1"})
        self.assertIn("ELSE_RAN", proc.stdout)
        self.assertNotIn("THEN_OK", proc.stdout)
        self.assertNotIn("OLD_VERSION", proc.stdout)
        self.assertNotIn("FAKE_KIANA_OK", proc.stdout)
        self.sb.assert_tmp_clean(self)

    def test_uninstall_posix_block_ignores_decoy_in_cwd_and_cleans_up(self):
        decoy_marker = self.sb.cwd / "DECOY_RAN"
        decoy = self.sb.cwd / "install.sh"
        decoy.write_text(f'#!/usr/bin/env bash\ntouch "{decoy_marker}"\nexit 0\n', encoding="utf-8")
        decoy.chmod(0o755)
        installer = self.sb.make_fake_installer()
        proc = self.sb.run(UNINSTALL_POSIX_BLOCK, extra_env={"FAKE_INSTALLER_SRC": str(installer)}, cwd=self.sb.cwd)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertFalse(decoy_marker.exists(), "decoy cwd install.sh must never be executed")
        log_text = self.sb.log.read_text(encoding="utf-8")
        self.assertIn("--uninstall --dry-run", log_text)
        self.sb.assert_tmp_clean(self)

        # Failure paths: curl fails, or installer exits non-zero -> non-zero rc, decoy untouched, temp cleaned.
        self.sb.log.unlink(missing_ok=True)
        proc_fail_dl = self.sb.run(UNINSTALL_POSIX_BLOCK, extra_env={"CURL_FAIL": "1"}, cwd=self.sb.cwd)
        self.assertNotEqual(proc_fail_dl.returncode, 0)
        self.assertFalse(self.sb.log.exists(), "installer must not run when download failed")
        self.assertFalse(decoy_marker.exists())
        self.sb.assert_tmp_clean(self)

        fail_installer = self.sb.root / "fail-uninst.sh"
        fail_installer.write_text("#!/usr/bin/env bash\nexit 3\n", encoding="utf-8")
        fail_installer.chmod(0o755)
        proc_fail_inst = self.sb.run(UNINSTALL_POSIX_BLOCK, extra_env={"FAKE_INSTALLER_SRC": str(fail_installer)}, cwd=self.sb.cwd)
        self.assertNotEqual(proc_fail_inst.returncode, 0)
        self.assertFalse(decoy_marker.exists())
        self.sb.assert_tmp_clean(self)

    def _write_release(self, tag, platform, files, sums_override=None, raw_append=None):
        import hashlib
        import io
        import tarfile
        stem = f"kiana-{tag}-{platform}"
        archive_name = f"{stem}.tar.gz"
        tar_path = self.sb.fixture / archive_name
        def _pack(file_map):
            with tarfile.open(tar_path, "w:gz") as tf:
                for name, content in file_map.items():
                    data = content.encode("utf-8")
                    info = tarfile.TarInfo(f"{stem}/{name}")
                    info.size = len(data)
                    info.mode = 0o755 if name in ("kiana", "kiana-rpc", "kiana-host", "kiana-codex") else 0o644
                    tf.addfile(info, io.BytesIO(data))
        _pack(files)
        good_raw = tar_path.read_bytes()
        digest = hashlib.sha256(good_raw).hexdigest()
        if raw_append is not None:
            # SHA256SUMS holds the digest of the ORIGINAL good archive, while on-disk archive is replaced with tampered content.
            tampered = dict(files)
            tampered["kiana"] = files.get("kiana", "") + "# tampered\n" + raw_append.decode("latin1")
            _pack(tampered)
        sums = sums_override if sums_override is not None else f"{digest}  {archive_name}\n"
        (self.sb.fixture / "SHA256SUMS").write_text(sums, encoding="utf-8")
        return archive_name

    def _prepopulate_bin(self):
        bin_dir = self.sb.root / "manual-bin"
        bin_dir.mkdir(exist_ok=True)
        for name in ("kiana", "kiana-rpc", "kiana-host"):
            f = bin_dir / name
            f.write_text(f"OLD_SENTINEL_{name}\n", encoding="utf-8")
            f.chmod(0o755)
        return bin_dir

    def _run_manual(self, bin_dir, tag="v0.3.0", extra_env=None):
        env = {
            "FAKE_RELEASE_DIR": str(self.sb.fixture),
            "KIANA_RELEASE_BASE_URL": "https://example.invalid/releases/download/" + (tag or "v0.3.0"),
            "KIANA_MANUAL_BIN_DIR": str(bin_dir),
            "TAG": tag,
        }
        if extra_env:
            env.update(extra_env)
        return self.sb.run(MANUAL_POSIX_BLOCK, extra_env=env)

    def test_manual_multicall_installs_all_three_hardlinks_replacing_old(self):
        bin_dir = self._prepopulate_bin()
        tag = "v0.3.0"
        plat = "linux-x86_64"
        fake_bin = '#!/usr/bin/env bash\nprintf "NEW_VERSION %s\\n" "$(basename "$0")"\n'
        self._write_release(tag, plat, {
            "kiana": fake_bin,
            "KIANA-MULTICALL": "kiana-rpc\nkiana-host\n",
            "LICENSE": "MIT\n",
        })
        proc = self._run_manual(bin_dir, tag=tag)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("NEW_VERSION kiana", proc.stdout)
        self.assertNotIn("OLD_VERSION", proc.stdout)
        self.assertFalse(Path(self.sb.old_log).exists(), "version check must run $BIN_DIR/kiana, not old PATH kiana")
        for name in ("kiana", "kiana-rpc", "kiana-host"):
            p = bin_dir / name
            self.assertTrue(p.exists() and os.access(str(p), os.X_OK), name)
            self.assertNotIn("OLD_SENTINEL", p.read_text(encoding="utf-8"), name)
        # Contents match kiana (linked in stage, then installed across filesystems) and argv[0] dispatch works.
        kdata = (bin_dir / "kiana").read_bytes()
        self.assertEqual((bin_dir / "kiana-rpc").read_bytes(), kdata)
        self.assertEqual((bin_dir / "kiana-host").read_bytes(), kdata)
        for name in ("kiana-rpc", "kiana-host"):
            out = subprocess.run([str(bin_dir / name)], capture_output=True, text=True, timeout=10)
            self.assertEqual(out.returncode, 0)
            self.assertIn(name, out.stdout)
        self.assertFalse(self.sb.shasum_log.exists())
        self.sb.assert_tmp_clean(self)

    def test_manual_legacy_archive_installs_separate_binaries(self):
        bin_dir = self._prepopulate_bin()
        tag = "v0.1.0"
        self._write_release(tag, "linux-x86_64", {
            "kiana": "#!/bin/sh\necho LEGACY_KIANA\n",
            "kiana-rpc": "#!/bin/sh\necho LEGACY_RPC\n",
            "kiana-host": "#!/bin/sh\necho LEGACY_HOST\n",
            "kiana-codex": "#!/bin/sh\necho LEGACY_CODEX\n",
        })
        proc = self._run_manual(bin_dir, tag=tag)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("LEGACY_KIANA", proc.stdout)
        self.assertEqual((bin_dir / "kiana-rpc").read_text(encoding="utf-8").strip(), "#!/bin/sh\necho LEGACY_RPC")
        self.assertEqual((bin_dir / "kiana-host").read_text(encoding="utf-8").strip(), "#!/bin/sh\necho LEGACY_HOST")
        self.assertTrue((bin_dir / "kiana-codex").exists())
        self.sb.assert_tmp_clean(self)

    def test_manual_tampered_hash_never_extracts_or_installs_and_no_shasum_fallback(self):
        bin_dir = self._prepopulate_bin()
        before = {p.name: p.read_bytes() for p in bin_dir.iterdir()}
        self._write_release("v0.3.0", "linux-x86_64", {
            "kiana": "#!/bin/sh\necho TAMPERED_RAN\n",
            "kiana-rpc": "#!/bin/sh\necho BAD_RPC\n",
            "kiana-host": "#!/bin/sh\necho BAD_HOST\n",
        }, raw_append=b"corrupted-bytes")
        proc = self._run_manual(bin_dir)
        self.assertNotEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("FAILED", proc.stderr + proc.stdout, "failure must come from sha256 verification itself")
        self.assertNotIn("TAMPERED_RAN", proc.stdout)
        self.assertNotIn("OLD_VERSION", proc.stdout)
        self.assertFalse(Path(self.sb.old_log).exists())
        after = {p.name: p.read_bytes() for p in bin_dir.iterdir()}
        self.assertEqual(after, before, "BIN_DIR must be byte-for-byte unchanged on hash failure")
        self.assertFalse(self.sb.shasum_log.exists(), "must not fall back to shasum after sha256sum failure")
        self.sb.assert_tmp_clean(self)

    def test_manual_sums_zero_or_multiple_entries_rejected(self):
        bin_dir = self._prepopulate_bin()
        before = {p.name: p.read_bytes() for p in bin_dir.iterdir()}
        archive = self._write_release("v0.3.0", "linux-x86_64", {
            "kiana": "#!/bin/sh\necho OK\n",
            "kiana-rpc": "#!/bin/sh\necho OK\n",
            "kiana-host": "#!/bin/sh\necho OK\n",
        })
        good_line = (self.sb.fixture / "SHA256SUMS").read_text(encoding="utf-8").splitlines()[0]
        for sums in ("", f"{good_line}\n{good_line}\n"):
            (self.sb.fixture / "SHA256SUMS").write_text(sums, encoding="utf-8")
            proc = self._run_manual(bin_dir)
            self.assertNotEqual(proc.returncode, 0, f"sums={sums!r} unexpectedly accepted")
            after = {p.name: p.read_bytes() for p in bin_dir.iterdir()}
            self.assertEqual(after, before)
        self.sb.assert_tmp_clean(self)

    def test_manual_missing_entrypoint_or_bad_marker_rejected_before_touching_bin(self):
        bin_dir = self._prepopulate_bin()
        before = {p.name: p.read_bytes() for p in bin_dir.iterdir()}
        # 1) legacy archive missing kiana-rpc
        self._write_release("v0.3.0", "linux-x86_64", {
            "kiana": "#!/bin/sh\necho OK\n",
            "kiana-host": "#!/bin/sh\necho OK\n",
        })
        proc = self._run_manual(bin_dir)
        self.assertNotEqual(proc.returncode, 0)
        self.assertEqual({p.name: p.read_bytes() for p in bin_dir.iterdir()}, before)
        # 2) invalid KIANA-MULTICALL content
        self._write_release("v0.3.0", "linux-x86_64", {
            "kiana": "#!/bin/sh\necho OK\n",
            "KIANA-MULTICALL": "unexpected\n",
        })
        proc2 = self._run_manual(bin_dir)
        self.assertNotEqual(proc2.returncode, 0)
        self.assertEqual({p.name: p.read_bytes() for p in bin_dir.iterdir()}, before)
        self.sb.assert_tmp_clean(self)

    def test_manual_unset_tag_aborts_without_network_or_parent_exit(self):
        bin_dir = self._prepopulate_bin()
        proc = self.sb.run(MANUAL_POSIX_BLOCK + "\necho SURVIVED_PARENT\n",
                           extra_env={"TAG": None, "KIANA_MANUAL_BIN_DIR": str(bin_dir)})
        self.assertIn("SURVIVED_PARENT", proc.stdout, "subshell exit must not close interactive shell")
        self.assertNotIn("NEW_VERSION", proc.stdout)
        self.assertFalse(self.sb.curl_log.exists(), "curl must not be called when TAG is unset")
        self.sb.assert_tmp_clean(self)

    def test_manual_download_failure_leaves_bin_untouched(self):
        bin_dir = self._prepopulate_bin()
        before = {p.name: p.read_bytes() for p in bin_dir.iterdir()}
        # Empty fixture dir -> curl stub cannot find SHA256SUMS -> exit 22.
        proc = self._run_manual(bin_dir, extra_env={"CURL_FAIL": "1"})
        self.assertNotEqual(proc.returncode, 0)
        self.assertEqual({p.name: p.read_bytes() for p in bin_dir.iterdir()}, before)
        self.sb.assert_tmp_clean(self)
