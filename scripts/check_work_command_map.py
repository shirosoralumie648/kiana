#!/usr/bin/env python3
"""Verify the WP15 mapping and check that live Work adapters handle their commands."""

import argparse
import json
from pathlib import Path
import re

from check_architecture import rust_files


ROOT = Path(__file__).resolve().parent.parent
PLAN_PATH = "docs/plans/plan/v2/WP15-commands-tui.v2.md"
CONTROL_PATH = "crates/kiana-server/src/v3_control"
ERROR_CODE_ALIAS = re.compile(r"\b(?:r#)?ErrorCode\s+as\s+(?:r#)?([^\W\d]\w*)")
DEFERRED_VARIANT = r"\b(?:r#)?FeatureDeferred\b"
TABLE_HEADER = "| M30 §7.1 行 |"
PHASE = r"S[1-6](?:/S[1-6])*"
DOC = re.compile(r"(?:WP(?:15|21|22|23|24) (?:§[\d.]+|AC\d{2})|模块 (?:30|31) (?:§[\d.]+|D3A))")
WIRE = r"[a-z][a-z0-9_]*(?:\.[a-z][a-z0-9_]*)+"
ACTIVE = {"已接入", "部分接入"}
# v3 names used by host, RPC or other UI surfaces outside the WP15 command table.
OTHER_METHODS = frozenset("""
    approval.decide_batch approval.request attention.ask attention.claim attention.response
    attention.timeout auth.renew auth.revoke config.set evidence.preview extension.ui.request
    inbox.list.counts notify.ack session.ack session.compact session.handoff session.interrupt shutdown
""".split())
OTHER_ACTIONS = frozenset("""
    acceptance.accept_unverified acceptance.replan context.expand context.recompile
    review.continue review.reassign review.request_evidence review.revoke
    work.deadline.set work.visibility.change
""".split())

# WP15 cross-references outside the M30 §7.1 table.
SUPPLEMENT = {"decisions.list", "session.prompt"}
SUPPLEMENT_ACTIONS = {"review.replan"}

# Exact wording in the controlled plan where an older spelling denotes a projection,
# a local action, or the design for an operation awaiting a v3 method.
PROJECTIONS = {
    ("list", "foreground.snapshot.work_views"): "foreground.snapshot",
    ("runs", "work_views[].run_terminal"): "foreground.snapshot",
    ("focus", "focus"): "foreground.snapshot",
}
LOCAL = {
    "board": "本地 alt-screen，无 wire 命令",
    "link": "本地生成深链 `kiana://w/{work_uid}`，无 wire 命令",
}
DESIGN_POINTERS = {
    ("run-now/accept/abandon", "S6；见下方“再跑一次”"): "WP15 AC07",
    ("pin / unpin", "S5；pin ≠ focus"): "模块 30 §7.1",
}
EVIDENCE_ROW = '`evidence.list` / `evidence.get`；预览 `detail.read{kind:"evidence"}`'


def table_rows(plan):
    lines = iter(plan.splitlines())
    for line in lines:
        if line.startswith(TABLE_HEADER):
            break
    else:
        raise ValueError("missing WP15 M30 §7.1 command mapping table")
    if not next(lines, "").startswith("|---"):
        raise ValueError("missing command mapping header separator")
    rows = {}
    for line in lines:
        if not line.startswith("|"):
            break
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) != 5 or not all(cells):
            raise ValueError(f"empty or malformed command row: {line}")
        label, *mapping = cells
        label = label.replace("`", "")
        # Expand the grouped labels, including the ten M30 extension commands.
        for command in label.split(" / "):
            if command in rows:
                raise ValueError(f"duplicate M30 command row: {command}")
            rows[command] = (label, *mapping)
    return rows


def unique_names(values, label):
    if not isinstance(values, list) or not all(isinstance(v, str) and v for v in values):
        raise ValueError(f"invalid {label} list in manifest")
    if len(values) != len(set(values)):
        raise ValueError(f"duplicate {label} in manifest")
    return set(values)


