# WP22 桌面端 MVP v2：Work 前台（Tauri 2 + kiana-host sidecar）

> 状态：v2 重写（2026-11-27）。本文件替代 `/tmp/kplan/plan/WP22-desktop-mvp.md`；不修改原文件，读者无需阅读旧版即可实施。
> 上游依据：`/tmp/kplan/work-design/00-OVERVIEW.md` 与 `modules/01..31`（下称「模块 N」）；`/tmp/kplan/wf-ui/ui-contract.md`（下称「契约」）；`/tmp/kplan/wf-ui/audit-desktop.md`（下称「审计」）；`/tmp/kplan/wf-ui/code-tui-host.md`（下称「宿主现状」）；`/tmp/kplan/feature-gap/24-desktop-gui.md`（下称「桌面调研」）；协议口径以 `/tmp/kplan/plan/v2/WP21-control-plane-protocol.v2.md`（下称「WP21」）为准，v1 边界见 `/tmp/kplan/plan/v2/WP23-desktop-v1.v2.md`（下称「WP23」）。
> 代码基线：分支 `integration-hardening`（2026-11-27 工作树）；`path:line` 均来自该工作树，行号会漂移，定位以「文件 + 符号」为准。参考项目路径相对 `/home/ctyun/code/kiana/reference_project/`。
> 引用纪律：只引用实际打开或检索到的来源；无法核实处标 `[未核实]`。产品版本只作选型输入，不构成行为约束。
> 语言：全文简体中文；协议字段、枚举与代码标识保持英文原样。

## 0.0 动态 Work 对齐补丁（2026-11-28）

