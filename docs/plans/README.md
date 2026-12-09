# Kiana 计划与设计目录（docs/plans）

本目录保存 Kiana 的实施计划、Work 领域设计、UI/协议审计、切片任务书与 codex 报告。
2026-11-27 重组为五块：规格在 `plan/`，设计依据在 `design/`，执行记录在 `slices/`，
一次性材料在 `scratch/`，日志在 `logs/`（不入库）。

> 历史文档里写的 `/tmp/kplan/...` 是迁移前路径；按下面的[路径映射](#路径映射历史文档按此阅读)阅读。
> **当前统一入口：[项目总计划与进度总账](PROJECT-MASTER-PLAN.md)**，配套[完整切片证据台账](PROJECT-EXECUTION-LEDGER.md)及[731项审计需求台账](PROJECT-REQUIREMENTS-LEDGER.md)。
> 当前施工规格为[Phase IV / Wave 20–27](plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md)；[ROADMAP.md](ROADMAP.md)保留2026-11-28历史快照，不再代表当前进度。

## 先读哪份

| 你想知道 | 读 |
|---|---|
| 全历史怎么串、现在做到哪、下一步如何执行和验收 | [统一总计划](PROJECT-MASTER-PLAN.md) |
| 全部切片身份、任务/结果缺口、父片拆分 | [切片证据台账](PROJECT-EXECUTION-LEDGER.md) |
| 389项PM需求与342项工程缺陷逐项目录 | [审计需求台账](PROJECT-REQUIREMENTS-LEDGER.md) |
| 当前产品目标与施工切片 | [Master PRD v2.2](../specs/KIANA_MASTER_PRD_v2.md)、[UI/UX 与全功能 IDE/TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md)、[动态模型与 Agent 集群工作流规格](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)、[v1.0/v1.1/v2.0 发布治理](../release/RELEASE_ROADMAP_AND_GOVERNANCE.md)、[v1.0 施工切片总表](plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md)与[Phase IV](plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md) |
| Phase I–III 已有阶段成果与历史收口 | [W1–13总账](plan/2026-12-02-EXECUTION-PLAN.md)、[W14–19整改总账](plan/2026-12-02-AUDIT-REMEDIATION-PLAN.md) |
| 11-28当时的Agent→Work→TUI→Desktop编排 | [历史路线图](ROADMAP.md) |
| 24 个 WP 的完整规格、AC、切片、工时、DAG | `plan/00-MASTER-PLAN.md` 与 `plan/WP*.md` |
| 覆盖度与明确不做的条目 | `plan/01-COVERAGE.md` |
| Work 模式的领域设计（D0–D6、31 个模块） | `design/work-design/00-OVERVIEW.md` 与 `design/work-design/modules/` |
| 38 篇 2025–2026 前沿动态 Agent 论文调研与 Rust 架构蓝图 | [`docs/research/work-dynamic-architecture-survey.md`](../research/work-dynamic-architecture-survey.md) |
| 原 29 模块 Work 设计的动态化修订单与 D7 延期边界 | [`design/work-design/00-DYNAMIC-AMENDMENT.md`](design/work-design/00-DYNAMIC-AMENDMENT.md) |
| Always-On PM、CLM与M0→M3单因子演进设计 | [Work v2.3封版设计](design/work-design/01-ALWAYS-ON-PM-CLM-ARCHITECTURE.md) |
| 阶段 B 动态 Work 实施规格，取代旧 WP12 的 Work 语义 | `plan/WP-D0..D4-*.md` |
| WP15/21/22/23/24 的 Work-Centric v2 规格 | `plan/v2/*.v2.md` |
| UI 契约、TUI/桌面/协议审计 | `design/wf-ui/` |
| 功能差距调研（24 份） | `design/feature-gap/` |
| 某个切片当时怎么派发、codex 报了什么 | `slices/` |
| 架构决策与 V1.1 规范 | 仓库的 `docs/implementation/kiana-v1/`（不在本目录） |

## 目录结构

```
docs/plans/
├── README.md                  # 本文件：索引、权威关系、路径映射
├── PROJECT-MASTER-PLAN.md      # 当前统一入口：全历史、现状、剩余工作与验收
├── PROJECT-EXECUTION-LEDGER.md # 全切片身份、文件证据与缺口
├── PROJECT-REQUIREMENTS-LEDGER.md # 389项PM + 342项工程审计输入
├── ROADMAP.md                 # 历史快照：2026-11-28
├── plan/                      # 旧WP、v2及日期化Phase I–IV施工规格
│   ├── 00-MASTER-PLAN.md      # 工程编排、DAG、工时、冻结批次、7.2 决策项
│   ├── 01-COVERAGE.md         # 覆盖矩阵与显式不做
│   ├── WP01..WP24-*.md        # 各 WP 的 AC、切片、验收命令
│   ├── WP-D0..D4-*.md        # 阶段 B 动态 Work 实施规格，取代旧 WP12 的 Work 语义
│   └── v2/                    # WP15/21/22/23/24 的 v2 规格（取代 v1 交互语义）
├── design/
│   ├── work-design/           # Work 领域设计：00-OVERVIEW + modules/（31 个模块）
│   │   └── 00-DYNAMIC-AMENDMENT.md  # 原 29 模块的动态化修订单与 D7 延期边界
│   ├── wf-ui/                 # UI 契约、TUI/桌面/协议/work 审计、G1–G6 契约
│   ├── feature-gap/           # 24 份功能差距调研
│   └── goal-contract-work/    # 目标契约相关输入材料
├── slices/                    # 每个切片的 head/tail/task/result 与 base commit
├── scratch/                   # 一次性分析稿、脚本、清单（不是规格）
└── logs/                      # codex 与测试日志、pid（gitignore，不入库）

docs/research/
└── work-dynamic-architecture-survey.md  # 38 篇 2025–2026 动态 Agent 论文调研与 Rust 架构蓝图
```

## 权威顺序与取代关系

0. **当前范围、进度与验收**：[统一总计划§3](PROJECT-MASTER-PLAN.md#文档权威与状态口径)区分产品目标、架构契约、施工顺序和真实证据。产品目标为Master PRD v2.2与[UI/UX 全功能 IDE/TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md)，当前切片规格为Phase IV与U0–U4；任务书/结果自述/历史Grand Gate不直接等于当前发布PASS。
1. **架构层**：根约束、`docs/implementation/kiana-v1/` 的 ADR/SPEC及`docs/adr/ADR-W01..W14.md`共同约束实现；冲突须显式修订，不仅按日期覆盖。
2. **交互语义**：`plan/v2/` 的 WP15/21/22/23/24 **取代** `plan/WP15|WP21|WP22|WP23|WP24-*.md`
   的交互语义。v1 文件保留作历史与工程层来源；v2 明确保留的旧 AC 以 v2 的编号为准
   （例如 WP15 旧 20 条 AC 在 v2 中成为工程层 AC19–AC32）。
3. **Work 领域语义**：`design/work-design/00-OVERVIEW.md` 提供基础设计，动态 Work 与 D7 延期以
   [`00-DYNAMIC-AMENDMENT.md`](design/work-design/00-DYNAMIC-AMENDMENT.md) 为准。
   阶段 B 的 `plan/WP-D0..D4-*.md` 取代旧 WP12 的 Work 语义。后续[Work v2.3](design/work-design/01-ALWAYS-ON-PM-CLM-ARCHITECTURE.md)演进PM/上下文组织；账本、信任和独立验收等不变量继续沿用，具体续接见统一总计划§6。
4. **工程量**：`plan/00-MASTER-PLAN.md` 仍是切片拆分（v1 口径）、工时估算、冻结批次与
   依赖 DAG 的来源；被 v2 或 D 系列改写的 WP，其切片需要重拆，不能直接照抄 v1 数字。
5. **审计与调研**：`design/wf-ui/` 是 v2 规格的审计依据；`design/feature-gap/` 与
   `design/goal-contract-work/` 是输入材料，不是规格。

## 当前进度入口（2026-12-03）

当前处于Phase IV产品化，多波次交叉推进；现存W20–W27任务/结果为60/33，27份任务暂缺结果，缺报告不代表未实现。2026-12-04已定稿[UI/UX 与全功能 IDE/TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md)（U0–U4，接管旧UI补丁切片）。Phase I–III总账已有历史收口记录，但本次文档整理未复跑任何构建、测试或产品验收。真实进度、局部接线与下一步见[统一总计划§7–9](PROJECT-MASTER-PLAN.md#当前执行证据与未收口范围)。

### 保留的历史进度（WP06-S3完成，2026-11-28）

下表仅复述原快照；“其余未开工”不是今天结论。

| WP | 状态 |
|---|---|
| WP01 配置单一真源 | 完成（S1–S8） |
| WP02 配置 CLI / profiles / env | 完成（S1–S6） |
| WP03 配置诊断与热加载 | 完成（S1–S8b） |
| WP04 权限规则统一解析 | 完成（S1–S7） |
| WP05 shell 运行时 | 完成（S1–S8） |
| WP06 hooks 全链路 | 进行中（S1–S3 完成） |
| WP07 项目信任门 | 完成（S1–S8） |
| 其余 WP 与 WP-D0..D6 | 未开工 |

该历史快照的完整状态表、阶段门与依赖硬边见[历史路线图](ROADMAP.md)；不得以其“下一刀”覆盖当前总计划。

## 路径映射（历史文档按此阅读）

| 历史写法 | 现在位置 |
|---|---|
| `/tmp/kplan/...` | `docs/plans/...` |
| `/tmp/kplan/plan/...` | `docs/plans/plan/...` |
| `feature-gap/...` | `docs/plans/design/feature-gap/...` |
| `wf-ui/...` | `docs/plans/design/wf-ui/...` |
| `work-design/...` | `docs/plans/design/work-design/...` |
| `goal-contract-work/...` | `docs/plans/design/goal-contract-work/...` |
| 根下平铺的 `WPxx-Sx_*.md` / `_base.txt` | `docs/plans/slices/` |
| 根下平铺的 `*.log` / `*.pid` | `docs/plans/logs/`（不入库） |
| 根下平铺的一次性分析/脚本 | `docs/plans/scratch/` |

## 工作约定

- **新切片**：沿用所属计划的`WPxx-*`或`Wxx-*`身份，不混号；任务写`_task.md`，结果写`_result.md`，必要时附head/tail/base。基线同时记录HEAD与dirty摘要、跨仓版本；拆片注明父子范围。
- **日志**：codex 与构建/测试日志进 `logs/`，文件名 `WPxx-Sx.log`；已被 `.gitignore` 覆盖。
- **一次性材料**：只有一次价值的分析、路径清单、验证脚本进 `scratch/`，不要放根目录。
- **进度维护**：更新[统一总计划](PROJECT-MASTER-PLAN.md)和两份台账，里程碑变更同步导航；旧路线图及历史总账保留原时点，不再维护为当前状态。独立审核、宿主复跑与真实产品门禁分开记账。
- **提交**：规格/任务书/报告随仓库提交（代码与文档可同 commit）；`logs/`、`scratch/`
  中的日志与 pid 不入库；不得提交 `*.snap.new`。
