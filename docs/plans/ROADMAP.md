# Kiana 历史路线图：Agent 增强 → Work → TUI → Desktop

> **历史快照提示（2026-12-03新增）**：本文保留2026-11-28的排期、状态与当时决策入口，**不是当前施工顺序或进度权威**。当前请读[项目总计划与进度总账](PROJECT-MASTER-PLAN.md)、[完整切片台账](PROJECT-EXECUTION-LEDGER.md)及[Phase IV / Wave 20–27](plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md)。下文的“当前”“下一刀”“未开工”和旧工期均仅对原快照有效；不据此重做已有成果。
>
> 状态基线：`f089dba`（2026-11-28）。本文把 `plan/` 的 24 个 WP、`design/work-design/`
> 的 D0–D7 与 `plan/v2/` 的五份 v2 规格串成当时的施工主线；
> 原主计划保留当时的工程细节、AC 与工时来源。
> [动态修订单](design/work-design/00-DYNAMIC-AMENDMENT.md)依据
> [38 篇论文调研](../research/work-dynamic-architecture-survey.md)修订动态上下文、路由、失效与企业模块延期；
> v1 WP 和原 29 模块设计的冲突处以修订单为准。

## 0. 一页结论

- 原 24 WP 计划（709 AC / 263 切片 / 448.5 codex 日）**原样做完只达到 Codex 对等，
  不能证明 Work 模式**。原因不是 WP 质量，而是目标不同：前者优化单 Agent 循环，
  后者要证明四组权威拆分在真实任务上有效（见 `design/work-design/00-OVERVIEW.md`）。
- **A1 Agent 核心底座 → 门 A1 → B-Core 动态 Work → B-Hardening → 门 B → C TUI → D Desktop**。
  A2 扩展能力与 B-Core 后半段、B-Hardening 并行，门 A2 须在 WP21 协议冻结前通过。
- WP15 / WP21 / WP22 / WP23 / WP24 的交互语义以 v2 为准；WP12 并入 D1/D2 重写。

**当前进度 / 下一刀**：WP04-S1–S7、WP05-S1–S8、WP06-S1–S3、WP07-S1–S8 完成；下一刀 WP06-S4。
WP05 共 9 切片（S1..S8 含 S4a/S4b）。

## 1. 主线图

```
A1 Agent 核心底座
   WP01 ✅ → WP02 ✅ → WP03 ✅ → WP05 ✅ → WP04 → WP07 → WP06 → WP09
        │
        ▼  门 A1：Work 最小硬前置，提前约 80+ codex 日进入 Work（串行估算）
B-Core 动态 Work 内核与实证
   WP-D0（5 组薄契约）
     → WP-D1（SingleAgent 默认 + 动态路由 + ALAS 局部修复 + MAST 探针）
     → WP-D2（4-Zone ContextCompiler + Concord + 精确失效 + kiana-evals 4 臂消融）
     → WP-D3（独立验收 + SpecTestConflict + Incumbent 保护）
A2 Agent 扩展能力（可与 B-Core 后半段、B-Hardening 并行，遵守 §7）
   WP08 ∥ WP10 ∥ WP11（版本化记忆）∥ WP17（MemTool 有界工具集）∥ WP16 ∥ WP18（最晚 WP21 前）
        └→ 门 A2（WP21 前）
B-Hardening
   WP-D4（单机授权/审批/信任）∥ WP13 ∥ WP20（待 WP08 / WP12）
        │
        ▼  门 B（与门 A2 共同解锁 WP21）

   旁支：WP-D5（默认关闭，Elo-per-token 拐点独立重启 / Parallel Agent Teams）
         SkillGen（D3 后可选离线验证）
         WP-D7（企业/多租户模块 24/25/28/29，默认不排期）
        │
        ▼
C  TUI
   WP14 → WP21 v2（协议 v3）→ WP15 v2（Work 前台）
   WP19（运维 / 遥测 / 更新）∥
   WP-D6 的恢复、三源对账、迁移/备份演练（C 出口前）
        │
        ▼  门 C：协议快照/增量、Work 前台、恢复演练
D  Desktop
   WP22 v2 → WP23 v2 → WP24 v2（Work v1 只读消费端 + 工作台机制）
   WP-D6 的同机多客户端、gate-record v2、真实入口 E2E 随本阶段收口
        │
        ▼  门 D：桌面 E2E、零泄露、deferred 清单与产品化认证边界
```