动态 Work 首期范围与投影以 [ROADMAP.md](../../ROADMAP.md)、[00-DYNAMIC-AMENDMENT.md](../../design/work-design/00-DYNAMIC-AMENDMENT.md)及 [WP21 §0.0](WP21-control-plane-protocol.v2.md#00-动态-work-对齐补丁2026-11-28) 为准。以下条款优先于原规格中的冲突描述。

- **五路由与 D7 延期裁剪**（“与后续 WP 的边界”、产品模型与交互契约第 2 节及第 3 节对象 14、WP22-AC01/AC25）。桌面 MVP 保持同机多客户端架构下的只读消费端与受控交互面定位。真实双客户端联调随 WP23 收口。跨租户身份管理（模块 24）、Portfolio 跨 Work 锁与合并 UI（模块 28）、外部 OAuth 连接器配置页（模块 29）归 D7，MVP 不构建。`sub_pm.tree` 仅在后端能力位开启时渲染。
- **消费动态 Work 一等对象**。
  - 主视图与验收详情提供独立的 `SpecTestConflict` 状态卡，绑定冻结条款与只读测试复现证据，引导用户显式裁决（产品模型与交互契约第 1 节、第 3 节对象 6、第 7 节，WP22-AC16/AC18/AC20）。
  - Work 详情下钻只读展示 `SingleAgent` / `PmWorkers` 路由决策、`LocalRepair` 作用域记录、Concord 观察失效、`compile.report` 缓存命中遥测、`GoalContract` 活跃的 `must_not` 约束与 `IntentEdit` 版本历史（产品模型与交互契约第 3 节对象 2/5/13，WP22-AC19/AC23/AC24）。
  - 审批 `args` 零泄露，`permission_card` 畸形输入 fail-closed 且不落决定，`Unverified` 与 `SpecTestConflict` 永不渲染为 `Accepted` 或 `Passed`（产品模型与交互契约第 6/11 节，WP22-AC16/AC20/AC31/AC47）。

## v2 变更说明

一句话：旧计划把工程做对了，把产品做错了。审计结论是 sidecar、协议、打包、fs jail、检查点、设置、更新、CI 都可保留；但交互面假定的是旧 Work 模型（WorkGraph 子代理运行树 + accept/reject 两个按钮）。v2 把 UI 与状态模型换到 Work 账本、回执、验收门、焦点、收件箱上，工程资产保留。下面逐条列出删除、替换与新增，并给出审计条目与模块 D 编号。

### 删除（不再实施）

| # | 删除内容 | 理由与依据 |
|---|---|---|
| D1 | 以「WorkGraph 子代理运行树」作为 Work 视图主体 | 审计 §2 #1/#2；模块 31 D2/D3；契约 R1/R21。WorkHeader + 账本才是权威（模块 02 D2/D4），图只是派生诊断视图。 |
| D2 | `work.verify` / `work.accept` / `work.reject` 三个桌面动作 | 审计 §2 #3；模块 15 D1/D2、16 D5/D7；契约 R2/R65/R73。提交≠验收；只有验收门能写 Accepted/Rejected，PM 只能 `SubmitForAcceptance`。 |
| D3 | 把 accept/reject 与审批放在同一层按钮 | 审计 §2 #4/#5；模块 19 D1/D13；契约 R3。审批是「同意某次执行」，验收是「判定某次提交」；对象、写者、TTL 都不同。 |
| D4 | `permission_card` 三按钮 + 600000 ms 固定超时即审批 | 审计 §2 #5；模块 19 D5/D6/D7；模块 31 D9。改为 Approval Center：16 字段 `ApprovalBinding`、9 态、服务端 TTL 10 分钟、`decision_seq` CAS。 |
| D5 | Escape = reject、危险操作默认 reject 的单键语义 | 审计 §2 #6；模块 19 D6；契约 R76。默认焦点在 Deny，但任何决定都必须显式提交并带 `decision_seq`；冲突不覆盖。 |
| D6 | 单一「needs_manual_reconciliation」横幅 | 审计 §2 #7；模块 20 D2/D5；契约 §1.8。改为 WorkHeader 五列（生命周期/当前提交验收/当前 Run/预算/注意力）+ 三个复核命名空间。 |
| D7 | 以会话侧栏为主的信息架构 | 审计 §2 #11/#12、§3.1；模块 31 D1/D2。改为五路由；Work 是一等对象，会话是前台；切换 Work 不新建会话。 |
| D8 | `work.create` 只有 clientRequestId；close/fork 当普通按钮 | 审计 §2 #9/#10；模块 01 D1/D6、02 D1/D5、16 D5；00-OVERVIEW P0-4。`work_uid` 幂等 + `GoalContract` 冻结；生命周期 Active/Paused/Closed/Abandoned；继续用新 `submission_seq`，fork 仅换目标或拆所有权。 |
| D9 | 只读 Work 视图 / 轮询事件 | 审计 §2 #22；模块 31 D5/D6。Work 读写走同一 host 协议；UI 只消费 snapshot/delta，不做乐观推断，不本地推验收。 |
| D10 | 通知 toast/tray 直接带 approve/reject | 审计 §2 #16；模块 27 D7；契约 R94。通知/托盘/迷你窗只能「打开并预选」，审批只在主窗审批中心。 |

| D11 | 计划/todo 面板作为独立状态源 | 审计 §2 #17；模块 06 D1/D8；契约 R8。计划是不可变版本化 DAG，按 `graph_rev` CAS；todo 不是独立状态源。 |
| D12 | 主题/i18n/a11y 全部后置 | 审计 §2 #24、§3.2；模块 31 D11。语义结构、焦点顺序、live region、错误码+文案模板、locale 检测从 S1 建；配色可后置。 |
| D13 | MVP 承诺跨机多设备 | 00-OVERVIEW P0-8/INV-12。v1 只做同机多客户端；跨机只写 release note。 |
| D14 | 「`desktop/src-tauri` 作为根 workspace 成员」的旧落点 | 审计 §5.1；硬约束「tauri 不进根 workspace」。改为独立 workspace + `--manifest-path` 门禁。 |

### 替换（保留工程资产，换产品语义）

| # | 旧内容 | 新内容与依据 |
|---|---|---|
| R1 | WorkGraph 树 | Work 账本 + WorkHeader 为唯一权威，图/树为派生视图（模块 02 D1/D2，31 D2） |
| R2 | 子代理运行树 | Sub-PM = depth-1 子 Work，显示 `TeamDecision`/派发理由/预算/回执；不是 Run 树（模块 07 D1/D2/D6，05 D2/D3） |
| R3 | verify/accept/reject | 五个验收动作 + 验收门（模块 15/16，31 D10） |
| R4 | `permission_card` 三按钮 | `ApprovalRequest` + `ApprovalToken` + 审批中心（模块 19 D1/D5） |
| R5 | 固定 600000 ms | 服务端绝对截止时间，持久化默认 10 分钟、可配 1–60（模块 19 D7） |
| R6 | 危险默认 reject | 默认焦点在 Deny；决定首写胜出（`decision_seq`）；StandingGrant 精确 scope（模块 19 D3/D4/D6/D8） |
| R7 | `session.snapshot` | `FocusMarkerV2` / `ForegroundSnapshot` / `ForegroundDelta`（模块 03 D3/D8，31 D5/D6） |
| R8 | 会话列表/恢复 | Work-first 侧栏 + ReturnView + `RepairRequired`（模块 03 D5/D9，04 D7） |
| R9 | 审批历史只在 transcript | 审批为 append-only 事实 + 队列 + 审计（模块 19 D7） |
| R10 | 记忆直接编辑 | 记忆候选 + 审批后生效（模块 17 D2/D4/D5） |
| R11 | token/cost 状态条 | 整数 micro-USD 预算树 + reserve/in-flight/settle（模块 11 D1/D2/D3） |
| R12 | 通知 toast | `NotificationRecord` outbox + Seen/Dismissed/Acted 三事实（模块 27 D1/D2/D3） |
| R13 | 计划/todo 面板 | 不可变计划图 + `PlanDelta` CAS（模块 06 D1/D8） |
| R14 | 后台任务/子代理面板 | Team 与执行统一页（模块 31 D3，07） |
| R15 | 单条 happy-path E2E | 六层测试 + ≥3 条真实 E2E + 故障注入（模块 31 §12.2） |
| R16 | 单客户端只读 attach | 焦点租约 + 注意力 claim + CAS（模块 03 D8，04 D10，19 D6） |
| R17 | 卖点写在说明文字里 | 回执/证据/验收做成可视组件（模块 15 D2/D3，16 D5/D7） |
| R18 | 轮询 work.graph | 只消费事件/快照；无乐观更新（模块 31 D5/D6） |
| R19 | daemon schema 分叉 / 裸 serde_json | 账本 seq 唯一序列 + kiana-json（审计 #23，宿主现状 §6.4） |
| R20 | 主题后置、a11y 后置 | MVP 即建语义与键盘契约，配色可后置（模块 31 D11） |

### 新增（旧计划完全没有）

| # | 新增 | 依据 |
|---|---|---|
| A1 | 四层完成语义（Run/Receipt/Verdict+Gate/Work）逐层显示 | 契约 §1.1，模块 30 D2，31 D10 |
| A2 | 十五类对象呈现契约 | 模块 31 D3 |
| A3 | 对象×入口矩阵与「未接入」登记 | 模块 31 D3、契约 M28 |
| A4 | 收件箱投影 + ReturnView | 模块 04 D7，03 D5 |
| A5 | 审批中心（主窗）与审批卡（时间线内只读摘要，可跳转） | 模块 31 D9，19 |
| A6 | 回执卡 + 证据 chip + 只读下钻 | 模块 15 D2/D3 |
| A7 | 验收三态 + GateOutcome 五态 + 五个 `acceptance.*` 动作 | 模块 16 D5/D7 |
| A8 | 事实三态（Current/Historical/Unknown）+ 适用版本 | 模块 13 D2/D3/D4 |
| A9 | 预算面板 + CompileReport 调试视图 | 模块 11、12 D12，31 D14 |
| A10 | handoff 一分钟视图（五段） | 模块 04 D6 |
| A11 | 五层本地键位 + a11y/i18n 基座 | 模块 31 D11、§3.3 |
| A12 | 桌面性能预算 + 精简模式 | 模块 31 D12 |

### 保留（工程资产，继续用）

K1 Tauri 2 + `desktop/` 独立 workspace；K2 sidecar 生命周期（握手/退避/日志/进程组）；K3 stdio JSONL 与 8 MiB 行上限；K4 `HostLink` 纯 Rust `Send` + 单测；K5 `--smoke` 先于 `tauri::Builder`；K6 三平台打包与 CI；K7 `desktop.json` v1 与 v0 迁移；K8 虚拟滚动与大 diff 摘要。交给 WP23 的既有资产：fs jail/原子写/`expectedSha256`、SettingsManager 单写者、检查点 diff/restore、签名更新与回滚——本包不实现，但不得破坏其接口。

## 目标与范围（含明确不做的内容）

### 目标

用户不打开 TUI，只靠桌面端完成一个 Work 的完整闭环：提出目标 → 看见 PM 决策与派发 → 需要时审批 → 看见回执与证据 → 对当前提交做验收/补证/重规划/关闭 → 在收件箱看到结果与下一步。任何时刻 UI 必须能回答五个问题：哪件 Work 在等我、等我做什么、最近一次结论是什么、证据在哪、它对我当前的版本是否仍有效。

MVP 完成定义（八条同时满足）：

1. 真实 daemon、真实 session、真实 Work 账本；无 mock 数据进入产品路径。
2. 五路由可用，默认落在最近焦点 Work；无焦点必须显式选择，不自动选。
3. 十五类对象有登记：已接入的按契约渲染，未接入的明确显示「未接入 + 阶段 + 文档链接」。
4. 审批中心：主窗内可看完整 payload、TTL、冲突与结果；`decision_seq` CAS 第一写入胜出（MVP 单客户端；双连接竞争仅用回放夹具验证，真实双客户端归 WP23）。
5. 验收只走门：五个 `acceptance.*` 动作；UI 不出现裸 verify/accept/reject；`accept_unverified` 需二次确认。
6. 收件箱与 ReturnView 可读；read 与 ack 分开；通知三事实不互相派生。
7. 空/错/断连/恢复五类状态都有确定界面与测试；断连只读且不本地补洞。
8. a11y/i18n/性能预算达标（见 AC）。

### 固定落点

```
crates/kiana-host/                    新增，根 workspace 第 33 个成员；sidecar bin
  src/main.rs                         RpcServer + LocalSet（!Send 会话只在这里）
  src/schema.rs                       --print-schema 的 kiana-json 输出
crates/kiana-desktop-core/            新增，根 workspace 第 34 个成员；Send 客户端库
  src/{host_link,sidecar,protocol,desktop_state,workspace,session_scan}.rs
  tests/*_test.rs
crates/kiana-session-core/src/work_protocol.rs   共享视图类型唯一来源（含 tests；WP21 §2.1 已登记）
desktop/                              新增，独立 workspace（根 Cargo.toml 加 exclude）
  src-tauri/                          package kiana-desktop-shell；main.rs、tauri.conf.json、build.rs、capabilities/
  ui/                                 Vite + React + TS；src/{routes,components,state,api,i18n}
  scripts/                            stage-sidecar、headless-smoke、gen-types、package、smoke、check-root-workspace、check-gates
crates/kiana-coding-agent/tests/desktop_e2e.rs   进程级 E2E（复用 product_e2e 夹具）
docs/implementation/kiana-desktop/{README,BUILD,PROTOCOL-WP22}.md
```

共享视图类型放 `crates/kiana-session-core/src/work_protocol.rs`（WP21 §2.1 唯一来源），由 `kiana-interactive` 与 `kiana-rpc-print` 共同依赖；TS 类型由 `kiana-host --print-schema` + `desktop/scripts/gen-types.mjs` 生成，禁止手写重复枚举。根 `Cargo.toml` 只增加成员与 `exclude = ["desktop"]`，不新增第三方依赖版本。

### 明确不做（写进 PR 描述）

- 不做 Web/远程/跨机/多用户/组织架构；不做登录、OAuth、云同步。
- 不做第二套协议或第二套状态源；不轮询、不乐观更新、不在 UI 推断验收。
- 不做真实双客户端联调、跨客户端接管与多端同步（MVP 单客户端；双连接只用于夹具验证，WP23 交付）。
- 不做自动验收、自动重试付款/推送/删除、自动 `finish_work_verification`；不把 `Unverified` 显示成通过。
- 不做设置写盘与主题编辑器（只读展示模型/权限模式；写归 WP23 走 SettingsManager）；不做检查点 UI、文件编辑器、PTY、富媒体预览、迷你窗、全局热键、托盘图标（登记「未接入」，WP23）。
- 不做签名更新与回滚（WP23）；不做 MCP/插件/连接器安装；不做跨机 focus。
- 不新增第三方 Rust crate；不升级任何依赖；不把 tauri 加进根 workspace。
- 不伪造数据、不在测试快照里放真实密钥、不用 `tokio::time::pause()`。

### 与后续 WP 的边界

WP22 交付「可用的 Work 前台 MVP + WP21 v3 协议（传输 `v=1` / 语义 `schema_version=3`）的桌面消费子集 + 可复用视图模型」。MVP 只交付单客户端（一个 host 连接 + 同客户端多窗口）；跨客户端竞争的真实联调归 WP23，MVP 用双连接回放夹具验证 CAS。WP23 在同一协议上升级为桌面 v1（同机多客户端、迷你窗/托盘、文件/检查点/PTY、设置、更新、更多对象入口）；WP24 是 Work v1 的只读消费端，最后接入。WP22 不预支 WP23 的功能，但接口（`HostLink`、schema、视图类型）必须允许 WP23 无破坏扩展。

## 依赖

### 顺序（硬约束）

`WP21（控制面协议） → WP15 / WP22 → WP23 → WP24`

- WP21 先交付协议 v3 的信封、错误码、`ForegroundSnapshot/Delta`、类型化命令与 schema 生成；WP22 只消费，不自创。WP21 未落地时，S0 只锁定桌面消费的 v3 只读子集与渲染约定（`PROTOCOL-WP22.md` 是消费说明，不定义版本/字段/错误码），fixture 与 golden 从 WP21 manifest 派生；子集之外的新需求一律回到 WP21，不另立 v0。
- WP15 是 TUI 计划，不提供回执/证据/验收门的持久化或只读模型（WP21 §3.1.1）；这些领域模型归属 WP-D0、模块 15/16 与模块 02 账本。WP22 的 S3 之后依赖其字段；未落地时 S1/S2 可先跑通 shell、焦点、审批、收件箱，所有未落地对象显示「未接入」。
- **MVP 关键路径后端切片**（S0 出口必须指定负责人与切片编号）：模块 19 审批状态机（9 态、`decision_seq` CAS、绝对 deadline、`approval.*` 事实）、模块 03 `ReturnView`/`FocusResolution`/`FocusMarkerV2` 读模型，底座是模块 02 账本 seq/幂等。未落地时 S4/S6 与 AC26–AC31、AC21 标 `blocked`，解锁条件=对应后端落地 + fixture 回放 + 真实 daemon E2E；不得用 UI 本地状态冒充。
- WP23 依赖 WP22 的 host 进程、`HostLink`、共享视图类型与测试夹具；不得 fork 协议。
- WP24 依赖 WP22/WP23 的只读协议面，最后接入。
- 后端既有依赖：模块 01/02（账本）、03（焦点）、04（注意力）、05/06（PM/计划）、11（预算）、12（CompileReport）、13（事实）、15/16（回执/验收）、19（审批）、27（通知）。本包不要求这些模块全部完成，但模块 19 审批状态机与模块 03 `ReturnView`/`FocusResolution` 必须在 MVP 关键路径上有负责人（见上一条）；其余缺失可被表达为「未接入/未产生」，不得用 UI 默认值补齐。
- 代码依赖：`kiana-rpc-print` 的 `RpcServer`（`rpc_mode.rs:623`，入口 `:1068/:1078`）、`kiana-session-core`（`session_manager::list_all_in`）、`kiana-json`、workspace 已 pin 的 `tokio = "=1.54.1"` 与 `windows-sys = "=0.61.2"`（含 `Win32_System_JobObjects`，`Cargo.toml:156`）。不新增第三方 crate。

### 上游未就绪时的门

S0 出口检查：`PROTOCOL-WP22.md` 评审通过、`--print-schema` golden 与 WP21 manifest 集合相等、三份计划共用的 handshake fixture 字节一致、模块 19/03 后端切片负责人已登记、至少一个真实 session 可快照。未过门不得开始 UI 联调；禁止先用 mock 假装完成（M28）。

## 现状（证据）

- 无桌面：仓库无 `desktop/`、无 `kiana-host`、无 Tauri 依赖；根 workspace 32 个成员（`Cargo.toml:4-35`），尚无 `exclude`。
- RPC 面：`rpc_types.rs:84` 有 33 个类型化命令（`ALL` `:159`），但 `rpc_mode.rs` 实际 39 个 match 臂；6 个 `work.*` 命令在 `:1392-1516` 字符串分发，不在 `RpcCommandType`、不在 `ALL`、不在 `get_commands`（`:1937`）、不在 spec。v2 必须先收口，再谈桌面（审计 #23，宿主现状 §6.4）。
- 事件面：`agent_session/types.rs:154` 有 28 类 `AgentSessionEvent`，没有 work/approval/receipt/fact/budget/inbox/handoff/memory_candidate 事件；审批以 custom entry `kiana.approval.request/decision/execution` 落盘（`approval_broker.rs:25-29`），`fold_approvals` `:218`，`ApprovalView` `:145`。
- 传输：`event_feed.rs:234/356/416` + `daemon.rs:439` 有 seq、重放、SSE/WS、15 s 心跳，但只发布会话事件；没有全局 inbox/unread 模型。
- Work 数据模型：`work_store.rs:899`（`WorkLifecycle`，旧 10 态）、`:980`（`WorkHeader`）；`verify.rs:88`（`WorkVerdict`）、`:110`（`WorkAcceptanceDecision`）。旧 10 态把 Accepted/Rejected 当 Work 状态，与 00-OVERVIEW P0-4（Accepted 是提交级事实）冲突；收口归 WP15/WP21，桌面只按新协议渲染，不得自行折叠成「完成」。
- `/work` 仍是 headless 文本：`panel_commands.rs:81/:95-101/:111/:176`；无 Work 选择器、无 Work 面板、无 `app.work.*` 键位。
- 裸 `finish_work_verification` 存在：`rpc_mode.rs:333`/`:1501`、`panel_commands.rs:284`；桌面不得暴露，由 dispatch 白名单拒绝。
- 并发：`AgentSessionRuntime` 是 `!Send`（`rpc_mode.rs:64-66`）；RpcServer 入口 `:623`，`new_current_thread`/`LocalSet` 装配 `:1068/:1078`。桌面只能在 sidecar 内跑会话。
- 渲染：主屏 line-diff `main_screen.rs:1368`、alt screen `alt_screen.rs:1209`、布局 `layout.rs:202`、16 ms 渲染 `tui.rs:4271`、10 ms pump `tui_renderer.rs:42/:328`；`render_core` 生产只接 `pending_user`，不是桌面依赖。
- 前端：无共享 message catalog、无 Playwright/Vitest 配置、无 `tauri-driver` 集成（`desktop/` 不存在）。`crates/kiana-coding-agent/src/app.rs` 的 `serde_json::to_value(event)`（当前 `:3009`）还有 raw `serde_json` 的 schema 分叉（宿主现状 §6.4），v2 不得复制。
- 结论：MVP 工作量主要在 host 协议与视图投影（S1–S3），UI 是纯消费者；先收口后端，再写界面，否则会做出第二套状态。

## 产品模型与交互契约（本包必须实现的语义）

### 1. 四层完成语义

| 层 | 权威字段 | 取值 | UI 规则 |
|---|---|---|---|
| L1 Run 终态 | run record terminal | Success / Failed / TimedOut / Cancelled / Interrupted | 只描述这次执行，不等于 Work 完成 |
| L2 回执状态 | `ReceiptStatus` | Completed / Partial / Failed / Cancelled / Interrupted | Partial 不升格为完成；缺回执显示「未产生」 |
| L3 判定与门 | `WorkVerdict` + `GateOutcome` | Passed / Failed / Unverified；Accept / Reject / StaySubmitted / Superseded / NeedsManualReconciliation | Unverified 永不显示为通过；StaySubmitted 不是拒绝 |
| L4 Work 生命周期 | `WorkHeader` | Active / Paused / Closed / Abandoned；提交验收事实 Accepted / UserAcceptedUnverified / Rejected | Accepted 只由验收门写；UserAcceptedUnverified 仅用户二次确认；Closed 与 Abandoned 都保留历史 |

规则：四层并列展示，禁止合成单一「完成」；任一缺失渲染为「未产生」并给原因；同一 Work 可有多个 `submission_seq`，验收只对具体提交生效，新提交不继承旧 verdict；迟到结果只归档、不覆盖结论（INV-22），UI 显示 `source_version` / `as_of_seq`；PM 自评永不通过（INV-21）。

### 2. 路由、模式与布局

- 五路由：`/work`（Work 前台列表）、`/work/:work_uid`（工作台）、`/inbox`、`/approvals`、`/settings`。`/` 重定向到最近焦点 Work；无焦点显示「选择或新建 Work」，绝不自动选最近项。
- Simple 模式只保留：对话、收件箱、审批、验收入口、四层状态条；Work 模式追加 Lens、时间线对象、Team、治理。切换模式不改数据与协议，只改入口密度。
- 断点：≥1440 三栏（Work 侧栏 / 主列 ≤880 px / Lens）；1024–1439 两栏；<1024 单栏 + sheet；最小窗口 960×600，再窄显示「窗口过小」与恢复布局按钮。
- Work 切换是一次 `focus.use`，成功后才换视图；失败保留当前视图并解释冲突。发送消息带 `expected_focus_epoch` + `idempotency_key`；点击卡片只是导航或展开，不向模型注入 prompt。
- 单时间线：卡片是投影，不是聊天消息；折叠只影响本地视图，不改变账本。Lens 固定 8 个：概览、计划与合同、Worker、回执、事实与上下文、预算、治理、调试。

### 3. 十五类对象呈现

| # | 对象 | 必须显示 | 禁止 / 未接入降级 |
|---|---|---|---|
| 1 | 四层状态条 | L1–L4 四段 + 缺失层「未产生」+ 原因 | 禁止合成单一「完成」；字段缺失显示「未接入」 |
| 2 | PM 决策卡 | 决策类型/状态、候选与所选、理由、使用的阶梯、预算影响、合同版本 | 原始 packet 只经 WP21 `decisions.list` 分区读展开，不进时间线快照 |
| 3 | 回执卡 | `ReceiptStatus` + 四段（结论 `ConclusionKind`、证据与定位、适用版本、未知与风险）+ `source_version`；字段以模块 15 的 Receipt 12 字段为准 | 不把 worker 自述当事实；结论字段缺失显示「未产生」 |
| 4 | 证据 chip | 四态（已捕获/缺失/已移动/无法核实）、`CaptureStatus`、sha256 前缀（截断 12 hex） | 「无法核实」不得显示为通过；不显示完整路径 |
| 5 | 事实行 | Current / Historical / Unknown、适用版本、冲突提示；stale 可跳到受影响决策 | 不把 Unknown 当失败；不隐藏旧事实 |
| 6 | 验收条 | L3 判定 + GateOutcome + 当前 `submission_seq` + 五个动作（`acceptance.submit/prove/replan/close_or_reconcile/accept_unverified`） | 无 `acceptance.accept/reject` 或 accept/reject 快捷键；`accept_unverified` 必须二次确认 |
| 7 | 收件箱条目 | 原因、Work、需要你做什么、截止、送达/通知状态 | read ≠ ack；不提供「全部通过」 |
| 8 | ReturnView | 四段（目标与当前状态、未完成义务、等你决定、最近结论）+ 适用版本/未读回执/过期事实 | 只读；「进入 Work」是显式 focus，不自动切换 |
| 9 | handoff 一分钟视图 | 五段（状态/严重度、摘要、已完成/未完成、风险与未知、下一步+`do_nothing`）+ `source_version`；字段以模块 04 D6 的 `HandoffPacket` 为准，`evidence`/`assumptions` 按字段携带，不占段 | 无 package 不得接管；缺 `unknowns`/`do_nothing` 或 `done` 无证据即生成失败 |
| 10 | 审批卡/中心 | 时间线内只显示摘要与跳转；中心见 §6 | 卡片内不得直接决策；通知/托盘不得审批 |
| 11 | 记忆候选 | 候选内容、来源、scope、批准后的效果 | 未批准不得生效；不提供直接编辑 |
| 12 | 预算徽标/面板 | `effective_remaining`、reserve/in-flight/settled、0.5/0.8 阈值、降级 0–6、`BudgetBlocked` 原因与动作 | 不显示注意力预算；不用估算值冒充 ledger |
| 13 | CompileReport 行 | 状态（4 态）、纳入/排除计数、失败原因 | 失败时明确「未发送模型请求」；不只显示「编译失败」 |
| 14 | Sub-PM 树 | 角色、depth=1、`TeamDecision`/派发理由、预算、回执抽屉 | 子 Work ≠ 子 Run；点击子 Work 不切焦点，只开抽屉 |
| 15 | 通知/送达 | `DeliveryLevel`、Seen/Dismissed/Acted 三个独立事实、去重键 | 通知不携带 approve/reject；未读数不得由通知推导 |

### 4. 焦点、多端与注意力

- 焦点租约：`focus_epoch` + `owner_client_id`，服务端 TTL 10 分钟、客户端每 60 s 续租；获取/切换必须带 `expected_focus_epoch`，CAS 失败返回当前持有者与时间，绝不抢占。`FocusResolution` 四值 None / Applied / Required / RepairRequired 各有独立界面。
- 一个 Work 同时只有一个焦点；无焦点时显示选择器，不自动选最近项；子 Work 在 MVP 中不作为焦点候选，只能从父 Work 的 Team 抽屉打开。
- MVP 单客户端（一个 host 连接 + 同客户端多窗口共享焦点）。跨客户端竞争、显式接管与失败方提示属于 WP23；MVP 只在协议回放/单元层用两个连接夹具验证 CAS 与冲突文案，不做真实双客户端联调。
- 注意力 claim：TTL 60 s、每 20 s 续租 `claim_epoch`；竞争响应被拒并显示当前持有者，不覆盖、不静默排队。
- 通知 ack：以 `(id, fact)` 为键 first-wins；Seen/Dismissed/Acted 互相独立，重复 ack 幂等。
- 收件箱 read 与 ack 是按条目的两个动作；ack 不改变 Work 状态，read 不代表同意；通知已读不推导收件箱已读。

### 5. 收件箱、ReturnView 与三套 ack

- 收件箱是账本投影，不是新表：合并键 `(work_uid, reason_code, source_event_id)`；排序：安全 > 阻塞 > 澄清 > 截止 > 建议 > 摘要；同一合并键只出现一次，计数按未读条目。
- 四类条目按契约 §1.1 `InboxItem`；本包不重定义枚举，只消费 `kind` 与文案键/参数（UI 边界映射）。迟到结果以迟到徽标插入，不改变焦点、不弹强提醒。
- 三套 ack 语义互不派生：① `InboxItem` 的 read / ack（逐条）；② `ReadReceipt`（每轮阅读回执）；③ `Notification` 的 Seen / Dismissed / Acted（逐通知、逐事实）。任何一套都不得用来计算另一套。
- 收件箱空态分「没有待办」与「有 0 条未读但 3 条已完成」两种文案；不把「空」画成「全部完成」。
- 断连或过期时收件箱只读并显示 `as_of_seq`；恢复后从快照重建，不本地补条目。

### 6. 审批中心

- 绑定字段固定 16 个，wire 以 WP21 §6.9 的 `ApprovalBinding` 为唯一口径：`approval_id`、`work_uid`、`run_id`、`tool_call_id`、`attempt`、`owner_epoch`、`tool_fingerprint`、`args_digest`、`resource_scope_digest`、`policy_hash`、`policy_seq`、`grant_id`、`principal_id`、`agent_chain`、`binding_version`、`request_digest`。`tool`/`prompt`/`reason`/`deadline_at_ms` 属于请求/展示层字段，不占绑定；UI 只显示摘要，不改写绑定。
- 9 态各自文案：Pending、ApprovedPendingExecution、Executing、Executed、Failed、OutcomeUnknown、Denied、Expired、Invalidated。状态只由 host 推送，UI 不推测「大概执行完了」。
- TTL：以服务端 `deadline_at_ms` 绝对时间为准，持久化默认 10 分钟、可配 1–60；客户端按本地时钟与 `deadline_at_ms` 计算剩余时间并显示，时钟偏差 ±5 分钟内只提示不阻断；到期自动只读、不可再决定，需重新发起新审批（新 `approval_id`）。
- 冲突：`decision_seq` CAS，第一写入胜出；失败方显示「已由 <client> 于 <time> 决定为 <decision>」并可刷新，绝不覆盖；同一审批重复点击只发一次（按钮在请求中禁用并显示进度）。
- 完整 payload：审批中心内滚动展示全文，不截断、不折叠成一行；`args` 只经 `detail.read kind=approval` 的一次性响应交给当前窗口渲染，显示 `args_digest`；长文本自动换行，复制走系统剪贴板。
- 安全默认：打开时焦点在 Deny（wire 决策值 `deny`，领域 `DecisionKind::Denied`）；`allow_once` 不落 grant、无需 scope；`allow_always` 必须显式选择 scope（`session|local|project`，对应模块 19 `ApprovalScope` 的 Session/Local/Project）并显示 TTL，禁止默认勾选；高风险工具二次确认。批量只经 `approval.decide_batch` 且仅允许 `deny`，需列出每条 id 再确认并逐项报告冲突；批量通过不存在。
- StandingGrant：只对精确 tool + scope 生效，显示有效期与撤销入口；不得显示成「永远允许一切」。
- Pause 与审批分离：暂停是 `run.pause`、恢复是 `run.resume`（WP21 §6.8），在安全点生效，工具执行中不可暂停；暂停不是拒绝，拒绝也不是暂停。
- 审批 ≠ 验收：审批页顶部固定一行「此处只决定是否允许这次执行，不代表验收通过」。
- 秘密：`args` 可能含 secret，只允许交给 UI 渲染；不得写进 `AgentSessionEvent`、日志、stderr、`host://event`、崩溃报告或测试快照；审计只存 `args_digest`。stderr 只允许打印 `decision`/`scope` 字面量（如 `allow_once`、`project`）。

### 7. 验收、事实与治理

- 五个验收动作以 WP21 §6.10 与契约 §2.5 为唯一口径：`acceptance.submit`（提交验收，UI 语义是「提交」不是「通过」）、`acceptance.prove`（补充证据）、`acceptance.replan`（重规划，新修订需重审批）、`acceptance.close_or_reconcile`（关闭/人工对账，需确认并写 detail）、`acceptance.accept_unverified`（接受未核实，仅用户、二次确认并显示「这不是已验证通过」）。不存在 `acceptance.accept`、`acceptance.reject`、`acceptance.request_evidence`，也没有「通过/拒绝」客户端按钮：`Verdict=Passed/Failed` 只由验收门写。要求补证/要求修改走 `review.request_evidence` / `review.request_change`；Work 关闭/归档走 `work.archive` 或 `acceptance.close_or_reconcile`，没有 `work.close/abandon` 命令。
- 验收动作只提交到门：UI 带 `acceptance_key`、`expected_revision`/`expected_owner_epoch` 做 CAS；冲突返回 WP21 `E_CONFLICT` + `reason=acceptance_conflict` + `data.current`，刷新后不重放旧决定。门返回 `StaySubmitted` 时显示「仍在提交中」，不是失败。
- 事实三态：Current（当前有效）、Historical（历史，带被替代版本）、Unknown（无法核实）；过期事实影响决策时，在验收前显示「有 N 条事实已过期」并要求勾选「我已知悉」，但客户端不得硬阻断，最终由服务端门决定。
- 记忆候选必须经 `memory.candidate.promote` / `memory.candidate.discard` 才生效；候选卡显示来源、scope、批准后的效果；discard 需理由。计划变更走不可变 `graph_rev` CAS，不提供拖拽直接改账本。
- 所有治理动作显示 `source_version` 与 `as_of_seq`；无法判断时显示「未知」，不猜。

### 8. 空、错、断连与恢复

- 五个空态，各有唯一主行动：无 Work（新建或导入）、无焦点（选择/新建）、Lens 无对象（回概览）、收件箱空（回 Work）、审批空（回 Work）。文案不把「空」说成「全部完成」。
- 结构化 `UiError` 固定 8 字段（snake_case，WP21 §6.12）：`state`、`reason`、`message_key`、`message_args`、`doc_url`、`trace_id`、`retry_after_ms`、`suggested_action`；禁止只显示「出错了」。`trace_id` 可复制，日志按 id 关联；不显示堆栈。
- 断连：顶部横幅「只读，最后同步 seq=N」；发送框、审批、验收、ack 全部禁用；不本地排队、不自动重放、不本地补洞；恢复后整页快照重建，并提示期间可能已过期的审批与事实。
- sidecar 状态机：Starting → Ready → Degraded → Restarting → Failed。启动 ≤45 s；健康检查 100 ms；单请求 2 s；失败输出保留 16 KiB；重启退避 250/500/1000 ms ×3，仍失败进 Failed，显示「查看日志 / 重启 host / 退出」；stop 幂等，5 s 未退则杀进程组，不留孤儿。
- 渲染进程崩溃：主进程检测后重载 WebView，重新拉快照；未提交草稿从 sessionStorage 恢复但绝不自动发送；已提交动作按 `idempotency_key` 去重，不重复执行。
- 结果未知：`OutcomeUnknown`（审批/执行）、`NeedsManualReconciliation`（Work 提交）、`Failed`（Run）三个命名空间分别显示，不合并成一个「出错了」。恢复卡列出动作及其效果类别（可逆/不可逆/仅记录），不可逆动作二次确认；不自动重试付款/推送/删除；迟到结果只追加归档徽标，不覆盖现有结论。

### 9. 无障碍与国际化

- 键盘：核心任务全部可键盘完成；焦点可见（3:1 对比）；提供跳转到主内容；无 hover-only 操作；快捷键在输入法与多语言下不冲突。
- 审批与「接受未核实」用 `role=alertdialog` + `aria-modal`，打开即焦点入内并锁定，Esc 只关闭非破坏性操作，关闭后焦点回到触发元素。
- live region：阻塞/审批用 assertive，回执/收件箱用 polite；500 ms 内合并播报，避免刷屏；每条播报含对象与动作，不只播「已更新」。
- 不只靠颜色：状态同时有图标、文字与图案；通过/拒绝/未核实三态在灰度下仍可区分；对比度达 WCAG AA（正文 4.5:1），支持 200% 缩放与 320 px 重排；尊重 `prefers-reduced-motion`，无 >3 Hz 闪烁。
- 文案：用户动词优先（「通过这次提交」），治理页可用对象术语；风险文案说明原因、范围、是否可逆；错误以 `code` + `data` 传输，文案键/参数由 UI 按 `code`/`reason` 映射，不在协议里传本地化句子。
- locale 优先级：用户显式设置 > 环境（`LC_ALL`/`LC_MESSAGES`/`LANG`）> 系统 > `en`；MVP 交付 zh-CN 与 en，其他 zh 变体回退 zh-CN 并标注；切换是原子的，不出现半中半英，不要求重启。
- 所有文案走 typed key，禁止字符串拼接与运行时模板注入；数字/日期/货币用 `Intl` 显示，不用 kiana-json 的数字格式；伪本地化 +30% 长度不截断关键控件。

### 10. 性能预算

| 指标 | 预算 | 测量口径 |
|---|---|---|
| 主窗冷启动 | ≤1.5 s；缓存热启 ≤500 ms | 进程启动 → 首帧可交互（非白屏）；参考机 4 核/集显 |
| 快照首屏 | 200 个 Work ≤300 ms | host 发出 snapshot → React 首帧完成；骨架屏不计入 |
| 增量合并 | p95 ≤16 ms/帧 | 1000 条 delta/秒压力下最长帧 |
| 输入回显 | ≤50 ms | keydown → 字符上屏 |
| 长列表 | 虚拟滚动阈值 200 条/页，每页 100 | 10k 消息滚动 p95 帧 ≤16 ms，长任务 ≤50 ms |
| 大对象 | diff >2 MiB 只显示摘要；图片 ≤20 MiB；PDF ≤50 页 | 超限给出「在系统中打开 / 下载」而非卡死 |
| 空闲 | CPU ≤5%，内存 ≤300 MB | 主窗可见、无动画、5 分钟采样中位数 |
| Lens 切换 | ≤100 ms | 点击到新面板首帧 |

超标时的「精简模式」：关闭富媒体预览、虚拟滚动预取与动画，仅保留文本与关键卡片；显示原因与设置入口，禁止静默降级。性能门禁在 nightly 参考机跑 20 次取 p95，不阻塞每个 PR，但阻塞 release；回归 >10% 必须解释。

### 11. 安全与秘密

- 窗口：主窗最小能力集；capability 按窗口白名单，渲染进程无 Node、无任意 shell；所有 Tauri command 在 Rust 侧重新校验 `work_uid`/`approval_id`/`decision_seq`/窗口身份，不信任前端参数；不提供通用 invoke 代理。
- CSP：无 remote origin、无 `unsafe-eval`、无 inline script；`connect-src` 只允许 Tauri IPC；`img-src` 只允许 self/data/blob；生产禁用 devtools。CSP 字符串在配置中单点定义并有 golden 快照。
- token：每次启动 32 随机字节，经环境变量交给 host，在 `hello` 的 result 中逐字节比对；不进 argv、不进渲染进程、不进 URL、不进日志；不匹配立即退出并记审计。
- 进程：sidecar 独立进程组（Unix `process_group(0)`；Windows Job Object + `CREATE_NO_WINDOW`，复用 workspace 已 pin 的 `windows-sys 0.61.2`），不做提权；stdout 单行上限 8 MiB，超限杀进程；stderr 滚动 8 MiB × 3 并脱敏；退出/崩溃清理进程组。
- 秘密：审批 `args` 只给 UI 渲染；不进 `AgentSessionEvent`、日志、stderr、`host://event`、崩溃报告、诊断导出、测试快照；审计只存 `args_digest`。stderr 只打印 `decision`/`scope` 字面量。测试固定用 `sk-SECRET-DO-NOT-LEAK` 做负向断言。
- 文件：MVP 只读打开证据路径，必须过 workspace jail 与路径规范化；不写用户文件、不执行证据内容。外部链接只允许 http/https，交系统浏览器，不在应用内打开任意 URL。
- 缓存：本地只存窗口尺寸/位置、最近 Work、最后焦点、`desktop.json` 版本；不缓存消息正文、审批 args、回执证据内容；退出可清除。
- 深链：MVP 只校验 scheme/host/参数白名单并记录，非法只提示、不导航；合法深链也不预选、不调用 `focus.use`（打开/预选归 WP23）。任何阶段都绝不直接执行决定或发送消息。
- 更新：MVP 不实现自动更新；WP23 必须签名校验 + 回滚，禁止未签名二进制进入安装包。

## 宿主协议与架构

### 进程与线程模型

- Tauri 主进程（Rust，多线程）只负责窗口、能力校验、sidecar 监管与 `HostLink`；它不构造 `AgentSessionRuntime`。
- 每个应用一个 `kiana-host` sidecar（单实例，`SessionWriterLease` 跨进程保证 Busy）；host 内用 `new_current_thread` + `LocalSet` 跑 `RpcServer`（`rpc_mode.rs:623`，入口 `:1068/:1078`），`AgentSessionRuntime` 的 `!Send` 状态全部留在该线程。
- 取消沿调用链用 `CancellationToken` 显式传递；请求、审批、验收、停止都接受取消；禁止轮询或超时冒充取消。
- 渲染进程只经 Tauri IPC 与主进程说话，永不直接连 host；host 的 stdout 是协议唯一出口，日志只进文件与 stderr（脱敏）。

### 线格式与握手（WP21 v3 为唯一口径）

- stdio JSONL：UTF-8、一行一个 JSON、LF 结尾、不 pretty、不允许 NaN/Infinity；每行 ≤8 MiB；全部走 `kiana-json`（含握手、命令、响应、快照、`desktop.json`），禁止裸 `serde_json` 落盘或上线。
- 版本双段固定：传输 `v = 1`，语义 `schema_version = 3`。不设「协议 v0/v2」等第三个版本号；WP22 只消费 WP21 v3。
- 父进程生成 32 随机字节 token，经环境变量 `KIANA_HOST_TOKEN` 交给 host；host 在收到首个 `hello` 前 stdout 输出 0 字节。父进程发出第一帧（键序由 schema 固定）：

```json
{"v":1,"schema_version":3,"kind":"command","id":"c-1","method":"hello","params":{"protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"desktop","locale":"zh-CN"},"features":["foreground.v3","detail.read","approval.cas"],"token":null}}
```

- host 返回 `hello` result：`protocol`、`protocol_schema`、`server{name,version,build}`、`identity{client_id,principal_id,tenant_id,purpose,expires_at_ms}`、`capabilities[]`、`features[]`、`locale`、`limits`、`server_time_ms`、`last_seq`、`ack_watermark`、`legacy_projection`。token 与父进程环境变量逐字节相等；不匹配 → `E_TOKEN_INVALID` 并退出，不进 argv/日志/渲染进程。
- 缺 `protocol_schema` 或 `max < 3` → WP21 legacy 投影（MVP 桌面客户端不启用；仅 fixture 覆盖）；`min > 3` → `E_PROTOCOL_VERSION` + `data{supported:{min:3,max:3}}` 后关闭；重复 `hello` → `E_ALREADY_INITIALIZED`。
- 三份计划（WP15/WP22/WP23）共用同一 handshake fixture/golden（`fixtures/protocol/handshake.jsonl`），不得各自定义首行或版本字段。

### 快照与增量（WP21 v3 的桌面只读子集）

- 首事件必须是 `foreground.snapshot`：`{schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, work_views, incomplete}`。`focus` 是必填 `FocusResolution` 对象；无焦点必须是 `{"resolution":"none"}`，不得为 null。`candidates` 只含可成为焦点的 Work（MVP 不含子 Work）；`work_views` 每项是 `WorkForegroundView`，固定 11 字段：`work_uid`、`header_revision`、`lifecycle`、`run_terminal`、`last_receipt_status`、`acceptance`、`budget_summary`、`attention_summary`、`timeline_cursor`、`as_of_seq`、`incomplete`。
- 之后是 `foreground.delta`：`{from_seq, to_seq, events[]}`，事件固定 5 类：`focus_changed`、`entry_appended`、`inbox_added`、`inbox_read`、`receipt_status_changed`。审批状态变化由 `entry_appended`（审批 custom entry）触发按需 `detail.read`，本包不新增第六类事件；若 WP21 增类型，按契约登记后使用。
- 洞规则：`from_seq != last_seq`、单批 >500 事件、单批 >1 MiB、或收到未知且必需的事件 → 整页重取 snapshot；禁止本地填洞、禁止猜测缺失事件。重取期间保留当前视图为只读并显示「同步中」。
- 所有 UI 写操作带 `idempotency_key`（客户端生成 UUID）与必要的 `expected_focus_epoch`/`decision_seq`/`submission_seq`；host 返回最新版本，客户端只应用服务端结果，不做乐观写。
- 会话恢复：同一 host 内切换 Work 只改焦点，不新建 session；冷启动按 `desktop.json` 最近焦点尝试恢复，失败则显示选择器，不静默新建。

### 命令面（WP21 v3 子集，全部类型化）

- `session.prompt {session_id?, text, attachments[], expected_focus_epoch, idempotency_key}`（WP21 方法名，不用 `prompt.submit`）；`expected_focus_epoch` 必填，发送前必须已持有匹配的焦点租约，无焦点不发。
- `focus.use {work_uid, expected_focus_epoch}`、`focus.renew {expected_focus_epoch}`、`focus.release {expected_focus_epoch}`；`owner_client_id` 由服务端按连接填写。
- `work.command {work_uid, command, payload, expected_revision?, expected_owner_epoch?, expected_graph_rev?+graph_hash?, acceptance_key?, idempotency_key}`。`command` 只能取 WP21 §6.8 封闭枚举 31 条中的 MVP 子集：`plan.approve`、`plan.reject`、`acceptance.submit`、`acceptance.prove`、`acceptance.replan`、`acceptance.close_or_reconcile`、`acceptance.accept_unverified`、`review.continue`、`review.request_evidence`、`review.request_change`、`review.replan`、`run.pause`、`run.resume`、`run.cancel`、`run.steer`、`work.archive`、`memory.candidate.promote`、`memory.candidate.discard`。表外名（含 `acceptance.accept/reject/request_evidence`、`contract.approve/clarify`、`work.close/abandon`、`run.set_control`、`memory_candidate.*`）→ `E_METHOD_NOT_FOUND`；旧方法名 `work.verify/accept/reject` → `E_DEPRECATED_METHOD` + `replaced_by`；MVP 未开放的枚举项 → `E_NOT_IMPLEMENTED` 并标只读。三者都不落账本。
- `approval.decide {approval_id, decision_seq, decision, scope?, reason?}`，`decision ∈ {allow_once, allow_always, deny}`（WP21 §6.8 唯一 wire 字面量；`deny` ↔ `DecisionKind::Denied`，UI 文案「拒绝」显式映射；旧 `ApprovalDecision::Reject` 仅作内部枚举，出 wire 一律 `deny`），`scope?` 仅在 `allow_always` 时必填，取值 `{session, local, project}`（领域 `ApprovalScope` Session/Local/Project）。`approval.decide_batch {items[{approval_id, decision_seq}], reason}` 仅允许 `deny`，逐项报告冲突，不得静默部分成功；不引入 `reject` 第二字面量。
- `inbox.read {ids}`、`inbox.ack {ids}`、`notify.ack {id, fact}`（`fact ∈ {seen, dismissed, acted}`）、`attention.claim {request_id}`、`attention.response {request_id, claim_epoch, outcome, answer?}`。
- `detail.read {kind, id, view?, limit?, cursor?, as_of_seq?}`：`kind` 白名单与 WP21 §6.7 完全相同 10 类：`return_view|handoff|approval|evidence|plan_diff|fact|budget|compile_report|audit|receipt`。MVP 可对未落地对象显示「未接入」，但不得自减种类；`pm_packet`/`inbox_item` 不是合法 kind（PM packet 走 `decisions.list`，收件箱条目走 `inbox.list`）。
- 设置只读页的数据来自 `hello` result 的 `capabilities/features` 与 `desktop.json`；MVP 不写 `settings.json`。`host.status`/`host.restart`/`logs.tail`/`schema.get` 不是线上协议方法，归 Tauri 主进程的监管能力（见 §Tauri IPC）；`evidence.open` 也不是协议方法，证据预览走 `detail.read kind=evidence`，系统打开由 Tauri 主进程在 jail 校验后执行。
- 命令表与 `get_commands`、spec、`RpcCommandType`/`ALL`、`as_str`、dispatch、测试六处必须同步；新增命令先过 WP21，禁止字符串分发黑户（宿主现状 §8.5）。

### 稳定错误码（WP21 独占注册表）

- 错误码只引用 WP21 `protocol/manifest.json` 的 `errors` 封闭注册表，本包不定义、不复制第二套。WP22 使用的子集：`E_TOKEN_INVALID`、`E_PROTOCOL_VERSION`、`E_ALREADY_INITIALIZED`、`E_UNSUPPORTED_SCHEMA`、`E_METHOD_NOT_FOUND`、`E_DEPRECATED_METHOD`、`E_INVALID_PARAMS`、`E_LINE_TOO_LONG`、`E_CAPABILITY_DENIED`、`E_NOT_FOUND`、`E_CONFLICT`、`E_RESYNC_REQUIRED`、`E_STALE_CLAIM`、`E_IDEMPOTENCY_MISMATCH`、`E_IDEMPOTENCY_EXPIRED`、`E_HANDOFF_INCOMPLETE`、`E_FOCUS_REPAIR_REQUIRED`、`E_NOT_IMPLEMENTED`、`E_TIMEOUT`、`E_SESSION_BUSY`、`E_BUSY`、`E_BACKPRESSURE`。
- 领域原因只写 `error.reason`（如 `acceptance_conflict`、`focus_lease_expired`、`idempotency_key_mismatch`），不新增 code、不复用 HTTP 状态；UI 的 `UiError.state/reason` 由错误帧映射到 `message_key`，`retry_after_ms` 取错误帧，客户端不得自造字符串。
- 传输层码→语义码映射、错误集合与枚举由 WP21 generation 脚本产出；Rust 与 TS 同源，AC03 断言集合相等。新增 code 必须改 WP21 manifest + 契约表 + fixture，再重新生成。

### Tauri IPC（全部类型化，无通用代理）

按动作拆分的类型化命令，每个有固定参数 schema、由 Rust 类型生成 TS；**不提供** `desktop_send(commandJson)` 或 `invoke('exec', …)` 之类的通用代理：

`host_status()`、`host_restart()`、`desktop_logs_tail(limit)`、`desktop_open_logs()`、`desktop_window(action)`、`desktop_config_get(key)`、`desktop_config_set(key, value)`、`submit_prompt(text, expected_focus_epoch, idempotency_key)`、`focus_use(work_uid, expected_focus_epoch)`、`work_command(work_uid, command, payload, expected_revision, expected_owner_epoch, expected_graph_rev, graph_hash, acceptance_key, idempotency_key)`、`approval_decide(approval_id, decision_seq, decision, scope?, reason?)`、`approval_decide_batch(items, reason)`、`inbox_read(ids)`、`inbox_ack(ids)`、`notify_ack(id, fact)`、`attention_claim(request_id)`、`attention_response(request_id, claim_epoch, outcome, answer)`、`detail_read(kind, id, view, limit, cursor, as_of_seq)`、`evidence_open(evidence_id)`。

Rust 侧二次校验：命令名必须在 WP21 封闭枚举/方法表内、参数按类型校验、窗口 capability 按矩阵授权；未授权或越窗口命令返回 `E_CAPABILITY_DENIED`，host 收到 0 字节。`desktop_config_set` 只写 `desktop.json` 白名单键（窗口位置/尺寸、最近 Work、最后焦点），绝不写 `settings.json`。事件仅 `host://snapshot`、`host://delta`、`host://status`、`host://error`、`app://deep-link`、`app://locale`。

### 单一 schema 与生成

`kiana-host --print-schema` 用 kiana-json 输出 `{schema_version, types[]}`（schema 文档版本，非线协议字段），`insta` golden 固定字节；`desktop/scripts/gen-types.mjs` 生成 `ui/src/api/schema.ts` 并提交；CI 比对 `git diff --exit-code`，漂移即失败。Rust 类型定义在 `kiana-session-core/src/work_protocol.rs` 与 host protocol，TS 禁止手写重复枚举（用 lint 脚本扫描）。

### sidecar 监管参数

启动 ≤45 s；健康检查 100 ms；单请求 2 s；失败输出保留 16 KiB；重启退避 250/500/1000 ms，最多 3 次；正常关闭先发取消、5 s 未退则杀进程组；stderr 滚动 8 MiB × 3 且脱敏；`stop` 幂等。命令与事件严格 FIFO，单写者；host 不接受渲染进程直连。

## 工作项与切片

顺序即依赖；S0 未过门不得开始 S2 联调。估算按 1 人全职，不含 WP21/WP15/模块 19/03 后端切片工时。

| 切片 | 内容 | 主要产出 | 估算 | 出口条件 |
|---|---|---|---|---|
| S0 协议门 | 锁定 WP21 v3 桌面消费子集、fixtures/golden（从 WP21 manifest 派生）、gen-types、模块 19/03 后端切片负责人 | `PROTOCOL-WP22.md`、`kiana-host --print-schema`、`desktop/ui/tests/fixtures/protocol/` | 2 人日 | 评审通过；错误码/命令集合与 WP21 相等；handshake fixture 三份计划共用；真实 session 可生成 snapshot；`git diff` 生成物稳定 |
| S1 shell 与 host 骨架 | sidecar 进程组/握手/健康/退避/日志、Tauri 空壳、类型化 IPC（§Tauri IPC）、`--smoke` | `kiana-host`、`kiana-desktop-core`、`desktop/` 可启动空窗 | 4 人日 | 启动-退出 100 次无孤儿；`--smoke` 退出码正确；CI 不拉 webkit |
| S2 只读前台 | snapshot/delta、焦点、Work 列表、ReturnView、四层头、desktop.json v1 | `/work`、`/work/:uid` 只读可用 | 4 人日 | 真实 daemon 显示 ≥3 个 Work；断连只读 |
| S3 对象接入 | 回执、证据、事实、验收条只读、`detail.read`、`evidence_open`、对象矩阵 | 十五类对象登记，≥9 类已接入 | 5 人日 | 矩阵脚本 15/15 有行；未接入项有阶段与链接 |
| S4 写路径与审批 | `session.prompt`、`work.command`（WP21 枚举子集）、审批中心、`approval.decide`/`decide_batch`、焦点写 | 审批→执行→回执 E2E | 5 人日 | 双连接回放夹具第一写入胜出（真实双客户端归 WP23）；秘密负向通过 |
| S5 收件箱与注意力 | inbox read/ack、notify ack、attention claim、排序与冲突文案 | `/inbox` 可用，侧栏计数正确 | 3 人日 | 合并键去重；三套 ack 不派生 |
| S6 验收闭环 | 五动作（`submit/prove/replan/close_or_reconcile/accept_unverified`）、CAS、二次确认、`work.archive` | 验收条可写，门决定回显 | 3 人日 | 提交→门判定、补充证据、接受未核实三条 E2E |
| S7 恢复与加固 | 五空态、UiError、断连、sidecar 崩溃、renderer 崩溃、结果未知、租约续期 | 故障注入套件 | 3 人日 | 断网/杀进程/重载全部有确定界面 |
| S8 性能与 a11y/i18n | 虚拟滚动、perf 标记、精简模式、键盘、live region、locale | 性能基线、a11y 报告 | 3 人日 | G 组 AC 达标 |
| S9 打包 | 三平台产物、stage sidecar、安装包、CI 矩阵、文档 | release 工件 + BUILD 文档 | 3 人日 | 三平台安装后 `--smoke` 通过 |
| S10 收口 | 全量测试、快照审阅、已知缺口、PR 描述 | 可合并 PR | 2 人日 | 全部 AC 通过；无 `*.snap.new` 提交 |

并行：S1 可与 WP21 并行；S2/S3 依赖 S0；S4/S6 依赖模块 19 审批与模块 15/16 门接口（未落地则相关 AC 标 blocked）；S8 可与 S7 并行。关键路径 S0→S1→S3→S4→S6→S7→S10，约 30 人日；含打包与缓冲约 37 人日。

## 验收条件

### 公共约定

- 单 crate：`cargo nextest run -p kiana-host -E 'test(<子串>)'`、`cargo nextest run -p kiana-desktop-core -E 'test(<子串>)'`；workspace 级仅跑 `-p kiana-host -p kiana-desktop-core -p kiana-session-core`。
- 进程级 E2E 只放 `crates/kiana-coding-agent/tests/desktop_e2e.rs`，复用 `product_e2e.rs` 的 `MockProvider`/`Workspace`/`RpcProcess`（`desktop_e2e.rs` 内复制必要夹具，`env_clear` + 显式变量）；mock 提示词用 `E2E-APPROVAL-ALLOW/DENY`、`E2E-WRITE-INSIDE`、`E2E-READ-INSIDE`、`E2E-NESTED`；环境变量 `KIANA_RPC_PERMISSION_CARDS`、`KIANA_RPC_PERMISSION_CARD_TIMEOUT_MS`、`KIANA_DESKTOP_HOST_BIN`、`KIANA_DESKTOP_LOG_DIR`。
- 快照：`insta::assert_snapshot!`，提交 `*.snap`，不提交 `*.snap.new`；快照内禁止真实密钥，统一用 `sk-SECRET-DO-NOT-LEAK` 且只出现在负向夹具。
- 协议回放：`desktop/ui/tests/fixtures/protocol/*.jsonl` 同时被 Rust `fixtures_replay` 与 Vitest `protocol-replay.test.ts` 读取；任何一端改字段必须两端同改。
- Playwright：`cd desktop/ui && npm ci && npx playwright test`；固定字体 `Noto Sans CJK SC`、固定时区/时钟、关闭动画；截图矩阵 1440×900、1024×768、960×600、200% 缩放。`tauri-driver`/`WebKitWebDriver` 在 CI 的可用性 `[未核实]`；若不可用，S1 必须给出替代（协议回放 + 组件测试 + 人工清单签字），不得谎报自动化覆盖。
- 时间：禁止 `tokio::time::pause()`/`advance()`（根 `tokio = "=1.54.1"` 无 `test-util`）；单测注入 `Clock`/`Sleeper` trait，进程测试用真实 ≤1 s 等待（总时长 ≤10 s）。
- 性能：参考机 4 核/8 GB/集显；`KIANA_DESKTOP_PERF=1` 写 perf 日志；每项 20 次取 p95；nightly 跑，release 前必须达标。
- 每条 AC 的 flaky 判定：同命令连跑 3 次全过；出现一次失败即不算通过。

#### WP22-AC01 握手、token 与版本

- `host` 在收到首个 `hello` 前 stdout 输出 0 字节；第一帧为 WP21 `hello` 命令：`{"method":"hello","params":{"protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"desktop"},"features":[...],"token":null}}`；成功结果含 `protocol`/`protocol_schema`/`server`/`identity`/`capabilities`/`last_seq`/`ack_watermark`。帧恒为传输 `v=1` + 语义 `schema_version=3`；线格式中不得出现 `schemaVersion` 字段、`协议 v0` 或 `协议 v2` 命名。
- token 由父进程经环境变量传入并与 host 比对；不匹配或首帧超时 >45 s → 杀进程组并退出（`E_TOKEN_INVALID`）。`protocol_schema.max<3` → `legacy_projection:true`（MVP 不启用）；`min>3` → `E_PROTOCOL_VERSION` + `data{supported:{min:3,max:3}}` 后关闭；重复 `hello` → `E_ALREADY_INITIALIZED`。
- **验证**：`cargo nextest run -p kiana-host -E 'test(handshake_contract)'`、`-p kiana-desktop-core -E 'test(token_isolation)'`、`-p kiana-coding-agent -E 'test(desktop_sidecar_lifecycle)'`；WP15/WP22/WP23 共用 `fixtures/protocol/handshake.jsonl`。阈值：首帧 golden 字节一致；100 次启动中 token 出现在 argv/日志/渲染进程存储的次数为 0；错误 token 在 1 s 内退出；版本四例（3、max<3、min>3、重复）100% 匹配。

#### WP22-AC02 JSONL 帧与 kiana-json

- 每行一个合法 JSON，LF 结尾，UTF-8，无 pretty；单行 >8 MiB 立即终止；握手、命令、响应、快照、`desktop.json` 全部经 `kiana-json`。
- **验证**：`cargo nextest run -p kiana-host -E 'test(wire_frames)'`、`-p kiana-desktop-core -E 'test(schema_golden)'`；静态检查 `rg 'serde_json::to_(string|vec)' crates/kiana-host crates/kiana-desktop-core` 只允许 `to_value` 等中间用途。阈值：50 条协议夹具逐字节一致；8 MiB+1 的用例 100% 终止且不落半行。

#### WP22-AC03 信封、版本与未知状态

- 请求/响应/事件都带 `v=1`、`schema_version=3` 与关联 id；未知事件类型可忽略但必须推进 `watermark_seq`；未知枚举不得映射成成功态，必须显示 `unsupported_state` 与原始 code；未知字段丢弃但记录诊断计数。错误码集合、`reason` 与传输层映射全部来自 WP21 `protocol/manifest.json` 的 `errors` 注册表；WP22 的 Rust 常量、TS union 与 WP21 集合相等；领域原因只出现在 `reason`，不得新增 code。
- **验证**：`cargo nextest run -p kiana-host -E 'test(envelope_contract)'`、`-p kiana-host -E 'test(error_code_matrix)'`、`-p kiana-desktop-core -E 'test(unknown_state_not_success)'`；`desktop/scripts/gen-types.mjs --check`。阈值：12 个版本/未知用例 100% 符合；错误码集合相等 100%；未知 code 显示 `unsupported_state`、映射成功 0 次；把未知枚举映射为 Passed/Completed 的用例为 0。

#### WP22-AC04 快照与增量

- 首事件必须是 `foreground.snapshot`；后续 `foreground.delta` 的 `from_seq` 必须等于本地 `last_seq`；只接受 5 类事件；应用后 `last_seq == to_seq`。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(delta_apply)'`；Vitest `protocol-replay.test.ts` 使用同一夹具。阈值：夹具 100% 重放成功；`last_seq` 误差 0。

#### WP22-AC05 洞检测与整页重取

- `from_seq != last_seq`、单批 >500 事件、单批 >1 MiB、或收到无法安全跳过的未知事件时，必须重取 snapshot；禁止本地填洞或猜测。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(delta_gap_refetch)'`。阈值：501 事件与 1 MiB+1 两用例均触发 snapshot 1 次、应用 delta 0 次；UI 最终 `last_seq` 等于新快照 `watermark_seq`。

#### WP22-AC06 写操作幂等

- 所有写命令带 `idempotency_key`；同 key 同参数重复提交返回同一结果，不产生第二条账本记录；同 key 不同参数返回 `E_IDEMPOTENCY_MISMATCH`（`reason=idempotency_key_mismatch`），不执行第二次。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(idempotency)'`、`-p kiana-coding-agent -E 'test(desktop_work_chain)'`。阈值：100 个并发重复请求只产生 1 条账本记录；冲突参数 100% 拒绝。

#### WP22-AC07 命令表单一来源

- `RpcCommandType`/`ALL`/`as_str`/dispatch/`get_commands`/spec/测试七处一致；不允许再有字符串分发的 `work.*` 黑户；桌面新增命令全部在表中。
- **验证**：`cargo nextest run -p kiana-rpc-print -E 'test(command_table_sync)'`、`-p kiana-host -E 'test(work_commands_typed)'`；`rg '"work\.' crates/kiana-rpc-print/src/rpc_mode.rs` 无字符串分发残留。阈值：drift 检查 0 条；33 个旧命令 + 新增命令全部可枚举。

#### WP22-AC08 会话单写者

- 同一 session 启动第二个 host 必须得到 `session_busy` 并退出，不写账本；第一个 host 继续正常服务；释放后可再启动。
- **验证**：`cargo nextest run -p kiana-coding-agent -E 'test(session_single_writer)'`。阈值：第二个进程 ≤2 s 退出且退出码稳定；第一个进程后续命令成功率 100%；并发 20 轮无账本损坏。

#### WP22-AC09 焦点租约 CAS

- 协议回放/单元层用两个连接夹具、同一 `expected_focus_epoch` 竞争 `focus.use`，只允许一个成功；失败方收到当前 `owner_client_id` 与时间；任何路径都不得静默覆盖。MVP 端到端只有一个客户端；真实双客户端联调归 WP23。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(focus_lease_cas)'`（双连接夹具）、`-p kiana-coding-agent -E 'test(desktop_focus_conflict)'`。阈值：100 轮中每轮恰好 1 个成功；覆盖写入 0 次；真实双进程用例不在本包。

#### WP22-AC10 无焦点不自动选

- 快照 `focus.resolution="none"` 时显示选择/新建界面；不得自动选最近 Work；MVP 候选不含子 Work。深链在 MVP 只做校验：非法只提示不导航；合法也不预选、不导航、不调用 `focus.use`（打开/预选归 WP23）。
- **验证**：Playwright `focus.spec.ts` + `cargo nextest run -p kiana-desktop-core -E 'test(focus_required_not_autoselect)'`。阈值：自动设置焦点 0 次；子 Work 出现在候选中 0 次；合法与非法深链触发的 `focus.use` 与导航均为 0 次。

#### WP22-AC11 焦点过期与续租

- 租约 TTL 10 分钟，每 60 s 续租；到期后写操作返回 `E_CONFLICT` + `reason=focus_lease_expired`，界面显示只读横幅与「申请接管」；注入 `Clock` 验证边界，不使用真实等待。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(focus_lease_expiry)'`。阈值：599 s 仍可写、600 s 起只读，100% 确定；续租失败 3 次后进入只读且提示一次。

#### WP22-AC12 收件箱投影、去重与排序

- 合并键 `(work_uid, reason_code, source_event_id)` 去重；排序为安全 > 阻塞 > 澄清 > 截止 > 建议 > 摘要；迟到结果以徽标插入，不改变焦点。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(inbox_projection)'`；Vitest `inbox.test.ts`。阈值：120 条夹具去重后数量精确；顺序逐项一致；插入迟到结果后 `focus` 与 `last_seq` 不变。

#### WP22-AC13 read 与 ack 分离

- `inbox.read` 只改未读计数；`inbox.ack` 只标记该条已处理；两者都不改 Work 状态；ack 不代表同意，read 不代表已读回执。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(inbox_ack_separation)'`。阈值：read-only、ack-only、先 read 后 ack、先 ack 后 read 四种组合状态都符合契约；Work 状态变化 0 次。

#### WP22-AC14 通知三事实

- 通知 Seen/Dismissed/Acted 以 `(id, fact)` first-wins，互相独立；重复 ack 幂等；通知已读不推导收件箱已读。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(notification_ack)'`。阈值：三事实独立性矩阵 100% 通过；重复 ack 100 次后状态不变；收件箱未读计数不被通知影响。

#### WP22-AC15 注意力 claim

- claim TTL 60 s、每 20 s 续租 `claim_epoch`；竞争响应被拒并显示当前持有者；过期 claim 的响应无效；claim 不是审批。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(attention_claim)'`。阈值：双端同时响应 100 轮每轮仅 1 个被接受；过期后响应 100% 拒绝；claim 记录不产生 `ApprovalStatus` 变化。

#### WP22-AC16 四层状态条

- 四个层各自渲染，缺失层显示「未产生」+ 原因；不存在单一「完成/Completed」状态；`Unverified` 不得带通过色调。
- **验证**：Vitest `four_layers.test.tsx` + Playwright `workbench.spec.ts`。阈值：4 种缺失组合与 3 种 Verdict 的矩阵快照逐字节通过；DOM 中无 `data-status="done"` 的单一徽标；`Unverified` 带 `data-tone="pass"` 的次数为 0。

#### WP22-AC17 回执卡与证据 chip

- 显示 `ReceiptStatus` + 四段（结论 `ConclusionKind`、证据与定位、适用版本、未知与风险）+ `source_version`；字段以模块 15 的 Receipt 12 字段与 WP21 `receipts.list/get` 的 `Receipt` 为准；证据 chip 四态（已捕获/缺失/已移动/无法核实）、`CaptureStatus`、12 hex sha 前缀；缺字段渲染「未产生」，不把 worker 叙述升级为事实。
- **验证**：Vitest `receipt_card.test.tsx` + Rust `receipt_projection`；Playwright 截图。阈值：10 个回执夹具四段齐全率 100%；缺字段用例 100% 显示「未产生」；sha 前缀长度恒为 12。

#### WP22-AC18 证据只读下钻

- `detail.read kind=evidence` 返回证据预览（Text/Diff/Image/Pdf/TooLarge/Unsupported）但不推进 `watermark_seq`；缺失/移动/无法核实分别给原因；界面只显示 basename，不泄露完整路径；Tauri `evidence_open` 仅在 jail 校验后调系统打开，不是 host 协议方法。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(evidence_detail_readonly)'`；Playwright `evidence.spec.ts`。阈值：读前后 `last_seq` 相同；写命令调用 0 次；快照中本机绝对路径出现 0 次；越界路径 100% 拒绝。

#### WP22-AC19 事实三态

- Current / Historical（带被替代版本）/ Unknown；Unknown 不得显示为失败；事实过期影响决策时显示「有 N 条已过期」，勾选知悉后仍可提交验收（最终由门决定）。
- **验证**：Vitest `facts.test.tsx`；Playwright `facts.spec.ts`。阈值：3×3 状态矩阵 100% 快照通过；Unknown 被渲染成 failed 的次数 0；过期提示出现后未勾选不能提交、勾选后可提交，两条路径各 1 个用例。

#### WP22-AC20 验收条与五个动作

- 显示 L3 判定 + GateOutcome + 当前 `submission_seq`；五个动作与 WP21 §6.10 一一对应：`acceptance.submit`（提交，不是通过）、`acceptance.prove`（补充证据）、`acceptance.replan`（重规划）、`acceptance.close_or_reconcile`（关闭/人工对账，需确认）、`acceptance.accept_unverified`（接受未核实，二次确认并显示「这不是已验证通过」）；要求补证/修改由 `review.request_evidence`/`review.request_change` 提供，不占验收五动作；不存在 `acceptance.accept/reject` 按钮与快捷键。
- **验证**：Playwright `acceptance.spec.ts`；Vitest `acceptance_bar.test.tsx`。阈值：五动作 5/5 可键盘操作且命令名逐字匹配 WP21；未二次确认的 `accept_unverified` 请求 0 次；`acceptance.accept/reject` 请求 0 次；无提交时按钮 100% 禁用。

#### WP22-AC21 验收 CAS 与冲突

- 协议回放/单元层用两个连接夹具对同一 `submission_seq`（`acceptance_key`）同时提交/接受未核实，只有一个决定被门接受；失败方收到 `E_CONFLICT` + `reason=acceptance_conflict` + `data.current`，刷新后显示服务端结果；UI 不本地置为通过，不重放旧决定。MVP 端到端单客户端，真实双客户端归 WP23。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(acceptance_cas)'`、`-p kiana-coding-agent -E 'test(desktop_acceptance_chain)'`。阈值：100 轮每轮仅 1 个权威决定；UI 在服务端确认前显示 Passed 的次数为 0。

#### WP22-AC22 不存在裸验收命令

- 桌面 `work.command.command` 的 Rust 枚举、TS union 与 WP21 §6.8 封闭枚举 31 条**集合相等**；任何非枚举名（含 `acceptance.accept`、`acceptance.reject`、`acceptance.request_evidence`、`contract.*`、`work.close`、`work.abandon`、`run.set_control`、`memory_candidate.approve/reject`）必须返回 `E_METHOD_NOT_FOUND` 且不落账本；旧方法名 `work.verify/work.accept/work.reject/finish_work_verification` 返回 `E_DEPRECATED_METHOD` + `replaced_by`，同样 0 写入。
- **验证**：`cargo nextest run -p kiana-host -E 'test(work_command_closed_enum)'`、`-p kiana-host -E 'test(no_bare_acceptance_commands)'`；`desktop/scripts/gen-types.mjs --check`；静态扫描 `rg 'acceptance\.(accept|reject|request_evidence)|contract\.(approve|clarify)|work\.(close|abandon)|run\.set_control|memory_candidate\.' crates/kiana-host/src desktop/ui/src` 仅测试负例可命中。阈值：31/31 集合相等；非法命令拒绝率 100%；账本新增 0 条；产品代码命中 0。

#### WP22-AC23 PM 决策卡

- 按契约的 7 个决策状态渲染；显示所选动作、理由、使用的阶梯、预算影响、合同版本；原始 packet 只经 WP21 `decisions.list` 分区读展开，不进快照；只有「等待用户」状态出现可执行按钮。
- **验证**：Vitest `pm_decision.test.tsx`；Playwright `workbench.spec.ts`。阈值：7/7 状态快照通过；`foreground.snapshot` 中不出现 `raw_packet` 字段；非等待用户状态下动作可用数为 0。

#### WP22-AC24 预算与 CompileReport

- 预算显示 `effective_remaining`、reserve/in-flight/settled、0.5/0.8 阈值、降级 0–6 级、`BudgetBlocked` 原因与动作；CompileReport 显示 4 态、纳入/排除计数；失败时明确「未发送模型请求」。
- **验证**：Vitest `budget.test.tsx` + `compile_report.test.tsx`；Playwright 截图。阈值：7 个降级级别 7/7 快照；失败文案逐字匹配；界面出现「注意力预算」字段 0 次。

#### WP22-AC25 Sub-PM 树与 handoff

- Sub-PM 显示 depth=1、角色、`TeamDecision`/派发理由、预算、回执抽屉；子 Work ≠ 子 Run；点击树节点不改变焦点。handoff 一分钟视图五段固定为状态/严重度、摘要、已完成/未完成、风险与未知、下一步+`do_nothing`；字段以模块 04 D6 的 `HandoffPacket` 为准（`evidence`/`assumptions`/`source_version` 按字段携带，不占段）；缺 `unknowns`/`do_nothing` 或 `done` 无证据时生成失败，缺段或空摘要时「继续」禁用。
- **验证**：Vitest `sub_pm_tree.test.tsx` + `handoff.test.tsx`；Playwright `team.spec.ts`。阈值：五段齐全 5/5；点击树后 `focus.use` 调用 0 次；不完整 handoff 的继续按钮可用次数 0。

#### WP22-AC26 审批绑定与 9 态

- 审批详情必须含且仅含 WP21 §6.9 的 16 个 `ApprovalBinding` 字段（键序固定）；`ApprovalRequest`/`ApprovalDisplay` 的展示字段另列，不混入绑定；9 个状态各有独立文案；状态只来自 host，UI 不推断。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(approval_binding_golden)'`；Vitest `approval_states.test.tsx`。阈值：16 字段 wire golden 逐字节一致；9/9 状态快照通过；前端自造状态 0 个。

#### WP22-AC27 TTL 与时钟偏差

- 以服务端 `deadline_at_ms` 为准；默认 600 s、可配 1–60 分钟；剩余时间按客户端时钟计算，±5 分钟偏差只提示；到期只读、不可再决定，重开新审批必须新 `approval_id`。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(approval_ttl)'`（注入 `Clock`）；Playwright `approval.spec.ts`。阈值：599 s 可决定、600 s 起不可决定，边界 100% 确定；过期后成功决定 0 次；复用旧 id 成功 0 次。

#### WP22-AC28 decision_seq 第一写入胜出

- 协议回放/单元层用两个连接夹具同时决定，`decision_seq` CAS 只允许一个成功；失败方看到「已由 <client> 于 <time> 决定为 <decision>」，可刷新；任何路径不覆盖已写入决定。MVP 端到端单客户端，真实双客户端归 WP23。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(approval_cas)'`、`-p kiana-coding-agent -E 'test(desktop_approval_chain)'`。阈值：100 轮每轮 1 个成功；覆盖写入 0 次；失败方文案包含持有者与时间，100% 匹配。

#### WP22-AC29 安全默认、批量与通知隔离

- 打开审批时焦点在 Deny（wire `deny`）；`allow_always` 必须显式选 `session|local|project`；高风险工具二次确认；批量只经 `approval.decide_batch` 且仅 `deny`，需列出 id 并逐项报告冲突；通知、托盘、迷你窗无批准/拒绝动作；UI「拒绝」文案与 wire `deny` 显式映射（领域 `DecisionKind::Denied`）。
- **验证**：Playwright `approval.spec.ts`（键盘打开、Tab 顺序、批量对话框）；静态扫描托盘/通知模板；`cargo nextest run -p kiana-host -E 'test(approval_batch_deny_only)'`。阈值：初始 `activeElement` 为 Deny 100%；批量通过入口 0 个；`allow_always` 未选 scope 成功 0 次；通知模板中 decide 动作 0 个。

#### WP22-AC30 暂停与审批分离

- 暂停走 `run.pause`、恢复走 `run.resume`，在安全点生效；工具执行中返回「将在安全点暂停」；暂停不改变审批状态，拒绝也不触发暂停；恢复必须显式。
- **验证**：`cargo nextest run -p kiana-coding-agent -E 'test(run_control_pause)'`。阈值：执行中暂停不中断工具的用例通过；`ApprovalStatus` 变化 0 次；恢复前自动继续执行 0 次。

#### WP22-AC31 审批 args 秘密隔离

- `args` 只允许经 `detail.read kind=approval` 的一次性响应交给当前窗口渲染；不得进入 `AgentSessionEvent`、快照/增量、日志、stderr、`host://event`、诊断导出、崩溃报告、测试快照；审计只存 `args_digest`；stderr 的审批输出只允许 `decision`/`scope` 字面量。
- **验证**：`cargo nextest run -p kiana-desktop-core -E 'test(secret_redaction)'`、`-p kiana-coding-agent -E 'test(desktop_secret_chain)'`；收集日志、快照、诊断包、事件 dump，`rg 'sk-SECRET-DO-NOT-LEAK'`。阈值：上述产物命中 0（仅负向夹具源文件允许 1 处）；stderr 中非 `decision`/`scope` 字面量的审批输出 0 行。

#### WP22-AC32 五个空态

- 无 Work、无焦点、Lens 无对象、收件箱空、审批空各有独立文案与唯一主行动；空态不得说成「全部完成」。
- **验证**：Playwright `empty_states.spec.ts`；Vitest 快照。阈值：5/5 状态各有截图与可点击主行动；「全部完成/All done」出现在空态的次数 0。

#### WP22-AC33 结构化 UiError

- 每个错误按 `UiError` 八字段渲染：`state`、`reason`、`message_key`、`message_args`、`doc_url`、`trace_id`、`retry_after_ms`、`suggested_action`；领域原因由 `state + reason` 映射到 `message_key`，不显示裸 reason 句子；提供复制 `trace_id`；不显示堆栈；不出现裸「出错了」；`actions[]`/`severity` 只是客户端按 `message_key` 渲染的派生，不是协议字段。
- **验证**：Vitest `ui_error.test.tsx`；Playwright `errors.spec.ts`。阈值：12 个错误夹具 12/12 渲染 8 字段；复制按钮可用；裸错误文案 0 次。

#### WP22-AC34 断连只读与恢复

- host 不可达时显示「只读，最后同步 seq=N」；发送、审批、验收、ack 全部禁用；不本地排队、不自动重放；恢复后整页快照，`last_seq` 单调不回退；期间过期审批明确标记。
- **验证**：`cargo nextest run -p kiana-coding-agent -E 'test(desktop_disconnect_recovery)'`；Vitest `disconnect.test.tsx`。阈值：断连期间写命令 0 次；恢复后快照 1 次；过期审批误显示 Pending 0 次。

#### WP22-AC35 sidecar 崩溃与退避

- 连续杀死 host：重启退避 250/500/1000 ms，3 次后进入 Failed；Failed 显示查日志/重启/退出；进程组无孤儿；stop 幂等；`SessionWriterLease` 释放后可重启。
- **验证**：`cargo nextest run -p kiana-coding-agent -E 'test(desktop_sidecar_lifecycle)'`（真实短等待，总时长 ≤10 s）。阈值：退避实测在标称 ±20%；孤儿进程 0；连续 stop 2 次退出码均为 0；重启成功 100%。

#### WP22-AC36 渲染进程重载与草稿

- WebView 重载后自动重取快照；sessionStorage 草稿恢复但绝不自动发送；已提交动作凭 `idempotency_key` 去重；未确认的审批回到 Pending 展示而不是本地判定。
- **验证**：Playwright `reload.spec.ts`（`page.reload()`）+ `cargo nextest run -p kiana-desktop-core -E 'test(reload_state)'`。阈值：重载后快照请求 1 次；自动发送 0 次；重复动作账本新增 0 条。

#### WP22-AC37 结果未知与迟到结果

- `OutcomeUnknown`（审批/执行）、`NeedsManualReconciliation`（Work 提交）、`Failed`（Run）三个命名空间分别呈现，不合并；恢复动作标注可逆/不可逆/仅记录，不可逆二次确认；不自动重试付款/推送/删除；迟到结果只追加归档徽标，不覆盖现有结论。
- **验证**：Vitest `unknown_outcomes.test.tsx`；Playwright `recovery.spec.ts`；Rust `late_result_archive`。阈值：三命名空间在 DOM 中可区分 100%；不可逆动作未确认执行 0 次；迟到结果覆盖旧结论 0 次。

#### WP22-AC38 键盘与 alertdialog

- 6 个核心任务（找 Work、切焦点、读回执、审批、验收、ack 收件箱）可全键盘完成；审批/接受未核实为 `alertdialog` + `aria-modal`，焦点锁定、Esc 只关非破坏性、关闭后焦点归还；焦点可见，无 hover-only 操作。
- **验证**：Playwright `a11y-keyboard.spec.ts` + `@axe-core/playwright`；人工清单 1 份。阈值：6/6 任务仅键盘完成；五路由 axe critical=0、serious=0；焦点丢失 0 次。

#### WP22-AC39 live region、颜色与缩放

- assertive 用于阻塞/审批、polite 用于回执/收件箱，500 ms 内合并；状态不只靠颜色；200% 缩放与 320 px 重排可用；正文对比度 ≥4.5:1；尊重 reduced-motion；无 >3 Hz 闪烁。
- **验证**：Playwright `a11y-visual.spec.ts`（灰度截图 + 200% 截图）+ axe。阈值：灰度下三态可区分 100%；200% 下核心控件不重叠、不截断；color-contrast violation 0。

#### WP22-AC40 国际化与文案键

- locale 优先级为显式设置 > 环境 > 系统 > en；MVP 交付 zh-CN/en；切换原子、无需重启；全部文案 typed key，协议只传 `message_key`+`message_args`；伪本地化 +30% 不截断主控件。
- **验证**：Vitest `i18n.test.ts`；Playwright `locale.spec.ts`。阈值：中英 key 覆盖率 100%；切换后旧语言文案残留 0 处；伪本地化后主按钮溢出 0 个；协议中出现自然语言句子 0 处。

#### WP22-AC41 启动、首屏与输入回显

- 冷启动 ≤1.5 s、热启 ≤500 ms；200 个 Work 的快照首屏 ≤300 ms；输入回显 ≤50 ms。
- **验证**：`KIANA_DESKTOP_PERF=1` 的 Playwright `perf.spec.ts` + `desktop/scripts/perf-report.mjs`。阈值：参考机 20 次 p95 全部达标；宽限仅允许 5% 单次离群且 p95 仍达标。

#### WP22-AC42 增量、长列表与大对象

- 1000 条 delta/秒下合并 p95 ≤16 ms；10k 消息滚动 p95 帧 ≤16 ms、长任务 ≤50 ms；虚拟滚动阈值 200 条/页、每页 100；diff >2 MiB 只显示摘要；图片 >20 MiB、PDF >50 页不内嵌。
- **验证**：Playwright `perf-scroll.spec.ts` + Vitest `virtual_list.test.tsx`。阈值：帧预算 p95 达标；10k 消息 DOM 节点数 ≤2 页 ×100 + 固定开销；超限对象内嵌次数 0。

#### WP22-AC43 空闲、内存、Lens 与精简模式

- 主窗可见空闲 CPU ≤5%、内存 ≤300 MB；Lens 切换 ≤100 ms；任何预算超标触发精简模式并显示原因与设置入口，禁止静默降级。
- **验证**：nightly `perf-nightly`（参考机 20 次 p95）；Playwright 强制降级用例。阈值：CPU/内存/Lens 三项达标；精简模式触发后仍可审批/验收/发消息；静默降级 0 次。

#### WP22-AC44 根 workspace 与 IPC 契约

- 根 workspace 32 → 34 个成员（`kiana-host`、`kiana-desktop-core`），并加 `exclude = ["desktop"]`；根依赖图无 tauri；新增 crate 只用 workspace 已 pin 依赖，不新增第三方 crate、不升级版本；根 `cargo check --workspace --all-targets` 不需要 webkit2gtk；桌面独立 workspace 用 `--manifest-path` 构建。Tauri IPC 全部类型化、与 §「Tauri IPC」清单逐条一致，无 `desktop_send`/通用 invoke 代理；未知或越窗口命令返回 `E_CAPABILITY_DENIED` 且 host 0 字节。
- **验证**：`desktop/scripts/check-root-workspace.sh`（`cargo metadata` 断言）；`cargo test --manifest-path desktop/Cargo.toml -p kiana-desktop-shell -E 'test(ipc_contract)'`（含负例）；`cargo check --workspace --all-targets`。阈值：成员数 34；根 metadata 中 tauri 包 0 个；新第三方直接依赖 0 个；IPC 命令清单集合相等、负例 100% 拒绝。

#### WP22-AC45 硬约束

- host 入口必须是 `new_current_thread` + `LocalSet`（源码断言 + 运行时顺序测试）；取消用 `CancellationToken` 并在测试中可观测；新 crate 禁止 `tokio::time::pause`/`advance`；`HostLink`/`SidecarSupervisor` 编译期 `Send`；`unsafe` 只允许集中在 Windows 进程组封装并有单测；`cargo fmt --check` 通过，clippy `-D warnings` 通过。
- **验证**：`cargo nextest run -p kiana-host -E 'test(localset_entry)'`、`-p kiana-desktop-core -E 'test(cancellation)'`；`rg 'tokio::time::(pause|advance)' crates desktop`；`cargo fmt --check -p kiana-host -p kiana-desktop-core`；`cargo clippy -p kiana-host -p kiana-desktop-core -- -D warnings`。阈值：上述检查 0 违规；取消用例在 100 ms 内停止且不提交结果。

#### WP22-AC46 三平台打包与 smoke

- macOS（aarch64/x86_64）、Windows x64、Linux x64 各产出安装包；sidecar 按目标三元组 stage 到资源目录；`--smoke` 必须在 `tauri::Builder` 之前跑通；安装后启动、加载体检、`headless-smoke` 全部通过。
- **验证**：CI `desktop-package` 矩阵 + `desktop/scripts/smoke.sh`。阈值：3/3 平台安装后 smoke 退出码 0；sidecar 缺失时安装包构建失败而不是静默；根 CI 不需要 webkit2gtk。

#### WP22-AC47 安全面

- CSP 无 remote origin、无 `unsafe-eval`、无 inline script，`connect-src` 只允许 IPC；capability 按窗口白名单；渲染进程无 Node/任意 shell；深链只校验、不预选、不执行；证据路径过 jail；本地缓存不含消息正文/审批 args；release 禁用 devtools。
- **验证**：`cargo test --manifest-path desktop/Cargo.toml -E 'test(security_contract)'`；Playwright `security.spec.ts`；Rust `deep_link_validate`。阈值：remote 请求被阻断 100%；越权/未知 Tauri 命令 100% 返回 `E_CAPABILITY_DENIED` 且 host 0 字节；深链预选/执行/发送均为 0 次；缓存敏感字段 0 个。

#### WP22-AC48 测试与交付纪律

- 测试不联网（`KIANA_OFFLINE=1`）；不使用 `tokio::time::pause`；快照不含真实密钥；`*.snap.new` 不提交；对象矩阵 15/15 有登记；README/BUILD/PROTOCOL-WP22 三份文档存在；PR 描述列出「未接入」与已知缺口；同一 AC 命令连跑 3 次全过。
- **验证**：`desktop/scripts/check-gates.sh`（rg + insta 未审阅检查 + 文档存在性）；人工审阅对象矩阵。阈值：违规 0；3 次重跑通过率 100%；未登记对象 0 个。

## 测试矩阵

| 层 | 覆盖 | 入口/命令 | 频率 |
|---|---|---|---|
| Rust 单元/契约 | 握手、帧、CAS、投影、TTL、脱敏、幂等 | `cargo nextest run -p kiana-host -p kiana-desktop-core -p kiana-session-core` | 每 PR |
| 协议回放 | 快照/增量/洞/未知态/错误码 | Rust `fixtures_replay` + Vitest `protocol-replay.test.ts`，同一 `fixtures/protocol/*.jsonl` | 每 PR |
| 组件（Vitest） | 十五类对象、空/错/未知、a11y 语义 | `cd desktop/ui && npm test` | 每 PR |
| Playwright | 五路由、焦点、审批、验收、断连、键盘、截图矩阵 | `npx playwright test`（Linux xvfb） | 每 PR；macOS/Windows nightly |
| 进程 E2E | 审批→执行→回执、验收、断连、崩溃、单写者 | `cargo nextest run -p kiana-coding-agent -E 'test(desktop_)'` | Linux 每 PR；三平台 nightly |
| 性能 | 启动、首屏、帧、滚动、空闲、精简模式 | `KIANA_DESKTOP_PERF=1` + `perf-nightly` | nightly / release 前 |
| a11y | axe + 灰度/200% 截图 + 人工键盘清单 | `a11y-*.spec.ts` + checklist | 每 PR 子集；release 全量 |
| 打包 | 三平台安装、sidecar stage、smoke | CI `desktop-package` 矩阵 | release |
| 安全扫描 | 秘密、路径、CSP、深链、capability | `desktop/scripts/check-gates.sh` | 每 PR |

## 风险

| # | 风险 | 影响 | 缓解 |
|---|---|---|---|
| 1 | WP21/WP15 延期或字段未定 | 桌面阻塞或做第二套状态 | S0 门禁；锁定 v3 只读子集与 WP21 fixture；模块 19/03 切片标 blocked；缺失显示「未接入」，禁止 mock |
| 2 | 审批 args 泄密 | 安全事故 | AC31 全链路负向；审计仅 digest；日志/快照/诊断脱敏 |
| 3 | 多端竞争覆盖决定 | 错误审批/验收 | 全部 CAS + 100 轮双连接回放；真实双客户端归 WP23；UI 只显示服务端结果 |
| 4 | 旧 Work 语义回流（WorkGraph、裸 accept） | 产品回到起点 | 审计映射 + AC22 集合相等/负例双闸；PR 模板检查 |
| 5 | WebView 差异（WebKitGTK/WKWebView/WebView2） | 布局/输入/焦点问题 | 固定字体与时区、截图矩阵、三平台 smoke；已知差异登记 |
| 6 | `tauri-driver`/WebKitWebDriver 不可用 | 自动化覆盖缺口 | 协议回放 + 组件测试 + 人工清单；[未核实] 项在 S1 澄清 |
| 7 | Windows 进程组/Job Object 行为差异 | host 孤儿或杀不干净 | 复用 `windows-sys` JobObjects；三平台进程测试；stop 幂等 |
| 8 | 性能预算在低端机不达标 | 体验差 | 精简模式、虚拟滚动、diff 摘要；nightly 回归 >10% 即拦 |
| 9 | 范围蔓延到 WP23（文件/PTY/设置/更新） | 延期 | 明确非目标；接口预留但功能不做 |
| 10 | 旧 `WorkLifecycle` 10 态与 P0-4 冲突 | 显示错误「已接受」 | 桌面只渲染新协议；后端未迁移时显示「未接入」；WP15 负责迁移 |
| 11 | 测试二进制与磁盘压力 | CI 失败/占满磁盘 | 只跑相关 crate；沿用 `[profile.test] debug=0`；不跑全 workspace |
| 12 | 依赖违规（tauri 进根、升级、新第三方） | 破坏门禁 | AC44 metadata 断言 + CI；desktop 独立 workspace 精确 pin |

## 开放问题

| # | 问题 | 当前处理 | 状态 |
|---|---|---|---|
| 1 | `tauri-driver`/`WebKitWebDriver` 在 CI 的可用性 | 公共约定已给协议回放 + 组件 + 人工清单的替代；S1 首日验证 | `[未核实]` |
| 2 | Linux WebKitGTK 的 CJK 字体、输入法、拖拽行为 | 固定字体与时区；三平台 smoke；人工清单覆盖 IME | `[未核实]` |
| 3 | Windows 下 Tauri 主进程 + Job Object + 子进程树的实际行为 | 复用 `windows-sys` JobObjects；真机进程测试；stop 幂等 | `[未核实]` |
| 4 | `evidence_open` 是否允许调系统默认程序 | 按只读打开设计；安全评审否决则降级为「复制 basename」，AC18 同步调整 | 待评审 |
| 5 | 共享视图类型落点 | 已定：`crates/kiana-session-core/src/work_protocol.rs`（WP21 §2.1 唯一来源），删除 `work_view.rs` 方案；若确需拆 `kiana-work-protocol`，必须先改 WP21 §5 与 ARCHITECTURE §5，再动工 | 已定 |
| 6 | 旧 `WorkLifecycle` 10 态迁移到 P0-4 的排期 | 由 WP15 负责；桌面只认新协议字段，缺失显示「未接入」 | 待 WP15 |
| 7 | 验收/审批各类 TTL 的精确数值 | 本版只固定审批默认 10 分钟、可配 1–60（模块 19 D7）；其余以契约与模块 16/19 正文为准，S0 对照登记，不臆造 | S0 核对 |
| 8 | 审批 `scope` 取值 | 已定：Session/Local/Project（wire `session|local|project`，取自模块 19 `ApprovalScope`；WP21 只有可选 `scope?` 字段）；新增值必须由 WP21 加 schema 与 UI 文案 | 已定 |
| 9 | Tauri 精确版本 | 桌面调研记录 2.12.7；S1 在 `desktop/Cargo.toml` 精确 pin 并提交 lockfile；不触碰根依赖 | `[未核实]` 版本号 |
| 10 | Wayland/macOS 全屏下的多窗口焦点与租约表现 | 真机手工清单 + 焦点冲突测试；不在 MVP 承诺跨屏一致 | `[未核实]` |
| 11 | 模块 19 审批状态机与模块 03 `ReturnView` 切片的负责人 | S0 出口前登记；未落地时 AC26–AC31/AC21 标 blocked，不得用 UI 状态补齐 | S0 决定 |

## 参考来源

| 来源 | 用途 | 阅读程度 |
|---|---|---|
| `/tmp/kplan/work-design/00-OVERVIEW.md` | 四分离、P0-4/P0-8、INV、WP 边界与评测 | 全文 |
| `/tmp/kplan/work-design/modules/31-desktop-work-interaction.md` | 桌面 IA、15 对象、窗口、协议、性能、测试 | 全文 |
| `/tmp/kplan/work-design/modules/30-tui-work-interaction.md` | 双端一致与四层语义对照 | 标题/决策编号 |
| `/tmp/kplan/work-design/modules/01..29` | 契约、账本、焦点、注意力、PM、计划、预算、编译、事实、回执、验收、审批、通知 | 仅核对决策标题与编号；实施前读相关正文 |
| `/tmp/kplan/wf-ui/ui-contract.md` | 对象/操作目录、R/M 编号、字段与状态 | 全文 |
| `/tmp/kplan/wf-ui/audit-desktop.md` | 30 行替换表、保留清单、缺口 | 全文 |
| `/tmp/kplan/wf-ui/code-tui-host.md` | 仓库锚点、现有 RPC/Work/事件、必须新增 | 全文 |
| `/tmp/kplan/feature-gap/24-desktop-gui.md` | 桌面能力缺口与产品选型 | 全文 |
| `/tmp/kplan/plan/WP22-desktop-mvp.md` | 旧工程资产、协议 v0、测试约定 | 全文（未修改） |
| `/tmp/kplan/plan/v2/WP21-control-plane-protocol.v2.md` | 协议版本、hello、封闭命令枚举、错误码、`detail.read`、审批 CAS | 全文 |
| `/tmp/kplan/plan/v2/WP23-desktop-v1.v2.md` | v1 边界、多客户端归属 | 全文 |

仓库锚点均来自当前工作树（行号为当前快照，定位以文件+符号为准）：`Cargo.toml:4-35`（32 成员）、`:156`（`windows-sys=0.61.2` 含 JobObjects）；`crates/kiana-rpc-print/src/rpc_mode.rs:64-66/623/1068/1078/1392-1516/1937`；`rpc_types.rs:84/159`；`crates/kiana-session/src/agent_session/types.rs:154`；`approval_broker.rs:25-29/145/218`；`work_store.rs:899/980`；`verify.rs:88/110`；`panel_commands.rs:81/95-101/111/176`；`event_feed.rs:234/356/416`；`daemon.rs:439`；`app.rs` 的 `serde_json::to_value(event)`（当前 `:3009`）；`tui.rs:4271`；`tui_renderer.rs:42/328`；`crates/kiana-env/src/sys/windows.rs:59-63/646/662-690`。

外部参考项目（opencode、qwen、ClaudeCode、codex、goose 等）的逐文件对照记录在模块 31 §3/§14；本版未重新打开这些文件，因此不在这里引用具体行号或结论。`[未核实]` 项必须在对应切片出口前关闭或显式降级。

> 冲突处理顺序：`00-OVERVIEW` > 契约 > WP21 > 本文件 > 旧 WP22。任何与本文件不一致的实现，必须先在 `docs/implementation/kiana-desktop/PROTOCOL-WP22.md` 记录差异并获得 WP21/WP15 评审，不得静默偏离。

