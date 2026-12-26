#!/usr/bin/env python3
"""Generate and publish package manager metadata from real release SHA256SUMS.

Pure standard library; runs on Python 3.10 and 3.12. Never imports tomllib or
third-party YAML packages. Homebrew formula, Scoop manifest and winget manifests
are published to the orphan `packages` branch; winget submission to
microsoft/winget-pkgs is best-effort and never fails an already published Release.
"""

from __future__ import annotations

import argparse
import base64
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
from urllib import error as urllib_error
from urllib import parse as urllib_parse
from urllib import request as urllib_request
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))

import check_release_artifacts as artifacts
import release

DEFAULT_REPO = "shirosoralumie648/kiana"
API = "https://api.github.com"
RAW = "https://raw.githubusercontent.com"
PACKAGES_BRANCH = "packages"
WINGET_ID = "Shirosoralumie648.Kiana"
WINGET_MANIFEST_VERSION = "1.10.0"
WINGET_UPSTREAM = "microsoft/winget-pkgs"
TOKEN_PLACEHOLDER = "<redacted>"

REPO_RE = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")
HEX64 = re.compile(r"[0-9a-f]{64}")
LOGIN_RE = re.compile(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})")


def repo_slug() -> str:
    repo = (os.environ.get("GITHUB_REPOSITORY") or DEFAULT_REPO).strip()
    if not REPO_RE.fullmatch(repo):
        raise ValueError(f"invalid GITHUB_REPOSITORY: {repo!r}")
    return repo


class GitHubApiError(Exception):
    def __init__(self, status: int, message: str):
        super().__init__(f"HTTP {status}: {message}" if status else message)
        self.status = status
        self.message = message


def _redact(text: object, token: str | None = None, limit: int | None = None) -> str:
    """Redact credentials; only truncate raw error details via explicit ``limit``.

    Assembled warnings and manual guides must never be cut off, or users lose the
    later steps (wingetcreate update, CI YAML PR instructions, manual publish steps).
    """
    out = str(text)
    tokens: list[str] = []
    if token and token.strip():
        tokens.append(token)
    for tok in tokens:
        out = out.replace(tok, TOKEN_PLACEHOLDER)
        stripped = tok.strip()
        if len(stripped) >= 6:
            out = out.replace(stripped, TOKEN_PLACEHOLDER)
    out = re.sub(r"gh[pousr]_[A-Za-z0-9_]{16,}|github_pat_[A-Za-z0-9_]{16,}", TOKEN_PLACEHOLDER, out)
    return out[:limit] if limit is not None else out


def _sleep(seconds: float) -> None:
    time.sleep(seconds)


def _headers(token: str | None, json_body: bool) -> dict[str, str]:
    headers = {"User-Agent": "kiana-release-packages"}
    if json_body:
        headers["Accept"] = "application/vnd.github+json"
        headers["X-GitHub-Api-Version"] = "2022-11-28"
    if token:
        headers["Authorization"] = f"Bearer {token}"
    return headers


def _http_json(method: str, url: str, token: str | None = None, payload: object = None,
               timeout: int = 30) -> tuple[int, object]:
    body = json.dumps(payload).encode("utf-8") if payload is not None else None
    headers = _headers(token, json_body=True)
    if body is not None:
        headers["Content-Type"] = "application/json"
    req = urllib_request.Request(url, data=body, headers=headers, method=method)
    try:
        with urllib_request.urlopen(req, timeout=timeout) as resp:
            status = resp.status
            raw = resp.read().decode("utf-8")
    except urllib_error.HTTPError as exc:
        try:
            detail = exc.read().decode("utf-8", errors="replace")
        except Exception:
            detail = str(exc)
        raise GitHubApiError(exc.code, _redact(detail, token, limit=600)) from None
    except (urllib_error.URLError, http.client.HTTPException, OSError, ValueError) as exc:
        raise GitHubApiError(0, f"{type(exc).__name__}: {_redact(exc, token, limit=300)}") from None
    if not 200 <= status < 300:
        raise GitHubApiError(status, _redact(raw, token, limit=600))
    if not raw.strip():
        return status, {}
    try:
        return status, json.loads(raw)
    except ValueError:
        raise GitHubApiError(status, "non-JSON response from GitHub") from None


def _http_text(url: str, timeout: int = 30) -> str:
    req = urllib_request.Request(url, headers=_headers(None, json_body=False), method="GET")
    try:
        with urllib_request.urlopen(req, timeout=timeout) as resp:
            return resp.read().decode("utf-8")
    except urllib_error.HTTPError as exc:
        try:
            detail = exc.read().decode("utf-8", errors="replace")
        except Exception:
            detail = str(exc)
        raise GitHubApiError(exc.code, _redact(detail, limit=600)) from None
    except (urllib_error.URLError, http.client.HTTPException, OSError, ValueError) as exc:
        raise GitHubApiError(0, f"{type(exc).__name__}: {_redact(exc, limit=300)}") from None


def cli_hashes(checksums_path: Path | str, tag: str) -> dict[str, str]:
    release.version(tag)
    try:
        sums = artifacts.read_checksums(Path(checksums_path))
    except (ValueError, OSError) as exc:
        raise ValueError(f"无法读取或解析 SHA256SUMS: {exc}") from None
    hashes: dict[str, str] = {}
    missing: list[str] = []
    for platform in release.PLATFORMS:
        name = release.archive_name(tag, platform)
        digest = sums.get(name, "")
        if not HEX64.fullmatch(digest):
            missing.append(name)
        else:
            hashes[platform] = digest
    if missing:
        raise ValueError("SHA256SUMS 缺少对应标签的归档哈希或哈希格式错误: " + ", ".join(missing))
    return hashes


def detect_zip_layout(zip_path: Path | str) -> str:
    try:
        with zipfile.ZipFile(zip_path) as zf:
            names = zf.namelist()
    except (OSError, zipfile.BadZipFile) as exc:
        raise ValueError(f"无法读取 Windows 压缩包 {zip_path}: {exc}") from None
    if any(name == artifacts.MULTICALL_MARKER or name.endswith("/" + artifacts.MULTICALL_MARKER)
           for name in names):
        return "multicall"
    name_set = set(names)
    marker = "kiana-rpc.exe"
    for name in names:
        if name == marker or name.endswith("/" + marker):
            prefix = name[: -len(marker)]
            if prefix + "kiana-host.exe" in name_set:
                return "legacy"
    raise ValueError(f"压缩包既不是 multicall 也不是已知 legacy 布局: {zip_path}")