## 2. 阶段 A：Agent 核心底座与扩展能力

目标：把单 Agent 的能力面与安全边界做到与 Codex / Claude Code 对等，
为 Work 提供权限、hook、信任、计划、沙箱、模型与工具底座。

### A1 Agent 核心底座

WP01 / WP02 已完成。

| 序 | WP | 内容 | 规格 | 规模（v1 口径） | 当前状态 |
|---|---|---|---|---|---|
| A1 | WP03 | 配置诊断与热加载 | `plan/WP03-*.md` | 8 切片 / 15d / 28 AC | 完成（S1–S8b） |
| A2 | WP05 | shell 运行时 | `plan/WP05-*.md` | 9 切片（S1..S8 含 S4a/S4b）/ 11.5d / 19 AC | S1–S8 完成 |
| A3 | WP04 | 权限规则统一解析 | `plan/WP04-*.md` | 7 / 11d / 28 AC | 完成（S1–S7） |
| A4 | WP07 | 项目信任门 | `plan/WP07-*.md` | 8 / 9.5d / 27 AC | 完成（S1–S8） |
| A5 | WP06 | hooks 全链路 | `plan/WP06-*.md` | 12 / 23d / 37 AC | 进行中（S1–S3 完成） |
| A6 | WP09 | 计划模式 / todo / AskUserQuestion | `plan/WP09-*.md` | 9 / 16d / 32 AC | 未开工 |

### A2 Agent 扩展能力

| 序 | WP | 内容 | 规格 | 规模（v1 口径） | 当前状态 |
|---|---|---|---|---|---|
| A7 | WP08 | 沙箱 | `plan/WP08-*.md` | 9 / 16d / 30 AC | 未开工 |
| A8 | WP10 | 项目指令 | `plan/WP10-*.md` | 9 / 13d / 38 AC | 未开工 |
| A9 | WP11 | 记忆 | `plan/WP11-*.md` | 9 / 14.5d / 17 AC | 未开工 |
| A10 | WP16 | 工具、web 与媒体 | `plan/WP16-*.md` | 14 / 16.5d / 24 AC | 未开工 |
| A11 | WP17 | MCP 治理 | `plan/WP17-*.md` | 10 / 16.5d / 29 AC | 未开工 |
| A12 | WP18 | 模型与认证 | `plan/WP18-*.md` | 9 / 16d / 43 AC | 未开工 |

**顺序说明**

- 按 §7 硬边收口 A1；A2 可与 B-Core 后半段并行，优先交付 WP08 以解锁 WP20。
- WP09 以计划图为唯一计划状态，todo 只作视图。骨架预留 `reads/writes` 路径范围、
  `WaitFor::{Milestone, ArtifactState}`、节点 `policy_ref`，供 D1 直接接入 AdaptOrch / SyncPlan / ALAS。
- WP10 指令带信任标签。WP11 与 WP17 后置至 A2 对接 Work 动态底座：
  WP11 候选记忆采用 Invalidation Contracts + TRACE 确定性失效与恢复准入；
  WP17 采用 MemTool 运行时有界有序活跃集与 KV-Cache 分桶稳定策略。
- 已完成切片保留；WP04 授权基底、WP05 证据戳、WP07 TrustLabel 在 B/C 增量落地。

**门 A1（进入 B-Core 的最小条件）**

- WP01–07 / WP09 完成；账本、回执、独立验收和审批中心由 B 阶段交付。
- `cargo build -p kiana-env && cargo nextest run --workspace --profile ci` 通过
  （已知时序 flake 重试两次并确认，见 `CLAUDE.md`）。
- A1 对应 M0–M2 的判定命令与演示通过，运行时、`kiana doctor`、权限、信任、hooks、计划模式有可复现证据。

**门 A2（WP21 协议前的补齐条件）**

- WP08/10/11/16/17/18 完成，WP18 保持 WP21 硬前置。
- A2 对应 M0–M2 的判定命令与演示通过，指令加载、记忆、工具治理等有可复现证据。

## 3. 阶段 B：动态 Work

B-Core 交付持久账本、可校准路由、精确失效和独立验收；B-Hardening 收口本地授权与集成。
实施契约见[动态修订单](design/work-design/00-DYNAMIC-AMENDMENT.md)。

