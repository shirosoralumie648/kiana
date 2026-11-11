# Kiana V1.1 — Corrective Implementation Report

- 基线：检查点 `f902564`（代码）、`3772dae`（证据/审计）
- 本报告状态：设计与整改计划已裁决；代码修复按 P1..P6 推进
- 纪律：任何未运行的能力保持 `UNVERIFIED`；任何未满足的 Gate 不得宣布 PASS

## 1. 审查发现与处理裁决

| ID | 修正后的结论 | 处理阶段 | 主要改动 |
|---|---|---|---|
| F-01 | Work 与 Run 身份未分离；无用户直建/多 Run/稳定 WorkId | P1 | v2 header+runs、create_work、begin_run、resume 保持 WorkId、fork/import workUid |
| F-02 | overflow/compact 后 scope 被重置；revision 虚报 | P2 | 单一 Context Compiler + dispatch attestation；压缩后重作用域 |
| F-03 | Worker/后台无持久审批；headless Ask→Deny | P3 | Approval Broker（custom entries）+ 同一 Run 的 AwaitingApproval 状态机 |
| F-04 | task 默认 ReportOnly 且无 criteria；验收非产品门禁 | P4 | task schema criteria 必填、RequirePassed、Submitted→Verifier |
| F-05 | 后台 Queued 仅进程内；重启无重放 | P5 | 明确不可重放语义、never_started 收口、审批/恢复可观察 |
| F-06 | Gate 未阻断依赖推进 | P0/P6 | Gate Contract + JSON 记录 + checker；回溯 FAIL/BLOCKED |
| F-07 | 缺真实产品 E2E | P6 | 确定性 mock provider + 真实二进制 E2E |
| F-08 | 无 commit 级基线 | 已完成 | `f902564`/`3772dae`；后续每阶段 commit |
| F-09 | 缺长周期场景/量化基线/具体兼容 | P6 | 本文档 + BASELINE-EVALUATION + MIGRATION |

## 2. 新架构裁决

- ADR-015：取消 Pi 长期兼容约束；保留数据兼容与安全纪律。
- Work 域：同一 durable 文档 v2（header + runs），不新建 WorkStore。
- Context：唯一 `compile_request_view` + provider dispatch attestation；子代理/
  reviewer 同 wrapper。
- 审批：会话级 Broker，append-only custom entries；不新建审批数据库。
- 验证：Submitted/Accepted 分离；Verifier 独立上下文；产品路径统一门禁。
- Gate：静态图 + 机器记录 + checker；`BLOCKED` 派生，不允许 conditional PASS。

## 3. 阶段计划与文件所有权

| 阶段 | 内容 | 文件（主） | 测试 | Gate |
|---|---|---|---|---|
| P0-GATE | 基线/审计/Gate 工具 | `docs/.../gate-*`、`scripts/check_gate_records.py`、CI workflow | checker fixtures | G0 前置（已完成基础） |
| **P0-SECURITY** | **I-03 Stage 2：默认安全基线** | `kiana-permissions`、`kiana-tools`、`kiana-session`、`kiana-config`、`kiana-resources` | `security_baseline.rs`、`read_boundary.rs`、`env_scrub.rs`、MCP/extension 负例 | **G0（解除死锁）** |
| P1 | Work 域 v2（稳定 WorkId/多 Run/用户创建/迁移） | `subagent/work.rs`、`work_store.rs`、`agent_session.rs`、`panel_commands.rs`、`work_context.rs` | `work_domain.rs`、迁移 fixture | G1 |
| P2 | Context Compiler（单一强制路径 + attestation） | `agent_session.rs`、`work_context.rs`、`subagent/runner.rs` | `context_invariants.rs`、强制压缩/overflow/注入 | G2 |
| P3 | Approval Broker（同 Run 状态机） | `agent_session.rs`、`subagent/permissions.rs`、`runtime.rs`、`panel_commands.rs`、事件 | `approval_broker.rs`、RPC/重启/绑定负例 | G3 |
| P4 | Verification Gate（Submitted/Accepted + 证据隔离） | `subagent/task_tool.rs`、`verify.rs`、`work.rs`、`panel_commands.rs` | `verification_gate.rs`、测试篡改/伪造证据负例 | G3 |
| P5 | 后台恢复语义 | `background/*`、`continuity.rs`、`agent_session.rs` | `background_recovery.rs`、kill E2E | G3 |
| P6 | 产品 E2E/评测 | `coding-agent/tests/e2e_*`、mock provider、`tests/product_effectiveness.rs` | `PRODUCT-E2E-PLAN` | G4 |

**冲突规则**：`agent_session.rs` 是热点，P1/P2/P3 串行；每阶段先完成接口与
所有权分析，其他文件可并行。只保留一条重型 Cargo 流水线。

### 3.1 P0-SECURITY-BASELINE（解除 G0 死锁）

