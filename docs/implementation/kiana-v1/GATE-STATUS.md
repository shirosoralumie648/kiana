# Kiana V1.1 — Gate Status

> 契约：`GATE-CONTRACT.md`（PASS/FAIL/BLOCKED/UNVERIFIED；依赖非 PASS 即 BLOCKED）。
> 校验：`python3 scripts/check_gate_records.py`（退出码 0 才可更新本文件）。
> 基线：代码检查点 `f902564`；证据/审计提交 `3772dae`；G0 记录提交 `0dac36c`
> （tree `71c4a33`，工作树干净）。

## 当前状态（2026-11-11 Integration Hardening 后）

| Gate | 本地判定 | 派生状态 | 记录/证据 | 阻断项 |
|---|---|---|---|---|
| G0 | **UNVERIFIED** | **UNVERIFIED** | 历史记录 `2026-11-11T05-18-00Z-0dac36c.json` 绑定 `0dac36c/71c4a33`，对当前 HEAD 标 `STALE` | 当前 tree 没有 CI 认证记录；本地 PASS 不再算认证 |
| G1 | **UNVERIFIED** | **BLOCKED** | 无当前记录 | 依赖 G0；SDK-01、fork_reference/import 未完成 |
| G2 | **UNVERIFIED** | **BLOCKED** | 无当前记录 | 依赖 G1；Memory Work scope 未完成 |
| G3 | **UNVERIFIED** | **BLOCKED** | 无当前记录 | 依赖 G2；APR-01 默认生产者、APR-02 跨存储窗口、E2E-C/E 未完成 |
| G4 | **UNVERIFIED** | **BLOCKED** | 产品 E2E A/B/D 已通过本地真实二进制测试；C/E 未执行 | 依赖 G3；基线评测未授权/未执行 |

**结论：** 旧 G0 的本地 PASS 属于历史事实，不是当前 HEAD 的认证。当前所有 Gate
均为 `UNVERIFIED`/`BLOCKED`。要恢复 G0 PASS，必须在干净 tree 上由 CI `verify`
job 生成 `certification.kind=ci` 的记录；本地手写 JSON 不再被接受。

## 解除条件（按顺序）

1. **G0**：在干净 tree 上运行 CI `verify` job（编译 + 定向测试 + 产品 smoke E2E），
   生成绑定当前 commit/tree 的 CI 记录。
2. **G1**：SDK-01 profile 源注册/发现；fork_reference/import 或明确裁剪。
3. **G2**：Memory Work scope；强制压缩下的恢复隔离 E2E。
4. **G3**：APR-01 的 Interactive 产品生产者；APR-02 跨存储事务与 E2E-C/E；
   `/work verify` 的独立复跑（非仅证据 digest）。
5. **G4**：E2E-01..03 产品级通过；迁移矩阵；基线评测报告（真实模型按授权）。

## 更新规则

1. 任何状态变化必须新增 `gate-records/<gate>/<ts>-<commit>.json`，并运行 checker。
2. PASS 必须绑定当前 HEAD/tree 且由 CI 生成；本地记录只能表达 `UNVERIFIED`。
3. 实现者不得自签 PASS；reviewer 必须来自不同上下文。
4. 工作树 dirty 或 commit/tree 不匹配时，记录无效。
