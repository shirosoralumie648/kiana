#!/usr/bin/env python3
"""把崩溃事件里的相对偏移还原成函数名和行号。

用法：
  python3 scripts/symbolize_crash.py --symbols <符号包.tar.gz|.zip> --crash <事件JSON文件|->

--crash 接受单个 crash 事件 JSON，也接受 `kiana telemetry show` 的队列 JSON
（裸数组或 {"events": [...]}）。多个 crash 事件用 --index 选择，默认第一个。
旧格式（没有 buildId）的崩溃事件是函数名哈希，无法还原，会直接报错；未注入
构建编号的 dev 构建也没有 buildId，它记录的是相对偏移，同样无法用符号包还原。
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile

import check_release_artifacts as artifacts


EXIT_OK = 0
EXIT_UNRESOLVED = 1
EXIT_BAD_INPUT = 2

HEX16 = re.compile(r"[0-9a-fA-F]{16}")


class CrashError(Exception):
    """输入或符号包不合格，按参数错误退出。"""


def load_payload(text: str) -> object:
    try:
        return json.loads(text)
    except json.JSONDecodeError as error:
        raise CrashError(f"无法解析崩溃事件 JSON: {error}") from error


def crash_events(payload: object) -> list[dict]:
    if isinstance(payload, list):
        events = payload
    elif isinstance(payload, dict) and isinstance(payload.get("events"), list):
        events = payload["events"]
    elif isinstance(payload, dict) and "event" in payload:
        events = [payload]
    else:
        raise CrashError("无法识别的崩溃事件 JSON")
    crashes = [
        event for event in events
        if isinstance(event, dict) and event.get("event") == "crash"
    ]
    if not crashes:
        raise CrashError("输入里没有 crash 事件")
    return crashes


def pick_crash(events: list[dict], index: int | None) -> dict:
    if index is None:
        return events[0]
    if index < 0 or index >= len(events):
        raise CrashError(f"--index {index} 超出范围：共有 {len(events)} 个 crash 事件")
    return events[index]


def build_id_of(event: dict) -> str:
    value = event.get("buildId")
    if value is None:
        raise CrashError(
            "没有 buildId 的崩溃事件无法还原：旧格式是函数名的哈希，"
            "未注入构建编号的 dev 构建记录的是相对偏移；需要带 buildId 的正式版崩溃事件。"
        )
    if not isinstance(value, str) or not artifacts.BUILD_ID.fullmatch(value):
        raise CrashError(f"崩溃事件的 buildId 不合法: {value!r}")
    return value


def offsets_of(event: dict) -> list[int]:
    stack = event.get("stack")
    if not isinstance(stack, list) or not stack:
        raise CrashError("崩溃事件没有 stack 偏移")
    offsets = []
    for item in stack:
        if not isinstance(item, str) or not HEX16.fullmatch(item):
            raise CrashError(f"崩溃事件的 stack 不是 16 位十六进制偏移: {item!r}")
        offsets.append(int(item, 16))
    return offsets


def safe_member_name(raw: str) -> str:
    try:
        return artifacts.member_name(raw, raw)
    except ValueError as error:
        raise CrashError(str(error)) from error


def extract_symbols(archive_path: Path, destination: Path) -> None:
    """把符号包解到临时目录。拒绝绝对路径、..、符号链接和重名。"""
    if not archive_path.is_file():
        raise CrashError(f"找不到符号包: {archive_path}")
    if archive_path.name.endswith(".zip"):
        try:
            with zipfile.ZipFile(archive_path) as archive:
                seen: set[str] = set()
                for entry in archive.infolist():
                    name = safe_member_name(entry.orig_filename)
                    key = name.casefold()
                    if key in seen:
                        raise CrashError(f"符号包成员重名: {name!r}")
                    seen.add(key)
                    mode = entry.external_attr >> 16
                    if stat.S_IFMT(mode) not in (0, stat.S_IFDIR if entry.is_dir() else stat.S_IFREG):
                        raise CrashError(f"符号包成员类型不支持: {name!r}")
                    if entry.is_dir():
                        continue
                    target = destination / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with archive.open(entry) as source, target.open("wb") as out:
                        shutil.copyfileobj(source, out)
        except (zipfile.BadZipFile, RuntimeError, NotImplementedError, EOFError, OSError) as error:
            raise CrashError(f"无法读取符号包: {error}") from error
        return
    try:
        with tarfile.open(archive_path, "r:gz") as archive:
            seen = set()
            for entry in archive:
                name = safe_member_name(entry.name)
                key = name.casefold()
                if key in seen:
                    raise CrashError(f"符号包成员重名: {name!r}")
                seen.add(key)
                if entry.isfile():
                    member = archive.extractfile(entry)
                    if member is None:
                        raise CrashError(f"无法读取符号包成员: {name!r}")
                    target = destination / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with member, target.open("wb") as out:
                        shutil.copyfileobj(member, out)
                elif not entry.isdir():
                    raise CrashError(f"符号包成员类型不支持: {name!r}")
    except (tarfile.TarError, EOFError, OSError) as error:
        raise CrashError(f"无法读取符号包: {error}") from error


def read_metadata(root: Path) -> tuple[str, str]:
    build_path = root / "BUILD-ID"
    platform_path = root / "platform"
    if not build_path.is_file():
        raise CrashError("符号包缺少 BUILD-ID")
    if not platform_path.is_file():
        raise CrashError("符号包缺少 platform")
    build_id = artifacts.metadata_line(build_path.read_text("utf-8", "strict"))
    if build_id is None or not artifacts.BUILD_ID.fullmatch(build_id):
        raise CrashError(f"符号包的 BUILD-ID 不合法: {build_id!r}")
    platform = artifacts.metadata_line(platform_path.read_text("utf-8", "strict"))
    if platform not in artifacts.SYMBOL_PLATFORMS:
        raise CrashError(f"符号包的 platform 不认识: {platform!r}")
    return build_id, platform


def find_debug_file(root: Path, platform: str) -> Path:
    names = sorted(path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_file())
    debug = [name for name in names if name not in ("BUILD-ID", "platform")]
    for name in debug:
        parts = PurePosixPath(name).parts
        if platform.startswith("windows-"):
            allowed = len(parts) == 1 and parts[0].lower().endswith(".pdb")
        elif platform.startswith("macos-"):
            allowed = len(parts) > 1 and parts[0].endswith(".dSYM")
        else:
            allowed = len(parts) == 1 and parts[0].lower().endswith((".debug", ".dwp"))
        if not allowed:
            raise CrashError(f"符号包里有不认识的成员: {name}")
    if not debug:
        raise CrashError("符号包里没有调试文件")
    if platform.startswith("macos-"):
        for name in debug:
            if "/Contents/Resources/DWARF/" in name:
                return root / name
        raise CrashError("符号包里没有 DWARF 文件")
    return root / debug[0]


def macho_text_vmaddr(path: Path) -> int | None:
    """读 64 位 Mach-O 的 __TEXT vmaddr，把相对偏移换回 DWARF 的链接地址。"""
    try:
        with path.open("rb") as file:
            data = file.read(65536)
    except OSError:
        return None
    if len(data) < 32 or struct.unpack_from("<I", data, 0)[0] != 0xFEEDFACF:
        return None
    count = struct.unpack_from("<I", data, 16)[0]
    offset = 32
    for _ in range(count):
        if offset + 8 > len(data):
            raise CrashError("Mach-O 的 load command 被截断")
        command, size = struct.unpack_from("<II", data, offset)
        if size < 8 or offset + size > len(data):
            raise CrashError("Mach-O 的 load command 长度不合法")
        if command == 0x19:  # LC_SEGMENT_64
            if size < 72:
                raise CrashError("Mach-O 的 LC_SEGMENT_64 长度不合法")
            name = data[offset + 8:offset + 24].split(b"\0", 1)[0]
            if name == b"__TEXT":
                return struct.unpack_from("<Q", data, offset + 24)[0]
        offset += size
    return None


def elf_type(path: Path) -> int | None:
    """读 ELF 的 e_type：2 是 ET_EXEC（非 PIE），3 是 ET_DYN（PIE）。"""
    try:
        with path.open("rb") as file:
            header = file.read(18)
    except OSError:
        return None
    if len(header) < 18 or header[:4] != b"\x7fELF":
        return None
    order = "big" if header[5] == 2 else "little"
    return int.from_bytes(header[16:18], order)


def address_for(platform: str, offset: int, debug: Path) -> int:
    if platform.startswith("macos-"):
        base = macho_text_vmaddr(debug)
        if base is not None:
            return base + offset
    if platform.startswith("linux-") and elf_type(debug) == 2:
        raise CrashError("Linux 非 PIE（ET_EXEC）的地址换算未支持：请用 PIE（ET_DYN）的 Release 构建")
    # Linux PIE 的加载基址相对偏移就是 link-time VA；Windows 的偏移就是 PE RVA。
    return offset


def parse_symbolizer_output(text: str) -> tuple[str, str, int] | None:
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    if not lines:
        return None
    if lines[0].startswith("{"):
        for line in lines:
            try:
                data = json.loads(line)
            except json.JSONDecodeError:
                continue
            symbols = data.get("Symbol") if isinstance(data, dict) else None
            if not isinstance(symbols, list):
                continue
            for symbol in symbols:
                if not isinstance(symbol, dict):
                    continue
                name = symbol.get("FunctionName") or ""
                file_name = symbol.get("FileName") or ""
                line_number = symbol.get("Line") or 0
                if name and name != "??" and file_name and line_number:
                    return str(name), str(file_name), int(line_number)
        return None
    name = lines[0]
    if name == "??" or len(lines) < 2:
        return None
    location = re.match(r"^(.*):(\d+)(?::\d+)?$", lines[1])
    if location is None:
        return None
    return name, location.group(1), int(location.group(2))


def symbolize_address(command: str, debug: Path, address: int) -> tuple[str, str, int] | None:
    args = [command, f"--obj={debug}", "--demangle", "--inlines",
            "--output-style=JSON", f"0x{address:016x}"]
    try:
        result = subprocess.run(args, capture_output=True, text=True, timeout=300)
    except FileNotFoundError as error:
        raise CrashError(
            f"找不到符号化工具 {command!r}：请安装 LLVM 的 llvm-symbolizer，"
            "或用 --symbolizer 指定它的路径"
        ) from error
    except subprocess.TimeoutExpired:
        return None
    if result.returncode != 0:
        return None
    return parse_symbolizer_output(result.stdout)


def run(args: argparse.Namespace) -> int:
    text = sys.stdin.read() if args.crash == "-" else Path(args.crash).read_text("utf-8")
    event = pick_crash(crash_events(load_payload(text)), args.index)
    build_id = build_id_of(event)
    offsets = offsets_of(event)

    with tempfile.TemporaryDirectory(prefix="kiana-symbols-") as temp:
        root = Path(temp)
        extract_symbols(Path(args.symbols), root)
        recorded_build_id, platform = read_metadata(root)
        if recorded_build_id != build_id:
            raise CrashError(
                f"符号包 BUILD-ID {recorded_build_id!r} 与崩溃事件 buildId {build_id!r} 不一致"
            )
        debug = find_debug_file(root, platform)
        command = args.symbolizer or "llvm-symbolizer"
        unresolved = 0
        for index, offset in enumerate(offsets):
            # backtrace 记的是返回地址（调用点的下一条指令），减 1 才落在调用指令上。
            address = max(address_for(platform, offset, debug) - 1, 0)
            result = symbolize_address(command, debug, address)
            if result is None:
                unresolved += 1
                print(f"#{index} 0x{offset:016x} ?? (未还原)")
            else:
                name, file_name, line_number = result
                print(f"#{index} 0x{offset:016x} {name} at {file_name}:{line_number}")
    return EXIT_UNRESOLVED if unresolved else EXIT_OK


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="用 Release 符号包还原崩溃事件的函数名和行号。")
    parser.add_argument("--symbols", required=True, help="符号包 .tar.gz 或 .zip")
    parser.add_argument("--crash", required=True, help="崩溃事件 JSON 文件，- 表示标准输入")
    parser.add_argument("--index", type=int, default=None, help="第几个 crash 事件（从 0 开始），默认第一个")
    parser.add_argument("--symbolizer", default=None, help="llvm-symbolizer 的路径")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    try:
        return run(args)
    except CrashError as error:
        print(f"symbolize_crash: {error}", file=sys.stderr)
        return EXIT_BAD_INPUT
    except (OSError, UnicodeDecodeError, ValueError, struct.error) as error:
        print(f"symbolize_crash: {error}", file=sys.stderr)
        return EXIT_BAD_INPUT


if __name__ == "__main__":
    raise SystemExit(main())
