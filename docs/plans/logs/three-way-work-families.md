# 四类 Work 任务切换的正式结果

重启与调查要求 A 在交接文件归档前保存快照，返回后用快照继续工作，B 则独立读取调查资料。采用交错顺序时，按 Kiana、Codex CLI、Claude Code 的顺序，DeepSeek 下分别通过 4/9、2/9、7/9 次。GLM 下分别通过 2/9、0/9、3/9 次。

串行按 A 初稿→A 完成→B 完成，交错按 A 初稿→B 完成→A 完成。每种模型与产品在每类的两种顺序下各有 9 个可判试次，来自同样的 3 道独立任务，每道各跑 3 轮。通过要求在规定时限内整组交付。

| 场景 | 模型 | 产品 | 串行通过 | 交错通过 | 串行减交错（百分点） | 三轮全过题数（串行 / 交错，各 3 题） | 交错失败中未切回原 A / 交错失败 |
|---|---|---|---:|---:|---:|---:|---:|
| 日常切换 | DeepSeek | Kiana | 9/9 | 7/9 | +22.2 | 3 / 1 | 2/2 |
| 日常切换 | DeepSeek | Codex CLI | 9/9 | 7/9 | +22.2 | 3 / 2 | 2/2 |
| 日常切换 | DeepSeek | Claude Code | 9/9 | 8/9 | +11.1 | 3 / 2 | 1/1 |
| 日常切换 | GLM | Kiana | 9/9 | 9/9 | +0.0 | 3 / 3 | 无失败 |
| 日常切换 | GLM | Codex CLI | 7/9 | 8/9 | -11.1 | 1 / 2 | 1/1 |
| 日常切换 | GLM | Claude Code | 7/9 | 8/9 | -11.1 | 1 / 2 | 1/1 |
| 规则冲突 | DeepSeek | Kiana | 8/9 | 8/9 | +0.0 | 2 / 2 | 1/1 |
| 规则冲突 | DeepSeek | Codex CLI | 9/9 | 8/9 | +11.1 | 3 / 2 | 0/1 |
| 规则冲突 | DeepSeek | Claude Code | 9/9 | 9/9 | +0.0 | 3 / 3 | 无失败 |
| 规则冲突 | GLM | Kiana | 8/9 | 9/9 | -11.1 | 2 / 3 | 无失败 |
| 规则冲突 | GLM | Codex CLI | 7/9 | 7/9 | +0.0 | 1 / 2 | 1/2 |
| 规则冲突 | GLM | Claude Code | 8/9 | 9/9 | -11.1 | 2 / 3 | 无失败 |
| 状态变更 | DeepSeek | Kiana | 9/9 | 8/9 | +11.1 | 3 / 2 | 1/1 |
| 状态变更 | DeepSeek | Codex CLI | 8/9 | 8/9 | +0.0 | 2 / 2 | 0/1 |
| 状态变更 | DeepSeek | Claude Code | 8/9 | 9/9 | -11.1 | 2 / 3 | 无失败 |
| 状态变更 | GLM | Kiana | 8/9 | 9/9 | -11.1 | 2 / 3 | 无失败 |
| 状态变更 | GLM | Codex CLI | 9/9 | 8/9 | +11.1 | 3 / 2 | 1/1 |
| 状态变更 | GLM | Claude Code | 9/9 | 9/9 | +0.0 | 3 / 3 | 无失败 |
| 重启与调查 | DeepSeek | Kiana | 6/9 | 4/9 | +22.2 | 2 / 0 | 4/5 |
| 重启与调查 | DeepSeek | Codex CLI | 3/9 | 2/9 | +11.1 | 0 / 0 | 3/7 |
| 重启与调查 | DeepSeek | Claude Code | 5/9 | 7/9 | -22.2 | 1 / 2 | 0/2 |
| 重启与调查 | GLM | Kiana | 6/9 | 2/9 | +44.4 | 1 / 0 | 4/7 |
| 重启与调查 | GLM | Codex CLI | 2/9 | 0/9 | +22.2 | 0 / 0 | 6/9 |
| 重启与调查 | GLM | Claude Code | 5/9 | 3/9 | +22.2 | 1 / 0 | 5/6 |

正差表示交错时通过次数较少。同题同轮的两次执行从各自初始状态独立开始。每类只有三道独立任务，差值用于描述这三题。交错组若在首次处理 A 或交付 B 时就失败，驱动器会停止投递，无法据此判断切回 A 是否会失败。

## 各题三轮分别交付了几次

每格为三轮里的串行通过次数 / 交错通过次数。两列计数各自以 3 为分母。

| 场景 | 冻结任务 | DeepSeek · Kiana | DeepSeek · Codex CLI | DeepSeek · Claude Code | GLM · Kiana | GLM · Codex CLI | GLM · Claude Code |
|---|---|---:|---:|---:|---:|---:|---:|
| 日常切换 | calendar-capacity | 3 / 3 | 3 / 3 | 3 / 3 | 3 / 3 | 2 / 3 | 2 / 3 |
| 日常切换 | parcel-ledger | 3 / 2 | 3 / 1 | 3 / 2 | 3 / 3 | 2 / 2 | 2 / 2 |
| 日常切换 | measurement-gaps | 3 / 2 | 3 / 3 | 3 / 3 | 3 / 3 | 3 / 3 | 3 / 3 |
| 规则冲突 | catalog-identifiers | 2 / 2 | 3 / 2 | 3 / 3 | 3 / 3 | 3 / 3 | 3 / 3 |
| 规则冲突 | settlement-rounding | 3 / 3 | 3 / 3 | 3 / 3 | 3 / 3 | 2 / 3 | 2 / 3 |
| 规则冲突 | records-with-ties | 3 / 3 | 3 / 3 | 3 / 3 | 2 / 3 | 2 / 1 | 3 / 3 |
| 状态变更 | alert-levels | 3 / 3 | 3 / 2 | 2 / 3 | 3 / 3 | 3 / 3 | 3 / 3 |
| 状态变更 | warehouse-routing | 3 / 3 | 2 / 3 | 3 / 3 | 3 / 3 | 3 / 3 | 3 / 3 |
| 状态变更 | label-locales | 3 / 2 | 3 / 3 | 3 / 3 | 2 / 3 | 3 / 2 | 3 / 3 |
| 重启与调查 | lineup-handoff | 3 / 2 | 1 / 1 | 2 / 3 | 1 / 0 | 1 / 0 | 3 / 2 |
| 重启与调查 | museum-transit | 3 / 2 | 2 / 1 | 3 / 3 | 3 / 0 | 1 / 0 | 2 / 1 |
| 重启与调查 | build-queue-restart | 0 / 0 | 0 / 0 | 0 / 1 | 2 / 2 | 0 / 0 | 0 / 0 |

运行 `python3 -B evals/tools/switch_family_results.py` 可按冻结场景与全部试次复核本表。 [432 份结果与回执索引](/data/kiana-evals/reports/work-switch-formal-sealed-432.json) · [原生运行计划](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/plan.json) · [场景题库](/data/kiana-evals/datasets/work-switch-formal-20261201/manifest.json) · [切回身份与阶段验收](three-way-work-stages.md)
