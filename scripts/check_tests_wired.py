#!/usr/bin/env python3
"""核对每个测试文件都真的有人跑。

Rust：`crates/*/tests/*.rs` 都要挂进入口文件（`suite*.rs`），一个入口编成一个程序。
脚本：每个测试文件都要归一条 CI 命令管，而且那条命令还在工作流里。

用法：
  python3 scripts/check_tests_wired.py        只检查
  python3 scripts/check_tests_wired.py --fix  把漏挂的 Rust 测试补进入口文件
"""

import argparse
from collections import Counter
import re
import sys
import tomllib

import devloop

# 单独编成一个程序的测试，和不能合并的原因。
ALONE = {
    "kiana-ai/catalog": "目录更新流程单独跑它",
    "kiana-ai/build_script": "目录更新流程单独跑它",
    "kiana-ai/streaming_tool_arguments_memory": "换掉了整个程序的内存分配器来计数",
    "kiana-coding-agent/product_e2e": "起真程序走完整流程，方便单独跑",
    "kiana-coding-agent/install_scripts": "三个系统的 CI 单独跑",
    "kiana-coding-agent/sdk_real_binary_e2e": "只在带 Python 和 Node 的任务里跑",
    "kiana-sandbox/seatbelt_live": "macOS 的 CI 单独跑",
    "kiana-config/config_watch": "数整个进程里还没被认领的内部写入",
    "kiana-core/http_dispatcher": "改整个进程的代理设置",
    "kiana-core/output_guard": "接管整个进程的标准输出",
    "kiana-extensions/extension_noop_ui": "反复换整个进程的主题，再数旧主题有没有释放",
    "kiana-resources/footer_data_provider": "改整个进程的 PATH，会让别的测试找不到 git",
    "kiana-session/background_concurrency": "后台并发上限一个进程只能定一次",
    "kiana-session/background_limits": "后台并发上限一个进程只能定一次",
    "kiana-session-core/export_html_package_override": "改整个进程的安装目录",
    "kiana-tui/uninitialized_theme": "要在整个进程还没设过主题时跑",
}
# 测试文件、跑它的工作流、工作流里的那条命令。{dir} 是文件所在的目录。ci_parts.py 把一组文件分给几台机器，不漏不重。
RUNS = (
    ("scripts/test_*.py", "gate-check.yml", "ci_parts.py pick 'scripts/test_*.py'"),
    ("scripts/test_*.mjs", "gate-check.yml", "ci_parts.py pick 'scripts/test_*.mjs'"),
    ("scripts/catalog_refresh/test_*.py", "cloud.yml", "scripts/catalog_refresh/test_catalog.py"),
    ("evals/tools/test_*.py", "gate-check.yml", "unittest discover -s evals/tools -p 'test_*.py'"),
    ("evals/suites/**/test_*.py", "gate-check.yml", "{dir}"),
    ("crates/kiana-evals/docker/*.test.mjs", "gate-check.yml", "crates/kiana-evals/docker/*.test.mjs"),
    ("cloud/test/*_test.py", "gate-check.yml", "unittest discover -s cloud/test -p '*_test.py'"),
    ("cloud/test/*.test.mjs", "cloud.yml", "ci_parts.py pick 'cloud/test/*.test.mjs'"),
    ("ide/tests/*.test.mjs", "ide.yml", "npm test"),
    ("desktop/test/*.test.js", "gate-check.yml", "npm --prefix desktop test"),
    ("sdks/python/tests/test_*.py", "gate-check.yml", "unittest discover -s tests"),
    ("sdks/typescript/tests/*.test.ts", "gate-check.yml", "npm run build && npm test"),
)
# CI 跑不了的测试，和原因。
BY_HAND = {
    "scripts/test_agent_catalog.mjs": "要先用只存在本机的论文题录生成两个网页，见 docs/wiki/reference/agent-survey.md",
    "scripts/test_personal_desk_cloud.mjs": "重放已经删掉的旧云端，要另外提供那份代码；现在的云端由 cloud/test/pm_*.test.mjs 测",
}
NOT_OURS = ("third_party/", "crates/kiana-extensions/tests/fixtures/",
            "evals/suites/engineering/heldout/tinydb/reference/")  # 当数据用的别人的代码
TEST_FILE = re.compile(r"(?:^|/)(?:test_[^/]*\.(?:py|mjs|js|ts)|[^/]*_test\.(?:py|mjs|js|ts)|[^/]*\.test\.(?:c|m)?[jt]sx?)$")
MOUNT = re.compile(r"^mod (\w+);", re.M)
MOD_PATH = re.compile(r'#\[path = "(\w+)\.rs"\]')
PROGRAM = re.compile(r"suite\w*")
HAS_TESTS = re.compile(r"#\[(?:\w+::)*test\b")


