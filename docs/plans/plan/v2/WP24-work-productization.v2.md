# WP24 Work 产品化 v2：工作台交互面（TUI/Desktop）产品化验收 + 只读端（CLI/审计/worktree/托管配置）

> 执行者：codex（gpt-6.2-sol）。除特别注明外，路径均相对 `/home/ctyun/code/kiana`。
> 本计划只允许改代码与本文档列出的 Markdown；不得用 `cargo fmt` 修改文件（只能 `--check`）。
> 权威来源：`docs/implementation/kiana-v1/ADR-015-KIANA-NATIVE-PI-EXIT.md`、`docs/implementation/kiana-v1/ADR-016-PORT-COMPLETE-OWN-PRODUCT.md`、`docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md`。交互面设计权威为 `/tmp/kplan/work-design/modules/30-tui-work-interaction.md`（下称「30」）与 `31-desktop-work-interaction.md`（下称「31」）；对象/规则权威为 `/tmp/kplan/wf-ui/ui-contract.md`（下称「契约」，引用 R/M 编号）。行号取自当前工作树；标注 `unverified` 的条目不作为验收依据。
> v2 定位：按 `00-OVERVIEW.md` 裁决，本计划认证「Work v1 只读消费端 + 工作台交互面机制」；AC41-AC44/AC50/AC51 属 Work v3 全链认证，一律标 `deferred`，不计入本计划通过，解锁条件见「认证边界」；Work v3 的模式认证归 WP-D3/D6，本计划不作为 Work v3 认证依据。本文件取代原 `WP24-work-productization.md`（原文件保留为历史，不修改）。

## v2 变更说明

> 只修订与交互面相关的部分；CLI、审计、worktree、托管配置、CI 等与交互面正交的工程判定沿用原计划。每条给出处置、理由与出处（审计 `/tmp/kplan/wf-ui/audit-work.md` §号、模块 D 编号、契约 R/M 编号）。

| # | 处置 | 条目 | 理由（出处） |
|---|---|---|---|
| 1 | 删除 | 原目标 1「`/work` 面板第一版只读：列表/详情/r/Esc」与 AC07-AC10 | 旧面板没有 PM 决策、回执、事实陈旧、验收三态、收件箱/ReturnView、交接包、预算、记忆候选、Sub-PM、CompileReport（审计 §3）；30 D1-D3/D3A 要求 15 类对象矩阵与入口矩阵 |
| 2 | 删除 | 「不做新的审批交互」「审批卡/批量审批归 WP12」 | 30 D6 定义审批卡 TTL 10min、`decision_seq` CAS、9 态、批量只允许拒绝；31 D9 同；契约 M24。旧计划以 accept/reject 按钮为交互中心，正是被否定的 WorkGraph 形态 |
| 3 | 删除 | 裸 `/work accept` 与 `/work reject`，以及「accept/reject 语义保持现状」 | 30 §7 不提供裸 accept、删除裸 reject；验收走 submit→Verdict→GateOutcome（R2/R70），受理只经 acceptance close/reconcile；`work_api.rs:115-141` 裸旁路必须封（R73/M18/G7） |
| 4 | 替换 | 原 AC07-AC10（只读面板/空错载/代际 guard） | 改为 AC07 工作台骨架与四层状态带、AC08 焦点 A→B→A 与 ReturnView、AC09 对象全覆盖、AC10 审批卡与 CAS（30 D2/D5/D7；31 D6/D10） |
| 5 | 替换 | 现状表「TUI 只有 headless `/work` 文本」单行 | 增补 30 §11.1 G1-G11 与 31 §11.1：无 snapshot/delta、无 inbox、无 `app.work.*`、无 view model、无 `desktop/`/`kiana-host`、审批无 `decision_seq` |
| 6 | 新增 | 真实入口 E2E：AC39-AC44（协议只读接入与断线、TUI 全链路、后台迟到、重启恢复、跨端交接；A→B→A 焦点见 AC08；AC41-AC44 按「认证边界」标 deferred） | 用户修订方向；30 §11.2、31 §11.2 要求真实 daemon 与真实入口，blocked 行不得 mock 验收 |
| 7 | 新增 | 状态/尺寸/可达性/性能/渲染安全/通知：AC45-AC49 | 审计 §3 指出无 resize 矩阵/CJK、无 keymap、无 a11y/i18n、无性能预算；30 D7-D12、31 D11-D13 |
| 8 | 新增 | 桌面端对等与安全 AC50（deferred） | 31 P01-P19、D13/D14；仓库无 `desktop/`、无 `kiana-host`、无 Tauri 依赖 |
| 9 | 新增 | 可用性指标门禁 AC51（deferred） | 30 §12.1、31 §12.1；31 §12 明确自动化只证机制、可用性需人测，两者都过才可称可用 |
| 10 | 新增 | 阶段开关与未接入登记 AC52 | 30 §11.2 每阶段独立开关与验收；契约 M28 禁止伪造入口 |
| 11 | 保留 | AC01-06、AC11-38（CLI/退出码/审计/worktree/drop-ins/MDM/CI） | 审计 §5「值得保留」；与交互面正交，v2 不改判定逻辑，仅压缩表述 |
| 12 | 保留但改挂 | 「面板只读」纪律 | 改为「只消费 `ForegroundSnapshot`/`ForegroundDelta`、客户端不回写派生视图（R8/M23）」；写操作只经封闭 `CommandBody` 与 CAS（30 D12、契约 §2） |
| 13 | 删除 | `WORK_COMMAND_USAGE` 旧子命令清单（含 `approve/deny/accept/reject` 文本入口） | 换成 30 §7 子命令集；`legacy on/off`、`clear` 保留为本地动作；每个 Alt 快捷键必须有斜杠等价 |
| 14 | 反转为硬依赖 | WP21/WP15/WP22/WP23 由「软」改「硬」 | 工作台只能消费统一协议（M21/M22/R99），桌面入口由 WP23 提供；链：WP21 → WP15/WP22 → WP23 → WP24 |
| 15 | 定位收窄 | 原「Work 产品化」 | 明确本计划认证 Work v1 只读消费端 + 交互面机制；Work v3 认证归 WP-D3/D6（`00-OVERVIEW.md` 裁决） |
| 16 | 修正（交叉核对） | 依赖表审批对象改指模块 19 的 9 态 + `ApprovalBinding`/`ApprovalDecision`；模块 03/04/16/19 升硬；AC41-AC44/AC50/AC51 标 `deferred`；CLI 明确为独立 v1 只读 schema | WP21 D2/D4/D5；交叉核对意见；`00-OVERVIEW.md` 裁决 |

## 目标与范围

### 目标

1. **TUI 工作台（30）**：内联默认 + `F2` alt-screen 三栏工作台（左：焦点/候选 + Sub-PM 树；中：一条会话流 + 状态带；右：上下文面板）；`F4` 收件箱、`F5` 审批、`F6` 证据、`F7` 预算、`F8` 事实、`F9` Sub-PM；15 类对象矩阵与入口矩阵全部可达（30 D1-D3A）。四层完成语义并列展示，禁止合并成单一「完成」（30 D2、契约 §1.1、R1）：L1 Run 终态、L2 `ReceiptStatus`、L3 `Verdict`+`GateOutcome`、L4 `WorkLifecycle`（含 `Unknown`）。
2. **Desktop 工作台（31）**：Tauri 2 + React + `kiana-host` sidecar（stdio JSONL），独立 workspace，`tauri` 依赖不进根 workspace；五路由 Portfolio/Work/Inbox/Approvals/Settings；Simple/Work 渐进披露；与 TUI 语义对等（P01-P19 无 gap；G2/G3/G5/G6 属 desktop-only/tui-only，不关闭；对等判定随 AC50 `deferred`）。
3. **协议消费纪律**：两端只消费 `ForegroundSnapshot`/`ForegroundDelta` 与统一 envelope（`schema_version/kind/work_uid/contract_hash/revision/owner_epoch/seq/watermark/origin`）；`kiana-json` 编码；`idempotency_key` 去重；缺口（`from_seq != last_seq` 或 >500 事件/1MiB）重取快照；本地只存 UI 偏好（30 D12、31 D6）。
4. **保留的 v1 只读端**：`kiana work list/show/check/audit`、退出码 0-6、确定性审计包、worktree 隔离、Managed/Enterprise drop-ins 与 MDM、CI 门禁示例（原计划主体，判定不变）。
5. **验收升级**：A→B→A 与工作台机制级真实入口场景（AC07-AC10）+ 只读协议/渲染/状态/尺寸/可达性/性能矩阵；TUI 全链路、后台迟到、重启恢复、跨端交接与可用性人测（AC41-AC44/AC50/AC51）按「认证边界」`deferred`，解锁后才计通过。
6. **产品化不变量**：不可逆误批 0；`Unverified` 不得显示为 `Accepted/Passed`（R11）；迟到结果只标 Historical/Superseded/Archived（R12）；断线只读、不排队不重放（R88）；未接入对象显示「未接入+阶段+文档链接」（M28）。

### 明确不做

- **不做**以 WorkGraph 子 agent run 树 + accept/reject 按钮为中心的交互；不提供裸 accept/reject；不把 L1-L4 合并成一个状态。
- **不做**离线写、离线审批、写操作排队重放；断线只读（R88、31 D8）。
- **不做**通知、托盘、迷你窗直接批准（R94、31 D1）；外部渠道只能 `Open`。
- **不做**第二套未读/收件箱状态；read、ack、Seen 三套语义分开（M29）；Dismissed 不减未读（R93）。
- **不做**新协议字段或枚举值；枚举只能来自模块原文（契约 §4.2）；**不做**注意力预算（M12）。
- **不做** CRDT/多写者；单写者 `WorkspaceLease`+`WriterToken`（M26）；焦点租约与 `decision_seq` 只做 fencing。
- **不做** Work v3 模式认证（归 WP-D3/D6）；**不做** Linux MDM、PR ref worktree、联网重跑式验收。
- **不升级依赖、不新增依赖**（必要时复用 workspace 精确 pin 并登记 `ARCHITECTURE.md` 附录 A）；**不改** `[profile.test]`；**不用** `cargo fmt` 改文件；**不改** `reference_project/`。
- **不改**主程序单线程 `LocalSet` 模型；`WorkbenchStore` 由 `Rc<RefCell<_>>` 持有（30 §8）。