| 分段 | WP | 内容 | 规模 | 说明 |
|---|---|---|---|---|
| B-Core | WP-D0 | 薄内核与写权限 | 6–10d | 先于 WP12，只冻五组契约：`GoalContract`（`must_not`、`IntentEdit` 墓碑）、`WorkLedger v3`、`ObservationRegistry/SourceDep`、四扩展 trait（`ContextCompiler/RoutingPolicy/FailureProbe/BudgetGovernor`）、`VerificationOutcome`（含 `SpecTestConflict`） |
| B-Core | WP-D1 | 动态派工与局部修复 | 25–35d | `SingleAgent` 默认；验图后动态切换 `PmWorkers`（最多 2 worker）；ALAS 最小受影响子图事务修复，CAS 保护已验收产物；SyncPlan 确定性 wait-for 死锁检测；MAST 在线探针零额外模型调用 |
| B-Core | WP-D2 | 上下文编译与精确失效 | 12–16d | 4-Zone 编译：A 钉死约束与稳定前缀，B 纯 Rust 机械提取，C 按模型分级并扣减 `max_thinking_reserve`，D 保留近期尾部；Concord 文件版本预组装对账；Invalidation Contracts 行级淘汰/重戳；TRACE LLM 隐式扫描仅为可选插件 |
| B-Core | WP12 | Work 与多代理重写 | 并入 D1/D2 | v1 的 17.5d 不重复计入；旧 Work API 冻结批次作接口参考 |
| B-Core | WP-D3 | 独立验收、集成、非编码 profile | 25–35d | ImpossibleBench 只读测试保护与 `SpecTestConflict` 显式退出；PDR 跨波次保留已通过测试的最佳 Incumbent，Judge 不得覆盖或丢弃；D3 后可选 SkillGen 离线对比验证 |
| B-Hardening | WP-D4 | 单机授权、信任和审批 | 20–25d | 复用 WP04 rule stage，单次令牌、egress 默认拒绝；跨租户（24）和外部 OAuth（29）归 D7 |
| B-Hardening | WP13 | headless 与 SDK | 16 / 25.5d | 工程切片可提前；Work API 待 D1 账本定型；result 字段在 S3 前决策（R15） |
| B-Hardening | WP20 | IDE / Git / review 集成 | 12 / 18d | WP08 与 WP12（D1/D2）完成后启动；组合集成与 worktree 隔离 |
| 条件扩展 | WP-D5 | 动态预算与小并行团队 | 30–40d（条件估算） | 默认关闭；按 scorer 校准 Elo-per-token 收益拐点后独立重启；Parallel Agent Teams 与等预算独立尝试配对；淘汰 AgentSpawn |
| 延期 | WP-D7 | 企业与多租户扩展 | 默认不排期 | 模块 24/25/28/29，详见 §10 |

**门 B（进入 TUI 的条件）**

- D0：schema / conformance、v2→v3 dry-run、四个崩溃点通过，同一对象双写为零。
- D1：8 条确定性不变量和真实二进制 E2E-01..07 通过；路由对照预注册
  （20–30 个私有任务，k=3），覆盖回退、死锁、局部修复和迟到结果。
- D2：过期事实拦截与无关变更误失效率达标，attestation 不匹配零请求。
  `kiana-evals` 完成四臂配对消融：`O0m+C1` / `O0m+C2_ReFold` /
  `O0m+C3_SCH` / `O1_Adaptive+C2`。报告独立验收率、pass^k、cached/uncached tokens、
  成本与耗时，以及假完成和假验收是否满足预注册上限。晋升门槛在 holdout 前冻结，
  未达标的端点或任务组维持 `SingleAgent+C1`。
- D3：seeded defect / correct patch 的 false accept / false reject 达标；
  task / composite / diverged golden 冻结，非编码 profile 可运行，冲突退出与 Incumbent 保留有回归证据。
- D4：单机零越权负测；越作用域、过期 grant、egress 绕过全拒，审批重放失败。
- WP13 result golden 冻结，WP20 worktree 不污染主工作区。
- 门 B 与门 A2 均通过后方可进入 WP21 协议冻结；WP18 保持硬前置。

## 4. 阶段 C：TUI

目标：把终端从“命令列表 + 一次性文本”升级为 Work 前台：快照/增量、ReturnView、
收件箱、审批中心、回执/证据/验收下钻；**UI 永不宣称完成**。

