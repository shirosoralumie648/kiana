#!/usr/bin/env python3
"""检查开发规则自己没有坏：短、有证据、指向的检查真的存在而且会跑。

规则文档会慢慢变长、过期、指向已经删掉的脚本。这里让它一坏就红。
"""

import argparse
from datetime import date, timedelta
from fnmatch import fnmatchcase
import json
from pathlib import Path
import re
import sys

import devloop

MAX_GUIDE_LINES = 60
MAX_GUIDE_BYTES = 4096
MAX_LESSON_BYTES = 8192
MAX_DECISION_LINES = 40
GATE = ".github/workflows/gate-check.yml"
COMMIT = re.compile(r"[0-9a-f]{7,40}")
STATUS = re.compile(r"新|有效|已升级 (R\d+)|归档 \d{4}-\d{2}-\d{2}")


def files_in(root):
    names = devloop.git("ls-files", "-co", "--exclude-standard", root=root).splitlines()
    return [name for name in names if (root / name).is_file()]


def unmatched(patterns, names):
    """Patterns that no longer point at any file."""
    def exists(pattern):
        # glob_regex escapes every literal. Only stars introduce wildcards.
        if "*" not in pattern:
            return pattern in names
        matches = devloop.glob_regex(pattern).fullmatch
        return any(map(matches, names))

    return [p for p in patterns if not p.startswith("!") and not exists(p)]


def duplicates(items):
    seen = set()
    for item in items:
        if item in seen:
            yield item
        seen.add(item)


def heading_anchors(text):
    found = set()
    for line in text.splitlines():
        heading = re.match(r"^ {0,3}#{1,6}\s+(.+)", line)
        if heading:
            title = re.sub(r"\[([^\]]+)\]\([^)]*\)", r"\1", heading[1])
            found.add(re.sub(r"[^\w -]", "", title.lower()).strip().replace(" ", "-"))
    return found


def guide_link_errors(root):
    """Links and docs/ paths in AGENTS.md must point at real pages and headings."""
    text = (root / "AGENTS.md").read_text(encoding="utf-8")
    targets = re.findall(r"\]\(([^)\s]+)\)", text)
    targets += [p for p in re.findall(r"`(docs/[^`\s]+)`", text) if "…" not in p and not p.endswith("/")]
    for target in dict.fromkeys(targets):
        if "://" in target or target.startswith("#"):
            continue
        url, _, fragment = target.partition("#")
        linked = (root / url).resolve() if url else root / "AGENTS.md"
        if not linked.is_file() or not linked.is_relative_to(root.resolve()):
            yield f"AGENTS.md：链接或路径 {target} 不存在"
        elif fragment and linked.suffix == ".md" and fragment not in heading_anchors(linked.read_text(encoding="utf-8")):
            yield f"AGENTS.md：链接 {target} 指向的标题不存在"


def guide_errors(root):
    text = (root / "AGENTS.md").read_text(encoding="utf-8")
    lines, size = len(text.splitlines()), len(text.encode("utf-8"))
    if lines > MAX_GUIDE_LINES or size > MAX_GUIDE_BYTES:
        yield (f"AGENTS.md：{lines} 行、{size} 字节，上限是 {MAX_GUIDE_LINES} 行、{MAX_GUIDE_BYTES} 字节。"
               "把细节移到规则表或 Wiki，这里只留每次都要看的")
    if (root / "CLAUDE.md").read_text(encoding="utf-8").strip() != "@AGENTS.md":
        yield "CLAUDE.md：只能写一行 @AGENTS.md。规则写进 AGENTS.md，不要两份"
    yield from guide_link_errors(root)


def commit_exists(name, root):
    return bool(devloop.git("rev-parse", "--verify", "-q", f"{name}^{{commit}}", root=root, check=False))


