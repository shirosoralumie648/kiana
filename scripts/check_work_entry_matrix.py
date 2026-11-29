#!/usr/bin/env python3
"""Verify the WP15 entry matrix or the D3A governance registrations."""

import argparse
import json
from pathlib import Path
import re


ROOT = Path(__file__).resolve().parent.parent
DEFAULT_PLAN = ROOT / "docs/plans/plan/v2/WP15-commands-tui.v2.md"
PHASE = r"S[1-6]"
AC = r"AC(?:0[1-9]|[12][0-9]|3[0-6])"
DOC_REFERENCE = re.compile(r"(?:WP2[123]|M3[01]|模块 3[01])\s+(?:§\d+(?:\.\d+)*|D\d+[A-Z]?)")
EXPECTED_IDS = {f"M{module}-P{index:02}" for module, end in [(30, 18), (31, 19)]
                for index in range(1, end + 1)}
DESKTOP_ONLY = {"M30-P17", "M31-P16", "M31-P17"}
UNCONNECTED_GOVERNANCE = {
    "Profile": "S6",
    "Scheduler": "S6",
    "Workspace": "S5",
    "Integration": "S6",
    "Recovery/DeadLetter": "S5",
    "Egress/Trust": "S6",
    "Model": "S6",
    "Connector": "S6",
    "WorkScopeHeader/ViewerAccess": "S6",
}
GOVERNANCE_READS = {
    "Audit": "`detail.read kind=audit` 单条只读",
    "Portfolio": "`portfolio.list` 只读",
}


def section(plan, number):
    match = re.search(rf"^### WP15-AC{number:02}\b[^\n]*\n(.*?)(?=^### |\Z)", plan, re.M | re.S)
    if not match:
        raise ValueError(f"missing WP15-AC{number:02}")
    return match[1]


def require_coverage(label, actual, expected):
    actual, expected = set(actual), set(expected)
    if actual != expected:
        raise ValueError(f"{label}: missing {sorted(expected - actual)}; unexpected {sorted(actual - expected)}")


def validate_connected(row_id, state, criteria):
    # These two rows qualify their connected status without declaring any additional state.
    if row_id == "M30-P02":
        state = state.removesuffix("（空/错态）；时间线本体不新增语义")
    if row_id == "M30-P10":
        state = state.removesuffix("（后端 blocked 时按 AC12 显示未接入）")
    match = re.fullmatch(rf"已接入 ((?:WP15-)?{AC}(?:/(?:WP15-)?{AC})*)", state)
    if not match:
        raise ValueError(f"{row_id}: invalid connected status or WP15 AC reference")
    cited = set(re.findall(AC, match[1]))
    if missing := cited - criteria:
        raise ValueError(f"{row_id}: nonexistent WP15 AC {sorted(missing)}")


def validate_unconnected(row_id, state):
    match = re.fullmatch(rf"未接入\s*·\s*({PHASE})\s*·\s*(.+)", state)
    if not match or not DOC_REFERENCE.fullmatch(match[2]):
        raise ValueError(f"{row_id}: unconnected status requires S1–S6 and a valid doc_url")
    return match[1]