G0 的唯一硬阻断是 I-03 Stage 2。没有工作包承接会让 G1–G4 永久 BLOCKED，因此把它
拆成可测试的子包，先于 P1 实施：

| 子包 | 内容 | 文件 | Owner | 测试（可执行路径） |
|---|---|---|---|---|
| S0-A 默认 PermissionEngine | 无 settings 时安装安全默认策略：工作区内读写/执行允许；工作区外读 Ask；敏感路径 Deny；headless Ask→Deny | `kiana-permissions/policy.rs`、`kiana-session/agent_session.rs` | core/security | `crates/kiana-permissions/tests/security_baseline.rs`（正/负例） |
| S0-B 默认读边界 | 工作区外普通文件读取默认拒绝（凭据路径已有地板）；显式 `additionalDirectories` 才放行 | `kiana-permissions/sensitive.rs`、`request.rs`、tools | core/security | `crates/kiana-permissions/tests/read_boundary.rs` |
| S0-C 默认沙箱 | 默认对 bash/powershell 应用可用的 OS 沙箱策略；不可用时 fail-closed 或显式降级诊断 | `kiana-tools/bash.rs`、`kiana-config` | core/security | `crates/kiana-tools/tests/sandbox_default.rs`（可用/不可用） |
| S0-D 子进程环境 | 敏感 env 剥离已实现，补默认策略与回归 | `kiana-tools/bash.rs` | core/security | `crates/kiana-tools/tests/env_scrub.rs` |
| S0-E Extension/MCP 边界 | Extension 工具走同一 engine；MCP hint 只收紧；破坏性/openWorld 强制确认 | `kiana-extensions`、`kiana-resources`、`kiana-session` | core/security | `crates/kiana-session/tests/mcp_annotations_permissions.rs`、`crates/kiana-extensions/tests/extension_permissions.rs`（负例） |
| S0-F 审批前置 | 默认模式下 Ask 必须进入 Broker 或显式 Deny，不得静默放行 | 依赖 P3 接口（先 fail-closed） | core/security | `crates/kiana-permissions/tests/security_baseline.rs`（headless Ask→Deny） |

**退出条件**：默认配置下（a）凭据路径拒绝并审计；（b）工作区外普通读 Ask/Deny；
（c）bash 看不到敏感 env；（d）Extension/MCP 不能绕过 engine；（e）正常区内读写/
执行成功；（f）所有负例无 `--permission-mode bypass`。完成后才能签 G0。

**实施状态（2026-11-11，提交 `508ed93` + `b149768`）**：S0-A..F 已实现，默认引擎为
`PermissionMode::Workspace`，默认沙箱为 `workspace-write`；新增
`kiana-permissions/tests/security_baseline.rs`（12）、
`kiana-session/tests/security_baseline.rs`（8）、
`kiana-tools/tests/env_scrub.rs`（+1）与 `kiana-extensions` 权限钩子单测（1）。
门禁状态仍以绑定 commit 的 `gate-records/G0` 为准；在独立 reviewer 签署前 G0 保持
FAIL，不得写成 PASS。

**注意**：允许在隔离分支提前开发 P1+，但 G0 未 PASS 前不得宣称 G1–G4 验收。

## 4. 每阶段退出条件

- P1：`/work create` 可用；一 Work 多 Run/多 Agent；重启后 WorkId 不变；v1 账本
  迁移通过；旧 API adapter 编译/行为等价。（核心已实现：`4834cce`；
  fork_reference/import 与同一 Work 并行 Run 仍属后续）
- P2：强制压缩/超窗口/多分支下无全量回退；revision digest 与捕获请求一致；注入
  不提升为 system；custom stream_fn 无 attestation 被拒绝。（已实现：`9c85181`、
  `eaed322`；待独立 Gate 审查）
- P3：Worker Ask 持久化→通知→批准→同一 Run 恢复（Running→AwaitingApproval→
  Running|Failed，不创建 continuation Run）；拒绝/超时/重启可见；
  无全局 bypass；正向授权成功。（核心已实现：`867fdff`；typed RPC 传输与跨进程
  重放仍属后续）
- P4：Worker 只能 Submitted；规则/独立测试/产物/receipt/reviewer 决定 Accepted；
  伪造证据负例失败。
- P5：SIGKILL 后状态准确、无重复副作用；Queued 的 never_started 收口可观察；
  不宣称自动重放。
- P6：E2E-01..03（最低）在真实二进制 + 确定性 provider 通过；基线报告三场景×
  三臂；真实模型列 UNVERIFIED 除非获授权。

## 5. 已完成的纠偏动作

1. 只读盘点：76 个未提交路径、无敏感泄露、独立 worktree 未触碰。
2. 独立审计 9 项 + 反证（18 Agent）；结论见 `V1.1-AUDIT.md`。
3. 用户授权后创建检查点 `f902564` 与证据提交 `3772dae`；工作树干净。
4. 十份 V1.1 文档与 ADR-015 完成；`CLAUDE.md` 兼容条款修订。
5. Gate 回溯裁定：V1 的 G0–G4 均非 PASS；W 包标记 Provisional。

