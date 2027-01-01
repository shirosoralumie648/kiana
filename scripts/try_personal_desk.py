#!/usr/bin/env python3
"""用两个临时项目体验 Kiana 工作台。无需模型，不接单，不保留更改。"""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile


def local_binary():
    """Honor the repository's Cargo target directory without compiling anything."""
    repo = Path(__file__).resolve().parents[1]
    name = "kiana.exe" if os.name == "nt" else "kiana"
    try:
        metadata = subprocess.check_output(
            ["cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1"],
            cwd=repo, stderr=subprocess.DEVNULL, timeout=20,
        )
        directory = Path(json.loads(metadata)["target_directory"])
    except (OSError, subprocess.SubprocessError, KeyError, ValueError):
        directory = repo / "target"
    return directory / "debug" / name


def tour(binary, root, *, team=False, tui=False):
    # Do not inherit the real agent profile, provider keys, project overrides,
    # session locations, remote endpoints or proxy environment variables.
    env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "WINDIR", "PATHEXT", "KIANA_LANG") if k in os.environ}
    env.update(HOME=str(root), USERPROFILE=str(root), LANG="C.UTF-8", TERM="xterm-256color",
               TMPDIR=str(root), TEMP=str(root), TMP=str(root),
               XDG_CONFIG_HOME=str(root / "config"), XDG_CACHE_HOME=str(root / "cache"),
               XDG_DATA_HOME=str(root / "data"), KIANA_CODING_AGENT_DIR=str(root / "agent"),
               KIANA_CONTINUITY_DIR=str(root / "history"), KIANA_OFFLINE="1", KIANA_TELEMETRY="0",
               OTEL_SDK_DISABLED="true")
    cli = [str(binary), "--offline", "work"]

    def local(directory, *args):
        return subprocess.check_output([*cli, *args], cwd=directory, env=env, stdin=subprocess.DEVNULL,
                                       encoding="utf-8", timeout=60)

    album = root / "gallery"
    journal = root / "journal"
    for folder, text in [(album, "导出旅行相册前，保留原图。"), (journal, "手记只使用确认过的相册目录。")]:
        folder.mkdir()
        (folder / "README.md").write_text(text + "\n", encoding="utf-8")
        local(folder, "link", folder.name)
    local(album, "dispatch", "gallery", "核对旅行相册的导出说明是否存在", "--accept", "file:README.md exists")
    ticket, = json.loads(local(root, "portfolio", "--json"))["tickets"]
    local(journal, "charter", "journal", "--revision", "0", "--goal", "持续维护旅行手记",
          "--constraint", "保留已有文章", "--must-not", "不得公开原图")
    local(journal, "dispatch", "journal", "等相册说明确认后，整理旅行手记的照片索引",
          "--after", ticket["id"], "--accept", "file:photos.json json-valid")
    local(root, "-p", "/work personal set 出行 周五早上八点在东门集合。")
    local(root, "-p", "/work agenda add 明天 出发前取返程票")
    if team:
        local(root, "team", "new", "product")
        local(root, "team", "new", "personal")
        local(root, "team", "delivery", "gallery", "核对导出说明文件是否存在",
              "--name", "相册交付组", "--accept", "file:README.md exists")
        print("临时档案内有三个团队。试试查看成员和流程。本次没有配置模型，也不会自动派工。", flush=True)
    if tui:
        print("F7 选择团队，F4 查看流程，F6 检查项目。输入 /web 同时打开本机网页。", flush=True)
        return subprocess.call(cli, cwd=root, env=env)
    print("试试展开 journal 的委托，看看它在等什么。也可以在个人安排里完成取票。", flush=True)
    # The only extra browser grant is editing the temporary personal profile.
    # No project directories, device handoffs or model credentials are provided.
    with subprocess.Popen([*cli, "--web", "--personal-settings"], cwd=root, env=env,
                          stdin=subprocess.DEVNULL) as server:
        try:
            return server.wait()
        except KeyboardInterrupt:
            if server.poll() is None:
                if os.name == "nt":
                    server.terminate()
                else:
                    server.send_signal(signal.SIGINT)
                try:
                    server.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    server.kill()
            return 0


def main():
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kiana", type=Path, help="已构建的 Kiana 路径，默认使用本仓库的 debug 构建")
    parser.add_argument("--team", action="store_true", help="同时创建可编辑的产品、生活和项目交付团队")
    parser.add_argument("--tui", action="store_true", help="从 Kiana 原生终端开始，进入后可用 /web 同时打开网页")
    args = parser.parse_args()
    if args.tui and not (sys.stdin.isatty() and sys.stdout.isatty()):
        parser.error("--tui 需要交互式终端。")
    binary = (args.kiana or local_binary()).resolve()
    if not binary.is_file():
        parser.error("找不到 Kiana。先运行 cargo build --locked -p kiana-coding-agent --bin kiana，或用 --kiana 指定路径。")
    print("正在创建临时体验档案。请勿输入真实个人信息或分享链接。按 Ctrl+C 结束并清除本次体验。", flush=True)
    try:
        with tempfile.TemporaryDirectory(prefix="kiana-tour-") as folder:
            return tour(binary, Path(folder).resolve(), team=args.team, tui=args.tui)
    except KeyboardInterrupt:
        return 0
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        print(f"体验启动失败。请核对当前源码与程序版本。{error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
