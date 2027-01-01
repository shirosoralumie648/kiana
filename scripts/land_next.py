#!/usr/bin/env python3
"""合进 next 前只编译，编过就合。由 .github/workflows/next.yml 调用，不在本机用。

next 用来攒改动，测试留到从 next 提 PR 到 dev 时一起跑。编译的总是“最新的 next 加上这个 PR”：
排队时别人先合了，就带上新的再编一次，所以 next 一直能编译。
"""

import os
from pathlib import Path
import subprocess
import sys
import tomllib

import ci_scope
import devloop

# Programs with their own Cargo.lock. Each one also has to compile when a package it uses changes.
OWN_LOCK = ("cloud", "ide/native")
TRIES = 5


def packages(folder, root=devloop.ROOT):
    """Every package of this repository that the program in this folder uses, directly or not."""
    found, todo = set(), [root / folder]
    while todo:
        here = todo.pop()
        manifest = tomllib.loads((here / "Cargo.toml").read_text(encoding="utf-8"))
        shared = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8")).get("workspace", {})
        tables = [manifest, *manifest.get("target", {}).values()]
        for name, spec in ((n, s) for t in tables for n, s in t.get("dependencies", {}).items()):
            spec, base = (spec, here) if isinstance(spec, dict) else ({}, here)
            if spec.get("workspace"):
                spec, base = shared.get("dependencies", {}).get(name, {}), root
            path = spec.get("path") if isinstance(spec, dict) else None
            if path:
                target = (base / path).resolve()
                name = target.relative_to(root.resolve()).as_posix()
                if name not in found:
                    found.add(name)
                    todo.append(target)
    return found


def compiles(names, root=devloop.ROOT):
    """What has to compile when these files change, as (folder, command). None means everything."""
    everything = names is None
    names = names or []

    def touches(*folders):
        return everything or any(name.startswith(tuple(f"{f}/" for f in folders)) for name in names)

    apart = [name for name in names if not name.startswith(("cloud/", "ide/", "sdks/"))]
    # A test may include a page or a script from outside crates/.
    read = any(path.startswith("crates/") for name in names if name not in apart
               for path in ci_scope.readers(name, root))
    # Each retry checks the merged tree, which can include newer workspace members.
    steps = [(".", ["python3", "-B", "scripts/check_workspace_lints.py"])]
    if everything or read or ci_scope.program_change(apart, root):
        steps.append((".", ["cargo", "check", "--locked", "--workspace", "--all-targets"]))
    if touches("cloud", *packages("cloud", root)):
        steps += [("cloud", ["cargo", "check", "--locked", "--tests"]),
                  # The deployed program is this one. Code behind the target is invisible to the check above.
                  ("cloud", ["cargo", "check", "--locked", "--target", "wasm32-unknown-unknown", "--lib"])]
    if touches("cloud"):
        steps += [("cloud", ["npm", "ci", "--ignore-scripts", "--no-fund", "--no-audit"]),
                  ("cloud", ["npm", "run", "console:check"])]
    if touches("ide/native", *packages("ide/native", root)):
        steps.append(("ide/native", ["cargo", "check", "--locked", "--all-targets"]))
    if touches("ide"):
        steps += [("ide", ["npm", "ci", "--ignore-scripts", "--no-fund", "--no-audit"]), ("ide", ["npm", "run", "build"])]
    return steps


def run(folder, command, root=devloop.ROOT):
    print(f"::group::{' '.join(command)}（{folder}）", flush=True)
    code = subprocess.run(command, cwd=root / folder, check=False).returncode
    print("::endgroup::", flush=True)
    return code == 0


def compile_all(names, root=devloop.ROOT, runner=run):
    """Run every step, so one push shows all the errors. Returns the commands that failed."""
    return [" ".join(command) for folder, command in compiles(names, root) if not runner(folder, command, root)]


def land(head, merge, root=devloop.ROOT, runner=run):
    """Compile head on top of the newest next until next stops moving, then merge. Returns what went wrong."""
    built = None
    for _ in range(TRIES):
        devloop.git("fetch", "-q", "origin", devloop.NEXT, root=root)
        base = devloop.git("rev-parse", "FETCH_HEAD", root=root).strip()
        if base == built:
            return merge()
        devloop.git("checkout", "-q", "--detach", base, root=root)
        merged = subprocess.run(["git", "merge", "-q", "--no-edit", head], cwd=root, check=False)
        if merged.returncode:
            return f"和最新的 {devloop.NEXT} 冲突了。把 origin/{devloop.NEXT} 合进你的分支，解决冲突后再推。"
        names = devloop.git("diff", "--name-only", "--no-renames", "-z", built or base, "HEAD", root=root).split("\0")[:-1]
        failed = compile_all(names, root, runner)
        if failed:
            return "编译没过：" + "；".join(failed) + "。错误在上面，修好再推。"
        built = base
    return f"{devloop.NEXT} 一直在变，编了 {TRIES} 次都没追上。重跑这个任务。"


def main():
    if os.environ["GITHUB_EVENT_NAME"] == "push":
        failed = compile_all(None)
        problem = "编译没过：" + "；".join(failed) if failed else ""
    else:
        number, head = os.environ["PR_NUMBER"], os.environ["PR_HEAD"]

        def merge():
            if os.environ["CAN_MERGE"] != "true":
                print("编过了。草稿和别人仓库来的 PR 不自动合。")
                return ""
            done = subprocess.run(["gh", "api", "-X", "PUT", f"repos/{os.environ['GITHUB_REPOSITORY']}/pulls/{number}/merge",
                                   "-f", "merge_method=merge", "-f", f"sha={head}"],
                                  capture_output=True, encoding="utf-8", check=False)
            if not done.returncode:
                print(f"编过了，已经合进 {devloop.NEXT}。")
                return ""
            # GitHub does not let a workflow merge a change to the workflows themselves.
            return f"编过了，但没能自动合：{(done.stdout or done.stderr).strip()[:300]}。改了 .github/workflows 的 PR 要手动点合并。"

        problem = land(head, merge)
    if problem:
        print(f"::error::{problem}")
    with Path(os.environ.get("GITHUB_STEP_SUMMARY", os.devnull)).open("a", encoding="utf-8") as page:
        page.write((problem or "通过。") + "\n")
    return int(bool(problem))


if __name__ == "__main__":
    sys.exit(main())