def lesson_errors(root, names, rules, shallow):
    lessons = devloop.read_lessons(root)
    folder = root / devloop.LESSONS
    index = (folder / "README.md").read_text(encoding="utf-8")
    for page in sorted(folder.glob("*.md")):
        if page.stat().st_size > MAX_LESSON_BYTES:
            yield f"{page.name}：超过 {MAX_LESSON_BYTES} 字节。按领域拆开，或者归档不再出现的"
        if page.name != "README.md" and f"({page.name})" not in index:
            yield f"{page.name}：没有列在 lessons/README.md 里"
    for name in duplicates(lesson.id for lesson in lessons):
        yield f"教训编号重复：{name}"
    latest = date.today() + timedelta(days=1)  # Any time zone may already be on the next day.
    for lesson in lessons:
        where = f"{lesson.page}:{lesson.line} {lesson.id}"
        lacking = [f for f in devloop.LESSON_FIELDS if not lesson.fields.get(f)]
        if lacking:
            yield f"{where}：缺{'、'.join(lacking)}"
            continue
        evidence = lesson.fields["证据"]
        commits = [c for c in lesson.codes("证据") if COMMIT.fullmatch(c)]
        if not commits and not re.search(r"#\d+|https://", evidence):
            yield f"{where}：证据要有提交号、#issue 或运行链接"
        case = lesson.codes("例子")
        if len(case) < 2 or not COMMIT.fullmatch(case[0]):
            yield f"{where}：例子要以出错的提交号开头，再写怎么重放、当时报什么"
        if not shallow:
            for name in dict.fromkeys([*commits, *filter(COMMIT.fullmatch, case[:1])]):
                if not commit_exists(name, root):
                    yield f"{where}：提交 {name} 不存在"
        days = [devloop.valid_day(d) for d in lesson.days]
        if not days or any(day is None or day > latest for day in days):
            yield f"{where}：“见过”要写真实日期，格式 YYYY-MM-DD"
        for pattern in unmatched(lesson.paths, names) if lesson.paths else ["（空）"]:
            yield f"{where}：适用路径 {pattern} 没有对应的文件"
        status = STATUS.fullmatch(lesson.fields["状态"])
        if not status:
            yield f"{where}：状态只能是 新、有效、已升级 R编号、归档 日期"
        elif status[1] and status[1] not in {r.id for r in rules}:
            yield f"{where}：{status[1]} 不在规则表里"
        for code in lesson.codes("检查"):
            if "/" in code and code.endswith((".py", ".mjs", ".rs")) and code not in names:
                yield f"{where}：检查里写的 {code} 不存在"


def discovered(path, text):
    """CI and precheck.json both name script tests by pattern: unittest discover -s scripts -p 'test_x*.py'."""
    globs = re.findall(r"""["' ](test_[\w*]*\*[\w*]*\.py)["' ]""", text)
    return Path(path).parent.as_posix() == "scripts" and any(fnmatchcase(Path(path).name, glob) for glob in globs)


def guard_test_missing(root, path, test_name):
    text = (root / path).read_text(encoding="utf-8", errors="replace")
    name = test_name.rsplit(".", 1)[-1]
    if path.endswith(".py"):
        if not re.search(rf"^\s*(?:async\s+)?def\s+{re.escape(name)}\s*\(", text, re.M):
            return True
        owner = test_name.rsplit(".", 1)[0] if "." in test_name else ""
        return bool(owner) and not re.search(rf"^\s*class\s+{re.escape(owner)}\b", text, re.M)
    return not re.search(rf"\bfn\s+{re.escape(name)}\b", text)


def rule_errors(root, names, rules):
    gate = (root / GATE).read_text(encoding="utf-8")
    local = "".join((root / p).read_text(encoding="utf-8") for p in
                    [devloop.CHECKS, "scripts/precheck.py", ".githooks/pre-push", ".githooks/commit-msg"])
    for name in duplicates(r.id for r in rules):
        yield f"规则编号重复：{name}"
    for rule in rules:
        where = f"rules.md:{rule.line} {rule.id}"
        for pattern in unmatched(rule.paths, names) if rule.paths else ["（空）"]:
            yield f"{where}：适用路径 {pattern} 没有对应的文件"
        if rule.guards == (devloop.BY_HAND,):
            continue
        if not rule.guards:
            yield f"{where}：没有写由什么守住。没有就写“{devloop.BY_HAND}”"
        in_ci = in_local = False
        for guard in rule.guards:
            target, sep, test_name = guard.partition("::")
            path = target.split(" ")[0]
            if path not in names:
                yield f"{where}：检查 {path} 不存在"
                continue
            if sep and (not test_name or guard_test_missing(root, path, test_name)):
                yield f"{where}：守门测试 {guard} 里的测试 {test_name} 不存在或已改名，这条规则没人守了"
            stem = Path(path).stem
            in_ci |= path in gate or discovered(path, gate) or re.fullmatch(r"crates/[^/]+/tests/[^/]+\.rs", path) is not None
            in_local |= path in local or discovered(path, local) or re.search(rf"^import {re.escape(stem)}$", local, re.M) is not None or stem == "precheck"
        if "CI" in rule.when and not in_ci:
            yield f"{where}：写着在 CI 跑，但 {GATE} 里没有"
        if "推送前" in rule.when and not in_local:
            yield f"{where}：写着推送前跑，但 {devloop.CHECKS} 和钩子里没有"


