#!/usr/bin/env python3
"""推送前自查：按改动的文件挑出要跑的检查，并记下结果。

用法：
  python3 scripts/precheck.py                 快档和编译档，推送前跑这条
  python3 scripts/precheck.py --fast          只跑不用编译的，任务分支推送时只跑这档
  python3 scripts/precheck.py --plan          只列出会跑什么
  python3 scripts/precheck.py --install-hooks 装好推送和提交钩子，每个克隆装一次

结果记在 .git 里。先暂存再跑快档，推送时命令和文件树都没变就不用重跑。
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

import commit_record
import devloop
import gate_status

FAST, COMPILE = "快", "编译"
PASS, FAIL, SKIPPED = "通过", "没通过", "没跑"
ZERO = re.compile(r"0+$")
KEEP_RECEIPTS = 60
RUST_TEST = re.compile(r"crates/([\w-]+)/tests/(\w+)\.rs")
HOOKS = ".githooks"


def plan(files, checks):
    """Pair each needed check with the changed files that make it necessary."""
    picked = []
    for item in checks:
        hit = [f for f in files if devloop.matches(f, item["paths"])]
        if hit:
            picked.append((item, hit))
    return picked


def program_of(crate, test, root, tip=None):
    """The compiled program that holds tests/<test>.rs, and the test name prefix in it."""
    if tip:
        found = devloop.git("grep", "-l", f"^mod {test};", tip, "--", f"crates/{crate}/tests/suite*.rs",
                            root=root, check=False).splitlines()
        return (Path(found[0]).stem, test + "::") if found else (test, None)
    for entry in sorted((root / "crates" / crate / "tests").glob("suite*.rs")):
        if re.search(rf"^mod {test};", entry.read_text(encoding="utf-8"), re.M):
            return entry.stem, test + "::"
    return test, None


def reading_tests(files, root, tip=None):
    """Rust tests that name a changed document, workflow or script. Without this only CI would run them."""
    found = {}
    revision = [tip] if tip else []
    for name in files:
        if name.endswith(".rs") or "/" not in name:
            continue
        for line in devloop.git("grep", "-I", "-F", "-e", name, *revision, "--", "crates/*/tests/*.rs", root=root,
                                check=False).splitlines():
            path, _, text = line.removeprefix(f"{tip}:").partition(":")
            test = RUST_TEST.fullmatch(path)
            if test and not text.lstrip().startswith("//"):
                tests, hit = found.setdefault(test[1], (set(), set()))
                tests.add(test[2])
                hit.add(name)
    picked = []
    for crate, (tests, hit) in sorted(found.items()):
        programs = sorted({program_of(crate, t, root, tip) for t in tests}, key=lambda p: (p[0], p[1] or ""))
        # A filter applies to every program in the command, so programs that run whole get their own.
        for title, group in (("", [p for p in programs if not p[1]]), ("（入口里的）", [p for p in programs if p[1]])):
            if group:
                names = [w for name in sorted({p[0] for p in group}) for w in ("--test", name)]
                filters = ["--", *(p[1] for p in group)] if group[0][1] else []
                picked.append(({"name": f"{crate} 里读这些文件的测试{title}", "tier": COMPILE,
                                "run": ["cargo", "test", "--locked", "-p", crate, *names, *filters]}, sorted(hit)))
    return picked


def needed(files, root, tip=None):
    checks = (json.loads(devloop.git("show", f"{tip}:{devloop.CHECKS}", root=root))["checks"]
              if tip else devloop.read_checks(root))
    return plan(files, checks) + reading_tests(files, root, tip)


def command(item, files):
    crates = sorted({f.split("/")[1] for f in files if f.startswith("crates/") and f.count("/") > 1})
    out = []
    for word in item["run"]:
        if word == "{crates}":
            out += ["--workspace"] if "Cargo.toml" in files else [part for crate in crates for part in ("-p", crate)]
        else:
            out.append(sys.executable if word == "python3" else word)
    return out


def shown(item, files):
    return " ".join("python3" if w == sys.executable else w for w in command(item, files))


def run_one(item, files, root):
    started = time.monotonic()
    words = command(item, files)
    if "{crates}" in item["run"] and "-p" not in words and "--workspace" not in words:
        return dict(name=item["name"], status=PASS, seconds=0, output="")
    if not shutil.which(words[0]):
        return dict(name=item["name"], status=SKIPPED, seconds=0, output=f"这台机器没有 {words[0]}")
    done = subprocess.run(words, cwd=root / item.get("cwd", "."), stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          encoding="utf-8", errors="replace", check=False)
    missing_tool = re.search(r"is not installed for the toolchain|no such command", done.stdout)
    status = PASS if not done.returncode else SKIPPED if missing_tool else FAIL
    return dict(name=item["name"], status=status, seconds=round(time.monotonic() - started, 1), output=done.stdout)


def receipts_dir(root):
    common = devloop.git("rev-parse", "--git-common-dir", root=root).strip()
    return (root / common).resolve() / "kiana-precheck"


def worktree_blobs(files, root):
    """Content hashes as they are on disk. A deleted file is recorded as null."""
    present = [f for f in files if (root / f).is_file()]
    hashes = []
    for at in range(0, len(present), 200):
        hashes += devloop.git("hash-object", "--", *present[at:at + 200], root=root).split()
    return dict.fromkeys(files) | dict(zip(present, hashes))


def commit_blobs(files, commit, root):
    found = {}
    for at in range(0, len(files), 200):
        for line in devloop.git("ls-tree", "-r", commit, "--", *files[at:at + 200], root=root).splitlines():
            meta, _, name = line.partition("\t")
            found[name] = meta.split()[2]
    return {f: found.get(f) for f in files}


def save_receipt(results, root):
    folder = receipts_dir(root)
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / f"{time.time_ns()}-{os.getpid()}.json"
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(results, ensure_ascii=False), encoding="utf-8")
    temporary.replace(path)
    for old in sorted(folder.glob("*.json"))[:-KEEP_RECEIPTS]:
        old.unlink(missing_ok=True)


def load_receipts(root):
    for path in sorted(receipts_dir(root).glob("*.json"), reverse=True):
        try:
            yield from json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue


def already_done(item, blobs, receipts):
    """The same command must have finished on exactly these file contents."""
    for old in receipts:
        if (old["name"] == item["name"] and old["run"] == item["run"] and old["status"] == PASS
                and all(old["blobs"].get(f, "missing") == blob for f, blob in blobs.items())):
            return old
    return None


def local_changes(root):
    # Collapse build and dependency directories. Include ignored files beside tracked sources.
    paths = devloop.git("ls-files", "-z", "--others", "--directory", root=root)
    return (any(path and not path.endswith("/") for path in paths.split("\0"))
            or bool(devloop.git("ls-files", "--modified", root=root)))


def checked_tree(root):
    """Only bind receipts to a tree when the checked files match the index."""
    if local_changes(root):
        return None
    if not devloop.git("diff", "--cached", "--name-only", root=root):
        return devloop.git("rev-parse", "HEAD^{tree}", root=root).strip()
    return devloop.git("write-tree", root=root).strip()


def fast_priority(item):
    # Keep environment diagnostics prompt, then start the longest suite before the queue fills.
    if item["name"] == "设置清单":
        return 0
    if item["name"] == "检查脚本自己的测试":
        return 1
    return 2


def execute(picked, root, say=print):
    """Independent fast checks share the CPU. Cargo commands run one after another."""
    tree = checked_tree(root)
    blobs = worktree_blobs(sorted({f for _, files in picked for f in files}), root)
    results = []

    def note(item, files, result):
        mark = {PASS: "✓", FAIL: "✗", SKIPPED: "–"}[result["status"]]
        say(f"  {mark} {item['name']}（{result['seconds']:.0f} 秒）" if result["status"] != SKIPPED
            else f"  {mark} {item['name']}：没跑，{result['output'].strip().splitlines()[-1]}")
        if result["status"] == FAIL:
            tail = result["output"].strip().splitlines()[-25:]
            say("\n".join("      " + line for line in tail))
            say(f"      重跑：{shown(item, files)}" + (f"\n      修复：{item['fix']}" if item.get("fix") else ""))
        results.append(dict(name=item["name"], run=item["run"], tier=item["tier"], status=result["status"],
                            seconds=result["seconds"], blobs={f: blobs[f] for f in files}))

    fast = [p for p in picked if p[0]["tier"] == FAST]
    with ThreadPoolExecutor(max_workers=min(4, os.cpu_count() or 2)) as pool:
        # Submit by priority but report and save receipts in plan order, including repeated commands.
        order = sorted(range(len(fast)), key=lambda i: fast_priority(fast[i][0]))
        jobs = {i: pool.submit(run_one, *fast[i], root) for i in order}
        for i, (item, files) in enumerate(fast):
            note(item, files, jobs[i].result())
    if not any(r["status"] == FAIL for r in results):
        for item, files in picked:
            if item["tier"] == COMPILE:
                note(item, files, run_one(item, files, root))
    if tree and tree == checked_tree(root):
        for result in results:
            result["tree"] = tree
    save_receipt(results, root)
    return results


def object_id(value):
    return bool(value and re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?", value))


def base_commit(root, base):
    """Identify ordinary references without interpreting paths, options or ranges."""
    if ".." in base or not re.fullmatch(r"[\w][\w./-]*(?:[~^][0-9]*)*", base):
        return None
    commit = devloop.git("rev-parse", "--verify", "--end-of-options", f"{base}^{{commit}}",
                         root=root, check=False).strip()
    return commit if object_id(commit) else None


def fast_scope(root, files, base):
    if files:
        return files, "unused"
    if not base:
        base = devloop.fork_point(root)
        return devloop.changed_files_since(root, base), base or "none"
    # Preserve the same git diff (including ambiguous-name errors) as --plan.
    before = base_commit(root, base)
    changes = devloop.changed_files(root, base)
    return changes, before if before and before == base_commit(root, base) else "unknown"


def fast_summary(results, seconds, base):
    """Only include fixed labels, full Git identifiers and counts from this run."""
    trees = {r.get("tree") for r in results}
    tree = trees.pop() if len(trees) == 1 else None
    scope = "files" if base == "unused" else "changes"
    if not object_id(base) and base not in ("unused", "none"):
        base = "unknown"
    counts = [sum(r["status"] == status for r in results) for status in (PASS, FAIL, SKIPPED)]
    return (f"快检回执 python3 scripts/precheck.py --fast scope={scope} base={base} "
            f"tree={tree if object_id(tree) else 'unbound'} pass={counts[0]} fail={counts[1]} "
            f"skipped={counts[2]} seconds={seconds:.0f}")


def record_lines(results, seconds):
    """Lines the author can paste into the commit message, then complete."""
    count = {status: [r["name"] for r in results if r["status"] == status] for status in (PASS, SKIPPED)}
    ran = f"跑过：precheck {len(count[PASS])} 项通过（{seconds:.0f} 秒）：" + "、".join(count[PASS])
    left = "没试：" + ("、".join(count[SKIPPED]) + "（工具缺失）；" if count[SKIPPED] else "") + "其他系统和真实模型，由 CI 或人工补"
    return ran + "\n" + left


def toolchain_gap(root):
    """CI pins its Rust version. A different local one can pass here and still fail there."""
    pinned = re.search(r'RUSTUP_TOOLCHAIN: "([\d.]+)"', (root / ".github/workflows/gate-check.yml").read_text(encoding="utf-8"))
    if not pinned or not shutil.which("rustc"):
        return None
    local = subprocess.run(["rustc", "--version"], cwd=root, capture_output=True, encoding="utf-8", check=False).stdout.split()
    return f"本机 Rust 是 {local[1]}，CI 用 {pinned[1]}，Clippy 和格式结果可能不同。" if len(local) > 1 and local[1] != pinned[1] else None


def install_hooks(root):
    now = devloop.git("config", "--get", "core.hooksPath", root=root, check=False).strip()
    if now and now != HOOKS:
        print(f"这个克隆已经用了别的钩子目录：{now}。没有改动它。要改用 Kiana 的钩子，先自己处理好原来的。")
        return 1
    devloop.git("config", "core.hooksPath", HOOKS, root=root)
    print("钩子装好了：提交时检查说明，推送前检查改动。这个克隆的所有工作树都生效。")
    return 0


def _is_shared(branch):
    return branch in devloop.SHARED_BRANCHES or branch.startswith("release/")


def _remote_shared(remote, ref):
    prefix = f"refs/remotes/{remote}/"
    return ref.startswith(prefix) and _is_shared(ref.removeprefix(prefix))


def _shared_base(remote, branch, root):
    """新建共享分支（old 全零）或更新 master 时的排除基准：只认远端已存在的共享分支。

    远端共享分支（dev、master、release/*）上的提交已经在共享分支上检查过，
    即使等于或包含 tip 也保留为基准，新建 release 分支指向远端 dev 时不会把历史当成新推。
    不选被推送的目标分支自身；本地分支和远端任务分支没有经过共享分支检查，
    一律不拿来排除，找不到可用的远端共享分支就不排除，让 tip 的全部提交进入校验。
    """
    prefix = f"refs/remotes/{remote}/"
    target_ref = f"{prefix}{branch}"
    remote_refs = devloop.git("for-each-ref", "--format=%(refname)", prefix, root=root, check=False).splitlines()
    candidates = [f"{prefix}{name}" for name in (devloop.DEV, devloop.STABLE) if name != branch]
    candidates += [ref for ref in remote_refs
                   if ref != target_ref and _remote_shared(remote, ref) and ref not in candidates]
    for ref in candidates:
        sha = devloop.git("rev-parse", "--verify", "-q", f"{ref}^{{commit}}", root=root, check=False).strip()
        if sha:
            return ref
    return None


def pushed_commits(lines, remote, root):
    """Read git's pre-push stdin and return (remote branch, tip, new commits)."""
    for line in lines:
        _, tip, target, old = line.split()
        if ZERO.match(tip) or not target.startswith("refs/heads/"):
            continue
        branch = target.removeprefix("refs/heads/")
        known = [] if ZERO.match(old) else [f"^{old}"]
        if _is_shared(branch):
            # 共享分支按“推入该分支新增的提交”算：提交即使已推到任务分支，直推 dev/release 也要查。
            exclude = known
            if not known or branch == devloop.STABLE:
                # master 只接 dev 上全绿的提交，由 stable_problems() 核对。dev 上已有的提交进 dev 时查过，不重查。
                base = _shared_base(remote, branch, root)
                exclude = [*known, f"^{base}"] if base else known
            out = devloop.git("rev-list", "--reverse", "--no-merges", tip, *exclude, root=root).split()
        else:
            # 任务分支从远端其它分支合进来的提交在那边推时查过，这里不重复算。
            args = ("rev-list", "--reverse", "--no-merges", tip)
            exclude = ("--not", f"--remotes={remote}")
            try:
                out = devloop.git(*args, *known, *exclude, root=root).split()
            except RuntimeError:
                if not known or devloop.git("rev-parse", "--verify", "--quiet", f"{old}^{{commit}}", root=root, check=False):
                    raise
                # The remote moved since the last fetch. Still check every locally unpublished commit.
                out = devloop.git(*args, *exclude, root=root).split()
                if not out:
                    raise
        yield branch, tip, out


@contextmanager
def check_root(root, tip):
    """Use an independent index, refs and checkout only when the working copy differs."""
    if (devloop.git("rev-parse", "HEAD", root=root).strip() == tip
            and not local_changes(root) and not devloop.git("diff", "--cached", "--name-only", root=root)):
        yield root
        return
    print(f"工作区与待推送的提交不同，在临时目录检查 {tip[:8]}。")
    with tempfile.TemporaryDirectory(prefix="kiana-precheck-") as folder:
        isolated = Path(folder)
        objects = devloop.git("rev-parse", "--path-format=absolute", "--git-path", "objects", root=root).rstrip("\n")
        devloop.git("init", "-q", "--template=", root=isolated)
        (isolated / ".git/objects/info/alternates").write_text(objects + "\n", encoding="utf-8")
        for branch in (devloop.NEXT, devloop.DEV):
            ref = f"refs/remotes/origin/{branch}"
            sha = devloop.git("rev-parse", "--verify", "--quiet", ref, root=root, check=False).strip()
            if sha:
                devloop.git("update-ref", ref, sha, root=isolated)
        devloop.git("update-ref", "--no-deref", "HEAD", tip, root=isolated)
        devloop.git("read-tree", "--reset", "-u", "HEAD", root=isolated)
        yield isolated


def hook(remote, root, lines):
    problems = []
    for branch, tip, commits in pushed_commits(lines, remote, root):
        if branch == devloop.STABLE:
            problems += gate_status.stable_problems(tip, root)
        if not commits:
            continue
        if branch == devloop.DEV:
            problems += gate_status.push_problems(branch, commits, root)
        for commit in commits:
            wrong = commit_record.check_commit(commit, root)
            problems += [f"{commit[:8]} {text}" for text in wrong]
        names = sorted({name for commit in commits for name in devloop.git(
            "diff-tree", "--no-commit-id", "--name-only", "-r", "--root", commit, root=root).splitlines()})
        # 用户不想在自己的电脑上编译（2026-12-26）。任务分支合进 next 或 dev 前，GitHub 上一定会编。
        defer_compile = not _is_shared(branch)
        todo, compile_todo, deferred, receipts = [], [], [], list(load_receipts(root))
        tree = devloop.git("rev-parse", f"{tip}^{{tree}}", root=root).strip()
        verified = [r for r in receipts if r.get("tree") == tree]
        for item, files in needed(names, root, tip):
            if defer_compile and item["tier"] == COMPILE:
                deferred.append(item)
                continue
            fast = item["tier"] == FAST
            if not already_done(item, commit_blobs(files, tip, root), verified if fast else receipts):
                (todo if fast else compile_todo).append((item, files))
        if todo:
            print(f"推送前自查：{len(todo)} 项还没跑过，现在跑。")
            with check_root(root, tip) as source:
                results = execute(todo, source)
            if any(r["status"] == FAIL for r in results):
                problems.append("快档没通过，见上面。")
            missing = [r["name"] for r in results if r["status"] == SKIPPED]
            if missing:
                problems.append("必跑的快档没跑：" + "、".join(missing) + "。请安装上面提示的工具后重试。")
            if any(r.get("tree") != tree for r in results):
                problems.append("自查期间文件发生变化，无法确认待推送的版本通过，请重新推送。")
        if compile_todo:
            problems.append("有要编译的检查，还没自查：" + "、".join(i["name"] for i, _ in compile_todo)
                            + "。先跑 python3 scripts/precheck.py，通过后再推送。")
        if deferred:
            print("任务分支不在本机编译，交给 PR 的 CI：" + "、".join(i["name"] for i in deferred) + "。")
    if problems:
        print("\n没有推送：\n" + "\n".join(f"- {text}" for text in problems), file=sys.stderr)
    return bool(problems)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("files", nargs="*", help="只看这些文件，默认看当前改动")
    parser.add_argument("--base", help="和哪个提交比，默认是共享分支的分叉点")
    parser.add_argument("--fast", action="store_true")
    parser.add_argument("--plan", action="store_true")
    parser.add_argument("--install-hooks", action="store_true")
    parser.add_argument("--hook", metavar="REMOTE", help=argparse.SUPPRESS)
    args = parser.parse_args()
    root = devloop.ROOT
    if args.install_hooks:
        return install_hooks(root)
    if args.hook:
        try:
            return hook(args.hook, root, sys.stdin.read().splitlines())
        except (OSError, RuntimeError, ValueError) as error:
            print(f"无法核对待推送的提交，已停止推送。请确认本地对象和检查清单完整后重试。{error}", file=sys.stderr)
            return 1

    base = None
    if args.fast and not args.plan:
        files, base = fast_scope(root, args.files, args.base)
    else:
        files = args.files or devloop.changed_files(root, args.base)
    picked = [p for p in needed(files, root) if not args.fast or p[0]["tier"] == FAST]
    if args.plan:
        for item, hit in picked:
            print(f"[{item['tier']}] {item['name']}：{shown(item, hit)}")
        return 0
    hints = [hint["text"] for hint in json.loads((root / devloop.CHECKS).read_text(encoding="utf-8"))["提醒"]
             if any(devloop.matches(f, hint["paths"]) for f in files)]
    if not picked:
        print("没有改动，或者这些文件不需要检查。" + "".join(f"\n  ! {hint}" for hint in hints))
        return 0
    print(f"改了 {len(files)} 个文件，要跑 {len(picked)} 项：")
    started = time.monotonic()
    results = execute(picked, root)
    seconds = time.monotonic() - started
    if base is not None:
        print(fast_summary(results, seconds, base))
    for hint in hints:
        print(f"  ! {hint}")
    gap = toolchain_gap(root) if any(item["run"][0] == "cargo" for item, _ in picked) else None
    if gap:
        print(f"  ! {gap}")
    if any(r["status"] == FAIL for r in results):
        print("没通过。修好再推送。")
        return 1
    print("\n可以贴进提交说明，再补上你实际试过和没试的：\n" + record_lines(results, seconds))
    return 0


if __name__ == "__main__":
    sys.exit(main())