| 序 | WP | 内容 | 规格 | 规模 | 说明 |
|---|---|---|---|---|---|
| C1 | WP14 | 会话检查点与管理 | `plan/WP14-*.md` + work-design 改造 | 9 / 16.5d / 21 AC | WP13 后；checkpoint 按 fact/policy version 失效，与 WP12 语义统一 |
| C2 | WP21 | 控制面协议 v2（协议 v3） | `plan/v2/WP21-*.v2.md` | v2 S1–S10（v1 11 / 20d / 26 AC） | 硬前置 WP01/02/03/04/07/12/13/18；`schema_version=3`、17 个读分区、9 态审批、`decision_seq` CAS、慢订阅者溢出契约；R11 在 S8 前决策 |
| C3 | WP15 | 命令表面与 TUI 精修 v2（Work 前台） | `plan/v2/WP15-*.v2.md` | v2 S1–S6；旧 20 AC 保留为工程层 AC19–AC32 | 硬前置 WP21；四层完成语义、ReturnView、收件箱、审批中心、15 类对象矩阵 |
| C4 | WP19 | 运维、遥测与更新 | `plan/WP19-*.md` | 15 / 25.5d / 36 AC | WP03 后即可与 WP21/15 并行；`/stats` 与 `kiana stats --json` 同字节、OTel、更新回滚；R9 在 S6 前决策 |
| C5 | WP-D6（前半） | 恢复、三源对账、迁移/备份演练 | work-design P6 | 计入 D6 的 35–45d | C 出口前完成恢复顺序与演练；同机多客户端、gate-record v2、能力台账、真实入口 E2E 放到 D |

**门 C（进入 Desktop 的条件）**

- `hello` 完整协商（`protocol_schema` / `work_ledger_schema` / features / capabilities /
  `last_seq` / `ack_watermark`）；`schema_version=3` 与 legacy 投影可用。
- `foreground.snapshot` + `foreground.delta` 的 `from_seq == last_seq` 约束、
  溢出契约与 `resnapshot_required` 验证通过；事实事件不静默丢。
- 审批 9 态、`decision_seq` CAS、first-decision-wins、`E_CONFLICT{current}`、
  单次 token 全部有测试。
- WP15 v2 的 AC01–AC18 与 AC33–AC36 通过：四层状态并列展示、空态/错误态/未知、
  断线重连、焦点 lease、收件箱、审批中心、回执/证据/验收下钻、性能与渲染安全。
- `/work` 只读展示零写调用；`Unverified` 不被显示为 `Accepted` / `Passed`。
- WP19 的 `/stats`、OTel 三信号、更新 SHA256/原子替换/回滚通过。
- D6 的恢复顺序、三源对账、迁移/备份/回滚演练通过（真实二进制）。

## 5. 阶段 D：Desktop

目标：交付同机多客户端的桌面工作台，作为 Work v1 的只读消费端与交互面；
产品化认证边界收窄为“Work v1 只读消费端 + 工作台机制”，不冒充 Work v3 认证。

| 序 | WP | 内容 | 规格 | 规模 | 说明 |
|---|---|---|---|---|---|
| D1 | WP22 | 桌面 MVP v2 | `plan/v2/WP22-*.v2.md` | v2 S0–S10（v1 10 / 19d / 34 AC） | 硬前置 WP21；Tauri 2 + `kiana-host` sidecar（stdio JSONL）；五路由；`work_uid` 幂等 + GoalContract 冻结；v1 只做同机多客户端；R8/R9 在开工前决策 |
| D2 | WP23 | 桌面 v1 v2 | `plan/v2/WP23-*.v2.md` | v2 S1–S16（v1 31 / 61d / 33 AC） | `desktop/src-tauri` 独立 workspace + `--manifest-path` 门禁，tauri 永不进根 workspace；a11y/i18n 从 S1 建；检查点/文件/终端/设置/更新 |
| D3 | WP24 | Work 产品化 v2（只读消费端） | `plan/v2/WP24-*.v2.md` | v1 9 / 13.5d / 38 AC | 硬依赖 WP21/15/22/23；保留 AC01–06、AC11–38（CLI/退出码/审计/worktree/drop-ins/MDM/CI）；AC41–44/50/51 标 `deferred`；R6 在 S1、R7 在 S8 前决策 |
| D4 | WP-D6（后半） | 同机多客户端、gate-record v2、真实入口 E2E | work-design P6 | 计入 D6 的 35–45d | 与 WP23/24 一起收口；能力台账不得用历史报告充抵 |

**门 D（完成条件）**

