#!/usr/bin/env python3
"""deny.toml 重复版本例外的静态回归测试。

只读 deny.toml 和 Cargo.lock，不跑 cargo。真实解析与重复拦截由 PR 的
supply-chain-audit 和协调者的反证验证。
"""

from collections import defaultdict
from pathlib import Path
import re
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
DENY = ROOT / "deny.toml"
LOCK = ROOT / "Cargo.lock"

# #542 之前就有的两条安全公告例外，本改动不应顺手动它们。
ADVISORY_IDS = {"RUSTSEC-2026-0543", "RUSTSEC-2026-0555"}
# 验收 2：例外清单必须比当前的 48 个重复名字更短。
MAX_EXCEPTIONS = 48
NAME = re.compile(r"[A-Za-z0-9_.\-]+")
EXACT_VERSION = re.compile(r"\d+(?:\.\d+)+(?:[-+][0-9A-Za-z.+\-]+)?")


def version_key(version):
    """分段数字元组比较；忽略 + 之后的 build 元数据。当前 lockfile 没有预发布版本。"""
    base = version.split("+", 1)[0]
    if "-" in base:
        raise AssertionError(f"出现预发布版本，需要更新版本比较：{version}")
    return tuple(int(part) for part in base.split("."))


def parse_crate_spec(spec):
    """把 skip / skip-tree 的 crate 字段拆成 (name, version)，只接受精确版本。"""
    if "@" in spec:
        name, _, rest = spec.partition("@")
    elif ":" in spec:
        name, _, rest = spec.partition(":")
    else:
        raise AssertionError(f"crate 必须是 name@version 精确版本，不能只写名字：{spec!r}")
    version = rest[1:] if rest.startswith("=") else rest
    if not NAME.fullmatch(name) or not EXACT_VERSION.fullmatch(version):
        raise AssertionError(f"crate 必须是 name@version 精确版本，不接受范围写法：{spec!r}")
    return name, version


def load_lock():
    packages = tomllib.loads(LOCK.read_text(encoding="utf-8"))["package"]
    versions = defaultdict(list)
    for package in packages:
        versions[package["name"]].append(package["version"])
    graph = defaultdict(list)
    for package in packages:
        node = (package["name"], package["version"])
        for dependency in package.get("dependencies", ()):
            parts = dependency.split()
            if len(parts) > 1 and parts[1][:1].isdigit():
                graph[node].append((parts[0], parts[1]))
            elif len(versions[parts[0]]) == 1:
                graph[node].append((parts[0], versions[parts[0]][0]))
            else:
                raise AssertionError(f"{node} 的依赖 {dependency!r} 没写版本，但 {parts[0]} 有多个版本")
    return dict(versions), graph, {(package["name"], package["version"]) for package in packages}


def expand_skip_tree(root, graph, depth=None):
    """从 root 按依赖图展开整棵子树；depth 省略即无限深度，否则按层数限制。"""
    seen = {root}
    frontier = [root]
    level = 0
    while frontier and (depth is None or level < depth):
        nxt = []
        for node in frontier:
            for child in graph.get(node, ()):
                if child not in seen:
                    seen.add(child)
                    nxt.append(child)
        frontier = nxt
        level += 1
    return seen


def covered_versions(skips, skip_trees, graph):
    covered = set()
    for entry in skips:
        covered.add(parse_crate_spec(entry["crate"]))
    for entry in skip_trees:
        root = parse_crate_spec(entry["crate"])
        depth = entry.get("depth")
        if depth is not None and (not isinstance(depth, int) or isinstance(depth, bool) or depth < 0):
            raise AssertionError(f"skip-tree 的 depth 必须是非负整数：{entry!r}")
        covered |= expand_skip_tree(root, graph, depth)
    return covered


class DenyMultipleVersions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.deny = tomllib.loads(DENY.read_text(encoding="utf-8"))
        cls.bans = cls.deny["bans"]
        cls.skips = cls.bans.get("skip", [])
        cls.skip_trees = cls.bans.get("skip-tree", [])
        cls.versions, cls.graph, cls.packages = load_lock()
        cls.duplicates = {name: vs for name, vs in cls.versions.items() if len(vs) > 1}
        cls.latest = {name: max(vs, key=version_key) for name, vs in cls.duplicates.items()}
        cls.covered = covered_versions(cls.skips, cls.skip_trees, cls.graph)

    def test_multiple_versions_is_deny(self):
        self.assertEqual(self.bans.get("multiple-versions"), "deny")

    def test_advisory_ignore_still_has_only_the_two_original_notices(self):
        entries = self.deny.get("advisories", {}).get("ignore", [])
        self.assertEqual(len(entries), 2)
        self.assertEqual({entry.get("id") for entry in entries}, ADVISORY_IDS)

    def test_every_exception_has_a_reason(self):
        for entry in self.skips + self.skip_trees:
            reason = entry.get("reason")
            self.assertIsInstance(reason, str, entry)
            self.assertTrue(reason.strip(), entry)

    def test_exception_crate_specs_are_exact_versions(self):
        for entry in self.skips + self.skip_trees:
            name, version = parse_crate_spec(entry["crate"])
            self.assertIn(version, self.versions.get(name, ()), entry["crate"])

    def test_every_exception_matches_a_lockfile_package(self):
        for entry in self.skips + self.skip_trees:
            self.assertIn(parse_crate_spec(entry["crate"]), self.packages, entry["crate"])

    def test_no_duplicate_exception_entries(self):
        specs = [entry["crate"] for entry in self.skips + self.skip_trees]
        self.assertEqual(len(specs), len(set(specs)))
        canonical = [parse_crate_spec(spec) for spec in specs]
        self.assertEqual(len(canonical), len(set(canonical)))

    def test_exception_count_is_shorter_than_duplicate_names(self):
        self.assertLess(len(self.skips) + len(self.skip_trees), MAX_EXCEPTIONS)

    def test_all_old_duplicate_versions_are_covered(self):
        for name, versions in self.duplicates.items():
            old = [v for v in versions if v != self.latest[name]]
            uncovered = [v for v in old if (name, v) not in self.covered]
            self.assertEqual(uncovered, [], f"{name} 的旧版本没被例外覆盖：{uncovered}")
            remaining = [v for v in versions if (name, v) not in self.covered]
            self.assertLessEqual(len(remaining), 1, f"{name} 还剩 {remaining} 个版本没被覆盖")

    def test_no_latest_duplicate_version_is_covered(self):
        for name, latest in self.latest.items():
            self.assertNotIn((name, latest), self.covered, f"{name} 的最新版本 {latest} 被例外盖住了")


if __name__ == "__main__":
    unittest.main()