def suite_for(name, suites):
    """The entry file whose tests share the longest name prefix, then the shortest one."""
    def shared(other):
        return next((i for i, pair in enumerate(zip(name, other)) if pair[0] != pair[1]), min(len(name), len(other)))
    return min(suites, key=lambda s: (-max(map(shared, suites[s]), default=0), len(suites[s]), s))


def mount(path, name):
    """Add `mod name;` to the sorted list at the end of the entry file."""
    head, _, block = path.read_text(encoding="utf-8").rstrip("\n").rpartition("\n\n")
    lines = sorted({*block.splitlines(), f"mod {name};"})
    path.write_text((head + "\n\n" if head else "") + "\n".join(lines) + "\n", encoding="utf-8")


def check_rust(root, fix=False):
    errors = []
    for manifest in sorted((root / "crates").glob("*/Cargo.toml")):
        crate, tests = manifest.parent.name, manifest.parent / "tests"
        files = {p.stem: p for p in sorted(tests.glob("*.rs"))}
        if not files:
            continue
        config = tomllib.loads(manifest.read_text(encoding="utf-8"))
        programs = {t["name"] for t in config.get("test", ())}
        if config["package"].get("autotests", True):
            errors.append(f"crates/{crate}/Cargo.toml 要写 autotests = false，不然每个测试文件会各编成一个程序")
            continue
        for name in sorted(programs):
            if not PROGRAM.fullmatch(name) and f"{crate}/{name}" not in ALONE:
                errors.append(f"crates/{crate} 的测试 {name} 单独编成了一个程序。把它挂进 suite 入口；"
                              "必须单独编的，在 scripts/check_tests_wired.py 的 ALONE 里写明原因")
        for name in sorted(n for n in files if PROGRAM.fullmatch(n) and n not in programs):
            errors.append(f"crates/{crate}/tests/{name}.rs 没有写进 Cargo.toml 的 [[test]]，里面的测试都不会跑")
        suites = {n: MOUNT.findall(files[n].read_text(encoding="utf-8")) for n in programs
                  if PROGRAM.fullmatch(n) and n in files}
        mounted = Counter(m for names in suites.values() for m in names)
        shared = {m for p in files.values() for m in MOD_PATH.findall(p.read_text(encoding="utf-8"))}
        for name in sorted(set(files) - programs - shared):
            if PROGRAM.fullmatch(name):
                continue
            if mounted[name] > 1 and HAS_TESTS.search(files[name].read_text(encoding="utf-8")):
                errors.append(f"crates/{crate}/tests/{name}.rs 挂进了多个入口，会重复跑")
            elif not mounted[name] and fix and suites:
                target = suite_for(name, suites)
                mount(files[target], name)
                suites[target].append(name)
                print(f"已把 {name} 挂进 crates/{crate}/tests/{target}.rs")
            elif not mounted[name]:
                errors.append(f"crates/{crate}/tests/{name}.rs 没挂进入口，不会跑。"
                              "运行 python3 scripts/check_tests_wired.py --fix 补上")
    return errors


def check_scripts(root):
    errors, flows = [], {}
    tracked = devloop.git("ls-files", "--cached", "--others", "--exclude-standard", root=root).splitlines()
    for path in sorted(p for p in tracked if TEST_FILE.search(p) and not p.startswith(NOT_OURS) and (root / p).exists()):
        if path in BY_HAND:
            continue
        run = next((r for r in RUNS if devloop.matches(path, [r[0]])), None)
        if not run:
            errors.append(f"{path} 没有 CI 任务跑它。加进工作流，再在 scripts/check_tests_wired.py 的 RUNS 里登记")
            continue
        _, flow, command = run
        text = flows.setdefault(flow, (root / ".github/workflows" / flow).read_text(encoding="utf-8"))
        command = command.replace("{dir}", path.rpartition("/")[0])
        if not re.search(re.escape(command) + r"(?![\w/-])", text):
            errors.append(f"{path} 没人跑：{flow} 里找不到 {command}")
    errors += [f"scripts/check_tests_wired.py 的 BY_HAND 里写着 {p}，但文件已经没有了" for p in BY_HAND if not (root / p).exists()]
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--fix", action="store_true")
    args = parser.parse_args()
    errors = check_rust(devloop.ROOT, args.fix) + check_scripts(devloop.ROOT)
    for error in errors:
        print(f"- {error}")
    if not errors:
        print("每个测试文件都有人跑。")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