- WP22：`kiana-desktop --smoke` 输出 `{"ok":true,"sidecar":"ready","sessions":N}`；
  审批 `args` 不出现在事件/日志/stderr/host://event/崩溃报告/快照；
  `permission_card` 畸形输入 fail-closed 且不落决定。
- WP23：六层测试与三条 E2E 路径（不可用驱动时按“协议回放 + 组件测试 + 手工清单”降级并记录）；
  根 `cargo metadata` 无 tauri；更新失败可回滚；a11y/i18n 基础契约从 S1 生效。
- WP24：AC01–06、AC11–38 通过；AC07–AC10 的真实入口场景通过；`deferred` 清单显式；
  `kiana work` 退出码、审计包两次 `cmp` 相同、worktree 无污染、MDM/drop-ins/CI 示例可用。
- 全仓最终门禁：`cargo build -p kiana-env && cargo nextest run --workspace --profile ci`；
  已知 flake 处理规则见 `CLAUDE.md`；`cargo fmt --check`、clippy、`Cargo.lock` 无变化。

## 6. 为什么是这个顺序

1. **Work 需要 Agent 底座**：门 A1 先交付权限规则、hooks、信任门、计划与运行时。
   A2 与 B 并行补齐扩展能力；WP08 解锁 WP20，门 A2 须在 WP21 前通过。
2. **WP-D0 必须先于 WP12**：Work v3 的领域对象、写权限与迁移基线若不先冻结，
   WP12 会把旧语义写进账本，后面每个阶段都要迁移。
3. **验收必须独立于执行**：D3 的独立验收门先于 TUI/桌面的“完成”展示，
   否则 UI 只能展示模型自述或 PM 自判，正是 v2 要删除的旧形态。
4. **协议是前端的地基**：WP21 把 Work 语义冻结成 wire format；WP15/WP22 只能消费，
   不能各自造推断。v2 把依赖反转为硬链：**WP21 → WP15/WP22 → WP23 → WP24**。
5. **桌面最后**：桌面同时消费协议、TUI 对等语义、检查点、更新与审批中心；
   提前开工只会把未定的对象再实现一遍（旧 WP22/23 的 WorkGraph 就是教训）。

## 7. 依赖硬边（不可违反）

**配置与运行时**

- WP01 → WP02 → WP03。
- WP05 需 WP01/02/03；WP04 需 WP01/02/03/05。
- WP07 需 WP01；WP06 需 WP01/03/04/07；WP08 需 WP01/02/03/04。
- WP09 需 WP01/02/03/04/05；WP10 需 WP01/02/03/07；WP11 需 WP01/02/04。

**Work**

- WP12 需 WP01/03/04/06/07/09 **且需 WP-D0**。
- WP13 需 WP01/02/04/06；涉及 Work API 的切片需 D1 账本定型。
- WP14 需 WP13；WP20 需 WP01/03/05/06/08/12。
- WP21 需 WP01/02/03/04/07/12/13/18；WP14 为接口依赖。

**协议与前端**

- WP18 → WP21；WP12/13 → WP21；WP21 → WP15 / WP22；
  WP23 需 WP22/21/14/12/17/11/01/03/07；
  **WP15 + WP21 + WP22 + WP23 → WP24**（v2 反转为硬依赖）。
- WP19 与 WP15/22 是接口关系，不阻塞；但 WP22 的更新 UI 需 WP19 先收口。

**Work 设计序列**

- 门 A1 → B-Core；D0 → D1 → D2 → D3 → D4。门 A2 与门 B 均须在 WP21 前通过。
- D5 只在 D1–D3 的预注册证据成立后触发，默认关闭；SkillGen 可在 D3 后离线验证。
- D7 默认不排期，不进入 A1/A2/B/C/D 阶段门。
- D6 的恢复、三源对账、迁移/备份演练在 C 出口前；同机多客户端、gate-record v2、
  能力台账与真实入口 E2E 随 D 收口。

## 8. 需要用户决策的点（来自主计划 7.2）