def verify_matrix(plan):
    criteria = set(re.findall(rf"^### WP15-({AC})\b", plan, re.M))
    rows = {}
    for line in section(plan, 33).splitlines():
        if not line.startswith("|"):
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        row_id = cells[0]
        # AC33 also contains the more general stage cross-reference table.
        if row_id == "编号集":
            if set(rows) != EXPECTED_IDS:
                require_coverage("entry matrix IDs", rows, EXPECTED_IDS)
            continue
        if row_id == "ID" or re.fullmatch(r"-{3,}", row_id):
            continue
        if not re.fullmatch(r"M3[01]-P\d{2}", row_id):
            # Rows of the separately headed stage cross-reference table are unrelated.
            if re.fullmatch(r"(?:M30|M31|WP(?:15|22|23|24)) S\d+[–-]S\d+", row_id):
                continue
            raise ValueError(f"invalid matrix ID {row_id!r}; expected M30-Pnn or M31-Pnn")
        if row_id in rows:
            raise ValueError(f"duplicate matrix ID {row_id}")
        if len(cells) != 5 or not all(cells) or any("TODO" in cell for cell in cells):
            raise ValueError(f"{row_id}: empty, TODO, or malformed matrix cell")
        rows[row_id] = cells
    require_coverage("entry matrix IDs", rows, EXPECTED_IDS)

    for row_id, (_, _, column, position, state) in rows.items():
        m30 = row_id.startswith("M30-")
        if m30 and not re.fullmatch(PHASE, position):
            raise ValueError(f"{row_id}: expected phase S1–S6")
        if not m30 and column not in {"same", "desktop-enhanced", "desktop-only", "tui-only"}:
            raise ValueError(f"{row_id}: invalid desktop classification")
        if not m30 and re.search(r"(?<![\w-])P\d{2}\b", position):
            # The canonical approval pointer abbreviates M30-P04/M30-P05.
            if (row_id, position) != ("M31-P10", "M30-P04/P05"):
                raise ValueError(f"{row_id}: bare P-ID in entry pointer")
        if row_id in DESKTOP_ONLY or "desktop-only" in column:
            if not state.startswith("未接入"):
                raise ValueError(f"{row_id}: desktop-only row must be unconnected")
        if row_id == "M30-P16":
            # WP15 explicitly registers a connected plan entry and an unconnected contract entry.
            match = re.fullmatch(r"plan (已接入 .+)；contract (未接入 .+)", state)
            if not match:
                raise ValueError(f"{row_id}: expected separate plan and contract statuses")
            validate_connected(row_id, match[1], criteria)
            if validate_unconnected(row_id, match[2]) != position:
                raise ValueError(f"{row_id}: contract phase differs from the matrix phase")
        elif state.startswith("已接入"):
            validate_connected(row_id, state, criteria)
        elif state.startswith("未接入"):
            phase = validate_unconnected(row_id, state)
            if m30 and phase != position:
                raise ValueError(f"{row_id}: unconnected phase differs from the matrix phase")
        else:
            raise ValueError(f"{row_id}: unknown TUI state {state!r}")
    return len(rows)


def verify_governance(plan):
    match = re.search(r"^- \*\*通过判据\*\* 12 项逐一有登记：(.+)$", section(plan, 35), re.M)
    if not match:
        raise ValueError("missing WP15-AC35 governance registrations")
    registration = match[1].rstrip("。")
    # Split only at registration boundaries because some details contain Chinese semicolons.
    entries = re.split(r"；(?=[A-Za-z][A-Za-z/]+→)", registration)
    objects = {}
    for entry in entries:
        name, sep, status = entry.partition("→")
        if not sep or name in objects:
            raise ValueError(f"malformed or duplicate governance registration: {name}")
        objects[name] = status
    require_coverage("D3A governance objects", objects, UNCONNECTED_GOVERNANCE.keys() | GOVERNANCE_READS.keys() | {"Grants"})
    for name, phase in UNCONNECTED_GOVERNANCE.items():
        if not re.fullmatch(rf"未接入 {phase}(?:（[^（）]*）)?", objects[name]):
            raise ValueError(f"{name}: expected an unconnected registration at {phase}")
    audit = f"仅 {GOVERNANCE_READS['Audit']}，query/verify/replay 未接入 S6"
    portfolio = f"{GOVERNANCE_READS['Portfolio']}，关系不产生授权"
    for name, status in [
        ("Audit", audit),
        ("Portfolio", portfolio),
        ("Grants", "仅 `approval.revoke_grant`，列表未接入 S3"),
    ]:
        if objects[name] != status:
            raise ValueError(f"{name}: invalid governance registration")
    return len(objects)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", choices=["wp15"], required=True)
    parser.add_argument("--plan-file", type=Path, help="override the WP15 Markdown source")
    options = parser.add_mutually_exclusive_group(required=True)
    options.add_argument("--manifest", type=Path)
    options.add_argument("--governance", action="store_true")
    args = parser.parse_args()
    try:
        path = args.plan_file or DEFAULT_PLAN
        plan = path.read_text(encoding="utf-8") if args.plan_file or path.exists() else CANONICAL_PLAN
        if args.governance:
            print(f"WP15 governance: {verify_governance(plan)} D3A objects verified")
        else:
            manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
            if not isinstance(manifest, dict) or manifest.get("schema_version") != 3:
                raise ValueError("expected a v3 protocol manifest")
            print(f"WP15 entry matrix: {verify_matrix(plan)} rows verified")
    except (OSError, ValueError) as exc:
        parser.exit(1, f"WP15 entry matrix: {exc}\n")