def manifest_names(manifest):
    partitions = manifest["read_partitions"]
    methods = {name for name, spec in manifest["methods"].items() if spec["since"] == 3}
    if manifest["schema_version"] != 3 or len(partitions) != 17 or manifest["read_partition_count"] != 17:
        raise ValueError("expected a v3 manifest with 17 read partitions")
    reads = set()
    for partition, values in partitions.items():
        names = unique_names(values, "read method")
        if not names or names & reads or any(
            name not in methods or manifest["methods"][name].get("partition") != partition
            for name in names
        ):
            raise ValueError(f"invalid read method registration for partition {partition}")
        reads.update(names)
    partitioned = {
        name for name in methods if "partition" in manifest["methods"][name]
    }
    if len(reads) != 19 or manifest["read_method_count"] != 19 or reads != partitioned:
        raise ValueError("expected exactly 19 registered read methods")
    actions = unique_names(manifest["enums"]["WorkCommand"], "work.command action")
    if len(actions) != 31:
        raise ValueError("expected exactly 31 work.command actions")
    return partitions, methods, actions


def require_names(label, actual, expected):
    if actual != expected:
        raise ValueError(
            f"{label}: missing {sorted(expected - actual)}; unexpected {sorted(actual - expected)}"
        )


def row_wires(row, partitions, methods, actions):
    label, wire, tui, desktop, notes = row
    if label in {"accept", "reject"}:
        removed = "不提供" if label == "accept" else "删除"
        if (tui, desktop) != (removed, removed) or wire != f"{removed}（无 `work.{label}`）":
            raise ValueError(f"/work {label} must remain unavailable (work.{label})")
        return set(), set()
    if (tui, desktop) == ("未接入", "未接入"):
        doc = DESIGN_POINTERS.get((label, notes)) or DOC.search(notes)
        if not wire.startswith("未接入") or not re.match(rf"{PHASE}；", notes) or not doc:
            raise ValueError(f"{label}: unconnected row requires phase and doc_url")
        return set(), set()
    if tui not in ACTIVE or (desktop not in ACTIVE and (label, desktop) != ("board", "不适用")):
        raise ValueError(f"{label}: invalid command mapping state")
    if LOCAL.get(label) == wire:
        return set(), set()

    spans = re.split(r"`([^`]+)`", wire)
    if re.search(WIRE, " ".join(spans[::2])):
        raise ValueError(f"{label}: unquoted v3 wire name")
    references = spans[1::2]
    if label == "evidence" and wire == EVIDENCE_ROW:
        # The plan names two design operations. Only detail.read is a connected wire in this row.
        references = references[2:]

    used_methods, used_actions = set(), set()
    for reference in references:
        projection = PROJECTIONS.get((label, reference))
        if projection:
            used_methods.add(projection)
            continue
        if (label, reference) == ("list", "limits"):
            continue
        name, _, arguments = reference.partition("{")
        params = re.fullmatch(r'command:(".*")}', arguments)
        if params and name == "work.command":
            names = re.findall(r'"([^"]+)"', params[1])
            if not names or params[1] != " / ".join(f'"{action}"' for action in names):
                raise ValueError(f"{label}: invalid work.command mapping")
            used_methods.add(name)
            used_actions.update(names)
            continue
        first, *alternatives = name.split("/")
        prefix, _, _ = first.rpartition(".")
        for item in [first, *(f"{prefix}.{option}" for option in alternatives)]:
            if item in methods:
                used_methods.add(item)
            elif item in actions:
                used_actions.add(item)
            elif item in partitions:
                used_methods.update(partitions[item])
            else:
                raise ValueError(f"{label}: unknown v3 wire name {item!r}")
    if unknown := used_actions - actions:
        raise ValueError(f"{label}: unknown work.command name(s) {sorted(unknown)}")
    if "work.command" in used_methods and not used_actions:
        raise ValueError(f"{label}: work.command requires an action")
    if not used_methods and not used_actions:
        raise ValueError(f"{label}: connected row has no v3 wire name")
    return used_methods, used_actions


