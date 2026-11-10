# Kiana V1.1 — Spec 一致性报告

- 日期：2026-11-11
- 基线：`90c6338`（`v1.1-baseline`）
- 方法：独立只读工作流核对（基线/文档/代码/Gate 六路并行），随后逐条修订；
  本文只记录**可验证事实**，不把计划写成完成。

## 1. 六项裁决落点

| 裁决 | 权威落点 | 被覆盖/冲突处（已修订） | 代码状态 |
|---|---|---|---|
| D1 完整 P0-SECURITY S0-A..F | `SPEC` §13.1；`CORRECTIVE` §3.1；`gate-graph.json` G0；`gate-claims.json` S0-A..F | 原 G0 依赖表缺该包（`GATE-CONTRACT` §2） | **未实施**（本报告之后开始） |
| D2 work_uid 单一权威 | `WORK-DOMAIN-MODEL` §7（W1–W6）；`SPEC` §13.2 | `MIGRATION` §3/§5 仍写“复制同 workUid/重绑”；`ADR-015` §7 含糊 | 设计已定；v2 账本未实现 |
| D3 同一 Run 审批 | `APPROVAL-AND-VERIFICATION`；`WORK-DOMAIN-MODEL` §5；`SPEC` §13.3 | `CORRECTIVE` P3 退出条件、`PRODUCT-E2E` E2E-06 曾写 continuation Run（HEAD 已修） | Broker 未实现；headless Ask 已 fail-closed |
| D4 无焦点 WorkFocusRequired | `CONTEXT-INVARIANTS` §1/§3；`SPEC` §13.4 | `ARCHITECTURE-ADR` ADR-011 item 3/6 与“已知边界”曾允许全量回退 | 未实现（当前 `scope_projection` 对无 focus 返回未过滤投影） |
| D5 验证独立性 | `APPROVAL-AND-VERIFICATION`；`SPEC` §13.5 | `ARCHITECTURE-ADR` ADR-009 仍称 ReportOnly 为默认 | 部分实现（RequirePassed/证据冻结）；Submitted→Accepted 未实现 |
| D6 Gate PASS/FAIL/BLOCKED/UNVERIFIED | `GATE-CONTRACT`；`GATE-STATUS`；`scripts/check_gate_records.py` | `GATE-CONTRACT` §2 树缺 P0/P1–P5；`EVIDENCE-MATRIX` Gate 列错配 | checker 本地通过；CI 未执行 → `UNVERIFIED` |

## 2. 本轮修订（文档）

1. `MIGRATION-AND-COMPATIBILITY.md`：fork/import 改为 `fork_copy` 新 uid +
   `forkedFrom`，`fork_reference` 显式只读，删除“复制同 workUid/重绑”。
2. `ARCHITECTURE-ADR.md`：ADR-009 的 `ReportOnly` 默认、ADR-011 的 focus schema、
   缺失标记全量回退、无 Work 全量投影、全局压缩边界，均标注 V1.1 Superseded 并
   指向新契约。
3. `CONTEXT-INVARIANTS.md`：所有“无 active Work”表述收窄为 `LegacyChat`，消除与
   `WorkFocusRequired` 的矛盾。
4. `GATE-CONTRACT.md` §2：按 `gate-graph.json` 重建 Gate 树（G0 含
   P0-SECURITY-BASELINE；G1–G3 含 P1–P5）。
5. `EVIDENCE-MATRIX.md`：修正 VER-01/REC-01/CTX-01 的 Gate 列；G1–G3 行改为与
   gate-graph 一致；更新 F-02 已修、F-03/F-04/F-05 部分修复的事实。
6. `gate-claims.json`：聚合 P0 claim 拆为 S0-A..F 六条（`planned`），checker 可
   逐包检测过度声称。
7. `WORK-DOMAIN-MODEL.md`：删除重复的 §8–§10 副本。
8. `SPEC-V1.1-DELTA.md`：§12/§13 编号按出现顺序重排。
9. `CORRECTIVE-IMPLEMENTATION-REPORT.md`：P3 退出条件改为同一 Run；S0 表增加
   Owner 与可执行测试路径；§8/§9 重编号。
10. `ADR-015` §7：fork/import 表述与 D2 对齐。

## 3. 仍存在的缺口（不得写成完成）

| 缺口 | 现状 | 关闭条件 |
|---|---|---|
| I-03 Stage 2 / S0-A..F | 未实施；`security_baseline.rs` 不存在 | 代码 + 正负例 + 默认路径 E2E；G0 记录 |
| P1 Work v2 | 设计完整，代码未迁移 | `create_work`/多 Run/迁移/owner 校验 |
| P2 attestation / 无焦点 | `scope_projection` 尚未返回 typed `WorkFocusRequired` | 单一编译器 + provider attestation + 负例 |
| P3 Approval Broker | 只有 headless fail-closed | custom entries + 同 Run 恢复 + 跨存储幂等 |
| P4 Submitted→Accepted | 部分（RequirePassed/证据冻结） | 独立 Verifier + 状态机 + 负例 |
| P5 后台跨进程恢复 | `never_started` 收口已实现 | 重启重放/对账语义 + 可观察测试 |
| P6 产品 E2E/评测 | 未运行 | 真实二进制 + mock 的 E2E-01..15；真实模型需授权 |
| CI 强制 | workflow 已存在，未执行 | GitHub Actions run URL + 日志 hash；否则 UNVERIFIED |

## 4. 验证命令

```bash
git status --porcelain=v1 -uall          # 记录时须为空
python3 scripts/check_gate_records.py    # 退出码 0；G0 FAIL / G1-G4 BLOCKED
grep -rn "同一 Work continuation\|复制同 .*workUid" docs/implementation/kiana-v1
```

## 5. 结论

文档层已消除 D2/D3/D4/D5/D6 的已知自相矛盾；**能力层仍以代码与产品 E2E 为准**。
在 P0-SECURITY 实施并取得绑定 commit 的证据前，G0 保持 FAIL，G1–G4 保持 BLOCKED。
