# Kiana V1.1 — Gate Status

> 契约：`GATE-CONTRACT.md`（PASS/FAIL/BLOCKED/UNVERIFIED；依赖非 PASS 即 BLOCKED）。
> 校验：`python3 scripts/check_gate_records.py`（退出码 0 才可更新本文件）。
> 基线：SEC-01 代码检查点 `e1b90d8`（tree `acdb6f2`）；证据/记录随后续 docs commit
> 提交。历史检查点 `f902564` / `0dac36c` 保留作对照。

## 当前状态（2026-11-12 SEC-01 后）

| Gate | 本地判定 | 派生状态 | 记录/证据 | 阻断项 |
|---|---|---|---|---|
| G0 | **PASS（本地执行）**：13769 passed / 0 failed / 394 skipped / 2 flaky（已复跑 3 次全过） | **UNVERIFIED（认证）** | `gate-records/G0/20261111T215531Z-e1b90d8.json`，绑定 `e1b90d8/acdb6f2`；`certification.kind=local`；证据 `evidence/LOCAL/20261111T212901Z-*` | CI `verify` job 未执行；本地记录不能认证 |
| G1 | **UNVERIFIED** | **BLOCKED** | 无当前记录 | 依赖 G0 认证；SDK-01、fork_reference/import 未完成 |
| G2 | **UNVERIFIED** | **BLOCKED** | 无当前记录 | 依赖 G1；Memory Work scope 未完成 |
| G3 | **UNVERIFIED** | **BLOCKED** | E2E-C（主会话 RPC 审批 Allow/Reject）与 E2E-NESTED 已通过；Worker Interactive 生产者仍缺 | 依赖 G2；`task` 仍 Headless、APR-02 跨存储窗口、E2E-E（真实 SIGKILL）未执行 |
| G4 | **UNVERIFIED** | **BLOCKED** | 真实二进制 E2E A/B/C/D + E2E-NESTED + 默认权限用例均通过 | 依赖 G3；E2E-E、真实模型基线评测未授权/未执行 |

**结论：** 本地 G0 全量回归已执行并通过（干净 tree，证据哈希写入记录），但
`certification.kind=local`，Gate 认证状态仍是 `UNVERIFIED`。要认证 G0，必须在
干净 tree 上由受控 CI `verify` job 生成 `certification.kind=ci` 的记录；本次
没有伪造 CI 来源。

> 记录绑定的是**测试执行时的代码树** `e1b90d8/acdb6f2`。随后提交的
> docs/evidence/gate-record 只增加文档与证据、不改变代码；checker 会把记录标为
> `STALE`（绑定 commit 与当前 HEAD 不同），这是预期的审计事实，不是测试失效。
> CI 认证应在最终 commit 上重新执行 `verify` job，并生成绑定该 commit/tree 的
> 新记录。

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