def _fetch_tag_layout_source(repo: str, tag: str) -> str:
    return _http_text(f"{RAW}/{repo}/{tag}/scripts/check_release_artifacts.py")


def _layout_from_source(source: str, repo: str, tag: str) -> str:
    if "MULTICALL_MARKER" in source or artifacts.MULTICALL_MARKER in source:
        return "multicall"
    if "kiana-rpc" in source:
        return "legacy"
    raise ValueError(f"无法从 {repo}@{tag} 的 check_release_artifacts.py 判定分包布局")


def _layout_for_tag_source(repo: str, tag: str) -> str:
    try:
        source = _fetch_tag_layout_source(repo, tag)
    except GitHubApiError as exc:
        raise ValueError(f"无法从标签 {tag} 读取打包脚本判定布局: {exc.message}") from None
    return _layout_from_source(source, repo, tag)


def resolve_layout(tag: str, checksums_path: Path | str, layout: str = "auto",
                   zip_path: Path | str | None = None) -> str:
    release.version(tag)
    if layout in ("multicall", "legacy"):
        return layout
    if layout != "auto":
        raise ValueError(f"未知分包布局: {layout}")
    candidate = Path(zip_path) if zip_path is not None else (
        Path(checksums_path).resolve().parent / release.archive_name(tag, "windows-x86_64")
    )
    if candidate.is_file():
        return detect_zip_layout(candidate)
    repo = repo_slug()
    try:
        return _layout_for_tag_source(repo, tag)
    except ValueError as exc:
        raise ValueError(f"本地没有 Windows 压缩包，且无法判定布局: {exc}") from None


def _hashes_from_sums_text(text: str, tag: str) -> dict[str, str]:
    """Extract per-platform archive hashes from a SHA256SUMS body without local files."""
    sums: dict[str, str] = {}
    for line_number, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        parts = line.split()
        if len(parts) != 2 or not HEX64.fullmatch(parts[0].lower()):
            raise ValueError(f"SHA256SUMS 第 {line_number} 行格式错误")
        name = parts[1].lstrip("*")
        if name in sums:
            raise ValueError(f"SHA256SUMS 第 {line_number} 行文件名重复: {name}")
        sums[name] = parts[0].lower()
    hashes: dict[str, str] = {}
    missing: list[str] = []
    for platform in release.PLATFORMS:
        name = release.archive_name(tag, platform)
        digest = sums.get(name, "")
        if not HEX64.fullmatch(digest):
            missing.append(name)
        else:
            hashes[platform] = digest
    if missing:
        raise ValueError("SHA256SUMS 缺少对应标签的归档哈希或哈希格式错误: " + ", ".join(missing))
    return hashes


def _remote_tag_artifacts(repo: str, remote_ver: str) -> tuple[dict[str, bytes], str]:
    """Render Formula/Scoop for an already-published remote tag from its real SHA256SUMS."""
    remote_tag = "v" + remote_ver
    release.version(remote_tag)
    sums_text = _http_text(f"https://github.com/{repo}/releases/download/{remote_tag}/SHA256SUMS")
    hashes = _hashes_from_sums_text(sums_text, remote_tag)
    layout = _layout_for_tag_source(repo, remote_tag)
    return {
        "Formula/kiana.rb": render_formula(remote_tag, remote_ver, hashes, layout).encode("utf-8"),
        "bucket/kiana.json": render_scoop(remote_tag, remote_ver, hashes, layout).encode("utf-8"),
    }, layout


FORMULA_TEMPLATE = '''class Kiana < Formula
  desc "Kiana terminal coding agent CLI"
  homepage "https://github.com/@REPO@"
  version "@BASE@"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "@URL_MACOS_AARCH64@"
      sha256 "@SHA_MACOS_AARCH64@"
    elsif Hardware::CPU.intel?
      url "@URL_MACOS_X86_64@"
      sha256 "@SHA_MACOS_X86_64@"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "@URL_LINUX_X86_64@"
      sha256 "@SHA_LINUX_X86_64@"
    end
  end

  def install
    odie "Kiana supports macOS arm64/x86_64 and Linux x86_64 only" unless (OS.mac? && (Hardware::CPU.arm? || Hardware::CPU.intel?)) || (OS.linux? && Hardware::CPU.intel?)
@INSTALL_BODY@
  end

  test do
    assert_equal version.to_s, shell_output("#{bin}/kiana --version").strip
    assert_path_exists bin/"kiana-rpc"
    assert_path_exists bin/"kiana-host"
  end
end
'''


def _archive_url(repo: str, tag: str, platform: str) -> str:
    return f"https://github.com/{repo}/releases/download/{tag}/{release.archive_name(tag, platform)}"


def render_formula(tag: str, base: str, hashes: dict[str, str], layout: str) -> str:
    if layout == "multicall":
        install_body = (
            '    bin.install "kiana"\n'
            '    bin.install_symlink "kiana" => "kiana-rpc"\n'
            '    bin.install_symlink "kiana" => "kiana-host"'
        )
    elif layout == "legacy":
        install_body = '    bin.install "kiana", "kiana-rpc", "kiana-host"'
    else:
        raise ValueError(f"未知分包布局: {layout}")
    repo = repo_slug()
    replacements = {
        "@REPO@": repo,
        "@BASE@": base,
        "@URL_MACOS_AARCH64@": _archive_url(repo, tag, "macos-aarch64"),
        "@SHA_MACOS_AARCH64@": hashes["macos-aarch64"],
        "@URL_MACOS_X86_64@": _archive_url(repo, tag, "macos-x86_64"),
        "@SHA_MACOS_X86_64@": hashes["macos-x86_64"],
        "@URL_LINUX_X86_64@": _archive_url(repo, tag, "linux-x86_64"),
        "@SHA_LINUX_X86_64@": hashes["linux-x86_64"],
        "@INSTALL_BODY@": install_body,
    }
    out = FORMULA_TEMPLATE
    for key, value in replacements.items():
        out = out.replace(key, value)
    return out


