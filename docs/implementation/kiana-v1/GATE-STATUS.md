# Kiana v1 — Gate Status

> 状态含义：`PASS` 仅当必备测试从真实产品路径执行并通过；无测试 = `UNVERIFIED`；失败 = `FAIL`。
> 初始状态：基线核验完成，所有产品能力门禁尚未在本轮独立执行。

| Gate | 要求 | 状态 | 证据 | 阻断项 |
|---|---|---|---|---|
| G0 | I-01 原子写/单写者租约；I-02 恢复顺序；I-03 默认安全；I-04 请求路径；I-05 daemon 契约 | `IN PROGRESS` | I-01/I-02/I-04 定向测试通过（`TEST-LEDGER.md` #1–#11）；I-05 daemon `--serve` 产品 E2E；I-03 Stage 1 定向测试通过（#17–#31）；全量 workspace 13,660 通过（#52），无失败 | I-03 Stage 2（always-on PermissionEngine、默认沙箱/读边界）未实施 |
| G1 | SDK-01 新 Agent Profile；ORCH-01 真实委派 | `IN PROGRESS` | 2026-11-10：`task` 工具垂直切片完成（#36–#42）；W-04 验证门禁完成（#43–#51）；全量 workspace 13,660 通过（#52） | SDK-01 profile 源接线未完成；真实模型产品 E2E 未跑 |
| G2 | CTX-01 请求级 memory；CTX-02 A→B→A | `IN PROGRESS` | CTX-01 定向 3/3+3/3；W-02 `work_context_projection` 3/3、全 crate 941/941（#53–#56）；W-06 `/work` 接入 print/TUI，cli_smoke 产品测试通过，四 crate 2527/2527（#57–#61） | `/work use` 的真实模型 Work 端到端与重启后切换仍无真实凭据，标 UNVERIFIED |
| G3 | WORK-01 后台 3 Worker；VER-01 验证门禁；REC-01 kill/resume | `IN PROGRESS` | VER-01（#44–#47）；WORK-01（#62–#65）；W-05 恢复修复、`/restore` 确认、checkpoint 去重（#66–#68）；最终全量 13,677 通过（#70） | 真实模型后台/kill-resume 产品 E2E 未跑；Queued 跨进程不自动重放 |
| G4 | COMP-01 向后兼容 + 回归 | `IN PROGRESS` | 旧 JSON 解码定向通过；最终全量 13,677/0/394（1 flaky 重试） | 真实产品 E2E 与真实模型凭据未验证 |

## 基线缺陷处置（2026-11-10）

- DUR-01：已修复（temp+fsync+rename、loader 不写盘），定向测试通过；待全量回归。
- DUR-02：已修复 writer lease 与 claim 先于恢复修复，定向测试通过；待全量回归。
- SEC-01：Stage 1 已修复（凭据路径地板、env 剥离、apply_patch 分类、MCP hint 收紧、拒绝审计），定向测试通过；always-on 权限引擎/默认沙箱属 Stage 2，未修复。
- CTX-01：已修复 typed pending overlay，定向测试通过；待全量回归。
- CTX-02：未修复，依赖 W-02。

## 更新规则

每个 Gate 状态变化必须同时更新 `EVIDENCE-MATRIX.md` 与 `TEST-LEDGER.md`，附命令、退出码、时间与证据路径；不得只改本文件。
