# Kiana v1 — Evidence Matrix

> 历史快照：本矩阵和其中所有测试数量、提交号、Gate 状态均绑定于 2026-11-11 的旧工作树。它不是当前证据；当前验收边界见[验证矩阵](../../12-validation.md)。

> **V1.1 状态（2026-11-11）**：G0 已 PASS（`gate-records/G0/2026-11-11T05-18-00Z-0dac36c.json`，
> 全量 13,705/0/394，独立复审签署）；G1=UNVERIFIED、G2–G4=BLOCKED。P2 在
> `7ed9c2c` 的全量为 13,734/0/394（0 flaky），但 G2 尚未独立审查，仍为 BLOCKED。
> P3 在 `8327be6` 的全量为 13,740/0/394（0 flaky）；G3 仍未独立审查。
> 本矩阵中的 `D` 仍只表示“定向测试通过”，不单独构成 Gate PASS。

> 规则：`PASS` 只认从真实产品入口/真实调用链执行并记录的测试；接口、Mock、文档、测试数量
> 不是完成证据。未运行项一律 `UNVERIFIED`。
> 标签：`S` 源码、`T` 测试存在、`R` 实际运行、`I` 人工检查、`U` 未验证。
> 状态 `D` = 定向单元/集成测试通过，**不等于 Gate PASS**；Gate 仍需全量回归与产品入口 E2E。

## 1. 需求 ↔ 证据