def render_scoop(tag: str, base: str, hashes: dict[str, str], layout: str) -> str:
    repo = repo_slug()
    inner = f"kiana-{tag}-windows-x86_64"
    exe = inner + "\\kiana.exe"
    if layout == "multicall":
        bin_entries: list[object] = [
            [exe, "kiana"],
            [exe, "kiana-rpc", "rpc"],
            [exe, "kiana-host", "host"],
        ]
    elif layout == "legacy":
        bin_entries = [exe, inner + "\\kiana-rpc.exe", inner + "\\kiana-host.exe"]
    else:
        raise ValueError(f"未知分包布局: {layout}")
    manifest = {
        "version": base,
        "description": "Kiana terminal coding agent CLI",
        "homepage": f"https://github.com/{repo}",
        "license": {
            "identifier": "MIT",
            "url": f"https://github.com/{repo}/blob/master/LICENSE",
        },
        "architecture": {
            "64bit": {
                "url": _archive_url(repo, tag, "windows-x86_64"),
                "hash": hashes["windows-x86_64"],
            }
        },
        "bin": bin_entries,
    }
    return json.dumps(manifest, indent=2, ensure_ascii=True) + "\n"


def render_winget(tag: str, base: str, win_hash: str) -> dict[str, str]:
    if not HEX64.fullmatch(win_hash):
        raise ValueError("winget InstallerSha256 必须是 64 位小写十六进制")
    repo = repo_slug()
    url = _archive_url(repo, tag, "windows-x86_64")
    rel_exe = f"kiana-{tag}-windows-x86_64\\kiana.exe"
    mv = WINGET_MANIFEST_VERSION
    version_yaml = (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.version.{mv}.schema.json\n"
        f"PackageIdentifier: {WINGET_ID}\n"
        f"PackageVersion: {base}\n"
        "DefaultLocale: en-US\n"
        "ManifestType: version\n"
        f"ManifestVersion: {mv}\n"
    )
    installer_yaml = (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.installer.{mv}.schema.json\n"
        f"PackageIdentifier: {WINGET_ID}\n"
        f"PackageVersion: {base}\n"
        "MinimumOSVersion: 10.0.17763.0\n"
        "InstallerType: zip\n"
        "Scope: user\n"
        "UpgradeBehavior: uninstallPrevious\n"
        "NestedInstallerType: portable\n"
        "Installers:\n"
        "  - Architecture: x64\n"
        f"    InstallerUrl: {url}\n"
        f"    InstallerSha256: {win_hash}\n"
        "    NestedInstallerFiles:\n"
        f"      - RelativeFilePath: '{rel_exe}'\n"
        "        PortableCommandAlias: kiana\n"
        "ManifestType: installer\n"
        f"ManifestVersion: {mv}\n"
    )
    locale_yaml = (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.defaultLocale.{mv}.schema.json\n"
        f"PackageIdentifier: {WINGET_ID}\n"
        f"PackageVersion: {base}\n"
        "PackageLocale: en-US\n"
        "Publisher: Shirosoralumie648\n"
        "PackageName: Kiana\n"
        "License: MIT\n"
        f"LicenseUrl: https://github.com/{repo}/blob/master/LICENSE\n"
        "ShortDescription: Kiana terminal coding agent CLI\n"
        f"Homepage: https://github.com/{repo}\n"
        "Tags:\n"
        "  - cli\n"
        "  - terminal\n"
        "  - coding-agent\n"
        "  - ai\n"
        "ManifestType: defaultLocale\n"
        f"ManifestVersion: {mv}\n"
    )
    return {
        f"{WINGET_ID}.yaml": version_yaml,
        f"{WINGET_ID}.installer.yaml": installer_yaml,
        f"{WINGET_ID}.locale.en-US.yaml": locale_yaml,
    }


