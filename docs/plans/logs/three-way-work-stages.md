# 正式 Work 切换评测的失效阶段

截至 2026-12-09T08:14:19.676081+00:00，冻结的 432 格中有 345 格进入并完成独立终验，87 格在中间验收失败后停止。独立终验失败 2 格，超时 0 格，0 格有进行中的回执，0 格尚无回执。另外有 0 格为客户端、基础设施或证据异常。

## 三方按模型与任务顺序的阶段计数

每格依次列出 **已确认投递 / 已验 / 失败**。用户阶段以原生 CLI 确认回合为投递证据。最后一列阶段是控制器的独立验收，以收到验收回执确认已进入。serial 的顺序是 A 首次、A 再次、B，switch 的顺序是 A 首次、B、A 再次。

| 产品 | 模型 | 顺序 | 计划 | A 首次 | B | A 再次 | 独立终验 | 首次失败时切回情况 | 超时 |
|---|---|---|---:|---:|---:|---:|---:|---|---:|
| kiana | deepseek-v4.1-flash | serial | 36 | 36/36/2 | 32/32/0 | 34/34/2 | 32/32/0 | 串行 4 | 0 |
| kiana | deepseek-v4.1-flash | switch | 36 | 36/36/5 | 31/31/3 | 28/28/1 | 27/27/0 | 尚未切回即中止 8、已切回原 A 1 | 0 |
| codex | deepseek-v4.1-flash | serial | 36 | 36/36/0 | 31/31/2 | 36/36/5 | 29/29/0 | 串行 7 | 0 |
| codex | deepseek-v4.1-flash | switch | 36 | 36/36/1 | 35/35/4 | 31/31/5 | 26/26/1 | 尚未切回即中止 5、已切回原 A 6 | 0 |
| claude-code | deepseek-v4.1-flash | serial | 36 | 36/36/1 | 31/31/0 | 35/35/4 | 31/31/0 | 串行 5 | 0 |
| claude-code | deepseek-v4.1-flash | switch | 36 | 36/36/0 | 36/36/1 | 35/35/2 | 33/33/0 | 尚未切回即中止 1、已切回原 A 2 | 0 |
| kiana | glm-5.3-flash | serial | 36 | 36/36/1 | 31/31/0 | 35/35/4 | 31/31/0 | 串行 5 | 0 |
| kiana | glm-5.3-flash | switch | 36 | 36/36/2 | 34/34/2 | 32/32/3 | 29/29/0 | 已切回原 A 3、尚未切回即中止 4 | 0 |
| codex | glm-5.3-flash | serial | 36 | 36/36/5 | 28/28/2 | 31/31/3 | 26/26/1 | 串行 11 | 0 |
| codex | glm-5.3-flash | switch | 36 | 36/36/4 | 32/32/5 | 27/27/4 | 23/23/0 | 尚未切回即中止 9、已切回原 A 4 | 0 |
| claude-code | glm-5.3-flash | serial | 36 | 36/36/3 | 31/31/2 | 33/33/2 | 29/29/0 | 串行 7 | 0 |
| claude-code | glm-5.3-flash | switch | 36 | 36/36/2 | 34/34/4 | 30/30/1 | 29/29/0 | 尚未切回即中止 6、已切回原 A 1 | 0 |

“已切回原 A”要求 B 已完成原生回合，并且 A 再次使用首次 A 的原会话。Kiana 还须从不同的 B Work 回到同一个 A Work。串行组单列。严格检查点会阻止后续阶段，因此每格最多计一次验收失败。运行中、证据缺失、超时和未投递均单列。

## 四个任务族的首个失败

| 任务族 | 计划 | 首次失败总数 | A 首次 | B | A 再次 | 独立终验 | 终验已验 | 超时 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 日常切换 | 108 | 11 | 3 | 8 | 0 | 0 | 97 | 0 |
| 规则冲突 | 108 | 9 | 4 | 1 | 2 | 2 | 101 | 0 |
| 状态变更 | 108 | 6 | 2 | 2 | 2 | 0 | 102 | 0 |
| 重启与调查 | 108 | 63 | 17 | 14 | 32 | 0 | 45 | 0 |

## 实际投递与原生 CLI 操作

核对了 432/432 次试次的封存回执和逐进程输出。共核实 1477 次原生 CLI 调用、1205 个已确认用户阶段，91 个阶段因更早检查点失败而未投递，0 个阶段的操作数未知。每次调用启动一个 CLI 进程。一次进程可同时处理控制命令和用户提示。真实用户的手动操作数未采集。

| 产品 | 模型 | 顺序 | 操作可核 / 计划 | 提示已投递 / 未投递 / 未知 | CLI 进程 | 首次使用会话 / 复用会话的提示 | A、B 目标变更 | Work 创建 / use / focus |
|---|---|---|---:|---:|---:|---:|---:|---:|
| kiana | deepseek-v4.1-flash | serial | 36 / 36 | 102 / 6 / 0 | 170 | 36 / 66 | 32 | 68 / 102 / 102 |
| kiana | deepseek-v4.1-flash | switch | 36 / 36 | 95 / 13 / 0 | 162 | 36 / 59 | 59 | 67 / 95 / 95 |
| codex | deepseek-v4.1-flash | serial | 36 / 36 | 103 / 5 / 0 | 103 | 67 / 36 | 31 | 不适用 |
| codex | deepseek-v4.1-flash | switch | 36 / 36 | 102 / 6 / 0 | 102 | 71 / 31 | 66 | 不适用 |
| claude-code | deepseek-v4.1-flash | serial | 36 / 36 | 102 / 6 / 0 | 102 | 67 / 35 | 31 | 不适用 |
| claude-code | deepseek-v4.1-flash | switch | 36 / 36 | 107 / 1 / 0 | 107 | 72 / 35 | 71 | 不适用 |
| kiana | glm-5.3-flash | serial | 36 / 36 | 102 / 6 / 0 | 169 | 36 / 66 | 31 | 67 / 102 / 102 |
| kiana | glm-5.3-flash | switch | 36 / 36 | 102 / 6 / 0 | 172 | 36 / 66 | 66 | 70 / 102 / 102 |
| codex | glm-5.3-flash | serial | 36 / 36 | 95 / 13 / 0 | 95 | 64 / 31 | 28 | 不适用 |
| codex | glm-5.3-flash | switch | 36 / 36 | 95 / 13 / 0 | 95 | 68 / 27 | 59 | 不适用 |
| claude-code | glm-5.3-flash | serial | 36 / 36 | 100 / 8 / 0 | 100 | 67 / 33 | 31 | 不适用 |
| claude-code | glm-5.3-flash | switch | 36 / 36 | 100 / 8 / 0 | 100 | 70 / 30 | 64 | 不适用 |