| 需求 | 基线源码证据（S/I） | 计划/现有测试（T） | 运行证据（R） | 状态 | Gate |
|---|---|---|---|---|---|
| DUR-01 会话原子写 | 已实现 temp+fsync+rename+父目录 fsync，失败删除 temp；loader 读路径不写盘 | `session_atomic_write.rs`、`session_manager_file_operations.rs` | 3/3 原子写（失败字节不变、无 temp、stale temp 回收）；35/35 文件操作 | `D` | G0 |
| DUR-02 单写者/恢复顺序 | 已实现 SessionWriterLease（进程内共享 + 跨进程 sidecar flock）、append/rewrite 前取租约、execution claim 先于恢复修复、replay intent/dispatched 分写 | `session_writer_lease.rs`、`recovery_ordering.rs`、`execution.rs` | 4/4 租约（含真实子进程 Busy）；1/1 恢复顺序；10/10 execution | `D` | G0 |
| SEC-01 默认安全边界 | Stage 1+2 已实现：凭据地板、敏感 env 剥离、`apply_patch`=Write、MCP hint 只收紧、拒绝审计；Stage 2：无配置默认 `PermissionMode::Workspace`（区内读写/可分析执行 Allow、区外 Ask、headless Deny）、`ReadOnly` 区外读 Deny、默认 `workspace-write` 沙箱、`execute_bash` env 清洗、`ctx.tools[i].execute` 权限钩子、修复 `kiana_permission_paths` 路径替换绕过 | `security_floor.rs`、`read_boundary.rs`、`env_scrub.rs`、`security_baseline.rs`（perms 12）、`security_baseline.rs`（session 8）、`cli_smoke` 默认模式、`execution_policy_gate.rs` | 3/3 + 3/3 + 3/3 + 12/12 + 8/8 + 1/1 + 43/43 + 22/22（`TEST-LEDGER.md` #76–#86） | `D` | G0 |
| CTX-01 请求级 memory | 已实现 typed pending overlay：`prepare_request`/压缩后重建均重附着，持久化仍跳过；自定义 stream_fn 也经 session policy wrapper | `memory_wiring_integration.rs`、`request_policy_wiring.rs` | 3/3 单轮 + 跨 tool turn 恰好 1 份；3/3 policy | `D` | G2 |
| CTX-02 Work 作用域/A→B→A | 已实现显式 `kiana.work.focus` 标记、按段请求投影（时间线不删改）、`<work-context>` 注入、`ContextRevision`（来源 id/排除数/请求摘要）；SDK 入口 `set_active_work`/`active_work`/`last_context_revision` | `work_context_projection.rs`（3：A→B→A canary、无 active Work 不变、状态注入+digest）、`work_context` 单测（3） | 6/6 + 全 crate 941/941（`TEST-LEDGER.md` #53–#56） | `D` | G2 |
| CTX-03 Work 焦点强制与 dispatch attestation | 已实现单一 `resolve_scope`（`LegacyChat`/`Applied`/`Degraded`）：有 Work 历史且无 active focus → `WorkFocusRequired`，在 prompt/prepare/压缩前零请求阻断；legacy 仅显式 `/work legacy on`，用户新建 Work 自动关闭；最终 transform 链 mint 请求 attestation（agent convert + `get_current_tools` + `kiana-json` + sha256），stream wrapper 对非 faux provider 校验并逐次匹配，缺失/不匹配返回 typed error；摘要调用按 purpose 逐次 mint；注入保持 user_data | `context_invariants.rs`（7）、`work_context_projection.rs`（3）、`work_context.rs` 单测 | 7/7 + 3/3 + 全 crate 986/986（`TEST-LEDGER.md` #95–#97） | `D` | G2 |
| CTX-04 Work-scoped checkpoint（I11） | 已实现：活动 Work 下自动/手动/扩展边界压缩写 `kiana.work.context_checkpoint`（workUid/workId/summary/coveredEntryIds/createdAtMs/policyVersion），摘要输入限定为 scoped 视图（baseline + 当前 Work）；replay 只应用 uid 匹配的最新 checkpoint、跳过 covered ids 与被吸收的旧压缩；LegacyChat 保持全局 compaction；扩展边界预览同样 scoped | `work_checkpoint_isolation.rs`（2）、`work_context_projection.rs`（4）、`work_context.rs` 单测 | 2/2 + 4/4 + 全 crate 993/993（`TEST-LEDGER.md` #100–#103） | `D` | G2 |
| APPR-01 Approval Broker（同 Run） | 已实现：`kiana.approval.request/decision` append-only（first-wins）、argsDigest（kiana-json）+ workUid/workId/runId/toolCallId/profile/policy 绑定、TTL 过期、进程内等待者；子代理 Interactive Work 的 Ask 持久化→Work `awaiting_approval`→批准后同一 Run 继续并单次执行（执行前重算 digest）→拒绝/过期同一 Run Failed 且不执行工具；startup/recover_work 保留未决、补写过期决定、拒绝幂等落定；默认委派仍 Headless（Ask→Deny） | `approval_broker.rs`（2 单测）、`approval_broker.rs`（4 集成）、`panel_commands` 用例 | 2/2 + 4/4 + 全 crate 999/999（`TEST-LEDGER.md` #107–#109） | `D` | G3 |
| SDK-01 新 Agent Profile | loader 支持 8 源；产品只用默认根（`agent_definition/mod.rs:469-489`）；`--agents` 未接线 | 计划 `sdk_surface.rs` 扩展 | 无 | `U` | G1 |
| ORCH-01 真实委派 | 已实现 opt-in `task` 工具：session-level builtin、`default_active=false`、LocalSet 桥、Work 账本（profileHash/parentTurnId）、父会话 spawn 条目、子代理排除 task、background 明确拒绝 | `task_tool.rs`、`subagent_work_durable.rs` | 3/3 + 71/71 + 321/321 + 61/61 | `D` | G3 |
| WORK-01 后台 3 Worker | 已实现进程级 Semaphore（默认 8，可配）、`Queued/Running/terminal`、队列许可后自推进、通知携带 workId/runId、`task` 工具 `run_in_background` 走 durable Work；Queued 崩溃记录 sweep 一次 `Interrupted` | `background_concurrency.rs`（2）、`task_tool.rs`（后台用例）、既有 `background.rs`/`background_durable.rs` | 2/2 + 26/26 + 全 crate 946/946（`TEST-LEDGER.md` #62–#65） | `D` | G3 |
| VER-01 验证门禁 | 已实现：`RequirePassed` 拒绝 Failed+Unverified、`AllowUnverified` 仅拒 Failed；review gate error 阻断/warning 记 `requiresConfirmation`/info 计数；缺省 review stage 用只读内建 `reviewer`；`WorkEvidence` 存 toolCallId+有界原始参数/输出；`verify_work` 重算哈希且 raw 缺失=Unverifiable；`AcceptanceReport.workdir` | `subagent_stages.rs`（20 用例含 4 新增）、`verify_work.rs`（6）、`acceptance.rs`/`work.rs`/`result.rs` 单测 | 20/20 + 6/6 + 67/67 + 42/42；sdk_surface 1/1 | `D` | G1 |
| REC-01 kill/resume | 已实现 pid+starttime liveness、claim 先于恢复修复、replay 标记；子代理 resume 修复悬挂 tool 对；checkpoint 失败不污染去重；`/restore` 需显式 confirm；profile drift 前置拒绝 | `execution.rs`、`recovery_ordering.rs`、`replay_marker.rs`、`subagent_recovery.rs`、`checkpoint.rs` | 10/10 + 1/1 + 1/1 + 3/3 + 10/10（`TEST-LEDGER.md` #66–#70） | `D` | G3 |
| COMP-01 兼容/回归 | 旧 Work/evidence/AcceptanceReport JSON 已补 serde default 并有定向解码测试；全量回归已复跑 | `work.rs`/`acceptance.rs`/`verify_work.rs` 旧记录用例 + 全量回归 | 定向解码通过；全量 13,660/0/394（`TEST-LEDGER.md` #52） | `D` | G4 |