def decision_errors(root, names):
    path = root / devloop.DECISIONS
    lines = len(path.read_text(encoding="utf-8").splitlines())
    if lines > MAX_DECISION_LINES:
        yield f"standing.md：{lines} 行，上限 {MAX_DECISION_LINES} 行。只留还在影响改动的决定"
    decisions = devloop.read_decisions(root)
    for name in duplicates(d.id for d in decisions):
        yield f"决定编号重复：{name}"
    for item in decisions:
        where = f"standing.md:{item.line} {item.id}"
        if not devloop.valid_day(item.day):
            yield f"{where}：日期要写成 YYYY-MM-DD"
        if not re.search(r"#\d+|\]\(", item.source):
            yield f"{where}：缺出处"
        for pattern in unmatched(item.paths, names) if item.paths else ["（空）"]:
            yield f"{where}：影响的文件 {pattern} 没有对应的文件"


def check_table_errors(root, names):
    table = json.loads((root / devloop.CHECKS).read_text(encoding="utf-8"))
    gate = (root / GATE).read_text(encoding="utf-8")
    for name in duplicates(item["name"] for item in table["checks"]):
        yield f"precheck.json：检查重名 {name}"
    for item in [*table["checks"], *table["提醒"]]:
        where = f"precheck.json {item.get('name', '提醒')}"
        for pattern in unmatched(item["paths"], names):
            yield f"{where}：路径 {pattern} 没有对应的文件"
        run = item.get("run")
        if not run:
            continue
        if item.get("tier") not in ("快", "编译"):
            yield f"{where}：tier 只能是 快 或 编译"
        for word in run:
            if word.startswith("scripts/") and word.endswith(".py"):
                if word not in names:
                    yield f"{where}：{word} 不存在"
                elif word not in gate:
                    yield f"{where}：{word} 只在本机跑，CI 没有兜底。加进 {GATE}"
        if "--test" in run:
            crate = run[run.index("-p") + 1]
            for at, word in enumerate(run):
                # 过滤名 `文件::测试` 写错了会跑 0 条，照样返回成功。
                name = run[at + 1] if word == "--test" else word.split("::")[0] if "::" in word else None
                target = name and f"crates/{crate}/tests/{name}"
                if target and f"{target}.rs" not in names and f"{target}/main.rs" not in names:
                    yield f"{where}：没有测试 {target}.rs"


def hook_errors(root):
    for line in devloop.git("ls-files", "-s", ".githooks", root=root).splitlines():
        if not line.startswith("100755"):
            yield f"{line.split(chr(9))[1]}：没有可执行权限，Git 不会运行它。用 git update-index --chmod=+x 修"


def check(root=devloop.ROOT):
    names = set(files_in(root))
    shallow = devloop.git("rev-parse", "--is-shallow-repository", root=root).strip() == "true"
    try:
        rules = devloop.read_rules(root)
        errors = [*guide_errors(root), *lesson_errors(root, names, rules, shallow), *rule_errors(root, names, rules),
                  *decision_errors(root, names), *check_table_errors(root, names), *hook_errors(root)]
    except (OSError, ValueError, KeyError) as error:
        return [f"读不了规则文件：{error}"], shallow
    return errors, shallow


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=devloop.ROOT)
    parser.add_argument("--only", choices=("rules", "workspace-lints"), help="只运行指定一组检查，默认两组都运行")
    args = parser.parse_args()
    root = args.root.resolve()
    errors, shallow = ([], False) if args.only == "workspace-lints" else check(root)
    if args.only != "rules":
        import check_workspace_lints

        errors.extend(check_workspace_lints.check(root))
    if shallow:
        print("这是只有最近提交的克隆，没有核对教训里的提交号。")
    print("\n".join(errors) if errors else "开发规则没有问题。")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
