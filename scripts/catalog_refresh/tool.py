"""Refresh an unprivileged review branch, or publish only an already reviewed tree."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from urllib.parse import urlsplit
from urllib.request import build_opener

from catalog import Catalog, DEFAULT_DATA, sha
import publish as catalog_publish
from publish import MAX_BYTES, R2, checked, package, publish
from sources import NoRedirect, load

# What publishing needs, and the name each one is saved under on GitHub. The bucket has a default.
SETTINGS = {"CATALOG_SIGNING_KEY": "CATALOG_SIGNING_KEY", "CATALOG_PUBLIC_KEY": "KIANA_CATALOG_PUBLIC_KEY",
            "CATALOG_R2_ACCOUNT": "CATALOG_R2_ACCOUNT", "AWS_ACCESS_KEY_ID": "CATALOG_R2_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY": "CATALOG_R2_SECRET_ACCESS_KEY"}


def configured(env):
    """False when publishing was never set up. A half-finished or broken setup is an error, not a reason to skip."""
    missing = [saved for name, saved in SETTINGS.items() if not env.get(name)]
    if missing and len(missing) < len(SETTINGS):
        raise ValueError("发布模型目录的配置不全，还缺：" + "、".join(missing))
    if missing:
        return False
    # 公钥格式先检查，不合格时不碰私钥、不跑 openssl。错误消息只报长度，不泄露变量内容。
    public = env["CATALOG_PUBLIC_KEY"]
    if not re.fullmatch(r"[0-9a-f]{64}", public):
        raise ValueError(
            f"发布模型目录的 KIANA_CATALOG_PUBLIC_KEY 格式不对：应为 64 位小写十六进制，现在是 {len(public)} 个字符。"
            "请按 cloud/README.md 的命令从签名私钥导出公钥。")
    pem = env["CATALOG_SIGNING_KEY"].encode()
    try:
        actual = catalog_publish.openssl("pkey", "-pubout", "-outform", "DER", "-passin", "pass:", data=pem)
    except (subprocess.CalledProcessError, ValueError, OSError):
        raise ValueError(
            "发布模型目录的 CATALOG_SIGNING_KEY 不是可用的无口令 Ed25519 PEM 私钥。"
            "请按 cloud/README.md 的说明重新生成或导出。") from None
    if actual != catalog_publish.DER_PREFIX + bytes.fromhex(public):
        raise ValueError(
            "发布模型目录的 CATALOG_SIGNING_KEY 私钥和 KIANA_CATALOG_PUBLIC_KEY 公钥对不上："
            "两个变量要来自同一对密钥。")
    return True


def write_publish_summary(version, changed):
    """发布成功后把清单地址和版本写进步骤摘要，方便在 Actions 页面直接核对。"""
    path = os.getenv("GITHUB_STEP_SUMMARY")
    if not path:
        return
    origin = (os.getenv("KIANA_DEFAULT_CLOUD_ORIGIN") or os.getenv("CATALOG_ORIGIN") or "").rstrip("/")
    result = "Published" if changed else "Already current"
    if origin:
        line = f"模型目录 {result}：版本 {version}，manifest 地址 {origin}/api/models/catalog/manifest.json\n"
    else:
        line = (f"模型目录 {result}：版本 {version}。"
                "未配置 KIANA_DEFAULT_CLOUD_ORIGIN，未生成 manifest 地址。\n")
    with open(path, "a", encoding="utf-8") as page:
        page.write(line)


def verify_release(snapshot, version, origin, key):
    """Never silently package an older branch after publishing a reviewed update."""
    if not key:
        print("No public signing key configured. Packaging the reviewed repository catalog only.")
        return
    url = urlsplit(origin)
    if (url.scheme != "https" or not url.hostname or url.username is not None or url.password is not None
            or url.path not in ("", "/") or url.query or url.fragment):
        raise ValueError("a pinned release requires an HTTPS catalog origin")
    endpoint = origin.rstrip("/") + "/api/models/catalog/manifest.json"
    with build_opener(NoRedirect).open(endpoint, timeout=30) as response:
        stamp = checked(response.read((16 << 10) + 1), key)
    if (stamp["version"], stamp["bytes"], stamp["sha256"]) != (version, len(snapshot), sha(snapshot)):
        raise ValueError("release snapshot differs from the public catalog. Reconcile the reviewed data first.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("update", "verify", "release", "package", "publish"))
    parser.add_argument("--data", type=Path, default=DEFAULT_DATA)
    parser.add_argument("--inputs", type=Path, help="read saved source responses, with no network")
    parser.add_argument("--output", type=Path, help="local directory for the signed package")
    args = parser.parse_args()
    catalog = Catalog(args.data)
    if args.operation == "update":
        changed = catalog.update(load(args.inputs), int(time.time() * 1000))
        if not changed:
            print("No changes")
        catalog = Catalog(args.data)
    snapshot = catalog.snapshot()
    if catalog.manifest.get("snapshotHash") != sha(snapshot):
        raise ValueError("public snapshot digest differs from the reviewed catalog manifest")
    if len(snapshot) > MAX_BYTES:
        raise ValueError("snapshot exceeds client size limit")
    print("version", catalog.version, "models", len(catalog.chats), "sha256", sha(snapshot))
    if args.operation == "release":
        verify_release(snapshot, catalog.version, os.getenv("CATALOG_ORIGIN", ""), os.getenv("CATALOG_PUBLIC_KEY", ""))
        return
    if args.operation in ("update", "verify"):
        return
    if args.operation == "publish" and not configured(os.environ):
        said = "模型目录还没配置，没有发布。数据本身没有问题。配置方法见 cloud/README.md 的“发布模型目录”。"
        print("::notice title=没有发布模型目录::" + said)
        if summary := os.getenv("GITHUB_STEP_SUMMARY"):
            with open(summary, "a", encoding="utf-8") as page:
                page.write(said + "\n")
        return
    # Keep the private material out of all child processes, including aws.
    pem = os.environ.pop("CATALOG_SIGNING_KEY").encode()
    public = os.environ["CATALOG_PUBLIC_KEY"]
    if args.operation == "package":
        if not args.output:
            parser.error("--output is required for package")
        package(catalog, args.output, pem, public)
        return
    with tempfile.TemporaryDirectory() as folder:
        package(catalog, folder, pem, public)
        store = R2(os.environ["CATALOG_R2_ACCOUNT"], os.environ["CATALOG_R2_BUCKET"])
        changed = publish(folder, public, store)
        print("Published" if changed else "Already current")
        write_publish_summary(catalog.version, changed)


if __name__ == "__main__":
    main()