## 2. 审计 Gate 映射

| Gate | 内容 | 当前证据 | 状态 |
|---|---|---|---|
| G0 | I-01/I-02/I-03 Stage1+2（P0-SECURITY S0-A..F）/I-04/I-05 | 定向测试与全量 13,705/0/394 通过；S0-A..F 独立复审 PASS；记录绑定 `0dac36c` | `PASS` |
| G1 | SDK-01、W-01（ORCH-01 即 task 委派）、P1-WORK-DOMAIN | W-01 定向通过；SDK-01 与 P1 未完成 | `UNVERIFIED` |
| G2 | CTX-01..CTX-04、W-02/W-06、P2-CONTEXT | 定向通过；F-02 已修复；WorkFocusRequired、dispatch attestation、子代理 attestation、post-construction 重包装与 Work-scoped checkpoint 均已实现（`9c85181`/`eaed322`）；待独立 Gate 审查与绑定的全量回归记录 | `BLOCKED` |
| G3 | WORK-01、VER-01、REC-01、P3-APPROVAL、P4-VERIFY、P5-BACKGROUND | 定向通过；F-04/F-05 部分修复；Approval Broker 核心已实现（`867fdff`）；typed RPC `work.approve` 传输、跨进程同 Run 重放、P4/P5 未完成 | `BLOCKED` |
| G4 | COMP-01 + E2E | 全量回归通过；产品 E2E/评测未运行 | `BLOCKED` |

## 3. 证据记录格式

每次 Gate 复审追加一节：

```markdown
### <date> <gate> / <package>

- 命令：`cargo nextest run -p ...`
- 退出码：0
- 通过/失败/忽略：x/y/z
- 耗时：x.xx s
- 证据路径：`target/nextest/...` / `artifacts/gates/kiana-v1/evidence/...`
- 结论：PASS/FAIL/UNVERIFIED
- 备注：flake 重试次数、未覆盖范围
```

## 4. 禁止事项

- 不得把“测试存在”写成“功能通过”。
- 不得用 `--permission-mode bypass` 的安全测试证明默认安全。
- 不得用 Mock 成功代替真实产品入口 E2E。
- 不得在未运行全量回归时声明 COMP-01 通过。