def verify(plan, manifest):
    partitions, methods, actions = manifest_names(manifest)
    canonical = table_rows(CANONICAL_TABLE)
    rows = table_rows(plan)
    require_names("M30 §7.1 command rows", set(rows), set(canonical))
    # The checked-in WP15 table and its stripped-source fallback describe the same command
    # surface. Controls used elsewhere are listed explicitly so a new manifest name needs review.
    canonical_methods = set(SUPPLEMENT)
    canonical_actions = set(SUPPLEMENT_ACTIONS)
    for command, row in rows.items():
        actual = row_wires(row, partitions, methods, actions)
        expected = row_wires(canonical[command], partitions, methods, actions)
        require_names(f"{command} v3 wires", actual[0], expected[0])
        require_names(f"{command} work.command actions", actual[1], expected[1])
        canonical_methods.update(expected[0])
        canonical_actions.update(expected[1])
    require_names("manifest v3 wire names", methods, canonical_methods | OTHER_METHODS)
    require_names("manifest work.command names", actions, canonical_actions | OTHER_ACTIONS)
    return len(rows)


def verify_live_adapters(root):
    adapters = rust_files(root, (
        f"{CONTROL_PATH}/**/live_adapter*.rs",
        f"{CONTROL_PATH}/**/live_adapter/**/*.rs",
    ))
    if not adapters and (root / CONTROL_PATH).is_dir():
        raise ValueError(f"{CONTROL_PATH}: no live adapter Rust sources found")
    errors = []
    for source in adapters:
        enum_names = {"ErrorCode", *ERROR_CODE_ALIAS.findall(source.code)}
        enum_pattern = "|".join(map(re.escape, sorted(enum_names)))
        deferred_error = re.compile(
            rf"\b(?:r#)?(?:{enum_pattern})\s*::\s*(?:\{{[^{{}}]*?)?{DEFERRED_VARIANT}"
        )
        for match in deferred_error.finditer(source.code):
            errors.append(
                f"{source.path}:{source.line_number(match.start())}: "
                "live adapter uses an ErrorCode::FeatureDeferred fallback"
            )
    if errors:
        raise ValueError("\n".join(errors))
    return len(adapters)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", choices=["wp15"], default="wp15")
    parser.add_argument("--plan-file", type=Path, help="override the WP15 Markdown source")
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    try:
        plan_path = args.plan_file or args.root / PLAN_PATH
        plan = plan_path.read_text(encoding="utf-8") if args.plan_file or plan_path.exists() else CANONICAL_TABLE
        manifest_path = args.manifest or args.root / "protocol/manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        count = verify(plan, manifest)
        adapter_count = verify_live_adapters(args.root)
    except (OSError, KeyError, TypeError, AttributeError, ValueError) as exc:
        parser.exit(1, f"WP15 command map: {exc}\n")
    print(f"WP15 command map: {count} commands verified against the v3 manifest, "
          f"{adapter_count} live adapter source files checked")