| 编号 | 内容 | 截止切片 | 当前建议 / 状态 |
|---|---|---|---|
| R15 | headless result 字段是否收窄/承诺稳定 | WP13-S3 冻结 golden 前 | 先按 AC0.3 冻结；裁剪走版本化 |
| R12 | `/init` 写 `AGENTS.md` 还是 `CLAUDE.md` | WP10-S7 前 | 建议默认 `AGENTS.md`，保留 `CLAUDE.md` 兼容候选 |
| R13 | 非交互 MCP 项目 server 批准 | WP17-S4 前 | 默认 fail-closed，是否提供显式 allow 开关需确认 |
| R10 | Linux keyring 依赖（`secret-tool`/libsecret） | WP18-S1 前 | 允许依赖则 auto 默认；否则 auto 降级 file + 一次性告警 |
| R11 | `--serve-allow-remote` 的 TLS/配对与回环限制 | WP21-S8 前 | MVP 默认拒绝非回环；远程不进入 MVP |
| R9 | 自更新与 SDK 发布策略（更新源、签名、npm 离线） | WP19-S6 / WP22-S1 前 | 先冻结“更新源 + 签名 + 回滚”三件事 |
| R8 | macOS 真机/CI、桌面签名与公证、更新签名 | WP08-S6 / WP22-S8 前 | 无真机时把 AC 标人工验收并记录证据；签名失败拒绝安装 |
| R6 | `kiana work` 退出码 2 与 auth `invalid_state` 冲突 | WP24-S1 前 | 建议保留 2 并在 `WORK-OPERATIONS.md` 明确例外，不得两套语义并存 |
| R7 | MDM 标识（发布后不可改） | WP24-S8 前 | 确认 macOS 偏好域与 Windows 注册表键（占位 `com.kiana.agent`、`HKLM\SOFTWARE\Policies\Kiana`） |
| R14 | 面板/错误文案语言 | M1 前 | 已按长期约定执行：JSON 字段/错误码英文，TUI/CLI 人读文案中文 |

到达对应切片**开工前**用 AskUserQuestion 与用户确认；未确认不得派发该切片。
R14 已有长期约定，不再单独提问；若用户改变口径，须在对应 golden 冻结前提出。

## 9. 估算与校准

- v1 口径：24 WP、709 AC、263 切片、448.5 codex 日；关键路径约 218.5 日。
- A1 的 WP03/05/04/07/06/09 合计 86 日（v1，含已完成切片）；A2 合计 92.5 日。
  提前约 80+ 日指拆去 A2 串行等待的量级，实际提前量取决于并行度及 §7 硬边。
- Work 必做 D0–D4 与 D6 合计 123–166 日（各包相加，含 D6 跨 C/D 工作）；
  WP12 的 17.5 日由 D1/D2 取代。D5 条件估算 30–40 日，SkillGen 与 D7 不计入必做工期。
- v2 的五份规格尚未重新拆分切片；WP15/21/22/23/24 的 v1 数字只作历史参照，
  真实工作量预计高于 v1，不在本表承诺。
- D0 完成后用 pilot 重新校准 D1/D2 与后续阶段；每次校准更新本节与相关 WP 的切片表。

## 10. 可裁剪与明确不做

- **WP-D5 默认关闭**。独立重启须验证 Elo-per-token 拐点，小团队须有同预算增益证据。
  D5 须通过预注册收益、预算对账、崩溃点和暂停恢复门槛。
  AgentSpawn 淘汰；SkillGen 仅在 D3 后按独立 holdout 结果决定是否版本化挂载。
- **WP-D7 默认不排期**。推迟模块 24 多租户/跨主体转移、25 全存储 `StorageEpoch` 注册表、
  28 跨 Work 组合锁与合并、29 外部 OAuth 连接器；首期保留单机身份、兼容读取、本地隔离与效果对账。
- **WP24 的 AC41–AC44、AC50、AC51 标 `deferred`**：真实入口 E2E 的认证边界、
  桌面端对等与可用性人测需认证体系（WP-D3/D6）；未解锁不计通过。
- D6 保留本地恢复、迁移/备份、同机多客户端与真实入口；WP24 v2 的认证边界以门 D 为准。
- 主计划 §9 的“明确不做”清单继续有效；从清单移出任何一项须先经用户决策并补 AC/切片。

## 11. 状态维护

- 每完成一个切片：更新第 2–5 节状态表与 `README.md` 的进度段。
- 每通过一个阶段门：在对应门下列出证据（commit、测试命令、报告路径）。
- 动态架构及其延期范围按本轮修订单执行。其他规格变更：先改 `plan/` 或 `plan/v2/`，再改本文；本文不复制 AC 细节，只保留顺序与门。
- 新增 Work 设计 WP（D 系列）：在 `design/work-design/` 下补切片书，再进 `slices/`。
