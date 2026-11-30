# Kiana Desktop

Kiana Desktop 是 Work 模式的主前台。WP22 v2 定义 MVP，WP23 v2 扩展桌面 v1。本文记录两份计划的实现契约。构建入口和发布证据见 [BUILD](BUILD.md)，宿主交互见 [协议消费规范](PROTOCOL-WP22.md)，账本巡检见 [Work 运维手册](../kiana-v1/WORK-OPERATIONS.md)。

## 权威边界与进程

| 边界 | 权威归属 |
|---|---|
| Session != Work | Session 承载交互和焦点，Work 拥有独立标识、契约、运行历史和生命周期。同一 Session 内显式切换 Work 焦点。 |
| Decision != Execution | 决策记录授权和意图，实际执行由 Run 与回执记录。审批通过后仍要等待执行结果。 |
| Fact != Chat/RAG | 有版本、来源和证据引用的事实进入账本。对话和检索结果可供阅读，事实投影以账本记录为准。 |
| Submission != Acceptance | PM 提交候选及其证据，独立验收门写入 `Accepted` 或 `Rejected`。用户可经二次确认记录 `UserAcceptedUnverified`。 |

Tauri 2 主进程位于独立 workspace 的 `desktop/src-tauri`，包名为 `kiana-desktop-shell`。WebView 经类型化 Tauri IPC 调用主进程，并订阅主进程转发的 `host://event` 快照与增量事件。根 workspace 中的 `crates/kiana-desktop-core` 承担 `Send` 客户端核心职责，依赖中零 `tauri`。主进程通过 `LiveHostBackend` 监管并经 stdio JSONL 连接 `kiana-host` sidecar（支持 `bundle.externalBin` 与 `--host-bin`/`KIANA_DESKTOP_HOST_BIN` 覆盖）。宿主用 `new_current_thread` 与 `LocalSet` 承载 `!Send` 的 `AgentSessionRuntime`，前台消费宿主投影并提交受控命令。见 [WP22 固定落点](../../plans/plan/v2/WP22-desktop-mvp.v2.md#固定落点)、[核心 crate 清单](../../../crates/kiana-desktop-core/Cargo.toml)和[宿主生命周期](../../../crates/kiana-host/src/lifecycle.rs)。

## 路由与 Work 对象

| 路由 | 用途 |
|---|---|
| `/work` | Work 列表、当前状态与焦点候选。 |
| `/work/:work_uid` | Work 详情、时间线、计划和证据下钻。浏览详情时保留现有焦点。 |
| `/inbox` | 收件箱、注意力请求和 ReturnView。 |
| `/approvals` | 审批队列、绑定详情、决定与审计。 |
| `/settings` | 桌面设置与宿主状态。 |

状态条并列呈现 **L1 Run** 的执行终态、**L2 Receipt** 的 `ReceiptStatus`、**L3 Verdict+Gate** 的 `Verdict` 与 `GateOutcome`、**L4 Work** 的 `WorkLifecycle`。缺回执显示「未产生」，`Partial` 与 `Unverified` 保留原义。生命周期 wire 值以 [manifest](../../../protocol/manifest.json) 的 `WorkLifecycle` 为准。

15 类标准对象为四层状态组合投影、`DecisionNode`、`Receipt`、`EvidenceManifest`、`FactVersion`、`Verdict`/`GateOutcome`、`InboxItem`、`ReturnView`、`HandoffPacket`、`ApprovalRequest`、记忆候选与 `MemoryEntryV2`、`BudgetSnapshot`、`CompileReport`、Sub-PM 树和 `NotificationRecord`。同一对象用同一展示组件，详情保留适用版本及证据入口。见 [WP23 v2](../../plans/plan/v2/WP23-desktop-v1.v2.md)。

动态 Work 一等对象的展示要求如下。客户端从权威投影取值，缺失时显示未接入或缺失状态。相关模型见 [manifest](../../../protocol/manifest.json) 与[动态 Work 决策用例](../../../crates/kiana-interactive/tests/decisions.rs)。

| 对象 | 展示重点 |
|---|---|
| `SpecTestConflict` | 展示规范与测试的冲突及对应证据，保留处理决定。 |
| `SingleAgent` / `PmWorkers` | 展示选定执行形态与派发理由。 |
| `LocalRepair` | 展示局部修复范围与关联修订。 |
| Concord invalidations | 标记被失效的引用，并保留来源和适用版本。 |
| `compile.report` | 读取 `CompileReport`，展示编译结果、降级或缺失。 |
| `GoalContract.must_not` | 展示当前契约版本的硬约束。 |
| `IntentEdit` | 展示意图编辑及关联修订，保留当前生效版本。 |

**ReturnView** 固定四段，依次为目标与当前状态、未完成义务、等你决定、最近结论。附适用版本、未读回执与过期事实。进入 Work 需显式设置焦点。

**Handoff** 的只读一分钟视图固定五段，依次为状态与严重度、摘要、已完成与待办、风险与未知、下一步与 `do_nothing`。证据、假设及来源版本可展开。读取走 `handoff.get`。见 [WP22 v2](../../plans/plan/v2/WP22-desktop-mvp.v2.md)和 [WP23 v2](../../plans/plan/v2/WP23-desktop-v1.v2.md)。

D7 延后范围包括模块 24 的跨机身份与连续性、模块 28 的 Work Portfolio 和模块 29 的 Connector 生命周期治理。v1 的焦点、写者租约与审批并发规则覆盖同机客户端。见[模块 24](../../plans/design/work-design/modules/24-identity-continuity.md)、[模块 28](../../plans/design/work-design/modules/28-work-portfolio.md)和[模块 29](../../plans/design/work-design/modules/29-connector-lifecycle.md)。

## Approval Center

`ApprovalBinding` 的 16 个字段依次为 `approval_id`、`work_uid`、`run_id`、`tool_call_id`、`attempt`、`owner_epoch`、`tool_fingerprint`、`args_digest`、`resource_scope_digest`、`policy_hash`、`policy_seq`、`grant_id`、`principal_id`、`agent_chain`、`binding_version`、`request_digest`。审批请求与展示信息由宿主另行提供。

九态为 `Pending`、`ApprovedPendingExecution`、`Executing`、`Executed`、`Failed`、`Denied`、`Expired`、`Invalidated`、`OutcomeUnknown`。以宿主状态和绝对截止时间为准。主窗默认焦点为 Deny，须显式提交决定。单项走 `approval.decide`，带 `decision_seq` 做 CAS，首个有效决定生效，冲突后刷新。批量操作仅支持拒绝，确认时列出各项，经 `approval.decide_batch` 提交并逐项显示结果。通知、托盘和迷你窗只提供打开与预选。见 [manifest](../../../protocol/manifest.json)和 [WP22 v2](../../plans/plan/v2/WP22-desktop-mvp.v2.md)。

## 路线图决策与人工验收

[R8、R9、R11](../../plans/ROADMAP.md#8-需要用户决策的点来自主计划-72) 的发布口径如下。

- R8 要求在 macOS 真机核验 Developer ID 签名和 notarization 并留存证据。签名校验失败时拒绝安装。
- R9 要求使用受控更新源，同时校验 SHA-256 和签名。校验成功后原子替换，启动或健康检查失败时回滚到已验证的上一版本。
- R11 将本地控制面限制在回环边界，远程访问排除在 MVP 范围之外。桌面 sidecar 使用 stdio，`kiana-host` 拒绝 `--listen`。见 [宿主 CLI](../../../crates/kiana-host/src/cli.rs)。

- [ ] [未核实] macOS 真机核验 Developer ID 签名、公证、票据和坏签名拒装，保存产物摘要及命令输出。
- [ ] [未核实] Windows 核验 Authenticode 签名、时间戳、证书链和篡改后拒装。
- [ ] [未核实] 通过 `tauri-driver` / `WebKitWebDriver` 跑交互式 GUI E2E，记录审批到回执、验收及断线恢复三条路径。
- [ ] [未核实] 参考机 nightly 每项运行 20 次，报告 p95 并与预算和基线对照。见 [构建与发布](BUILD.md)。
