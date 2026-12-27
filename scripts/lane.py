#!/usr/bin/env python3
"""新开一个工作树，并沿用当前目录已经编好的结果，之后只重编改过的部分。

用法：
  python3 scripts/lane.py ../kiana-310 -b task/310                    从当前提交拉出
  python3 scripts/lane.py ../kiana-310 -b task/310 --from feat/inbox  从别的分支拉出
分支或工作树已经有了就接着用，中断后再跑一遍同一条命令就行。

先在当前目录编一次，后面开的每个工作树才有东西可以沿用：
  cargo build --locked -p kiana-coding-agent --bin kiana

不要自己复制 target/，也不要让几个工作树共用一个。Cargo 只比较文件时间，不看内容，
会把别的分支编出来的旧程序当成最新的，而且不报错。
"""

import argparse
import filecmp
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

import devloop
import precheck

SPARE = 5 * 1024**3  # Left free after the copy, so that the first build still fits.
SHARED = ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_BUILD_DIR")
KINDS = ("build", "deps", ".fingerprint", "examples")


class Stop(Exception):
    """The reason to show instead of a traceback."""


def target_dir(root):
    """Return where Cargo builds for the checkout at `root`, which has to be a place that no other checkout uses."""
    found = json.loads(run(["cargo", "metadata", "--no-deps", "--format-version", "1", "--offline"], root))
    dirs = {Path(found[key]) for key in ("target_directory", "build_directory") if found.get(key)}
    outside = [path for path in dirs if not path.is_relative_to(root)]
    outside += [value for name in SHARED if os.path.isabs(value := os.environ.get(name, ""))]
    if outside:
        raise Stop(f"编译结果放在 {outside[0]}，几个工作树会共用它，悄悄用上别的分支的旧代码。\n"
                   f"先去掉 {'、'.join(SHARED)} 或 Cargo 配置里的同名设置，再开工作树。")
    if len(dirs) > 1:
        raise Stop("target-dir 和 build-dir 分开放时还不能沿用，先让它们在同一个目录。")
    return dirs.pop()


def run(command, cwd):
    result = subprocess.run(command, cwd=cwd, capture_output=True, text=True, encoding="utf-8")
    if result.returncode:
        raise Stop(f"{' '.join(map(str, command[:3]))} 没有成功：\n{result.stderr.strip()}")
    return result.stdout


def keep_times(seed, lane):
    """Give files that are the same in both checkouts the same time, so Cargo judges them as it does in `seed`.

    Everything else gets the current time. That is later than any build that can be copied, so the crates that use it are
    built again. The time of the checkout would not do: another build may have ended after it, while this one was waiting.
    """
    same = 0
    files = [name for name in run(["git", "ls-files", "-z"], lane).split("\0") if name]
    folders = {parent for name in files for parent in Path(name).parents}
    for name in files:
        old, new = seed / name, lane / name
        if not new.is_file():
            continue
        # The time is read first: an edit made during the comparison then looks newer than the copied build.
        before = old.stat().st_mtime_ns if old.is_file() else 0
        if before and filecmp.cmp(old, new, shallow=False):
            os.utime(new, ns=(before, before))
            same += 1
        else:
            os.utime(new)
    for name in folders:  # A build script can watch a whole folder. A file that was added or removed counts as a change.
        old, new = seed / name, lane / name
        before = old.stat().st_mtime_ns if old.is_dir() else 0
        if before and sorted(os.listdir(old)) == sorted(os.listdir(new)):
            os.utime(new, ns=(before, before))
        else:
            os.utime(new)
    return same, len(files)


def copy_builds(sources, dest):
    """Copy build folders with their times. File systems that can share the blocks take no extra space."""
    dest.mkdir(parents=True)
    command = {"linux": ["cp", "-a", "--reflink=auto"], "darwin": ["cp", "-Rpc"]}.get(sys.platform)
    if command and subprocess.run([*command, *sources, dest], capture_output=True).returncode == 0:
        return
    for source in sources:
        shutil.rmtree(dest / source.name, ignore_errors=True)
        shutil.copytree(source, dest / source.name, symlinks=True)