## 认证边界（v1 只读消费 / v3 交互语义 / v3 全链 deferred）

> 按 `00-OVERVIEW.md` 裁决：WP24 只认证「Work v1 只读消费端 + 交互面机制」，不能作为 Work v3 模式已产品化的证据。下表把 AC 划清，避免把交互面 AC 误读成 Work v3 认证。

| 层 | AC | 判定与前置 |
|---|---|---|
| A. v1 只读消费（本计划直接判定） | AC01-AC06、AC11-AC19、AC33-AC40、AC45-AC49、AC52 | 只读 CLI/审计/worktree/配置/CI、协议只读快照与渲染、状态/尺寸/可达性/性能矩阵；前置为 WP21 只读面（硬） |
| B. v3 交互语义（机制级，本计划判定） | AC07-AC10 | 四层状态带、焦点与 ReturnView、对象矩阵、审批 9 态与 `decision_seq` CAS；前置为模块 03/04/16/19 硬依赖；只证明交互机制，不证明 Work v3 模式 |
| C. v3 全链认证（deferred） | AC41-AC44、AC50、AC51 | 真实入口全链、后台迟到、重启恢复、跨端交接、Desktop P01-P19 对等、可用性人测；需完整 Work v3 链与产品入口认证 |

**deferred 解锁条件**：WP-D3（独立验收、集成与非编码 profile）与 WP-D6（恢复、身份、数据生命周期、评测门禁、产品入口/真实入口 E2E）合入并通过 Work v3 模式认证，且 WP21（审批/竞态/焦点）与 WP23（多客户端）对应 AC 通过。解锁前 AC41-AC44/AC50/AC51 的测试可先行实施与留存证据，但一律记 `deferred`，不计入通过、不得以 mock 或单端替代，也不得引用为 Work v3 认证依据。

## 依赖与前置

| 依赖 | 关系 | 说明 |
|---|---|---|
| WP21 控制面协议 | 硬（先决） | 统一 envelope、`ForegroundSnapshot/Delta`、封闭 `CommandBody`、`hello limits{max_line_bytes,max_in_flight,heartbeat_ms,approval_ttl_ms,event_retention,attachment_bytes,diff_bytes}`、能力协商。未合入则 S2 阻塞，**不得以 mock 协议验收**（30 §11.2） |
| WP15 命令与 TUI 基础设施 | 硬 | 面板注册、`app.work.*` 键位命名空间与冲突检测、messageKey 文案 catalog、help/斜杠等价；不得与现有键冲突（F3 已占用） |
| WP22 桌面 MVP | 硬 | Tauri 壳、独立 workspace、`kiana-host` sidecar 骨架；`tauri` 不进根 workspace |
| WP23 桌面 v1 | 硬 | 五路由、Tauri 命令白名单、sidecar 生命周期 Starting→Ready→Degraded→Restarting→Failed、真实入口；跨端交接 E2E 依赖它 |
| WP12 Work 多智能体 | 硬 | 对象来源：`WorkHeader/WorkRecord/WorkResult/WorkVerdict/WorkAcceptanceDecision`。审批对象**不再引用 WP12 的 `ApprovalView`/四态审批**（WP21 D2/D4/D5 已删除/替换），改由模块 19 的 9 态 `ApprovalStatus` + `ApprovalRequest`/`ApprovalBinding`（16 字段）/`ApprovalDecision`（WP21 §6.9）供给 |
| WP14 会话持久化 | 硬 | 会话目录、owner lease、`DurableWorkStore`；CLI 只读与活会话保护 |
| WP01/WP03 配置分层 | 硬 | drop-ins/MDM 接在唯一装配点 |
| WP07 项目信任 | 软 | 未落地时退化为 `Some(false)` 并在文档标注 |
| 模块 03/04/16/19 对象 | 硬 | ReturnView/焦点（03）、收件箱/交接（04）、`Verdict` 三态 + `GateOutcome` 五态（16）、9 态 `ApprovalStatus` + `ApprovalBinding`/`ApprovalDecision`/`decision_seq`（19）；AC08-AC10 直接判定，任一未合入对应 AC 记 `blocked` |
| 模块 13/27 对象 | 软 | 事实 `FactVersion`/`UnknownReason`、通知 Seen/Dismissed/Acted；按阶段 S5-S6 引入，未落地显示「未接入」（M28） |

依赖链：**WP21 → WP15/WP22（并行）→ WP23 → WP24**。WP24 内切片顺序：S1 可与 WP21 并行；S2 起必须等 WP21；S12/S13 必须等 WP23。任一硬依赖未合入时，对应 AC 记 `blocked`，不得计通过；AC08-AC10 直接依赖模块 03/04/16/19，AC41-AC44/AC50/AC51 另按「认证边界」记 `deferred`，硬依赖满足也不自动解冻。

## 现状（证据）

| 事实 | 证据（路径:行号） |
|---|---|
| Work 账本：v2 生命周期权威是 header；`WorkLifecycle` 10 态；`WorkState::Terminal` 持有终态 result | `crates/kiana-session/src/subagent/work_store.rs:36,38,741-762,765-809,898-919,980-1025` |
| 验收/回执数据模型已存在：`WorkVerdict` 三态、`WorkAcceptanceDecision`、`WorkEvidence` | `crates/kiana-session/src/subagent/verify.rs:88,110`；`subagent/work.rs:379,458-490` |
| TUI 只有一次性 `/work` 文本：`work` 在 `PANEL_COMMANDS` 标 `tui:false`，执行后写聊天区；无选择器/面板/键位/实时刷新 | `crates/kiana-session/src/panel_commands.rs:81,95-101,176,579,599`；`crates/kiana-interactive/src/interactive_mode/commands/panels.rs:14-19` |
| 裸验收旁路：`finish_work_verification` 直写，被 RPC/面板调用；交互面不得暴露（R73/M18） | `crates/kiana-session/src/agent_session/work_api.rs:115-141`；`panel_commands.rs:284`；`rpc_mode.rs:333,1501` |
| RPC 只有 6 个未文档化 `work.*`；不在 `RpcCommandType`、不被 `get_commands` 发现 | `crates/kiana-rpc-print/src/rpc_mode.rs:1392-1516,1937`；`rpc_types.rs:84` |
| 事件面无 Work：28 个 `AgentSessionEvent` 全是 agent/message/tool/permission；`WireEvent` 无 Work 快照 | `crates/kiana-session/src/agent_session/types.rs:154`；`crates/kiana-rpc-print/src/event_feed.rs:234,356,416` |
| 审批视图有 `ApprovalView`、首写胜、TTL 600000ms；**无 `decision_seq`、无 9 态枚举、无批量规则** | `crates/kiana-session/src/approval_broker.rs:145,218,115-133,452-565` |
| 键位：47 个 `tui.*` + 43 个 `app.*`；无 `app.work.*`；F3 已占用 | `crates/kiana-tui/src/keybindings.rs:68`；`crates/kiana-config/src/keybindings/mod.rs:234-406,350` |
| 渲染：主屏按行差分、备用屏布局/滚动/搜索/鼠标；10ms pump、16ms 最小渲染间隔 | `crates/kiana-tui/src/main_screen.rs:1368`；`alt_screen.rs:127,1209`；`tui.rs:4271` |
| 通知只有内联状态/Flash/OSC 9/OSC 7501；无全局收件箱/未读模型；OSC 7501 `MAX_MESSAGE_BYTES` 2048 | `crates/kiana-interactive/src/interactive_mode/events.rs:231-257`；`crates/kiana-tui/src/program_status.rs:1-45` |
| 无 `desktop/`、无 `kiana-host` crate、无 Tauri 依赖；桌面需从协议开始 | 全仓检索（code-tui-host §0.10） |
| 离线验收：`evaluate_acceptance` 的 `tests_passed:` 依赖运行时 `ExecutionRecord`，离线不可重建；读文件上限 50,000 字节 | `crates/kiana-session/src/acceptance.rs:33,137-207,229-330,332-544,551-700,1774` |
| 证据门：seq/tool 非空、sha256 形状、raw 与摘要一致；零证据 → 未验证；原文上限 8 KiB | `crates/kiana-session/src/subagent/verify.rs:137,147,159-208`；`subagent/result.rs:328,333,546,555` |
| 隔离后端已有 `create_workspace`/所有权记录/sweep/adopt；subagent worktree 为 `git worktree add --detach` | `crates/kiana-session/src/subagent/isolation.rs:76,232,302-307,409,1577,1586,1693,2298` |
| 配置层：Managed/Enterprise 只有单文件 `standard_path`，无 drop-in/MDM；`push` 允许同 source 重复、`resolve` 同优先级按 append 合并 | `crates/kiana-config/src/settings/layers.rs:70,93,106,121,136,144,154-162,183,203,433,444,505,642,956,976` |
| 会话配置唯一装配点 `load_session_config_layers`；坏文件跳层诊断不阻启动 | `crates/kiana-session/src/agent_session/setup.rs:48,128`；`core_init.rs:190-193` |
| CLI 帮助文本是冻结契约（goldens 逐字节）；无 `--worktree`、无 `work`/`worktree` 子命令 | `crates/kiana-coding-agent/src/cli/args.rs:40-41,131,237,335,573,655,716,795`；`tests/args.rs:931,947`；`tests/cli_smoke.rs:139`；`tests/golden/help.txt` |
| `windows-sys = "=0.61.2"` 已启用 `Win32_System_Registry`；无需升级 | `Cargo.toml:156` |
| 现有 CI：gate-contract、nextest、product_e2e；无审计包/干净工作树示例 | `.github/workflows/gate-check.yml:16,21,47,56-61,65-77` |