def winget_target_dir(base: str) -> str:
    release.version("v" + base)
    parts = WINGET_ID.split(".")
    if (len(parts) != 2 or not all(parts)
            or not all(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]*", p) for p in parts)):
        raise ValueError(f"WINGET_ID 必须是 <发布者>.<包名> 形式（字母数字、-、_，且各段以字母数字开头）: {WINGET_ID!r}")
    owner, package = parts
    return f"manifests/{owner[0].lower()}/{owner}/{package}/{base}"


def winget_target_relpaths(base: str) -> list[str]:
    prefix = winget_target_dir(base) + "/"
    names = (
        f"{WINGET_ID}.yaml",
        f"{WINGET_ID}.installer.yaml",
        f"{WINGET_ID}.locale.en-US.yaml",
    )
    return [prefix + name for name in names]


def _validate_generated(files: dict[str, bytes], base: str, hashes: dict[str, str]) -> None:
    for name, raw in files.items():
        if not raw or raw.startswith(b"\xef\xbb\xbf") or b"\r" in raw:
            raise ValueError(f"生成的 {name} 为空、含 BOM 或含 CR")
        raw.decode("utf-8")
    formula = files["Formula/kiana.rb"].decode("utf-8")
    if f'version "{base}"' not in formula:
        raise ValueError("Formula 版本与标签不一致")
    for platform in ("linux-x86_64", "macos-aarch64", "macos-x86_64"):
        if hashes[platform] not in formula:
            raise ValueError(f"Formula 缺少 {platform} 的哈希")
    scoop = json.loads(files["bucket/kiana.json"].decode("utf-8"))
    if scoop.get("version") != base or scoop["architecture"]["64bit"]["hash"] != hashes["windows-x86_64"]:
        raise ValueError("Scoop 清单版本或哈希不一致")
    for rel in winget_target_relpaths(base):
        raw = files["winget/" + rel].decode("utf-8")
        if f"PackageVersion: {base}" not in raw or f"ManifestVersion: {WINGET_MANIFEST_VERSION}" not in raw:
            raise ValueError(f"winget 清单版本字段不一致: {rel}")


def build_artifacts(tag: str, checksums_path: Path | str, layout: str = "auto",
                    zip_path: Path | str | None = None) -> tuple[dict[str, bytes], str]:
    base = release.version(tag)
    hashes = cli_hashes(checksums_path, tag)
    resolved = resolve_layout(tag, checksums_path, layout=layout, zip_path=zip_path)
    files: dict[str, bytes] = {
        "Formula/kiana.rb": render_formula(tag, base, hashes, resolved).encode("utf-8"),
        "bucket/kiana.json": render_scoop(tag, base, hashes, resolved).encode("utf-8"),
    }
    prefix = winget_target_dir(base) + "/"
    for filename, text in render_winget(tag, base, hashes["windows-x86_64"]).items():
        files["winget/" + prefix + filename] = text.encode("utf-8")
    _validate_generated(files, base, hashes)
    ruby = shutil.which("ruby")
    if ruby:
        with tempfile.TemporaryDirectory() as tmp:
            rb = Path(tmp) / "kiana.rb"
            rb.write_bytes(files["Formula/kiana.rb"])
            proc = subprocess.run([ruby, "-c", str(rb)], capture_output=True, text=True, timeout=30)
            if proc.returncode != 0:
                raise ValueError(f"ruby -c 校验 Formula 失败: {proc.stderr.strip()}")
    return files, resolved


def write_output_files(files: dict[str, bytes], out_dir: Path | str, checksums_path: Path | str) -> None:
    out = Path(out_dir).resolve()
    sums_dir = Path(checksums_path).resolve().parent
    if out == sums_dir or out in sums_dir.parents or sums_dir in out.parents:
        raise ValueError("refuse to write --out overlapping SHA256SUMS directory")
    out.mkdir(parents=True, exist_ok=True)
    for rel, raw in sorted(files.items()):
        target = out / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(raw)


def _version_tuple(base: str) -> tuple[int, ...]:
    if not isinstance(base, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", base):
        raise ValueError(f"无法解析版本号: {base!r}")
    return tuple(int(p) for p in base.split("."))


def _try_version_tuple(base: str | None) -> tuple[int, ...] | None:
    if not base:
        return None
    try:
        return _version_tuple(base)
    except ValueError:
        return None


def _extract_formula_version(text: str) -> str | None:
    match = re.search(r'''(?m)^\s*version\s+(["'])([^"'\r\n]+)\1\s*(?:#.*)?$''', text)
    if not match:
        return None
    return match.group(2).strip() or None


def _extract_scoop_version(raw: bytes | None) -> str | None:
    if raw is None:
        return None
    try:
        obj = json.loads(raw.decode("utf-8"))
    except (ValueError, UnicodeDecodeError):
        return None
    if isinstance(obj, dict) and isinstance(obj.get("version"), str):
        return obj["version"].strip() or None
    return None


def _write_step_summary(text: str, token: str | None = None) -> None:
    target = os.environ.get("GITHUB_STEP_SUMMARY")
    if not target:
        return
    safe = _redact(text, token)
    try:
        with open(target, "a", encoding="utf-8") as fh:
            fh.write(safe.rstrip("\n") + "\n\n")
    except OSError as exc:
        detail = _redact(exc, token, limit=300)
        print(f"::warning::无法写入 GITHUB_STEP_SUMMARY：{detail}", file=sys.stderr)


def _is_conflict(exc: GitHubApiError) -> bool:
    return exc.status in (409, 422)


def _get_branch_head(repo: str, branch: str, token: str) -> str | None:
    branch_q = urllib_parse.quote(branch, safe="")
    try:
        _, data = _http_json("GET", f"{API}/repos/{repo}/git/ref/heads/{branch_q}", token=token)
    except GitHubApiError as exc:
        if exc.status == 404:
            return None
        raise
    if (not isinstance(data, dict) or not isinstance(data.get("object"), dict)
            or not isinstance(data["object"].get("sha"), str) or not data["object"]["sha"]):
        raise GitHubApiError(200, f"unexpected ref payload for {branch}")
    return data["object"]["sha"]


def _get_commit_info(repo: str, sha: str, token: str) -> tuple[str, list[str]]:
    sha_q = urllib_parse.quote(sha, safe="")
    _, data = _http_json("GET", f"{API}/repos/{repo}/git/commits/{sha_q}", token=token)
    if not isinstance(data, dict) or not isinstance(data.get("tree"), dict):
        raise GitHubApiError(200, "unexpected commit payload")
    tree_sha = data["tree"].get("sha")
    raw_parents = data.get("parents", [])
    if not isinstance(tree_sha, str) or not tree_sha or not isinstance(raw_parents, list):
        raise GitHubApiError(200, "unexpected commit payload")
    parents: list[str] = []
    for item in raw_parents:
        if not isinstance(item, dict) or not isinstance(item.get("sha"), str) or not item["sha"]:
            raise GitHubApiError(200, "unexpected commit parent payload")
        parents.append(item["sha"])
    return tree_sha, parents


def _read_remote_file(repo: str, branch: str, path: str, token: str) -> bytes | None:
    path_q = urllib_parse.quote(path, safe="/")
    query = urllib_parse.urlencode({"ref": branch})
    try:
        _, data = _http_json("GET", f"{API}/repos/{repo}/contents/{path_q}?{query}", token=token)
    except GitHubApiError as exc:
        if exc.status == 404:
            return None
        raise
    if not isinstance(data, dict) or not isinstance(data.get("content"), str):
        return None
    if data.get("encoding", "base64") != "base64":
        return None
    try:
        compact = "".join(data["content"].split())
        return base64.b64decode(compact, validate=True)
    except (ValueError, TypeError):
        return None


def _write_git_commit(repo: str, branch: str, changes: dict[str, bytes], message: str, token: str,
                      *, base_tree: str | None, parents: list[str],
                      create_ref: bool, force: bool = False) -> str:
    """Single shared git-data writer for ``packages`` and fork winget topic branches.

    ``base_tree=None, parents=[]`` is reserved for orphan branch creation. Every
    other commit must pass an explicit base tree and non-empty parents. Branch
    names are URL-quoted on ref update; ``force`` defaults to False.
    """
    tree_entries = []
    for path, raw in sorted(changes.items()):
        _, blob = _http_json(
            "POST",
            f"{API}/repos/{repo}/git/blobs",
            token=token,
            payload={"content": base64.b64encode(raw).decode("ascii"), "encoding": "base64"},
        )
        if not isinstance(blob, dict) or not isinstance(blob.get("sha"), str) or not blob["sha"]:
            raise GitHubApiError(200, "unexpected blob payload")
        tree_entries.append({"path": path, "mode": "100644", "type": "blob", "sha": blob["sha"]})

    _, tree = _http_json(
        "POST", f"{API}/repos/{repo}/git/trees", token=token,
        payload={"base_tree": base_tree, "tree": tree_entries},
    )
    if not isinstance(tree, dict) or not isinstance(tree.get("sha"), str) or not tree["sha"]:
        raise GitHubApiError(200, "unexpected tree payload")
    _, commit = _http_json(
        "POST", f"{API}/repos/{repo}/git/commits", token=token,
        payload={"message": message, "tree": tree["sha"], "parents": list(parents)},
    )
    if not isinstance(commit, dict) or not isinstance(commit.get("sha"), str) or not commit["sha"]:
        raise GitHubApiError(200, "unexpected commit create payload")
    commit_sha = commit["sha"]
    if create_ref:
        _http_json("POST", f"{API}/repos/{repo}/git/refs", token=token,
                   payload={"ref": f"refs/heads/{branch}", "sha": commit_sha})
    else:
        ref_q = urllib_parse.quote(branch, safe="")
        _http_json("PATCH", f"{API}/repos/{repo}/git/refs/heads/{ref_q}", token=token,
                   payload={"sha": commit_sha, "force": force})
    return commit_sha


PUBLISH_TOKEN_GUIDE = """包管理器清单手动发布 / 修复步骤（目标为本仓库 packages 分支）：
仓库已提交 Formula/kiana.rb 与 bucket/kiana.json 种子，但 Homebrew tap / Scoop bucket 指向 packages 分支。
packages 分支尚未播种前 Homebrew/Scoop 的 URL 会 404；手动补齐或首次播种时请在本仓库根目录执行：
  1. 先确认 gh auth status 已登录且有本仓库写权限，导出 GH_TOKEN（也可用 GITHUB_TOKEN）。
  2. gh release download {tag} --repo <owner/repo> --pattern SHA256SUMS --dir <临时目录>/sums --clobber
     gh release download {tag} --repo <owner/repo> --pattern 'kiana-*-windows-x86_64.zip' --dir <临时目录>/sums --clobber
  3. python3 scripts/release_packages.py generate --tag {tag} --checksums <临时目录>/sums/SHA256SUMS --out <临时目录>/out --layout auto
     （若访问 raw.githubusercontent.com 失败，解压 Windows zip 看有无 KIANA-MULTICALL 后显式传 --layout multicall 或 --layout legacy。）
  4. GH_TOKEN=... python3 scripts/release_packages.py publish-packages --tag {tag} --manifest-dir <临时目录>/out
（也可以让下一次正式 Release 的 packages 作业自动写入 orphan packages 分支。）"""


def load_publish_changes(manifest_dir: Path, base: str) -> dict[str, bytes]:
    changes: dict[str, bytes] = {}
    for rel in ("Formula/kiana.rb", "bucket/kiana.json"):
        path = manifest_dir / rel
        if not path.is_file():
            raise ValueError(f"找不到清单文件: {path}")
        changes[rel] = path.read_bytes()
    formula = changes["Formula/kiana.rb"].decode("utf-8")
    fver = _extract_formula_version(formula)
    if fver != base:
        raise ValueError(f"Formula 版本 {fver!r} 与标签版本 {base} 不一致")
    scoop = json.loads(changes["bucket/kiana.json"].decode("utf-8"))
    if not isinstance(scoop, dict) or scoop.get("version") != base:
        raise ValueError(f"Scoop 版本与标签版本 {base} 不一致")
    return changes


def publish_packages(tag: str, manifest_dir: Path | str) -> int:
    try:
        base = release.version(tag)
        changes = load_publish_changes(Path(manifest_dir), base)
        repo = repo_slug()
    except Exception as exc:
        guide = PUBLISH_TOKEN_GUIDE.format(tag=tag)
        token_hint = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN") or None
        detail = _redact(getattr(exc, "message", str(exc)), token_hint, limit=600)
        warning = f"::warning::publish-packages 参数或清单校验失败（不影响已发布的 Release，不发网络请求）：{detail}\n\n{guide}"
        print(_redact(warning, token_hint), file=sys.stderr)
        _write_step_summary(warning, token_hint)
        return 0

    if tag != "v" + base:
        print(f"跳过：{tag} 是预发布标签，不更新正式包管理器清单元数据（packages 分支）。")
        return 0

    token = (os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN") or "").strip()
    if not token:
        guide = "跳过发布包管理器清单：未设置 GH_TOKEN（或 GITHUB_TOKEN）。\n" + PUBLISH_TOKEN_GUIDE.format(tag=tag)
        print(guide)
        _write_step_summary(guide)
        return 0

    guide = PUBLISH_TOKEN_GUIDE.format(tag=tag)
    local_tuple = _version_tuple(base)
    max_attempts = 4
    try:
        for attempt in range(max_attempts):
            try:
                head = _get_branch_head(repo, PACKAGES_BRANCH, token)
                if head is None:
                    _write_git_commit(repo, PACKAGES_BRANCH, changes,
                                      f"Publish Kiana {tag} package manifests", token,
                                      base_tree=None, parents=[], create_ref=True, force=False)
                    print(f"已在 orphan 分支 {PACKAGES_BRANCH} 发布 {tag} 的 Homebrew / Scoop 清单。")
                    return 0

                remote_formula = _read_remote_file(repo, PACKAGES_BRANCH, "Formula/kiana.rb", token)
                remote_scoop = _read_remote_file(repo, PACKAGES_BRANCH, "bucket/kiana.json", token)
                if remote_formula == changes["Formula/kiana.rb"] and remote_scoop == changes["bucket/kiana.json"]:
                    print(f"{PACKAGES_BRANCH} 分支的 {base} 清单已与本地一致，跳过重复提交。")
                    return 0

                f_raw_ver = _extract_formula_version(remote_formula.decode("utf-8", errors="replace")) if remote_formula is not None else None
                s_raw_ver = _extract_scoop_version(remote_scoop)
                f_tuple = _try_version_tuple(f_raw_ver)
                s_tuple = _try_version_tuple(s_raw_ver)
                known = [t for t in (f_tuple, s_tuple) if t is not None]
                remote_max = max(known) if known else None

                if remote_max is not None and remote_max > local_tuple:
                    ver_str = f"{remote_max[0]}.{remote_max[1]}.{remote_max[2]}"
                    f_ok = f_tuple == remote_max and remote_formula is not None
                    s_ok = s_tuple == remote_max and remote_scoop is not None
                    if f_ok and s_ok:
                        print(f"跳过：{PACKAGES_BRANCH} 分支已有更新版本 {ver_str}，不降级写入 {base}。")
                        return 0
                    mismatch_detail = (
                        f"Formula 版本 {f_raw_ver!r} 与 Scoop 版本 {s_raw_ver!r} 不一致或一方缺失/损坏，"
                        f"且其中已有版本 {ver_str} 高于本地 {base}，拒绝把较高版本降级覆盖为 {base}。"
                    )
                    # Heal ONLY the missing/corrupt side(s) using that remote tag's real
                    # SHA256SUMS; keep any healthy remote_max side byte-for-byte intact.
                    # Fetch/build before writing so a fetch failure never touches the branch.
                    heal_changes: dict[str, bytes] = {}
                    try:
                        remote_files, heal_layout = _remote_tag_artifacts(repo, ver_str)
                        if not f_ok:
                            heal_changes["Formula/kiana.rb"] = remote_files["Formula/kiana.rb"]
                        if not s_ok:
                            heal_changes["bucket/kiana.json"] = remote_files["bucket/kiana.json"]
                    except Exception as heal_exc:
                        heal_err = _redact(getattr(heal_exc, "message", str(heal_exc)), token, limit=600)
                        warning = (
                            f"::warning::{PACKAGES_BRANCH} 分支清单版本不一致且自动按远端 {ver_str} 补齐失败"
                            f"（不影响已发布的 Release）：{mismatch_detail} 拉取远端哈希/布局失败：{heal_err}\n\n"
                            f"请核对后手动补齐缺失或损坏的一方，切勿覆盖较高的 {ver_str} 版本：\n\n{guide}"
                        )
                        print(_redact(warning, token), file=sys.stderr)
                        _write_step_summary(warning, token)
                        return 0
                    head_tree, _ = _get_commit_info(repo, head, token)
                    _write_git_commit(repo, PACKAGES_BRANCH, heal_changes,
                                      f"Heal Kiana package manifests at v{ver_str}", token,
                                      base_tree=head_tree, parents=[head], create_ref=False, force=False)
                    healed_names = "、".join(sorted(heal_changes))
                    print(
                        f"{PACKAGES_BRANCH} 分支已有较高版本 {ver_str}（分包布局 {heal_layout}），"
                        f"已按该版本真实 SHA256SUMS 补齐/修复缺失或损坏的一侧（{healed_names}），"
                        f"健康一侧原样保留、未降级，保留父提交非强制更新。"
                    )
                    return 0

                head_tree, _ = _get_commit_info(repo, head, token)
                _write_git_commit(repo, PACKAGES_BRANCH, changes,
                                  f"Update Kiana package manifests to {tag}", token,
                                  base_tree=head_tree, parents=[head], create_ref=False, force=False)
                print(f"已更新 {PACKAGES_BRANCH} 分支的包管理器清单到 {tag}（非强制推送，保留父提交）。")
                return 0
            except GitHubApiError as exc:
                if not _is_conflict(exc) or attempt == max_attempts - 1:
                    raise
                _sleep(1.5 * (attempt + 1))
    except Exception as exc:
        msg = _redact(getattr(exc, "message", str(exc)), token, limit=600)
        warning = f"::warning::写入 {PACKAGES_BRANCH} 分支失败（不影响已发布的 Release）：{msg}\n\n{guide}"
        print(_redact(warning, token), file=sys.stderr)
        _write_step_summary(warning, token)
        return 0
    return 0


def load_winget_changes(manifest_dir: Path, base: str) -> dict[str, bytes]:
    changes: dict[str, bytes] = {}
    for rel in winget_target_relpaths(base):
        candidate = manifest_dir / "winget" / rel
        if not candidate.is_file():
            candidate = manifest_dir / rel
        if not candidate.is_file():
            raise ValueError(f"找不到 winget 清单文件: {candidate}")
        raw = candidate.read_bytes()
        text = raw.decode("utf-8")
        if f"PackageVersion: {base}" not in text or "ManifestVersion:" not in text:
            raise ValueError(f"winget 清单版本与标签 {base} 不一致: {candidate}")
        changes[rel] = raw
    return changes


def winget_manual_guide(tag: str, base: str, repo: str) -> str:
    url = _archive_url(repo, tag, "windows-x86_64")
    dest_dir = winget_target_dir(base) + "/"
    return f"""### winget 上架后可用（当前需要手动或配置 Token 提交）

winget 安装源是微软外部仓库 https://github.com/{WINGET_UPSTREAM} ，本仓库的默认 GITHUB_TOKEN 对它没有写权限。
`winget install --id {WINGET_ID} -e` 只有在 PR 合并并上架后才可用（上架前请勿当已可用宣传）。

**方式一：wingetcreate（微软官方工具）**
1. 安装：`winget install --id Microsoft.WingetCreate -e`
2. 首次使用需登录 GitHub，并签署微软 CLA（首次向 microsoft/winget-pkgs 提 PR 时按机器人提示点一次同意即可）。
   也可以在环境变量中提供 `WINGET_CREATE_GITHUB_TOKEN`（个人 PAT，含 `public_repo` / `repo` 权限）：
   `$env:WINGET_CREATE_GITHUB_TOKEN = "<你的 PAT>"`
   不建议把 Token 直接写在命令行 `--token` 后面（微软官方文档提示命令行参数可能被日志记录）。
3. 首次上架（交互式补全元数据，InstallerType 选 zip，Scope 选 user，架构 x64）：
   `wingetcreate new "{url}"`
   若已上架、只是更新版本，使用已核实的非交互命令（`WINGET_CREATE_GITHUB_TOKEN` 自动生效）：
   `wingetcreate update {WINGET_ID} --version {base} --urls "{url}|x64" --submit`
   注意：wingetcreate 会自动探测 portable 配置；若生成结果不含 `NestedInstallerType: portable` 和 `PortableCommandAlias: kiana`，请改用下方方式二，避免误装出未别名入口。

**方式二：直接使用 CI 生成的三份 YAML 提 PR（与脚本完全一致）**
本次生成的文件在 Release 工作流产物 `package-manifests-{tag}` 中，或在本地运行：
`python3 scripts/release_packages.py generate --tag {tag} --checksums <SHA256SUMS路径> --out <输出目录>`
把 `<输出目录>/winget/{dest_dir}` 下的 3 个 YAML 复制到你 fork 的 `microsoft/winget-pkgs` 仓库同名路径
`{dest_dir}`（默认分支 master），提交并发起 Pull Request 到 `microsoft/winget-pkgs:master`。
首次 PR 按 CLA 机器人提示签署 CLA，通过验证后由微软审核合并。

CI 凭据分工（三个环境变量名字和用途都不同，不要混淆）：
- `GH_TOKEN` / `GITHUB_TOKEN`：`publish-packages` 用来写本仓库 `packages` 分支的凭据（CI 里传 `${{{{ github.token }}}}`）。
- `WINGET_TOKEN`：本仓库 Actions Secret，仅供 `submit-winget` 用 classic PAT（`public_repo` / `repo` 权限）fork `microsoft/winget-pkgs` 并向上游提 PR；它不用于本仓库 `packages` 分支。
- `WINGET_CREATE_GITHUB_TOKEN`：`wingetcreate` 工具自身读取的个人 PAT 环境变量（也可 `wingetcreate token -s` 登录），只在本机运行 `wingetcreate` 时使用，CI 不把它当 `packages` 或 fork 推送凭据。
"""


def _find_open_winget_prs(upstream: str, head_label: str, token: str) -> list[dict]:
    query = urllib_parse.urlencode({"state": "all", "head": head_label})
    _, prs = _http_json("GET", f"{API}/repos/{upstream}/pulls?{query}", token=token)
    if not isinstance(prs, list):
        return []
    open_prs = []
    for pr in prs:
        if not isinstance(pr, dict) or pr.get("state") != "open":
            continue
        head_info = pr.get("head")
        label = head_info.get("label") if isinstance(head_info, dict) else None
        if label is not None and label != head_label:
            continue
        open_prs.append(pr)
    return open_prs


def _pr_urls(prs: list[dict]) -> str:
    return ", ".join(str(pr["html_url"]) for pr in prs if isinstance(pr.get("html_url"), str))


def submit_winget(tag: str, manifest_dir: Path | str) -> int:
    try:
        base = release.version(tag)
        changes = load_winget_changes(Path(manifest_dir), base)
        repo = repo_slug()
        guide = winget_manual_guide(tag, base, repo)
    except Exception as exc:
        try:
            guide_base = release.version(tag)
        except Exception:
            guide_base = "0.0.0"
        try:
            guide = winget_manual_guide(tag, guide_base, repo_slug())
        except Exception:
            guide = ""
        token_hint = os.environ.get("WINGET_TOKEN") or None
        detail = _redact(getattr(exc, "message", str(exc)), token_hint, limit=600)
        warning = f"::warning::submit-winget 参数或清单校验失败（不影响 Release，winget 上架后可用，不发网络请求）：{detail}"
        if guide:
            warning += f"\n\n{guide}"
        print(_redact(warning, token_hint), file=sys.stderr)
        _write_step_summary(warning, token_hint)
        return 0

    if tag != "v" + base:
        print(f"跳过 winget 提交：{tag} 是预发布标签，不上架到正式 winget-pkgs 源。")
        return 0

    token = (os.environ.get("WINGET_TOKEN") or "").strip()
    if not token:
        banner = f"跳过 winget 自动提交：未配置 Secret WINGET_TOKEN（不影响 Release 发布；winget 目前上架后可用）。\n{guide}"
        print(banner)
        _write_step_summary(banner)
        return 0

    upstream = WINGET_UPSTREAM
    branch = f"kiana-{base}"
    branch_q = urllib_parse.quote(branch, safe="")
    try:
        try:
            _, user = _http_json("GET", f"{API}/user", token=token)
            if not isinstance(user, dict) or not isinstance(user.get("login"), str) or not LOGIN_RE.fullmatch(user["login"]):
                raise GitHubApiError(200, "unexpected /user payload")
            login = user["login"]
            login_q = urllib_parse.quote(login, safe="")
            _, up_repo = _http_json("GET", f"{API}/repos/{upstream}", token=token)
            raw_base_branch = up_repo.get("default_branch") if isinstance(up_repo, dict) else None
            base_branch = raw_base_branch if isinstance(raw_base_branch, str) and raw_base_branch else "master"
            base_branch_q = urllib_parse.quote(base_branch, safe="")
            head_label = f"{login}:{branch}"

            dir_path = urllib_parse.quote(winget_target_dir(base), safe="/")
            dir_url = f"{API}/repos/{upstream}/contents/{dir_path}?{urllib_parse.urlencode({'ref': base_branch})}"
            try:
                _http_json("GET", dir_url, token=token)
                print(f"跳过 winget 提交：{upstream} 中 {base} 的清单目录已存在，不再重复提 PR。")
                return 0
            except GitHubApiError as exc:
                if exc.status != 404:
                    raise

            existing = _find_open_winget_prs(upstream, head_label, token)
            if existing:
                urls = _pr_urls(existing)
                print(f"已存在针对 {head_label} 的打开的 winget PR，直接复用：{urls}")
                _write_step_summary(f"winget 已存在打开的 PR：{urls}", token)
                return 0

            fork_repo = f"{login}/winget-pkgs"
            meta: object = None
            try:
                _, meta = _http_json("GET", f"{API}/repos/{fork_repo}", token=token)
            except GitHubApiError as exc:
                if exc.status != 404:
                    raise
                _http_json("POST", f"{API}/repos/{upstream}/forks", token=token, payload={})
                meta = None
                for attempt in range(10):
                    try:
                        _, candidate = _http_json("GET", f"{API}/repos/{fork_repo}", token=token)
                        _http_json("GET", f"{API}/repos/{fork_repo}/git/ref/heads/{base_branch_q}", token=token)
                        meta = candidate
                        break
                    except GitHubApiError as probe:
                        if probe.status != 404 or attempt == 9:
                            raise
                        _sleep(2.0)

            if (not isinstance(meta, dict) or meta.get("fork") is not True
                    or not isinstance(meta.get("parent"), dict)
                    or meta["parent"].get("full_name") != upstream):
                raise GitHubApiError(200, f"{fork_repo} 已存在但不是 {upstream} 的 fork，拒绝向其中推送或强推 winget 分支")

            _, head_ref = _http_json("GET", f"{API}/repos/{upstream}/git/ref/heads/{base_branch_q}", token=token)
            if not isinstance(head_ref, dict) or not isinstance(head_ref.get("object"), dict) or not isinstance(head_ref["object"].get("sha"), str):
                raise GitHubApiError(200, "unexpected upstream ref payload")
            upstream_head = head_ref["object"]["sha"]

            topic_exists = False
            try:
                _http_json("GET", f"{API}/repos/{fork_repo}/git/ref/heads/{branch_q}", token=token)
                topic_exists = True
            except GitHubApiError as exc:
                if exc.status != 404:
                    raise

            up_tree, _ = _get_commit_info(upstream, upstream_head, token)
            _write_git_commit(fork_repo, branch, changes, f"Kiana: Add version {base}", token,
                              base_tree=up_tree, parents=[upstream_head],
                              create_ref=not topic_exists, force=topic_exists)
        except Exception as exc:
            detail = _redact(getattr(exc, "message", str(exc)), token, limit=600)
            warning = f"::warning::winget 分支准备失败（不影响 Release，winget 上架后可用）：{detail}\n\n{guide}"
            print(_redact(warning, token), file=sys.stderr)
            _write_step_summary(warning, token)
            return 0

        title = f"New version: {WINGET_ID} version {base}"
        body = (
            f"Update `{WINGET_ID}` to `{base}`.\n\n"
            f"- Release: https://github.com/{repo}/releases/tag/{tag}\n"
            f"- Installer SHA256 is taken directly from the release `SHA256SUMS` file.\n"
        )
        try:
            # POST /pulls is attempted at most once: a 5xx/network error can still have created the PR.
            _, pr = _http_json(
                "POST",
                f"{API}/repos/{upstream}/pulls",
                token=token,
                payload={
                    "title": title,
                    "head": f"{login}:{branch}",
                    "base": base_branch,
                    "body": body,
                    "maintainer_can_modify": True,
                },
            )
            if not isinstance(pr, dict):
                raise GitHubApiError(200, "unexpected pull request payload")
            url = pr.get("html_url") if isinstance(pr.get("html_url"), str) else ""
            print(f"已向 {upstream} 提交 winget PR：{url}（首次贡献需按机器人提示签署 CLA，审核通过后上架可用）。")
            _write_step_summary(f"winget PR: {url}\n\n首次提交若未签过 CLA，请在 PR 评论区按微软 CLA 机器人提示完成签署。", token)
            return 0
        except Exception as exc:
            # Never retry POST /pulls; re-query state=all and strictly filter open PRs.
            try:
                open_prs = _find_open_winget_prs(upstream, head_label, token)
            except Exception:
                open_prs = []
            if open_prs:
                urls = _pr_urls(open_prs)
                print(f"创建 winget PR 请求返回错误，但查询到已存在的打开 PR（不重试 POST）：{urls}")
                _write_step_summary(f"winget 已存在的打开 PR（POST 失败后查询确认）：{urls}", token)
                return 0
            compare_url = (
                f"https://github.com/{upstream}/compare/"
                f"{urllib_parse.quote(base_branch, safe='')}...{urllib_parse.quote(login, safe='')}:{urllib_parse.quote(branch, safe='')}?expand=1"
            )
            detail = _redact(getattr(exc, "message", str(exc)), token, limit=600)
            warning = (
                f"::warning::创建 winget PR 失败（已按安全策略只尝试一次 POST /pulls；不影响 Release）：{detail}\n\n"
                f"也可直接打开下面的链接手动发起 PR（{login}:{branch} -> {upstream}:{base_branch}）：\n{compare_url}\n\n{guide}"
            )
            print(_redact(warning, token), file=sys.stderr)
            _write_step_summary(warning, token)
            return 0
    except Exception as exc:
        detail = _redact(getattr(exc, "message", str(exc)), token, limit=600)
        warning = f"::warning::winget 提交流程异常（不影响 Release，winget 上架后可用）：{detail}\n\n{guide}"
        print(_redact(warning, token), file=sys.stderr)
        _write_step_summary(warning, token)
        return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    gen = sub.add_parser("generate", help="generate Homebrew, Scoop and winget manifests from SHA256SUMS")
    gen.add_argument("--tag", required=True)
    gen.add_argument("--checksums", required=True)
    gen.add_argument("--out", required=True)
    gen.add_argument("--layout", default="auto", choices=("auto", "multicall", "legacy"))
    gen.add_argument("--zip", default=None)
    gen.add_argument("--non-blocking", action="store_true",
                     help="on any failure print ::warning:: and full manual steps and exit 0 (CI packages job)")

    pub = sub.add_parser("publish-packages", help="publish Formula/ and bucket/ to orphan packages branch")
    pub.add_argument("--tag", required=True)
    pub.add_argument("--manifest-dir", required=True)

    wing = sub.add_parser("submit-winget", help="best-effort winget PR submission (never fails release)")
    wing.add_argument("--tag", required=True)
    wing.add_argument("--manifest-dir", required=True)

    args = parser.parse_args(argv)

    if args.command == "generate":
        try:
            files, resolved = build_artifacts(args.tag, args.checksums, layout=args.layout, zip_path=args.zip)
            write_output_files(files, args.out, args.checksums)
        except Exception as exc:
            if args.non_blocking:
                detail = _redact(getattr(exc, "message", str(exc)), limit=600)
                tag = args.tag
                manual = (
                    f"生成包管理器清单未完成（不影响已发布的 Release）。手动生成步骤：\n"
                    f"  1. gh release download {tag} --repo <owner/repo> --pattern SHA256SUMS --dir <临时目录>/sums --clobber\n"
                    f"     gh release download {tag} --repo <owner/repo> --pattern 'kiana-*-windows-x86_64.zip' --dir <临时目录>/sums --clobber\n"
                    f"  2. python3 scripts/release_packages.py generate --tag {tag} --checksums <临时目录>/sums/SHA256SUMS "
                    f"--out <临时目录>/out --layout auto\n"
                    f"  3. GH_TOKEN=... python3 scripts/release_packages.py publish-packages --tag {tag} --manifest-dir <临时目录>/out\n"
                    f"  4. （可选，winget）WINGET_TOKEN=... python3 scripts/release_packages.py submit-winget --tag {tag} --manifest-dir <临时目录>/out"
                )
                warning = f"::warning::generate 失败（不影响已发布的 Release）：{detail}\n\n{manual}"
                print(warning, file=sys.stderr)
                _write_step_summary(warning)
                return 0
            if isinstance(exc, (ValueError, OSError, KeyError, TypeError)):
                print(f"生成包管理器清单失败：{exc}", file=sys.stderr)
                return 2
            raise
        print(f"resolved layout: {resolved}")
        print(f"wrote {len(files)} files to {args.out}")
        return 0
    if args.command in ("publish-packages", "submit-winget"):
        env_token = (os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
                     or os.environ.get("WINGET_TOKEN") or "")
        try:
            if args.command == "publish-packages":
                return publish_packages(args.tag, args.manifest_dir)
            return submit_winget(args.tag, args.manifest_dir)
        except Exception as exc:
            detail = _redact(exc, env_token or None, limit=600)
            extra_guide = ""
            try:
                if args.command == "publish-packages":
                    extra_guide = PUBLISH_TOKEN_GUIDE.format(tag=args.tag)
                else:
                    extra_guide = winget_manual_guide(args.tag, release.version(args.tag), repo_slug())
            except Exception:
                extra_guide = ""
            suffix = f"\n\n{extra_guide}" if extra_guide else ""
            warning = f"::warning::{args.command} 未预期异常（不影响 Release 与后续步骤）：{detail}{suffix}"
            print(_redact(warning, env_token or None), file=sys.stderr)
            try:
                _write_step_summary(warning, env_token or None)
            except Exception:
                pass
            return 0
    print(f"未知子命令: {args.command}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