def size(folders):
    return sum(os.lstat(os.path.join(path, name)).st_size for folder in folders for path, _, names in os.walk(folder)
               for name in names)


def spellings(path):
    """The ways a path is written in the files that rustc, Cargo and build scripts leave behind."""
    text = str(path)
    return [form.encode() for form in dict.fromkeys((text, text.replace("\\", "\\\\"), text.replace(" ", "\\ ")))]


def in_program(text, root):
    """True when a crate of ours has the old checkout inside its program, as with env!("CARGO_MANIFEST_DIR")."""
    lines = text.splitlines()
    if not any(line.endswith(b":") and not os.path.isabs(os.fsdecode(line)) for line in lines):
        return False  # From crates.io. The only thing it can name in this checkout is code that its build script wrote.
    variables = (line.partition(b"=") for line in lines if line.startswith(b"# env-dep:"))
    # OUT_DIR is used to include generated code. Cargo checks that code in the new folder.
    return any(form in value for name, _, value in variables if name != b"# env-dep:OUT_DIR" for form in root)


def repoint(data, old, new):
    """Change a folder in Cargo's list of source files, where four bytes before each path hold its length.

    Return None when the bytes are not laid out like that.
    """
    result, at = b"", 0
    while (start := data.find(old, at)) >= 0:
        length = int.from_bytes(data[max(at, start - 4):start], "little")
        if start - at < 4 or not len(old) < length <= len(data) - start:
            return None
        moved = new + data[start + len(old):start + length]
        result += data[at:start - 4] + len(moved).to_bytes(4, "little") + moved
        at = start + length
    return result + data[at:]


def rewrite(path, data):
    """Replace a file but keep its time, which is what Cargo compares with the time of the source files."""
    times = path.stat()
    path.write_bytes(data)
    os.utime(path, ns=(times.st_atime_ns, times.st_mtime_ns))


def move_paths(builds, seed, lane):
    """Point the copied build at `lane`, and make Cargo rebuild the programs that would still use files in `seed`.

    Cargo itself cannot see the second kind: a test with env!("CARGO_BIN_EXE_kiana") would start the old program and pass.
    """
    # The separator keeps /work/kiana apart from /work/kiana-310.
    root, new_root = spellings(f"{seed}{os.sep}"), spellings(f"{lane}{os.sep}")
    forgotten = set()
    for folder, _, files in os.walk(builds):
        for name in files:
            path = Path(folder, name)
            if name in ("stdout", "output", "root-output") or name.endswith(".rs"):  # Written by build scripts.
                text = moved = path.read_bytes()
                for old, new in zip(root, new_root):
                    moved = moved.replace(old, new)
                if moved != text:
                    rewrite(path, moved)
            elif name.startswith("dep-"):  # Files outside a package, such as CHANGELOG.md, are listed by full path.
                text = path.read_bytes()
                moved = repoint(text, root[0], new_root[0])
                if moved is None:
                    forgotten.add(fingerprint(builds, path))
                elif moved != text:
                    rewrite(path, moved)
            elif name.endswith(".d") and in_program(path.read_bytes(), spellings(seed)):
                forgotten.add(fingerprint(builds, path))
    for record in forgotten:
        shutil.rmtree(record)
    return len(forgotten)


def fingerprint(builds, path):
    """Return the folder that tells Cargo the unit owning `path` is up to date."""
    parts = path.relative_to(builds).parts
    if parts[0] == ".fingerprint":
        return builds / parts[0] / parts[1]
    if parts[0] in ("deps", "examples"):  # deps/name-HASH.d belongs to .fingerprint/package-HASH
        found = list((builds / ".fingerprint").glob("*-" + path.stem.rpartition("-")[2]))
    else:  # build/package/HASH/{out,fingerprint}/name
        found = [path.parents[1] / "fingerprint"]
    if len(found) != 1 or not found[0].is_dir():
        raise Stop(f"看不懂这个版本的 Cargo 怎么存放结果（{path.relative_to(builds)}），为免用错代码，没有沿用。")
    return found[0]