## 可抄来源

> 用户已明确：不按许可/禁抄清单过滤，能抄就抄；本表只如实记录许可事实。ClaudeCode 仓库根目录无 LICENSE 文件；codex、qwen-code 为 Apache-2.0；kilocode 为 MIT；Kiana 自身为 MIT。表内路径均已实际打开核对。

| 来源（路径:行号） | 许可 | 实现了什么 → 落点 |
|---|---|---|
| `crates/kiana-interactive/src/components/tasks_dialog.rs:371,599,636`；`interactive_mode/commands/tasks.rs:32,52,56,130`（Kiana 自身） | MIT | 长任务面板快照/回调/`spawn_local`/`Weak` 槽位/generation guard → 工作台 store 绑定与异步刷新范式 |
| `crates/kiana-interactive/src/components/permissions_dialog.rs:878`（Kiana 自身） | MIT | 审批卡选项/键盘/回调/fail-closed → 审批卡组件（扩展 16 字段绑定、TTL、`decision_seq`） |
| `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:231,416`（Kiana 自身） | MIT | `show_selector` 模态替换编辑器、token 清理、延迟恢复 → 工作台浮层与焦点归还 |
| `crates/kiana-tui/src/alt_screen.rs:1209`；`layout.rs:202`；`layout_node.rs:389`；`alt_screen_search.rs`（Kiana 自身） | MIT | alt-screen 布局/滚动/选择/搜索/鼠标 → F2 三栏工作台底座 |
| `crates/kiana-rpc-print/src/event_feed.rs:234,356,416`（Kiana 自身） | MIT | seq/重放/心跳/背压 → 多端增量底座（需补 Work 事件与 envelope） |
| `reference_project/ClaudeCode/src/utils/settings/managedPath.ts:8-34`；`settings.ts:58-176,127-155` | 无 | managed 目录与 drop-in 枚举/字典序/后写覆盖/ENOENT 静默 → `layers.rs`、`managed_files.rs`（新） |
| `reference_project/ClaudeCode/src/utils/settings/mdm/settings.ts:11-13,228-316`；`mdm/constants.ts:12-74`；`mdm/rawRead.ts:55-128` | 无 | first-source-wins、plist/reg query、5s 超时、presence → `managed_mdm.rs`（新） |
| `reference_project/qwen-code/docs/design/worktree.md`；`packages/core/src/services/gitWorktreeService.ts:34,37-38,2264-2306`；`packages/cli/src/startup/worktreeStartup.ts:138-250,288` | Apache-2.0 | `--worktree[=<name>]`、分支前缀/slug、脏工作区携带、配置后 chdir → `worktree_cli.rs`（新）、`app.rs`、`isolation.rs` |
| `reference_project/qwen-code/packages/cli/src/serve/server/worktree-orphan-cleanup.ts:131,216-219,282,582` | Apache-2.0 | 孤儿预分类/加锁/所有权校验/fail-closed → `worktree_cli.rs`、`isolation.rs:1577,1586,1693` |
| `reference_project/kilocode/packages/kilo-vscode/src/agent-manager/WorktreeManager.ts:19,42,52,131` | MIT | 目录名 = 清洗分支名+sha256 前缀 → `isolation.rs` 命名函数 |
| `reference_project/codex/codex-rs/worktree/src/lib.rs:30,235-250`；`metadata.rs:3,19,24`；`.github/actions/check-clean-worktree/action.yml`；`.github/workflows/issue-translator.yml:17-50` | Apache-2.0 | 版本化 sidecar、`.git` backlink 校验、干净工作树门禁、固定 SHA/最小权限 → `worktree_cli.rs`、`examples/ci/work-gate.yml` |

> 审计包信封、`work check` 报告、工作台状态矩阵、协议回放与可用性脚本无等价完整参考实现，标「自写」；上表只提供局部形状。

## 验收条件

### 通用约定