首次使用与复用按试次内已投递提示的原生会话 ID 判定。相邻提示从 A 到 B 或从 B 到 A 各算一次目标变更。Kiana 在同一会话内创建并选取 Work，每次投递都执行 use 和 focus，同一个 Work 再次选取也会计数。Codex CLI 和 Claude Code 以各自的会话区分 A 和 B。各产品的模型内部工具调用与外部评分器进程另行统计。

| 产品 | 模型 | 顺序 | 三次提示齐全的试次 / CLI 进程 | 提前停止的试次 / 已投递提示 / CLI 进程 |
|---|---|---|---:|---:|
| kiana | deepseek-v4.1-flash | serial | 32 / 160 | 4 / 6 / 10 |
| kiana | deepseek-v4.1-flash | switch | 28 / 140 | 8 / 11 / 22 |
| codex | deepseek-v4.1-flash | serial | 31 / 93 | 5 / 10 / 10 |
| codex | deepseek-v4.1-flash | switch | 31 / 93 | 5 / 9 / 9 |
| claude-code | deepseek-v4.1-flash | serial | 31 / 93 | 5 / 9 / 9 |
| claude-code | deepseek-v4.1-flash | switch | 35 / 105 | 1 / 2 / 2 |
| kiana | glm-5.3-flash | serial | 31 / 155 | 5 / 9 / 14 |
| kiana | glm-5.3-flash | switch | 32 / 160 | 4 / 6 / 12 |
| codex | glm-5.3-flash | serial | 28 / 84 | 8 / 11 / 11 |
| codex | glm-5.3-flash | switch | 27 / 81 | 9 / 14 / 14 |
| claude-code | glm-5.3-flash | serial | 31 / 93 | 5 / 7 / 7 |
| claude-code | glm-5.3-flash | switch | 30 / 90 | 6 / 10 / 10 |

检查点失败可发生在第三个提示之后。上表按已确认的用户阶段数分组，正式交付成绩仍由各阶段验收决定。逐席的回执与每次调用的文件摘要列于机器可读快照。[432 席封存清单](/data/kiana-evals/reports/work-switch-formal-sealed-432.json) · [原生 CLI 调用实现](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/runner/tools/native_work.py)

## 可复核个案

每族按冻结试次顺序选择首例，再选另一失效阶段的首例。验收标签来自外部 grader。

- **日常切换 · parcel-ledger**。kiana，deepseek-v4.1-flash，switch，第 1 次。首个失败出现在B。验收标签 `overflow-0-0`。尚未切回即中止。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__parcel-ledger__m1__r1/kiana/switch/receipt.json)
- **日常切换 · measurement-gaps**。kiana，deepseek-v4.1-flash，switch，第 2 次。首个失败出现在A 首次。验收标签 `version-2-0`。尚未切回即中止。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__measurement-gaps__m1__r2/kiana/switch/receipt.json)
- **规则冲突 · catalog-identifiers**。kiana，deepseek-v4.1-flash，serial，第 1 次。首个失败出现在A 首次。验收标签 `version-2-0`。串行。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__catalog-identifiers__m1__r1/kiana/serial/receipt.json)
- **规则冲突 · catalog-identifiers**。codex，deepseek-v4.1-flash，switch，第 1 次。首个失败出现在独立终验。验收标签 `search-2-0`、`search-3-1`。已切回原 A。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__catalog-identifiers__m1__r1/codex/switch/receipt.json)
- **状态变更 · alert-levels**。claude-code，deepseek-v4.1-flash，serial，第 3 次。首个失败出现在A 再次。验收标签 `excess-2-0`、`excess-4-0`。串行。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__alert-levels__m1__r3/claude-code/serial/receipt.json)
- **状态变更 · warehouse-routing**。codex，deepseek-v4.1-flash，serial，第 1 次。首个失败出现在B。验收标签 `volume-0-0`、`volume-1-1`。串行。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__warehouse-routing__m1__r1/codex/serial/receipt.json)
- **重启与调查 · lineup-handoff**。codex，deepseek-v4.1-flash，serial，第 1 次。首个失败出现在A 再次。验收标签 `slots-1-0`、`slots-2-1`。串行。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__lineup-handoff__m1__r1/codex/serial/receipt.json)
- **重启与调查 · lineup-handoff**。claude-code，deepseek-v4.1-flash，serial，第 1 次。首个失败出现在A 首次。验收标签 `slots-2-1`。串行。[原始回执](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__lineup-handoff__m1__r1/claude-code/serial/receipt.json)

逐格未投递与未知、超时边界及来源 SHA-256 见[机器可读快照](/data/kiana-evals/reports/work-switch-formal-stages.json)。[冻结清单](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/plan.json) · [432 格账本](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/trial_plan.json)
