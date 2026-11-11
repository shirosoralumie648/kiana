# Kiana V1.1 — Gate Status

> 契约：`GATE-CONTRACT.md`（PASS/FAIL/BLOCKED/UNVERIFIED；依赖非 PASS 即 BLOCKED）。
> 校验：`python3 scripts/check_gate_records.py`（退出码 0 才可更新本文件）。
> 基线：代码检查点 `f902564`；证据/审计提交 `3772dae`；G0 记录提交 `0dac36c`
> （tree `71c4a33`，工作树干净）。

## 当前状态（2026-11-11 回溯裁定）

| Gate | 要求 | 本地判定 | 派生状态 | 记录/证据 | 阻断项 |
|---|---|---|---|---|---|
| G0 | I-01 原子写/租约；I-02 恢复顺序；I-03 默认安全（Stage 1+2，含 P0-SECURITY-BASELINE）；I-04 请求路径；I-05 daemon | **PASS** | **PASS** | `gate-records/G0/2026-11-11T05-18-00Z-0dac36c.json`；全量 13,705/0/394（5 flaky 重试通过，exit 0）；`evidence/G0/full-workspace-0dac36c.log` | —（S0-A..F 已实现并通过独立复审；CI 真实执行仍未验证，保持 UNVERIFIED，不影响本地判定） |
| G1 | SDK-01 profile 源注册/发现；W-01 task 委派；稳定 WorkId/多 Run | **UNVERIFIED** | **UNVERIFIED** | W-01 定向通过；P1 v2 核心 `4834cce`（971/971）；审计 F-01 已关闭核心部分 | G0 已 PASS；SDK-01 未完成；fork_reference/import 与并行 Run 未完成 |
| G2 | CTX-01；CTX-02；W-02/W-06；单一 Context Compiler | **UNVERIFIED** | **BLOCKED** | CTX-01/02 定向通过；审计 F-02 confirmed | 依赖 G1；P2 attestation 与无焦点策略未实施 |
| G3 | WORK-01；VER-01；REC-01；Approval Broker；Submitted/Accepted；后台恢复 | **UNVERIFIED** | **BLOCKED** | W-03/W-04/W-05 定向通过；Approval Broker 核心已实现（`867fdff`），定向 6/6 + 全 crate 999/999 | 依赖 G2；typed RPC 审批传输、跨进程同 Run 重放、Submitted/Accepted、后台跨进程语义未完成 |
| G4 | COMP-01；产品 E2E；基线评测 | **UNVERIFIED** | **BLOCKED** | 旧 JSON 解码定向通过；G0 全量 13,705/0/394（5 flaky） | 依赖 G3；产品 E2E/评测未执行；真实模型未授权 |

**结论：G0 已 PASS（记录 `2026-11-11T05-18-00Z-0dac36c.json`）；G1 为
UNVERIFIED，G2–G4 因依赖未满足派生 BLOCKED。** V1 的 W-01..W-06 实现与测试保留，
但在 `gate-claims.json` 中仍为 `provisional`，不得作为 G1+ 的 Gate PASS 证据。

## 回溯说明

- V1 报告中的 `IN PROGRESS` 不是本契约状态，已废止。
- 既有全量回归证明“已实现部分没有回归”，不证明“Gate 要求全部满足”。
- 历史：G0 曾因范围缺失（I-03 Stage 2）判 FAIL；该缺口已由 `508ed93` + 后续修复关闭，
  并在 `0dac36c` 上以全量回归与独立复审重判为 PASS。
- G1–G4 的 BLOCKED 由依赖规则派生；各自还存在独立缺口（见上表）。

## 解除条件（按顺序）

1. ~~**G0**：完成 P0-SECURITY-BASELINE 并绑定 commit 记录。~~ 已完成（`0dac36c`）。
2. **G1**：SDK-01 profile 源注册/发现 + P1 Work 域（稳定 WorkId、多 Run、用户创建）。
3. **G2**：P2 Context Compiler + attestation；F-02 强制压缩测试通过。
4. **G3**：P3 Approval Broker、P4 Verification Gate、P5 后台恢复语义；产品审批/恢复 E2E。
5. **G4**：E2E-01..03 产品级通过；迁移矩阵通过；基线评测报告（真实模型部分按授权）。

## 更新规则

1. 任何状态变化必须新增 `gate-records/<gate>/<ts>-<commit>.json`，并运行 checker。
2. 同时更新 `EVIDENCE-MATRIX.md` 与 `TEST-LEDGER.md`；记录命令、退出码、耗时、
   证据 hash、reviewer context id。
3. 实现者不得自签 PASS；reviewer 必须来自不同上下文。
4. 工作树 dirty 或 commit 不匹配时，记录无效。PASS 记录的 `commit/tree` 指被测试的
   代码提交；记录之后的 docs/evidence 提交不改变该判定。
