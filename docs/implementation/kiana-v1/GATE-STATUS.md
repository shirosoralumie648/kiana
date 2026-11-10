# Kiana V1.1 — Gate Status

> 契约：`GATE-CONTRACT.md`（PASS/FAIL/BLOCKED/UNVERIFIED；依赖非 PASS 即 BLOCKED）。
> 校验：`python3 scripts/check_gate_records.py`（退出码 0 才可更新本文件）。
> 基线：代码检查点 `f902564`；证据/审计提交 `3772dae`；工作树在记录时为干净。

## 当前状态（2026-11-11 回溯裁定）

| Gate | 要求 | 本地判定 | 派生状态 | 记录/证据 | 阻断项 |
|---|---|---|---|---|---|
| G0 | I-01 原子写/租约；I-02 恢复顺序；I-03 默认安全（Stage 1+2，含 P0-SECURITY-BASELINE）；I-04 请求路径；I-05 daemon | **FAIL** | **FAIL** | `gate-records/G0/2026-11-11T00-00-00Z-3772dae.json`；全量 13,677 通过；I-01/02/04/05 定向通过 | I-03 Stage 2（always-on PermissionEngine、默认沙箱/读边界）未实施；必需项缺失 → FAIL 而非 PASS |
| G1 | SDK-01 profile 源注册/发现；W-01 task 委派；稳定 WorkId/多 Run | **UNVERIFIED** | **BLOCKED** | W-01 定向通过；审计 F-01 confirmed | 依赖 G0 非 PASS；SDK-01 未完成；P1 Work 域未实施 |
| G2 | CTX-01；CTX-02；W-02/W-06；单一 Context Compiler | **UNVERIFIED** | **BLOCKED** | CTX-01/02 定向通过；审计 F-02 confirmed | 依赖 G1；P2 attestation 与无焦点策略未实施 |
| G3 | WORK-01；VER-01；REC-01；Approval Broker；Submitted/Accepted；后台恢复 | **UNVERIFIED** | **BLOCKED** | W-03/W-04/W-05 定向通过；审计 F-03/F-04/F-05 confirmed | 依赖 G2；Approval Broker、Submitted/Accepted、后台跨进程语义未完成；P3–P5 未实施 |
| G4 | COMP-01；产品 E2E；基线评测 | **UNVERIFIED** | **BLOCKED** | 旧 JSON 解码定向通过；最终全量 13,677/0/394（1 flaky） | 依赖 G3；产品 E2E/评测未执行；真实模型未授权 |

**结论：没有任何 Gate PASS。** V1 的 W-01..W-06 实现与测试保留，但在
`gate-claims.json` 中标记为 `provisional`，不得作为 Gate PASS 证据。

## 回溯说明

- V1 报告中的 `IN PROGRESS` 不是本契约状态，已废止。
- 既有全量回归证明“已实现部分没有回归”，不证明“Gate 要求全部满足”。
- G0 的 FAIL 是范围缺失（I-03 Stage 2），不是测试失败。
- G1–G4 的 BLOCKED 由依赖规则派生；各自还存在独立缺口（见上表）。

## 解除条件（按顺序）

1. **G0**：完成 **P0-SECURITY-BASELINE**（S0-A..F：默认 engine、读边界、沙箱、
   子进程 env、Extension/MCP、审批前置）并绑定 commit 记录。
2. **G1**：SDK-01 profile 源注册/发现 + P1 Work 域（稳定 WorkId、多 Run、用户创建）。
3. **G2**：P2 Context Compiler + attestation；F-02 强制压缩测试通过。
4. **G3**：P3 Approval Broker、P4 Verification Gate、P5 后台恢复语义；产品审批/恢复 E2E。
5. **G4**：E2E-01..03 产品级通过；迁移矩阵通过；基线评测报告（真实模型部分按授权）。

## 更新规则

1. 任何状态变化必须新增 `gate-records/<gate>/<ts>-<commit>.json`，并运行 checker。
2. 同时更新 `EVIDENCE-MATRIX.md` 与 `TEST-LEDGER.md`；记录命令、退出码、耗时、
   证据 hash、reviewer context id。
3. 实现者不得自签 PASS；reviewer 必须来自不同上下文。
4. 工作树 dirty 或 commit 不匹配时，记录无效。