def wait_for_cargo(builds):
    """Hold Cargo's own locks, so that no build changes the folder while it is copied."""
    held = []
    try:
        import fcntl
    except ImportError:
        print("开始复制。复制完之前不要在当前目录编译。", flush=True)  # Windows cannot take Cargo's locks from here.
        return held
    for path in sorted(builds.glob(".cargo*lock")):
        handle = path.open("rb")
        try:
            fcntl.flock(handle, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except OSError:
            print("当前目录正在编译，等它编完再复制…", flush=True)
            fcntl.flock(handle, fcntl.LOCK_SH)
        held.append(handle)
    return held


def reuse(seed, lane, target):
    """Copy the debug build of `seed` into `lane` and return what to tell the user."""
    source = target / "debug"
    # Left out: compiler state in incremental/, which only works in the folder it was made in, and the finished programs,
    # which belong to `seed` until Cargo puts the new ones there.
    folders = [source / name for name in KINDS if (source / name).is_dir()]
    if not folders:
        raise Stop("当前目录还没有编过。先在这里编一次，再开下一个。")
    locks = wait_for_cargo(source)
    dest = lane / source.relative_to(seed)
    unfinished = dest.with_name("debug.copying")
    try:
        need, free = size(folders), shutil.disk_usage(lane).free
        if free < need + SPARE:
            raise Stop(f"硬盘只剩 {free / 1024**3:.0f}GB，要沿用的结果有 {need / 1024**3:.0f}GB，放不下。"
                       "可以先用 git worktree remove 清掉做完的，或在当前目录 cargo clean 后重编。")
        same, total = keep_times(seed, lane)
        copy_builds(folders, unfinished)
        forgotten = move_paths(unfinished, seed, lane)
        unfinished.rename(dest)  # Cargo never sees a copy that was interrupted or that could not be checked.
    finally:
        shutil.rmtree(unfinished, ignore_errors=True)
        for handle in locks:
            handle.close()
    return (f"沿用了 {need / 1024**3:.1f}GB 编好的结果。{total} 个文件里 {total - same} 个和当前目录不同，用到它们的部分会重编。"
            f"另有 {forgotten} 个程序记着原来的目录，用到时重编。")


def install_hooks(root):
    """给工作树把推送钩子装上；小仓库没有 .githooks 就跳过，已有别的钩子目录不动。"""
    if not (root / ".githooks").is_dir() or not (root / "scripts/precheck.py").is_file():
        return
    precheck.install_hooks(root)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("path", type=Path, help="新工作树放在哪里")
    parser.add_argument("-b", "--branch", required=True, help="新分支名，例如 task/310")
    parser.add_argument("--from", dest="start", default="HEAD", help="从哪个分支或提交拉出，默认当前提交")
    args = parser.parse_args(argv)
    seed, lane = devloop.ROOT.resolve(), args.path.resolve()
    try:
        target = target_dir(seed)  # A shared build folder is refused before anything is created.
        # A branch or a checkout that is already there is work that was interrupted.
        started = not subprocess.run(["git", "show-ref", "--quiet", "--verify", f"refs/heads/{args.branch}"], cwd=seed).returncode
        if not (lane / ".git").exists():
            run(["git", "worktree", "add", *([lane, args.branch] if started else ["-b", args.branch, lane, args.start])], seed)
        elif (there := run(["git", "branch", "--show-current"], lane).strip()) != args.branch:
            raise Stop(f"{lane} 已经在用，上面是 {there or '没有分支的提交'}。换一个目录。")
    except (Stop, OSError) as reason:
        print(reason, file=sys.stderr)
        return 1
    print(f"工作树：{lane}（{args.branch}，{'接着已有的分支' if started else '新分支'}）", flush=True)
    install_hooks(seed)
    if (lane / target.relative_to(seed) / "debug").exists():
        print("它已经编过，直接用。")
        return 0
    try:
        print(reuse(seed, lane, target))
    except (Stop, OSError) as reason:
        print(f"工作树可以用，但要从头编，没有沿用的原因：{reason}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
