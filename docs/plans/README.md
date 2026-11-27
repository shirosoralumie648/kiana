# Kiana 计划与设计目录（docs/plans）

本目录保存 Kiana 的实施计划、Work 领域设计、UI/协议审计、切片任务书与 codex 报告。
2026-11-27 重组为五块：规格在 `plan/`，设计依据在 `design/`，执行记录在 `slices/`，
一次性材料在 `scratch/`，日志在 `logs/`（不入库）。

> 历史文档里写的 `/tmp/kplan/...` 是迁移前路径；按下面的[路径映射](#路径映射历史文档按此阅读)阅读。
> 施工顺序与当前进度看 **[ROADMAP.md](ROADMAP.md)**；本文件只负责索引与权威关系。

## 先读哪份

| 你想知道 | 读 |
|---|---|
| 现在做到哪、下一步做什么、四个阶段怎么串 | `ROADMAP.md` |
| 24 个 WP 的完整规格、AC、切片、工时、DAG | `plan/00-MASTER-PLAN.md` 与 `plan/WP*.md` |
| 覆盖度与明确不做的条目 | `plan/01-COVERAGE.md` |
| Work 模式的领域设计（D0–D6、31 个模块） | `design/work-design/00-OVERVIEW.md` 与 `design/work-design/modules/` |
| WP15/21/22/23/24 的 Work-Centric v2 规格 | `plan/v2/*.v2.md` |
| UI 契约、TUI/桌面/协议审计 | `design/wf-ui/` |
| 功能差距调研（24 份） | `design/feature-gap/` |
| 某个切片当时怎么派发、codex 报了什么 | `slices/` |
| 架构决策与 V1.1 规范 | 仓库的 `docs/implementation/kiana-v1/`（不在本目录） |

## 目录结构

```
docs/plans/
├── README.md                  # 本文件：索引、权威关系、路径映射
├── ROADMAP.md                 # 主线：Agent 增强 → Work → TUI → Desktop
├── plan/                      # 24 个 WP 的规格（v1 主体）
│   ├── 00-MASTER-PLAN.md      # 工程编排、DAG、工时、冻结批次、7.2 决策项
│   ├── 01-COVERAGE.md         # 覆盖矩阵与显式不做
│   ├── WP01..WP24-*.md        # 各 WP 的 AC、切片、验收命令
│   └── v2/                    # WP15/21/22/23/24 的 v2 规格（取代 v1 交互语义）
├── design/
│   ├── work-design/           # Work 领域设计：00-OVERVIEW + modules/（31 个模块）
│   ├── wf-ui/                 # UI 契约、TUI/桌面/协议/work 审计、G1–G6 契约
│   ├── feature-gap/           # 24 份功能差距调研
│   └── goal-contract-work/    # 目标契约相关输入材料
├── slices/                    # 每个切片的 head/tail/task/result 与 base commit
├── scratch/                   # 一次性分析稿、脚本、清单（不是规格）
└── logs/                      # codex 与测试日志、pid（gitignore，不入库）
```

## 权威顺序与取代关系

1. **架构层**：`docs/implementation/kiana-v1/` 的 ADR/SPEC 是最高权威，不在本目录。
2. **交互语义**：`plan/v2/` 的 WP15/21/22/23/24 **取代** `plan/WP15|WP21|WP22|WP23|WP24-*.md`
   的交互语义。v1 文件保留作历史与工程层来源；v2 明确保留的旧 AC 以 v2 的编号为准
   （例如 WP15 旧 20 条 AC 在 v2 中成为工程层 AC19–AC32）。
3. **Work 领域语义**：`design/work-design/00-OVERVIEW.md` 是 Work 的权威裁决。它把 24 WP 中的
   WP04–WP24 逐项标注为保留/改造/重写/降级，并新增 WP-D0..WP-D6。与 v1 WP 文本冲突时，
   以 work-design 的裁决与 v2 规格为准。
4. **工程量**：`plan/00-MASTER-PLAN.md` 仍是切片拆分（v1 口径）、工时估算、冻结批次与
   依赖 DAG 的来源；被 v2 或 D 系列改写的 WP，其切片需要重拆，不能直接照抄 v1 数字。
5. **审计与调研**：`design/wf-ui/` 是 v2 规格的审计依据；`design/feature-gap/` 与
   `design/goal-contract-work/` 是输入材料，不是规格。

## 当前进度（截至 WP03-S7a，2026-11-27）

| WP | 状态 |
|---|---|
| WP01 配置单一真源 | 完成（S1–S8） |
| WP02 配置 CLI / profiles / env | 完成（S1–S6） |
| WP03 配置诊断与热加载 | 进行中（S1–S7a 完成，S7b–S8 待做） |
| WP04 权限规则统一解析 | 进行中（S1–S3 完成，S4–S7 待做） |
| WP05 shell 运行时 | 进行中（S1 完成，S2–S9 待做） |
| WP07 项目信任门 | 进行中（S1 完成，S2–S8 待做） |
| 其余 WP 与 WP-D0..D6 | 未开工 |

完整状态表、阶段门与依赖硬边见 `ROADMAP.md`。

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

- **新切片**：写 `slices/WPxx-Sx_head.md`、`_tail.md`、`_task.md`，派发前用
  `slices/WPxx-Sx_base.txt` 记录基线 commit；codex 报告写 `_result.md`。
- **日志**：codex 与构建/测试日志进 `logs/`，文件名 `WPxx-Sx.log`；已被 `.gitignore` 覆盖。
- **一次性材料**：只有一次价值的分析、路径清单、验证脚本进 `scratch/`，不要放根目录。
- **进度维护**：每完成一个切片更新 `ROADMAP.md` 的状态表；里程碑或阶段门变化时同步
  本文件的进度段。
- **提交**：规格/任务书/报告随仓库提交（代码与文档可同 commit）；`logs/`、`scratch/`
  中的日志与 pid 不入库；不得提交 `*.snap.new`。