- 所有写入磁盘、发给模型或进入协议流的 JSON 走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`）；禁止 `serde_json::to_string`/`to_vec`/`to_writer`（grep 断言）。视图结构先转 `kiana_json::Value` 再 `stringify`。
- 测试用 `cargo nextest run -p <crate> -E 'test(<子串>)'`；`TZ=UTC`、`LC_ALL=C`；CLI 测试把 `KIANA_CONTINUITY_DIR` 指向临时目录，绝不读写真实 `~/.kiana`；单测 ≤10s。
- 快照：`kiana-session`/`kiana-coding-agent` 用 `insta`（`*.snap` 提交）；`kiana-interactive`/`kiana-config`/`kiana-tui` 当前无 `insta` dev-dependency，用 `tests/fixtures/*` + `include_str!` + `assert_eq!` 逐字节 golden，**不新增依赖**。若 WP15 已引入 `insta`，同一 AC 改用 insta 快照，判定不变。
- 终端尺寸矩阵固定 `{40×15, 60×20, 80×24, 120×40, 200×50}`；布局断言只读取渲染文本/单元格，不依赖真实像素。桌面断点 `1440`（三栏）/`1024-1439`（两栏）/`<1024`（单列 sheet），最小 `960×600`。
- 桌面端 E2E 位于仓库根 `desktop/` 独立 workspace，不在 `crates/` 下（`tauri` 不进根 workspace）；CI 以 `desktop/` 为工作目录运行 Playwright/WebDriver，路径一律写作 `desktop/e2e/*.spec.ts`。
- 真实入口 E2E 一律「真实二进制 + 真实 daemon + fake provider + 注入时钟」，**不得 mock `ForegroundSnapshot/Delta`**（30 §11.2「blocked 行不得 mock 验收」）；PTY 驱动细节在 S2 落地时确认（`unverified`），不可用时退化为「进程内 `LocalForegroundSource` + 同一 wire JSONL 回放」，并在 AC 记录标注降级原因。
- 退出码契约（产品契约）：`0` 成功/通过；`1` 已确定失败；`2` 无法判定；`3` 会话被活进程占用；`4` 未找到；`5` 用法错误；`6` I/O 或内部错误。`1`/`2` 分界是「有确定失败结论」还是「无法判定」。
- 交互面结构化错误必须是 WP21 §6.12 的 `UiError` 八字段：`state`、`reason`、`message_key`、`message_args`、`doc_url`、`trace_id`、`retry_after_ms`、`suggested_action`（30 D7）；文案只传 `message_key` + `message_args`（31 D11、契约 §4.2）。
- 所有 JSON 输出不含绝对路径、hostname、用户名、当前时间；审计 payload 的 `workdir`/`sessionFile`/worktree `path` 归一化为相对路径或 `basename+sha256`。
- 不修改 `kiana.work_records` v1、session JSONL 既有键与键序；不做迁移；新增 sidecar 带 `version`。
- 依赖零变更（`git diff -- Cargo.toml Cargo.lock` 为空）；新增依赖必须同步 `ARCHITECTURE.md` 附录 A。不得改 `[profile.test]`。不得改 `reference_project/`。
- 性能测试在参考机跑（记录 CPU/内存/终端；复用现有 bench 设施，不新增 criterion/divan）；可用性测试按预注册脚本执行，原始数据随 PR 提交。

### A. 只读 CLI 与账本（保留原判定）

> CLI 的 `--json`/`--ci` 输出是独立的 **v1 只读 schema**：不复用协议 v3 信封，`schemaVersion:1` 与协议 `schema_version=3` 是两套版本号，字段随 v1 兼容期冻结。`runCount/activeRunId` 只存在于该 CLI 只读投影，不得回灌协议；WP21 D2 已从协议 `work.list` 删除 `runCount/awaitingApproval/status`，列表项统一为 `WorkForegroundView` 派生视图（四层状态分字段）；`WorkTimelineView` 只指模块 03 的折叠时间线，不作 Work 头摘要；协议 `work.list`/`work.get` 仅 legacy 只读、不新增字段。该 CLI schema 的废弃/迁移由 WP-D6 的产品入口统一执行，变更须走版本化 schema + legacy 别名，禁止静默改字段或复用到 v3 信封。

| AC | 场景（Given/When/Then） | 验证 | 通过判据 |
|---|---|---|---|
| WP24-AC01 | 会话 S 有 2 个 Work（`submitted`、`accepted`）；`kiana work list --session S --json` → 单行 JSON，`schemaVersion:1`，`works` 按 `(createdAtMs,workId)` 升序，字段 `workId/workUid/state/objective/createdAtMs/updatedAtMs/runCount/activeRunId/detached/referenceOnly/forkedFrom`，无绝对路径 | `cargo nextest run -p kiana-coding-agent -E 'test(work_cli_list_json_is_byte_stable)'`；快照 `tests/snapshots/work_list_json.snap` | exit 0；stderr 空；快照逐字节一致；两次运行字节相等；解析断言 2 项且顺序为 submitted、accepted |
| WP24-AC02 | 同上数据；`--state accepted` 只返回 1 项；无 Work 会话返回 `works:[]` exit 0；human 输出含 workId、状态、截断 objective 且非 JSON；`--state bogus` → exit 5、stderr 含允许值 | `test(work_cli_list_filters_and_empty)`；快照 `work_list_human.snap`、`work_list_empty.snap` | 过滤计数 1；空列表 exit 0 且数组为空；human 快照一致；非法状态 exit 5 |
| WP24-AC03 | `kiana work show <id> --json` 返回 header 摘要 + `runs[]`（`runId/terminal/startedAtMs/finishedAtMs/evidenceCount/acceptanceStatus`）与终态 result 摘要；workId 或会话不存在 → exit 4 | `test(work_cli_show_terminal_and_unknown)`；快照 `work_show_json.snap`、`work_show_missing.snap` | `runs[0].terminal==true`；每个 evidence `sha256` 为 64 位小写 hex；两次运行字节一致；缺失场景 exit 4、stdout 空、stderr 含 "not found" |
| WP24-AC04 | 测试进程 flock 持有 S 的 `owner.lock`；依次 `list/show/check/audit --session S` → 四者 exit 3、stderr 含 "live process"；`list --all` → S 在 `skipped`（`reason:"live"`），其余正常且 exit 0 | `test(work_cli_live_session_exits_busy)` | 四个退出码均 3；递归采集 `<state_dir>` 的 `(相对路径,长度,mtime,sha256)` 前后完全一致；无 panic/回溯 |
| WP24-AC05 | `list --session does-not-exist`、`show 1 --session does-not-exist` → exit 4；空 state_dir 上 `--all` → exit 0 且 `sessions:[]` | `test(work_cli_unknown_session_has_no_side_effects)` | 前后递归文件清单（路径+大小+mtime）全等，不新建任何目录；stderr 提示如何列出会话；无 panic |
| WP24-AC06 | state_dir 含 3 会话：A 正常、B 仅 v1 记录、C `work.json` 损坏；`list --all --json` → A/B 的 works，C 进 `skipped`（`reason:"corrupt"`），B 条目带 `legacyResumedFrom` | `test(work_cli_all_scans_legacy_and_skips_corrupt)`；v1 fixture 用手写 JSON 字面量（注明版本） | exit 0；A/B 计数与状态精确；C 在 skipped；前后文件 mtime/hash 不变（不把 v1 写回 v2）；重复运行字节一致 |
| WP24-AC37 | 子进程持 S 的 `owner.lock` 后被 `SIGKILL`；`list --session S` → exit 0；`owner.json` 的 pid 已死或被复用但未持锁 → 不视为 live；worktree sidecar owner 已死且超过注入阈值（测试注入 0）→ `worktree sweep` 删除并标 `stale_owner` | `test(work_cli_recovers_after_kill_nine)`（Unix `#[cfg(unix)]`） | 活性以非阻塞 `flock` 为准；SIGKILL 后读命令 exit 0 且账本 hash 不变；仍被活进程持有的不删除 |
| WP24-AC38 | state_dir 放 v1 `work_records` 与旧 custom entry（`kiana.approval.*`、`kiana.work.verification`、`kiana.work.user_acceptance`）；依次 `list/show/check/audit` → 全按 v1 语义读取；删除 worktree sidecar 后 `list` 仍成功 | `test(work_cli_legacy_is_read_only_and_sidecar_optional)` | 四条命令退出码符合场景；所有文件（相对路径集合、大小、mtime、sha256）全等；无迁移痕迹；`kiana.work_records` 与 `main.jsonl` 字节不变 |

### B. TUI 工作台（替换原 AC07-AC10）

#### WP24-AC07 工作台骨架与四层状态带（替换）

- 场景：Given 交互会话有 3 个 Work（A 运行中且带 1 个 Sub-PM、B 已提交且有 Receipt、C 已验收），When 在真实 `kiana` TUI 按 `F2`，Then 进入 alt-screen 三栏工作台：左栏焦点/候选 + Sub-PM 树、中栏一条会话流 + 状态带、右栏上下文面板（收件箱/回执/证据/事实/预算/Compile）；状态带同时显示 L1 `Terminal`、L2 `ReceiptStatus`、L3 `Verdict`+`GateOutcome`、L4 `WorkLifecycle`，任一对象都不出现无层次的「完成」；`Esc` 返回内联，再 `F2` 恢复上次视图与滚动位置；`F3` 行为不变。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(workbench_layout_three_columns)'`；快照 `tests/fixtures/workbench_120x40.txt`、`workbench_80x24.txt`（无 insta 时 golden 逐字节；WP15 引入 insta 后改同名 `.snap`）；真实入口 harness `crates/kiana-coding-agent/tests/e2e/workbench_smoke.rs` 以 `KIANA_CONTINUITY_DIR` 临时目录启动二进制。
- 通过：120×40 快照逐字节一致；80×24 为两区；状态带四层标签全部出现且值来自 `ForegroundSnapshot`（不得本地推导）；A 的 Sub-PM 只出现在左树、不在候选（R21）；无「已完成」独立文案；退出后 alt-screen 恢复序列（`ESC[?1049l`）齐全；退出码 0；无 panic。

#### WP24-AC08 焦点 A→B→A 与 ReturnView

- 场景：同会话 A/B 两 Work；`/work use A` 需确认（不得静默切换），焦点切 A；`/work use B` → B；`/work use A` → 回 A；返回时 ReturnView 只按契约四段显示：①未读回执（`unseen_receipts` 列表）、②未完成义务（`acceptance` 列表）、③环境差异（`work.evidence_staleness` + 证据 `observed_version`，按需 `detail.read kind=evidence`）、④未决事实（`stale_facts` 列表）；`objective`/`last_decision` 只作上下文；不显示计数、摘要或「since you left」；UI 如需数量只能对列表本地 `len()`，收件箱未读数取 `inbox.list.counts` 或快照，预算走 `budget.get`，事实走 `facts.list`，不得塞进 ReturnView；`/work use` 带过期 `expected_focus_epoch` → `E_CONFLICT{reason:"focus_epoch_mismatch", current}`（含当前 epoch 与候选），焦点不变；`alt+1..9` 只切本地最近焦点，仍发 `focus.use`；深链只预选（高亮），不切焦点（M11/R94）。
- 验证：协议回放 `tests/fixtures/protocol/focus_aba.jsonl`（含 `FocusChanged` 序列与重复/乱序）；`test(workbench_focus_aba_and_return_view)`；ReturnView 快照 120×40、80×24、桌面 1440。
- 通过：恰好 3 次焦点切换、`owner_epoch` 单调递增；ReturnView 首屏 p95 ≤300ms（TUI，200 Work）/ ≤1s（桌面）；过期 epoch 场景状态不变且 `UiError` 八字段齐全；深链不产生 `FocusChanged`；Sub-PM 不进候选（R21）。

#### WP24-AC09 对象全覆盖：收件箱、回执、证据、事实、预算、Compile、Sub-PM、handoff、记忆候选

- 场景：Given 真实 daemon 经公开 API 造数据：Work A（2 run、1 条 12 字段 Receipt、3 份证据含 4KiB/64KiB/32KiB 分页、1 条 stale fact + `NeedsReview` 解释、祖先链预算、`CompileReport`、handoff 包、memory candidate、1 个 Sub-PM 子 Work），When 依次打开 `F4`/`F6`/`F7`/`F8` 与 `/work board|receipts|evidence|facts|budget|compile|subpm|handoff|memory`，Then 每个面板只读渲染且与协议快照一致；`read` 不改变 `ack`，`ack` 不改变通知 `Seen`（M29）；`CompileReport` 只显示元数据；`available=false` 的计划板区别于空板（R26）。
- 验证：每面板 golden（120×40、80×24）；`test(workbench_objects_matrix)`；入口矩阵脚本 `scripts/check_work_entry_matrix.py`（纯标准库）；泄漏断言（fixture 中的 secret marker 不出现在任何渲染）；快照 `workbench_receipts/evidence/facts/budget/compile.txt`。
- 通过：15 类对象每类有入口或登记「未接入」（M28）；Receipt 12 字段齐全、`ConclusionKind` 7 值可显示；证据读取按 4096/65536/32KiB 分级；事实显示 `Confidence` 与 `UnknownReason`，分数不作为质量分（R55）；预算显示最紧祖先与来源而非单一数字（R45）；CompileReport 无正文/转录（R52）；Sub-PM 只在树内（R21）；handoff 五段 60 秒版章节顺序正确；记忆候选 Quarantined 不注入且审批可见、可撤销（R84）；错误态/空态均有独立快照。

#### WP24-AC10 审批卡、TTL 与 `decision_seq` CAS

- 场景：Given 同一 `ApprovalRequest` 在 TUI 与 desktop 同时可见；When TUI 在 `decision_seq=N` 批准，desktop 以旧 seq 拒绝，Then 先到者胜，后者收到 `approval_decision_stale`（含当前 seq），状态不变。TTL 用服务端 `deadline_at`（默认 10min、可 1-60）倒计时，到期转 Expired 且动作禁用；批量选择 3 条只允许拒绝（批准在 UI 与命令层同时拒绝，code `batch_approve_forbidden`）；不可逆动作需二次确认；`ApprovalBinding` 16 字段任一变化（policy fingerprint/目标/参数）使旧批准失效（R77）；`ApprovedPendingExecution` 不得显示为 Executed（R76）；审批动作只经审批卡或封闭 `CommandBody`（带 digest），不存在 `/work approve` 文本旁路，也不存在「直接完成验证」动作（M18）。
- 验证：回放 `tests/fixtures/protocol/approval_race.jsonl`；假时钟 50/80/100% TTL；`test(approval_card_decision_seq_cas)`；两客户端 E2E；后端 trace 断言。
- 通过：恰好一条 decision 提交；败者结构化错误；默认 TTL 断言 600000ms；批量批准在 UI 与命令层都不可达；过期后全部动作禁用并有文案；trace 中无 `finish_work_verification`；未验证结果只显示 `Unverified/StaySubmitted`，绝不显示 `Accepted`（R11/R73）。

### C. 离线验收与审计包（保留原判定）

| AC | 场景（Given/When/Then） | 验证 | 通过判据 |
|---|---|---|---|
| WP24-AC11 | 终态 Work，criteria `file:out/report.md`/`file:out/data.json`/`file:out/t.csv:col=a,b`；满足 → `work check --json` `status:"pass"` exit 0；删 `report.md` → `fail` exit 1 `file_missing`；`../escape.txt` 或 workdir 内符号链接指向外部 → 该项 `unchecked` `path_outside_workdir`、整体 exit 2 | `nextest -p kiana-session -E 'test(work_check_file_families)'`；`-p kiana-coding-agent -E 'test(work_check_cli_file_families)'` | 每 criterion 有 `status`（`holds/failed/unchecked`）与 `code`；失败码精确；exit 0/1/2 对应；解析后真实路径做 workdir 前缀包含校验，标 read 计数器为 0 |
| WP24-AC12 | criteria 含 `tests_passed:` → `unverifiable` exit 2 且不启动子进程；空 criteria → exit 2 `no_criteria`；`workdir` 为 None 且无 `--workdir` → exit 2 `workdir_unknown`；补 `--workdir` 后文件族可判定 | `nextest -p kiana-coding-agent -E 'test(work_check_tests_passed_is_unverifiable)'` | 三场景 exit 2；`executions` 为空、子进程计数 0；`--workdir` 后退出码随文件满足变化；账本不变 |
| WP24-AC13 | 无 evidence → `no_evidence` exit 1；篡改 `evidence.raw` 与 `sha256` 不符 → `evidence_digest_mismatch`；正常 → `verification.verified==true` pass；非终态 → `not_terminal` exit 2 | `nextest -p kiana-session -E 'test(work_check_evidence_gate)'`；`-p kiana-coding-agent -E 'test(work_check_evidence_mismatch_fails_closed)'` | 四场景码精确；失败码固定顺序；账本 hash 前后一致 |
| WP24-AC14 | 失败 Work `work check --ci` → stdout 恰一行 JSON（无 ANSI/进度），含 `schemaVersion:1`、`ok:false`、`status:"fail"`、`exitCode:1`、`failures[{code,detail}]`；`--ci` 与 `--json` 同给 → exit 5 | `nextest -p kiana-coding-agent -E 'test(work_check_ci_output_is_single_line)'` | `lines().count()==1`；进程退出码等于 `exitCode`；stderr 空；三次运行 sha256 相同 |
| WP24-AC15 | 同一 Work 两次 `work audit --stdout` → 逐字节相同；信封恰为 `{bundleVersion:1,digest:<64hex>,payload:<canonical kiana-json>}`，`sha256(payload) == digest`；payload 路径归一化 | `nextest -p kiana-session -E 'test(work_audit_bundle_is_deterministic)'`；快照 `work_audit_bundle.snap` | 字节一致；digest 校验通过；无绝对路径/时间/hostname/用户名 |
| WP24-AC16 | 2 run、2 审批、1 verification、1 user_acceptance、1 隔离记录 → payload 对应数组计数一致、顺序按 `(时间,id)` 稳定；缺某来源时数组为 `[]` 不报错 | `nextest -p kiana-session -E 'test(work_audit_bundle_contains_all_sources)'` | 计数与顺序断言；审批 required keys（`requestId/kind/decision/decidedAtMs/reason`）；路径字段不以 `/` 或盘符开头 |
| WP24-AC17 | `--out` 首写成功；目标存在 → exit 5 原文件不变；`--force` 原子替换；rename 失败不留半文件 | `nextest -p kiana-session -E 'test(work_audit_write_is_atomic_and_refuses_overwrite)'` | 原文件 sha256 不变；无 `.tmp*` 残留；Unix 0o600；失败 exit 6 且目录状态回滚 |
| WP24-AC18 | `main.jsonl` 10 MiB（含审批/验证/覆盖条目）→ 最多读 8 MiB，`transcript.truncated==true`；损坏行 `skippedLines>0` 仍 exit 0；文件 sha256 与 mtime 不变 | `nextest -p kiana-session -E 'test(work_audit_transcript_scan_is_bounded)'` | `bytesRead<=8 MiB`；inode/hash/mtime 不变；不调用 `SessionManager::open`；会话目录清单全等 |
| WP24-AC19 | CLI `work audit --stdout`、TUI `/work audit <id> <path>` 与共享 golden 逐字节相同；TUI 写失败显示 warning 不 panic | `test(work_audit_bundle_is_deterministic)`+`-p kiana-coding-agent -E 'test(work_audit_cli_matches_golden)'`+`-p kiana-interactive -E 'test(work_audit_tui_matches_golden)'`（同一 `include_str!` golden） | 三处与 golden 一致；`WORK_COMMAND_USAGE` 含 `audit`；TUI 只写目标文件，`main.jsonl` 与账本 hash 不变 |

### D. worktree 隔离（保留原判定）

| AC | 场景（Given/When/Then） | 验证 | 通过判据 |
|---|---|---|---|
| WP24-AC20 | 临时 git 仓库 `worktree create feat-x --json` → exit 0、`{path,branch:"kiana-worktree-feat-x",created:true,repoRoot}`；`rev-parse --abbrev-ref HEAD` 等于 branch、`status --porcelain` 空；sidecar `.kiana-worktree.json` `version:1`；再次 `created:false` 且不复位修改；`--worktree=feat-x` 启动走同一 `prepare_startup_worktree` | `nextest -p kiana-coding-agent -E 'test(worktree_create_switch_and_reuse)'`；核心在 `crates/kiana-session/tests/worktree.rs` | 字段与 branch 断言；sidecar schema；二次创建保留预置修改；`git worktree list` 只新增一条 |
| WP24-AC21 | `--worktree=` 空值或 `../evil` → exit 5；`'Bad Name!'` 规范化为 `bad-name`；非 git 目录 → exit 1 `not_a_git_repo`；`--worktree feat` 空格形式不取值并提示 `--worktree=<name>`；`--help` golden 含 `--worktree[=<name>]`、`work`、`worktree`；扩展帮助 golden 同步 | `test(worktree_flag_validation_and_help_golden)`；`help_matches_ts_cli_golden`、`help_with_extensions_matches_ts_golden`（`tests/args.rs:931,947`）、`tests/cli_smoke.rs:139` | 各退出码/错误码；两个 help golden 逐字节匹配且 diff 只含相关行；slug 单测（大小写/空格/`..`/超长/空）全覆盖，分支名与目录名一致 |
| WP24-AC22 | origin 1 修改 + 1 未跟踪 → worktree 同样携带；origin 修改仍在、`git stash list` 不新增；apply 冲突 → 删 worktree 与 branch、exit 1、origin 完全不变 | `test(worktree_create_carries_dirty_state)` | 文件逐字节比对；origin `status --porcelain` 与初始相同；冲突后 worktree 目录与 branch 不存在、origin hash 不变 |
| WP24-AC23 | origin 未信任 → 新路径无 trust 记录且 `project_trusted==Some(false)`；已信任 → `Some(true)` 且不写新路径记录 | `test(worktree_start_inherits_trust)` | trust store hash 前后一致；断言等于 origin 决策；新路径不在 store；未信任不加载 project 配置 |
| WP24-AC24 | `--resume <id> --worktree=feat` → exit 5 且不创建；正常退出后 worktree/branch 保留、sidecar 更新 `lastUsedAtMs`；再次复用 `created:false` | `test(worktree_rejects_resume_and_persists)` | 组合 exit 5 且 `worktrees/` 无新增；退出后目录与 branch 存在；复用不复位；sidecar schema 通过 |
| WP24-AC25 | 干净/脏两个 worktree；`list --json` 给 `path/branch/dirty/createdAtMs/ageMs/sessionId/orphan`；`remove clean` 成功；`remove dirty` exit 1 要求 `--force`；`--delete-branch` 删 branch；不存在 → exit 4 | `test(worktree_list_and_remove)` | 字段与 dirty 判定；各退出码；`git worktree list` 条目消失；branch 存在性断言 |
| WP24-AC26 | A 超 30 天无 owner → 删；B 超 30 天但 owner.lock 被活进程持有 → 跳过；C 有 retained 隔离记录 → 跳过；`--dry-run` 只输出计划；读锁失败/sidecar 损坏按 kept | `test(worktree_orphan_sweep_is_fail_closed)`；复用 `isolation.rs:1577,1586,1693` | A 消失、B/C 存在；dry-run 前后目录 hash 一致；输出 `{removed,kept:[{path,reason}]}`，reason 为 `live_session/retained/lock_unavailable/corrupt_metadata`；不确定分支不删 |

### E. 托管配置 drop-ins 与 MDM（保留原判定）

| AC | 场景（Given/When/Then） | 验证 | 通过判据 |
|---|---|---|---|
| WP24-AC27 | Managed 目录含 base、`10-a.json`、`20-b.json`、`ignored.txt`、`.hidden.json`、子目录 `sub.json`、符号链接 `30-link.json` → 生效顺序 base→10→20→30；后文件覆盖标量、对象深合并、ConcatDedup 去重；非 `.json`/隐藏/子目录忽略、符号链接接受；Enterprise 同样支持 `enterprise-settings.d` | `nextest -p kiana-config -E 'test(managed_dropins_merge_order_and_filters)'`；golden `crates/kiana-config/tests/fixtures/managed_dropins_resolved.json`（`kiana_json::stringify`+`include_str!`+`assert_eq!`，不新增 insta） | golden 逐字节一致；每个文件一层且 source 为 Managed/Enterprise；diagnostics 空；文件名字节序排序与 ClaudeCode 规则一致 |
| WP24-AC28 | `15-bad.json` 语法错误、`16-schema.json` 类型非法 → 跳过且 diagnostics 含文件名，其余层生效、会话可启动；`kiana doctor --strict` exit 1 列出两文件，无 `--strict` exit 0 但仍打印诊断 | `nextest -p kiana-config -E 'test(managed_dropins_invalid_json_is_diagnostic)'`；`-p kiana-coding-agent -E 'test(doctor_reports_managed_diagnostics)'` | 诊断数量与文件名精确；resolve 等于移除坏文件后的结果；启动不失败（保持 `core_init.rs:190-193`）；exit 1/0；`doctor --help` 含 `--strict` |
| WP24-AC29 | (a) 无 drop-in/MDM 时 resolve 与改动前 golden 逐字节一致；(b) Enterprise 覆盖 Managed；(c) base 允许某工具、drop-in 拒绝 → deny 累积；allowlist 取最后处理文件 | `test(managed_settings_precedence_and_policy)`；`nextest -p kiana-config`（全量确认无回归） | (a) golden 一致；(b) 优先级断言；(c) `ManagedPolicy`、deny 集合、allowlist 断言；同优先级按 append 合并；无新增 clippy warning |
| WP24-AC30 | fake probe：用户 plist 合法 → 生效且不读 HKLM/文件；用户缺失、设备合法 → 设备生效；均缺失 → 文件生效；plist 非 JSON/非对象 → 诊断并回退；真实 `plutil` 分支 `#[cfg(target_os="macos")]`（CI 无 macOS runner 时跳过并记明）；超时默认 5000ms | `test(managed_mdm_macos_first_source_wins)` | 来源标记 `MdmSourceKind::MacPlist(path)` 或 `None`；调用计数（高优先级命中后不再探测）；诊断含路径与原因；回退结果等于仅文件结果 |
| WP24-AC31 | fake registry：HKLM 有值 → 生效且忽略文件/HKCU；HKLM 无值、文件存在 → 文件生效且忽略 HKCU；都无、HKCU 有值 → HKCU；`parse_reg_query` 支持 `REG_SZ`/`REG_EXPAND_SZ`、大小写不敏感、尾部空白裁剪 | `test(managed_mdm_windows_first_source_wins)`；`test(parse_reg_query_stdout)` | 三种优先级与调用计数；样例解析断言；来源 `WindowsHklm`/`WindowsHkcu`；真实 `reg query` 测试 `#[ignore]` 并注明需 Windows 管理员 |
| WP24-AC32 | Linux 探测返回 `None`，无子进程、无诊断；仅文件 base+drop-ins 生效 | `test(managed_mdm_linux_is_noop)` | probe 计数 0 或 None；resolve 等于仅文件结果；未 spawn `plutil`/`reg`；无警告 |
| WP24-AC35 | `work audit --out <只读目录>/b.json` → exit 6、stderr 含路径与 OS 错误、无半文件/`.tmp*`；Managed drop-in 某文件 chmod 000 → 跳过且诊断 `permission_denied`，其余层生效、会话启动；`doctor --strict` exit 1 | `test(work_audit_out_permission_denied)`；`-p kiana-config -E 'test(managed_dropins_unreadable_is_diagnostic)'`（Unix） | 退出码 6/0/1；无半文件；诊断文件名与错误码精确；resolve 等于移除该文件后的结果；账本与配置 hash 不变 |
| WP24-AC36 | fake probe 永不返回 → 超时（默认 5000ms，测试注入 50ms）内 kill 并 `wait`、回退文件、诊断 `probe_timeout`；无僵尸进程 | `test(managed_mdm_probe_timeout_falls_back)` | 子进程在 `timeout+1s` 内回收（`try_wait`/进程表断言）；结果等于仅文件 golden；诊断含 `probe_timeout` 与来源；常量默认 5000ms 断言 |

### F. 校验脚本与 CI 示例（保留原判定）

| AC | 场景（Given/When/Then） | 验证 | 通过判据 |
|---|---|---|---|
| WP24-AC33 | 合法 bundle → exit 0、`--json` `{ok:true,errors:[]}`；digest 篡改 → exit 1 `digest_mismatch`；payload 非 JSON → `payload_invalid`；`bundleVersion:2` → `unsupported_version`；缺字段 → 对应 code；目录/不存在 → exit 2 | `nextest -p kiana-coding-agent -E 'test(work_audit_script_accepts_and_rejects)'`（`python3 scripts/check_work_audit.py`，fixtures 在 `tests/fixtures/work_audit/`） | 每 fixture 退出码与错误码精确；`--json` 键序稳定；脚本只 import 标准库（静态文本断言）；脚本自身 0/1/2 与 CLI 0-6 契约无关 |
| WP24-AC34 | `examples/ci/work-gate.yml` 存在；文本断言含 `permissions: contents: read`、`git status --porcelain=v1 --untracked-files=normal --ignore-submodules=none`、`kiana work check .* --ci`、`python3 scripts/check_work_audit.py`；`uses:` 均为 40 位 SHA；无 `pull_request_target`；不在 `.github/workflows/` 下 | `test(work_gate_example_workflow_shape)`（纯文本断言，不引入 YAML 依赖） | 每条规则断言；失败步骤显式 `exit 1`；`docs/implementation/kiana-v1/WORK-OPERATIONS.md` 链接示例且 `docs/START_HERE.md` 链接该文档 |

### G. 协议只读接入与断线（新增）

#### WP24-AC39 `ForegroundSnapshot/Delta` 只读接入与缺口重取

- 场景：Given 真实 daemon（WP21 协议）与 fake provider 产生 A 的 600 条前台事件；When TUI 与 desktop 各自连接并消费，Then 两端渲染内容一致；注入丢弃 `seq 100..120`（`from_seq != last_seq`）→ 客户端不拼接、重取快照，最终视图与完整回放一致；单行 >8 MiB 或 `inFlight` 超限 → 结构化错误并按 `hello limits` 退避。
- 验证：`tests/fixtures/protocol/foreground_gap.jsonl` 回放；`test(foreground_snapshot_delta_gap_refetch)`；两端 E2E 对照同一 fixture 的渲染 golden；`kiana-json` 字节断言。
- 通过：两端 golden 逐字节一致；丢弃区间后无错位、无重复事件（`idempotency_key` 去重）；重取恰好一次；超过 500 事件/1MiB 也触发重取；连接期间无 `serde_json` 序列化（grep + 运行时 trace）；客户端不回写派生视图（R8/M23）。

#### WP24-AC40 断线与恢复：只读、不排队

- 场景：When 工作台打开时杀掉 daemon/sidecar，Then 两端进入只读（输入框显示断线横幅，写动作禁用），本地不排队任何命令；恢复后按 `watermark` 重取快照，未读/收件箱不重复计数；恢复卡提供 9 动作且互斥（R82）；desktop sidecar 退避 250/500/1000ms 最多 3 次后转 Degraded/Failed（31 D8）。
- 验证：`test(workbench_offline_readonly_and_recover)`；假时钟断言退避序列；恢复卡 golden；`test(desktop_sidecar_restart_backoff)`。
- 通过：断线期间写动作 0 次成功、队列长度 0；恢复 ≤5s（p95）；9 动作互斥（任意时刻至多一个可用高亮）；sidecar 重启次数恰 3、时间戳为 250/500/1000ms；恢复后视图等于断线前快照 + 增量。

### H. 真实入口端到端（新增）

> 本节 AC41-AC44 均属 v3 全链认证，按「认证边界」记 `deferred`；测试可先行，不计入本计划通过。

#### WP24-AC41 真实 TUI 入口全链路（无 mock 协议；deferred）

- 状态：`deferred`（Work v3 全链认证；解锁条件见「认证边界」）。
- 场景：Given 真实 `kiana` 二进制、真实 daemon、fake provider（确定性 2 个 run + 1 个需审批工具）；When 在 PTY 中依次 `F2` 打开工作台 → `/work use A`（确认）→ `F5` 审批卡批准 → `/work submit` 产生 `Verdict` → `/work acceptance close` → 打开 `F6` 证据与收件箱 → `F4` 标记 `ack`；Then 每一步都读到真实 `ForegroundSnapshot/Delta`（后端 trace 断言），最终 Work 进入 `Accepted`，收件箱未读减少而通知 `Seen` 不变。
- 验证：`crates/kiana-coding-agent/tests/e2e/workbench_full_flow.rs`（PTY 驱动；不可用时按通用约定降级并标注）；`test(workbench_e2e_full_flow)`；后端 JSONL trace + 协议 fixture 双份留存。
- 通过：全链路一次通过；进程退出码 0；trace 中 `ForegroundSnapshot` 至少 1 次、`ForegroundDelta` ≥ 事件数、无任何客户端本地合成状态；无 `finish_work_verification`；无裸 accept；终端恢复序列齐全；无 panic。

#### WP24-AC42 后台迟到：不抢焦点、不篡改结论（deferred）

- 状态：`deferred`（Work v3 全链认证；解锁条件见「认证边界」）。
- 场景：Given A 在前台，B 在后台运行；When B 在 90 秒后完成并到达（含一条审批请求），期间用户已切到 A 并滚动；Then 焦点不变、滚动不变；B 的新结果只以计数/摘要进入收件箱，迟到结果按 `Superseded/Historical` 标注（R12），不得把已 `Rejected` 的 B 改写成 `Accepted`；通知合并且 ≤6 次/小时（D4），外部渠道只 `Open`、深链只预选（R94）。
- 验证：`test(workbench_late_result_does_not_steal_focus)`；假时钟推进；通知计数断言；快照 `workbench_late_banner_120x40.txt`。
- 通过：`FocusChanged` 次数为 0；滚动位置逐行一致；迟到条目带 `Historical` 或 `Superseded`；`Rejected` 不被覆盖（账本 hash 断言）；通知 ≤6/h、去重键一致；无自动批准。

#### WP24-AC43 重启恢复与会话重连（deferred）

- 状态：`deferred`（Work v3 全链认证；解锁条件见「认证边界」）。
- 场景：Given 工作台打开 A、有 3 条未读与 1 条 in-flight `/work submit`；When 进程被 `SIGKILL` 后重启 `kiana --resume` 并打开工作台，Then 恢复上次焦点/视图/滚动与未读数（来自快照，不来自本地缓存的重建）；in-flight 命令显示 `Unknown` 并给「重试/放弃」而非自动重放（R88）；stale fact 标 `Historical`；恢复卡 9 动作可用且互斥；source_version 变化时提示重取（R102）。
- 验证：`test(workbench_restart_restores_view)`（Unix `#[cfg(unix)]`）；`test(workbench_restart_does_not_replay_commands)`；两份快照对照（重启前后同尺寸）。
- 通过：焦点/未读数与重启前快照一致；`in-flight` 状态为 `Unknown` 且重放计数 0；恢复卡动作互斥；恢复 p95 ≤5s；无重复回执、无重复审批 decision。

#### WP24-AC44 跨端交接（TUI↔Desktop；deferred）

- 状态：`deferred`（Work v3 全链认证；解锁条件见「认证边界」）。
- 场景：Given TUI 持有焦点 A（`owner_epoch=e1`），desktop 打开同一 Work；When desktop 执行 `focus.use` 带 `expected_focus_epoch=e1` → 收到 `FocusChanged(e2)`，TUI 自动降为只读（横幅「由 desktop 接管」）；随后 TUI 以过期 `e1` 发审批 → `focus_epoch_mismatch`；desktop 发起 `handoff takeover(continue|redirect|close)` 三选一后所有权转移（04 D6 `ClaimOwner`）；期间离线端不排队、恢复后不重放；双开端 `view_pin` 只本地生效。
- 验证：`desktop/e2e/handoff.spec.ts`（Playwright，31 D15；在根 `desktop/` 独立 workspace 内运行）或等价的 WebDriver 脚本 + `test(workbench_cross_surface_handoff)`；`tests/fixtures/protocol/handoff_race.jsonl`。
- 通过：`owner_epoch` 单调递增且仅一个写者；过期 epoch 返回结构化 `UiError` 八字段；takeover 三选一必选其一后才允许写；离线期间写 0 次；恢复后无重放；两端视图对同一快照渲染差异仅为平台 chrome。

### I. 状态、尺寸、可达性、性能、渲染安全、通知（新增）

#### WP24-AC45 状态矩阵：空态/错误态/断线态/恢复态

- 场景：When 依次构造：① 五类空态（无 Work、无收件箱、无证据、无事实、无预算）；② 六类结构化错误（如 `focus_epoch_mismatch`、`approval_decision_stale`、`batch_approve_forbidden`、`protocol_line_too_large`、`snapshot_unavailable`、`sidecar_unavailable`；最终 messageKey 以 30/31 文案 catalog 为准）；③ 断线态（daemon 被杀）；④ 恢复态（恢复卡 9 动作、历史 stale 标注）；Then 每种状态有独立、可区分的渲染与文案，错误必含 `UiError` 八字段（`state`、`reason`、`message_key`、`message_args`、`doc_url`、`trace_id`、`retry_after_ms`、`suggested_action`）。
- 验证：状态矩阵 golden 目录 `tests/fixtures/workbench_states/`（每状态 120×40 + 80×24 各一份）；`test(workbench_state_matrix)`；`scripts/check_work_structured_errors.py` 静态扫描八字段。
- 通过：矩阵每格有快照且相邻状态文案不同；`UiError` 八字段 100% 出现（缺一即失败）；空态不显示假数据（fixture marker 断言）；断线态所有写控件 disabled；恢复卡 9 动作与 R82 逐项对应；无「已完成」合并文案。

#### WP24-AC46 终端尺寸矩阵与降级层级（L0-L6）

- 场景：同屏内容在 `40×15/60×20/80×24/120×40/200×50` 五档尺寸渲染；When 依次缩放，Then 布局按断点降级：≥120×40 三区、80-119 两区、60-79 单列、40-59 或 15-23 行最小模式、<40 或 <15 行纯文本；最小模式逐字段确认 allow/deny；alt-screen 在低于阈值时拒绝进入并提示；desktop 1440 三栏 / 1024-1439 两栏 / <1024 单列 sheet、最小 960×600。
- 验证：`test(workbench_breakpoint_matrix)`；五档 golden；`test(desktop_layout_breakpoints)`（Playwright 视口断言）；resize 抖动属性测试（随机 200 次尺寸变化无 panic、无错位）。
- 通过：五档快照逐字节一致；断点边界（119/120、79/80、59/60、39/40）行为精确；降级不丢四层状态带与主要动作；最小模式字段确认矩阵 100% 覆盖；desktop 三档截图基线通过；窄屏审批卡改为逐字段分页（X1 缓解）。

#### WP24-AC47 可达性、键盘与 i18n

- 场景：When 设置 `KIANA_A11Y=1` 或 desktop 开启屏幕阅读器，Then 线性输出按阅读顺序给出对象/状态/动作且不含装饰字符；全键盘可达（无鼠标路径）；`zh-CN`/`en` 两套 catalog 每个 `messageKey` 100% 覆盖；bidi 控制符、零宽字符、超宽 CJK 经 sanitizer 后不破坏布局；desktop 200% 缩放、320px 宽、WCAG AA 对比度。
- 验证：`test(workbench_a11y_linear_snapshot)`；`scripts/check_i18n_catalog.py`（两 catalog 键集合差为空）；`test(render_sanitizer_bidi_wide)`（属性测试）；Playwright axe 扫描（CI 步骤，不新增运行时依赖）。
- 通过：线性快照与视觉快照语义一致（对象集合相等）；键覆盖差集为空；sanitizer 属性测试 0 失败；键盘路径覆盖 15 类对象入口；axe 0 serious/critical；200%/320px 下关键字段（workId、四层状态、GateOutcome）仍可见。

#### WP24-AC48 性能预算门禁

- 场景：When 在参考机（记录 CPU/内存/终端）用 200 个 Work、1 条 6000 事件流压测，Then TUI：首屏 ≤150ms、冷启 ≤1.5s、120×40 渲染 p95 ≤16ms、200×50 ≤40ms、空闲 CPU ≤5%、内存增量 ≤30MB、列表 ≤200 行/页、证据按 4KiB/64KiB/32KiB 分页；Desktop：冷启 ≤1.5s、快照首屏 ≤300ms（200 Work）、33ms 合帧 p95 ≤16ms、输入回显 ≤50ms、虚拟化 200/页 100、diff >2MiB 转摘要、图片 ≤20MiB/PDF ≤50 页、空闲 CPU ≤5%、内存 ≤300MB；超预算进入精简模式。
- 验证：`test(workbench_perf_budgets)`（复用现有 bench 设施，不新增 criterion/divan）；`test(desktop_perf_budgets)`；CI 记录基线 JSON；超预算对照精简模式 golden。
- 通过：每项指标 ≤ 预算（连续 3 次取中位数）；精简模式触发与恢复条件各 1 用例；不因性能裁剪丢失四层状态带；单项 ≤10s。

#### WP24-AC49 渲染安全与通知纪律

- 场景：When fixture 内含 ANSI 转义、OSC 52/777、bidi、超长行、secret marker、绝对路径；Then 渲染只保留允许的 SGR，OSC 777/52 默认关闭，OSC 7501 只映射 L1 终态（R93）；非前台 Work 标题为 `Work w-8f3a` 形式；通知合并 ≤6 次/小时、`Dismissed` 不减未读、read/ack/Seen 三套独立（M29）；托盘/浮窗不含批准（31 D1）；外部渠道只有 `Open`。
- 验证：`test(render_escape_and_osc_policy)`；`test(notification_budget_and_unread_semantics)`；泄漏断言（secret marker 与绝对路径在全部渲染快照中 0 命中）；`scripts/check_no_approve_in_shell.py` 静态断言。
- 通过：转义/OSC 策略精确；通知计数 ≤6/h 且合并键稳定；三套未读语义各自用例；secret/路径 0 命中；托盘/浮窗动作清单不含批准；标题格式断言。

### J. 桌面端对等与产品化门禁（新增）

#### WP24-AC50 Desktop 对等、路由与安全边界（deferred）

- 状态：`deferred`（Work v3 全链认证；解锁条件见「认证边界」）。
- 场景：Given WP23 提供的 Tauri 壳与 `kiana-host` sidecar；When 走五路由 Portfolio/Work/Inbox/Approvals/Settings 与 Simple/Work 模式，Then P01-P19 与 TUI 语义对等（G2/G3/G5/G6 为平台专属，不算 gap）；CSP 恰为 `default-src 'self'; script-src 'self'; connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`；per-window capability 最小化；token 只在 Rust 主进程；stdio 单行 ≤8MiB；workspace jail；深链 `kiana://w/{uid}/r/{run_id}` 只预选（R94）；默认拒绝摄像头/麦克风/定位/剪贴板；secret 只进 OS keychain；迷你浮窗 640×168 无独立连接、托盘不含批准、单实例；`tauri` 不进根 workspace。
- 验证：`desktop/e2e/parity.spec.ts` + `desktop/e2e/security.spec.ts`（在根 `desktop/` 独立 workspace 内运行）；`test(desktop_capabilities_and_csp)`（读 tauri.conf 文本断言）；`git diff -- Cargo.toml` 为空；`scripts/check_desktop_isolation.py`（独立 workspace 断言）。
- 通过：P01-P19 逐项有对应用例（无 gap 表随 PR 提交）；CSP 字符串逐字符匹配；capability 每窗只含所需命令；恶意深链/超长行/越界路径三类攻击用例全部被拒并留诊断；`kiana-host` 崩溃最多重启 3 次后进入 Failed；无 `tauri` 依赖出现在根 workspace；诊断页（D14）可导出脱敏包。

#### WP24-AC51 可用性指标门禁（30 §12.1 + 31 §12.1；deferred）

- 状态：`deferred`（交接判断正确率与全链路成功率依赖 AC41/AC44；解锁条件见「认证边界」）。
- 场景：When 按预注册脚本执行人测（n=12，任务顺序固定，TUI 与 desktop 各一轮），Then 指标全部达标：60 秒正确选择率 ≥85%；不可逆误批 0、总体误批 ≤5%（TUI）/≤2%（desktop）；误读完成率 <5%；打断 ≤6/小时且相关性 ≥4；ReturnView 首屏 p95 ≤300ms（TUI）/≤1s（desktop）；断连恢复 p95 ≤5s 且静默写 0；审批完成中位 ≤20s（n≥8）；降级可用率 40×15 100%、60×20 ≥95%；交接判断正确率 ≥80%；全链路成功率（全程未开 TUI）≥90%；可访问任务成功率 ≥90%；SUS ≥75；缩放/语言关键字段 100%。
- 验证：仓库内 `scripts/usability/run_protocol.md`（预注册任务与阈值）+ 原始数据 `docs/usability/2026-*/`（随 PR 提交）；`scripts/usability/analyze.py`（纯标准库，阈值常量与预注册一致）。
- 通过：每项指标有样本量、分母、置信区间与原始记录；任一项未达标则该 AC 记 `fail` 且不得以「机制已测」替代；自动化只证机制、人测证可用，两者都过才可勾选（31 §12）。

#### WP24-AC52 阶段开关与未接入登记（M28）

- 场景：When 逐阶段打开 S2-S6 开关，Then 未打开阶段的对象显示「未接入 + 阶段 + 文档链接」，不显示假入口、假数据、假按钮；`/work` 子命令集与 30 §7 逐项一致（无裸 accept、无裸 reject、无 `finish_work_verification` 入口）；每个 Alt 快捷键有斜杠等价且不与现有键冲突（F3 已占用）；隐藏入口清单与入口矩阵脚本输出一一对应。
- 验证：`test(workbench_stage_gates_and_registry)`；`scripts/check_work_entry_matrix.py`（输出「对象 × 入口 × 阶段」矩阵）；help golden 断言新子命令与快捷键说明。
- 通过：15 类对象每类状态（已接入/未接入）与模块表一致；开关关闭时对应命令返回 `not_available_yet`（含阶段与 docUrl），而非空实现或伪造成功；快捷键冲突检测 0 冲突；`WORK_COMMAND_USAGE` 与 30 §7 集合相等；无 mock 验收残留（grep `todo!`/`unimplemented!` 在交互路径为 0）。

### 任务切片

| 切片 | 内容 | 依赖 | 覆盖 AC |
|---|---|---|---|
| S1 只读 CLI 与账本 | `kiana work list/show/check/audit`、退出码、活会话保护、legacy 只读 | 无（可与 WP21 并行） | AC01-06、AC11-19、AC37、AC38 |
| S2 协议消费与工作台骨架 | `kiana-session-core/src/work_protocol.rs` wire 类型唯一来源、`LocalForegroundSource`、envelope/水位/去重、F2 三栏与四层状态带 | WP21 | AC07、AC39、AC40 |
| S3 收件箱/ReturnView/焦点 | F4、ReturnView 四段、`focus.use`+`expected_focus_epoch`、`FocusChanged`、Alt+1..9 | S2 | AC08、AC42 |
| S4 审批卡与中心 | 审批卡 TTL/9 态/`decision_seq` CAS/16 字段绑定/批量只拒绝；封裸旁路（G7） | S2、WP12 审批对象 | AC10、AC45（审批相关格） |
| S5 对象面板与验收三态 | 回执 12 字段、证据分页、事实陈旧、预算祖先、CompileReport、Sub-PM 树、handoff、记忆候选；acceptance submit/close/reconcile | S3、S4、模块 13/16/19/27 | AC09、AC41 |
| S6 多端/无障碍/窄屏/通知 | 焦点租约、A11Y、尺寸矩阵、状态矩阵合拢、通知预算、渲染安全 | S3-S5 | AC43、AC45-AC49 |
| S7 离线 check 与 `--ci` | 文件族、不可判定、证据门、单行 CI 输出 | S1 | AC11-14 |
| S8 审计包 | 确定性信封、来源完整性、原子写、有界转录、跨入口 | S1 | AC15-19、AC33 |
| S9 worktree 创建 | `--worktree`、slug、脏携带、信任继承 | S1、WP07 软 | AC20-23 |
| S10 worktree 生命周期 | resume 拒绝、list/remove、孤儿清扫 | S9 | AC24-26、AC37 |
| S11 drop-ins/MDM | Managed/Enterprise 目录、优先级、macOS/Windows/Linux | WP01/WP03 | AC27-32、AC35、AC36 |
| S12 Desktop 对等/安全/E2E | 五路由、CSP/能力、sidecar 生命周期、跨端交接与 Playwright | WP22、WP23、S2-S6 | AC44、AC50 |
| S13 CI 示例与文档 | `examples/ci/work-gate.yml`、WORK-OPERATIONS、可用性脚本 | S7、S8 | AC34、AC51、AC52 |

> 切片 S3/S5/S6/S12/S13 中映射到 AC41-AC44/AC50/AC51 的判定均为 `deferred`；实现与证据可在 WP-D3/D6 解锁前先行完成，但不得计入通过，也不得作为 Work v3 认证依据。

## 风险

| # | 风险 | 影响 | 缓解 |
|---|---|---|---|
| X1 | 窄终端审批卡截断（30 §13 已知） | 误读后误批 | AC46 逐字段分页 + 最小模式 allow/deny 确认 + AC45 断线禁用 |
| X2 | 多端竞态（30 §13 已知） | 双写/重复 decision | `decision_seq` CAS + `owner_epoch` fencing + AC10/AC44 双客户端用例 |
| X3 | 四层完成语义被误读成一个「完成」（30 §13 最大风险） | 误把 `Unverified` 当 `Accepted` | 状态带四层并列 + `Unverified/StaySubmitted` 文案断言（AC07/AC41）+ AC51 误读率 <5% |
| E1 | WP21 协议缺失或形态变化 | S2 起全线 blocked | 硬依赖；S2 前不写消费代码；协议 fixture 先行 |
| E2 | Tauri 平台差异（WebView/权限） | Desktop AC 不可重复 | CI 矩阵与平台跳过标注；能力最小化；AC50 逐项用例 |
| E3 | 富审批自动化偏倚（自动化只证机制） | 误称「可用」 | AC51 人测门禁；机制与人测分开报告 |
| E4 | 长会话性能退化 | 首屏/渲染超预算 | AC48 预算门禁 + 精简模式 + 分页/虚拟化 |
| E5 | 安全边界（深链、sidecar、路径越界） | 越权读写 | AC50 攻击用例 + workspace jail + 默认拒绝；AC49 泄漏断言 |
| E6 | a11y/i18n 后补成本 | 返工 | AC47 与 S6 同期；catalog 键覆盖脚本进 CI |
| E7 | 语义漂移（TUI/Desktop 各自解释状态） | 两端结论不一致 | 共享 wire 类型唯一来源 + 同一 fixture 双端 golden（AC39/AC44） |
| E8 | 本地缓存泄露敏感内容 | 审计失败 | 本地只存 UI 偏好（D12）；AC49 secret/路径 0 命中 |

## 开放问题

| # | 问题 | 现状与建议 |
|---|---|---|
| OQ1 | 原 OQ1 退出码语义 | 已定：0-6 产品契约（通用约定），AC 沿用 |
| OQ2 | 原 OQ2 `--ci` 与 `--json` 互斥 | 已定：互斥 exit 5（AC14） |
| OQ3 | 原 OQ3 审计包路径归一化 | 已定：相对路径或 `basename+sha256`（AC15/AC16） |
| OQ4 | 原 OQ4 worktree 默认分支名前缀 | 已定：`kiana-worktree-<slug>`（AC20/AC21） |
| OQ5 | 原 OQ5 MDM 探测超时 | 已定：5000ms（AC36） |
| OQ6 | PTY E2E 驱动是否可用 | `unverified`：S2 落地时确认；不可用按通用约定降级为进程内 source + wire 回放并在 AC 标注 |
| OQ7 | `kiana-interactive`/`kiana-config`/`kiana-tui` 是否引入 `insta` | 建议不引入；用既有 golden 模式。若 WP15 已引入则改 insta 快照，判定不变 |
| OQ8 | 可用性测试执行方与排期 | 需产品/设计侧执行 n=12；脚本与阈值预注册后冻结，结果随 PR 提交 |
| OQ9 | Desktop E2E 运行环境（Playwright 版本、WebDriver） | 不新增根 workspace 依赖；若 CI 无图形环境，用 headless + 视口断言，标注平台跳过 |
| OQ10 | WP23 五路由与 Tauri 命令白名单最终形态 | 以 WP23 合入版本为准；AC50 只断言安全边界与对等表，不锁具体命令名 |

## WP 级完成定义（DoD）

1. 所有 AC 有对应测试/脚本；`blocked` 行数为 0，或每个 blocked 均有硬依赖链接与阶段标注；仅 AC41-AC44/AC50/AC51 允许 `deferred`，按「认证边界」单列且不计入通过。
2. `cargo nextest run --workspace --profile ci` 通过（先 `cargo build -p kiana-env`；已知时序 flake 重试两次并记录）；`cargo clippy` 无新增 warning；`cargo fmt --check` 通过（不得用 `cargo fmt` 改文件）。
3. `git diff -- Cargo.toml Cargo.lock` 为空；`[profile.test]` 未改；根 workspace 无 `tauri`；`reference_project/` 未改。
4. 全部落盘/协议/模型 JSON 走 `kiana-json`（grep `serde_json::to_string|to_vec|to_writer` 在相关 crate 为 0）；快照与 golden 已提交；无 `.snap.new` 遗留。
5. 真实入口证据：A→B→A（AC08）与 AC07-AC10 机制级场景的 trace/截图/日志随 PR 留存；TUI 全链路、后台迟到、重启恢复、跨端交接（AC41-AC44）按 `deferred` 留存预跑证据，解冻后转为通过证据；无 mock 协议验收。
6. 文档：`docs/implementation/kiana-v1/WORK-OPERATIONS.md` 覆盖 `work`/`worktree` 子命令、退出码、审计包、drop-ins/MDM 与工作台键位；`docs/START_HERE.md` 有入口；模块 30/31 的对象矩阵与入口矩阵在文档中有对应表。
7. 可用性：AC51 为 `deferred`，解冻后提交原始数据与 `analyze.py` 结果；未达标项记为未完成而非「后续跟进」。