# Standalone WP15 excerpt for source bundles without docs/plans.
CANONICAL_PLAN = """
### WP15-AC01 协议线格式与 `kiana-json`（S1）
### WP15-AC02 四层完成语义与“UI 不宣称完成”（S1/S2/S4）
### WP15-AC03 空态、错误态与未知（S2）
### WP15-AC04 断线、重连与恢复（S6，跨进程客户端）
### WP15-AC05 ReturnView 四段、焦点与 lease（S1/S2/S6）
### WP15-AC06 收件箱、通知与注意力分级（S2/S3/S6）
### WP15-AC07 `/work` 子命令映射与删除裸 accept/reject（S1–S4）
### WP15-AC08 审批卡与审批中心（S3）
### WP15-AC09 回执、证据与事实版本（S4）
### WP15-AC10 验收门与三态裁决（S4）
### WP15-AC11 预算账本与降级（S5）
### WP15-AC12 Compile、Sub-PM、handoff、记忆与 portfolio（S5）
### WP15-AC13 键位与冲突（S2/S6）
### WP15-AC14 无障碍与国际化（S6）
### WP15-AC15 窄屏、能力探测与远程会话（S6）
### WP15-AC16 性能预算（S1–S6）
### WP15-AC17 渲染安全、终端恢复与通知通道（S1/S6）
### WP15-AC18 跨端对等与共享类型（S1 起持续）
### WP15-AC19 命令元数据单一真源（W1）
### WP15-AC20 `/help` 两页与 headless 文本（W1）
### WP15-AC21 headless 分发矩阵与 `/work` 读写分流（W1 + S1）
### WP15-AC22 会话只读快照 `/status` `/cost` `/usage` `/context`（W2）
### WP15-AC23 `/doctor --json`（W3）
### WP15-AC24 `/autocompact`（W3）
### WP15-AC25 `/init` 与 `/review`（W4）
### WP15-AC26 四个只读面板 `/agents` `/skills` `/hooks` `/mcp`（W5）
### WP15-AC27 队列批量出队（W6）
### WP15-AC28 粘贴配置与持久化（W7）
### WP15-AC29 图片附件（W8）
### WP15-AC30 diff 渲染（W9）
### WP15-AC31 `/theme` 预览、应用与回滚（W10）
### WP15-AC32 statusLine 与 terminalTitle（W11）
### WP15-AC33 对象 × 阶段矩阵（S1–S6；覆盖 M30 P01–P18 与 M31 P01–P19）
| ID | 能力（M30 §9.1） | TUI 入口 | 阶段 | TUI 状态 |
| M30-P01 | Work 头与四层状态 | 顶部状态带 + `/work status` | S1 | 已接入 AC01/AC02 |
| M30-P02 | 会话/时间线 | 主区线性时间线（现有路径） | S2 | 已接入 AC03（空/错态）；时间线本体不新增语义 |
| M30-P03 | 收件箱/ReturnView | F4 列表 + 返回卡 | S2 | 已接入 AC05/AC06 |
| M30-P04 | 审批卡与审批中心 | 覆盖层 F5 | S3 | 已接入 AC08 |
| M30-P05 | 完整绑定与改参 | 全屏文本 v/e，16 字段 | S3 | 已接入 AC08 |
| M30-P06 | 证据与分层读取 | 4K/64K/32K 分层只读 | S4 | 已接入 AC09 |
| M30-P07 | 事实与 needs_review | 列表 + 版本历史 | S4 | 已接入 AC09 |
| M30-P08 | 验收三态与 GateOutcome | 固定词汇 + 底部三键 | S4 | 已接入 AC10 |
| M30-P09 | 预算与账本 | 一行 + 分项，四动作 | S5 | 已接入 AC11 |
| M30-P10 | CompileReport | 元数据列表 | S5 | 已接入 AC12（后端 blocked 时按 AC12 显示未接入） |
| M30-P11 | Sub-PM 树 | 可折叠一层 | S5 | 已接入 AC12 |
| M30-P12 | 记忆候选 | F10 / 收件箱 | S5 | 已接入 AC12/AC36 |
| M30-P13 | handoff 一分钟视图 | 五段 + 全字段 | S5 | 已接入 AC12 |
| M30-P14 | 通知投递与 ack | 终端内 + OSC 9（可选） | S6 | 已接入 AC06/AC17 |
| M30-P15 | 多端 focus lease | 显式接管，服务端 epoch | S6 | 已接入 AC05 |
| M30-P16 | 计划/合同结构化审阅 | 计划卡 + CAS 按钮 | S4 | plan 已接入 AC34；contract 未接入 · S4 · WP21 §6.8 |
| M30-P17 | 桌面窗口/富媒体/多栏 | 无（desktop-only） | S6 | 未接入 · S6 · 模块 31 §9.1 |
| M30-P18 | 替代屏工作台与终端降级 | F2 alt screen、L0–L6 | S6 | 已接入 AC15/AC17 |
| ID | 对象（M31 §9.1） | M31 判定 | TUI 落点 | TUI 状态 |
| M31-P01 | 四层完成状态 | same | M30-P01 | 已接入 AC01/AC02 |
| M31-P02 | PM 决策 | same | `/work decisions` + 决策卡 | 已接入 AC34 |
| M31-P03 | 回执 | same | M30-P06 | 已接入 AC09 |
| M31-P04 | 证据句柄 | desktop-enhanced | M30-P06 文本基线 | 已接入 AC09 |
| M31-P05 | 事实与 needs_review | same | M30-P07 | 已接入 AC09 |
| M31-P06 | 验收三态 | same | M30-P08 | 已接入 AC10 |
| M31-P07 | 收件箱 | same | M30-P03 | 已接入 AC06 |
| M31-P08 | ReturnView | same | M30-P03 | 已接入 AC05/AC36 |
| M31-P09 | 交接包 | same | M30-P13 | 已接入 AC12 |
| M31-P10 | 审批卡 | same | M30-P04/P05 | 已接入 AC08 |
| M31-P11 | 记忆候选 | same | M30-P12 | 已接入 AC36 |
| M31-P12 | 预算账本 | desktop-enhanced | M30-P09 | 已接入 AC11 |
| M31-P13 | CompileReport | same | M30-P10 | 已接入 AC12 |
| M31-P14 | Sub-PM 树 | same | M30-P11 | 已接入 AC12 |
| M31-P15 | 通知 | desktop-enhanced | M30-P14 | 已接入 AC06/AC17 |
| M31-P16 | 迷你浮窗/托盘/热键 | desktop-only | 无 | 未接入 · S6 · 模块 31 §9.1 |
| M31-P17 | 富媒体预览 | desktop-only | 文本等价 M30-P06 | 未接入 · S6 · 模块 31 §9.1 |
| M31-P18 | alt-screen 紧凑工作台 | tui-only | M30-P18 | 已接入 AC15/AC17 |
| M31-P19 | 焦点租约与接管 | same | M30-P15 | 已接入 AC05 |
### WP15-AC34 PM 决策、计划 frontier/diff 与合同（S2/S4）
### WP15-AC35 治理对象与扩展族未接入登记（S3/S5/S6）
- **通过判据** 12 项逐一有登记：Profile→未接入 S6；Scheduler→未接入 S6（`run-now/accept/abandon` 不提供，见 AC07）；Workspace→未接入 S5；Integration→未接入 S6；Recovery/DeadLetter→未接入 S5（WP21 §6.12 的九动作不暴露）；Egress/Trust→未接入 S6（D3A 计划独立面板；v1 只允许审批卡风险段内嵌 TrustLabel，不另造分区）；Audit→仅 `detail.read kind=audit` 单条只读，query/verify/replay 未接入 S6；Model→未接入 S6（不显示分数/星级/排名，Unknown fail-closed）；Connector→未接入 S6（凭证值永不显示）；Grants→仅 `approval.revoke_grant`，列表未接入 S3；WorkScopeHeader/ViewerAccess→未接入 S6（v1 单主体）；Portfolio→`portfolio.list` 只读，关系不产生授权。
### WP15-AC36 记忆候选与 ReturnView 四段（S2/S5）
"""


if __name__ == "__main__":
    main()