# The canonical WP15 table ships with the verifier for source bundles without docs/plans.
CANONICAL_TABLE = """
| M30 §7.1 行 | WP21 v3 线命令 / 读分区 | TUI | Desktop | 阶段 / 备注 |
|---|---|---|---|---|
| `list` | `foreground.snapshot.work_views`（分页读 `limits`） | 已接入 | 已接入 | S1/S2；`work.list` 仅 legacy |
| `create` | 未接入（WP21 §6.8 无 create 方法） | 未接入 | 未接入 | S1；需先在 manifest 增方法，见 WP21 §6.8 |
| `use` | `focus.use{expected_focus_epoch}` | 已接入 | 已接入 | S1/S6；冲突 `E_CONFLICT{current}` |
| `status` | `work.header` + `plan.frontier` + `acceptance.get` + `budget.get` + `receipts.list` | 已接入 | 已接入 | S2；四层分字段，不合并 |
| `runs` | 当前 Run：`work_views[].run_terminal`；历史 Run 无分区 | 部分接入 | 部分接入 | S4；历史列表未接入，文档 WP21 §6.7 |
| `submit` | `work.command{command:"acceptance.submit"}` | 已接入 | 已接入 | S4 |
| `verify` | `work.command{command:"acceptance.prove"}` | 已接入 | 已接入 | S4；无 `work.verify` |
| `accept` | 不提供（无 `work.accept`） | 不提供 | 不提供 | 验收只走 `acceptance.*` |
| `reject` | 删除（无 `work.reject`） | 删除 | 删除 | 用户否决走 `review.request_change` |
| `rework` | `work.command{command:"review.request_change"}` | 已接入 | 已接入 | S4 |
| `acceptance close/reconcile` | `work.command{command:"acceptance.close_or_reconcile"}` | 已接入 | 已接入 | S4；二次确认 + 审计 |
| `close` | `work.command{command:"work.archive"}` | 已接入 | 已接入 | S4；未验收关闭需二次确认 |
| `fork` | 未接入（v3 无 fork 方法） | 未接入 | 未接入 | S4；文档 WP21 §6.8 |
| `plan diff` | `plan.diff`（读） | 已接入 | 已接入 | S4 |
| `plan approve/reject/force-accept` | `work.command{command:"plan.approve" / "plan.reject" / "plan.force_accept"}`（改目标用 `plan.change_goal`） | 已接入 | 已接入 | S4；`graph_rev+graph_hash` CAS |
| `contract clarify/approve/change` | 未接入（31 名无 `contract.*`） | 未接入 | 未接入 | S4；文档 WP21 §6.8 |
| `pause` / `resume` | `work.command{command:"run.pause" / "run.resume"}`；`run.cancel` / `run.steer` 仅在运行中面板 | 已接入 | 已接入 | S4；工具执行中途禁止；无 `run.start` |
| `run-now/accept/abandon` | 未接入（无 `run.start`，无调度 accept/abandon） | 未接入 | 未接入 | S6；见下方“再跑一次” |
| `approvals` | `foreground.snapshot` + `inbox.list` + `detail.read{kind:"approval"}` | 已接入 | 已接入 | S3 |
| `approve` / `deny` | `approval.decide{decision_seq, decision}` | 已接入 | 已接入 | S3；deny 只是取值，不覆盖 allow |
| `board` | 本地 alt-screen，无 wire 命令 | 已接入 | 不适用 | S2；P18 为 TUI-only |
| `inbox` | `inbox.list`；写 `inbox.read` / `inbox.ack` | 已接入 | 已接入 | S2；读≠ack |
| `return` | `return_view.get` | 已接入 | 已接入 | S2；四段固定 |
| `receipts` | `receipts.list` / `receipts.get`；下钻 `detail.read{kind:"receipt"}` | 已接入 | 已接入 | S4 |
| `evidence` | `evidence.list` / `evidence.get`；预览 `detail.read{kind:"evidence"}` | 已接入 | 已接入 | S4；三层上限 |
| `facts` | `facts.list`；`work.command{command:"fact.correct"}` | 部分接入 | 部分接入 | S4；`invalidate` 无独立命令，未接入 |
| `budget` | `budget.get`；`budget.topup_temporary/topup_permanent/accept_partial/wait` | 部分接入 | 部分接入 | S5；`--release` 未接入 |
| `compile` | `compile.report` | 已接入 | 已接入 | S5 |
| `subpm` | `sub_pm.tree`（depth-1） | 已接入 | 已接入 | S5 |
| `handoff` | 读 `handoff.get`；生成无命令 | 部分接入 | 部分接入 | S5；生成未接入 |
| `memory` | 读 `memory_candidates.list`；写 `memory.candidate.promote`（approve）/ `memory.candidate.discard`（suppress） | 部分接入 | 部分接入 | S5；`delete` 与 `--search` 未接入 |
| `pin` / `unpin` | 未接入（无 pin 命令） | 未接入 | 未接入 | S5；pin ≠ focus |
| `link` | 本地生成深链 `kiana://w/{work_uid}`，无 wire 命令 | 已接入 | 已接入 | S2/S6；只预选 |
| `focus` | snapshot `focus` + `focus.use/renew/release` | 已接入 | 已接入 | S1/S6 |
| `schedule` / `profile` | 未接入 | 未接入 | 未接入 | S6；模块 30 D3A |
| `workspace` | 未接入 | 未接入 | 未接入 | S5；模块 30 D3A |
| `portfolio` | `portfolio.list`（只读） | 已接入 | 已接入 | S5；关系不产生授权 |
| `grants` | 仅 `approval.revoke_grant`；无列表分区 | 部分接入 | 部分接入 | S3；列表未接入 |
| `recovery` | 未接入（无读分区） | 未接入 | 未接入 | S5；九动作见 WP21 §6.12 |
| `connector` / `audit` / `model` / `integration` | 仅 `detail.read{kind:"audit"}` 读审计；其余未接入 | 部分接入 | 部分接入 | S6；模块 30 D3A |
"""


if __name__ == "__main__":
    main()