## 6. 明确未完成 / UNVERIFIED

- 任何代码修复（P1–P6）尚未实施；本报告是计划，不是完成声明。
- 产品 E2E、基线评测未运行；真实模型/凭据未授权。
- Work 账本 v2 迁移、Approval Broker、Context Compiler 仅有设计。
- I-03 Stage 2 已实施并随 G0 在 `0dac36c` PASS（S0-A..F）；剩余产品 E2E/评测仍属 P6。
- Pi 兼容性取消后的 SDK/事件迁移未实施；旧 Pi 扩展 drop-in 已不承诺。

## 7. 风险与缓解

| 风险 | 缓解 |
|---|---|
| v2 迁移不可逆 | 迁移前导出 + 备份 hash + 失败 fail-closed + 回滚演练 |
| Context 重构影响所有请求 | 单一编译器 + attestation；先用回归/强制压缩测试锁行为 |
| 审批恢复顺序吞掉 pending | 启动顺序：pending approval → RecoveryPlan → dangling repair |
| Gate 记录自证 | 独立 reviewer context id、evidence hash、checker、禁止自签 |
| 热点文件冲突 | 串行 P1/P2/P3；接口先行；单条 Cargo 流水线 |
| 范围膨胀 | 明确非目标：无第二 Runtime/Store/DAG；不做全仓重写 |

## 8. 实施进度（2026-11-11）

| 提交 | 内容 | 证据 |
|---|---|---|
| `f902564` | V1 代码检查点（86 路径） | `CURRENT-BASELINE.md` §7 |
| `3772dae` | V1.1 审计结论 + 基线记录 | `V1.1-AUDIT.md` |
| `eb1a549` | ADR-015、十份 V1.1 文档、Gate 图/checker、CLAUDE.md 修订 | 本文件与 `GATE-CONTRACT.md` |
| `59cc644` | F-02 overflow 作用域/revision 修复；F-04 task 强制验收 | `TEST-LEDGER.md` #71–#73；954/954 |
| `5934341`/`dace32a` | F-05 Queued `never_started` 可观察语义；格式 | #74–#75 |
| `508ed93` | P0-SECURITY S0-A..F：默认 Workspace 引擎、读边界、沙箱、env、扩展钩子 | #76–#82 |
| `b149768`/`b1b3c8f` | 产品默认模式与 destructive MCP 默认会话测试 | #83–#84 |
| `51a5632`/`0dac36c` | 独立复审 B1–B3 修复与子代理模式加固 | #85–#87 |
| `0dac36c` | G0 全量回归 13,705/0/394 | #88；`gate-records/G0/2026-11-11T05-18-00Z-0dac36c.json` |
| `4834cce` | P1 Work v2：header+runs、稳定 WorkId、create/多 Run/fork、迁移、/work 命令 | #89–#93；`kiana-session` 971/971 |
| `9c85181` | P2 WorkFocusRequired + dispatch attestation：单一 `resolve_scope`、typed `ContextScopeError`、最终转换链 digest、按 purpose mint、legacy 显式化 | #95–#99；`kiana-session` 986/986 |
| `eaed322` | P2 完成：Work-scoped checkpoint（I11）、子代理/reviewer attestation、post-construction stream 重包装 | #100–#105；`kiana-session` 993/993 |
| `867fdff` | P3 Approval Broker：append-only 审批、同 Run 恢复、拒绝/过期、恢复保留、/work 命令 | #107–#110；`kiana-session` 999/999 |

**仍未实施**：P3 的 typed RPC `work.approve` 传输与跨进程同 Run 重放（已批准未执行
在重启后保持可见但不自动重放，属 P5）；P1 的 fork_reference/import 与同一 Work 并行
Run；P4 Submitted/Accepted 独立 Verifier、P5 后台跨进程恢复、P6 产品 E2E/评测。
G0 PASS；G1/G2 仍 `UNVERIFIED`/`BLOCKED`，G3–G4 `BLOCKED`，不因上述修复提升。

## 9. 下一步执行顺序

1. P0-GATE：checker 接入 CI/合并流程（已提供脚本与 workflow，本地执行待验证）。
2. **P0-SECURITY**：按 S0-A..F 实施 I-03 Stage 2，解除 G0 死锁。
3. P1：Work 域 v2（先迁移与适配器，再 create/resume/多 Run；owner 单一权威）。
4. P2：Context Compiler（F-02 已修，继续统一 attestation 与无焦点策略）。
5. P3/P4：Approval Broker（同 Run）与 Verification Gate（证据隔离）。
6. P5：后台恢复语义；P6：产品 E2E 与基线评测。
