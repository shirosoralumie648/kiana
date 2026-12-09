# Kiana、Codex CLI、Claude Code 正式评测快照

采样时间 2026-12-09T08:27:55.748098+00:00。正式计划 900 格，已收终态 711 格，其中按时自主通过 523 格。逐题逐次配对中，210 / 300 组三家结果齐备。

校准集不进入分母。第二个公开工程待绑定的格数为 0。具有实付金额证据的格数为 0 / 900。

| 任务轨 | 模型 | 产品 | 计划 | 已收终态 | 通过 | 超时 | 证据过期或不符 | 运行逾期 | 未见回执 | 待绑定 |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 仓库编程 | deepseek-v4.1-flash | kiana | 60 | 29 | 27 | 0 | 0 | 0 | 31 | 0 |
| 仓库编程 | deepseek-v4.1-flash | codex | 60 | 29 | 28 | 0 | 0 | 0 | 31 | 0 |
| 仓库编程 | deepseek-v4.1-flash | claude-code | 60 | 29 | 20 | 0 | 0 | 0 | 31 | 0 |
| 仓库编程 | glm-5.3-flash | kiana | 60 | 28 | 24 | 1 | 0 | 0 | 31 | 0 |
| 仓库编程 | glm-5.3-flash | codex | 60 | 28 | 20 | 2 | 0 | 0 | 31 | 0 |
| 仓库编程 | glm-5.3-flash | claude-code | 60 | 28 | 17 | 5 | 0 | 0 | 31 | 0 |
| 任务切换 | deepseek-v4.1-flash | kiana | 72 | 72 | 59 | 0 | 0 | 0 | 0 | 0 |
| 任务切换 | deepseek-v4.1-flash | codex | 72 | 72 | 54 | 0 | 0 | 0 | 0 | 0 |
| 任务切换 | deepseek-v4.1-flash | claude-code | 72 | 72 | 64 | 0 | 0 | 0 | 0 | 0 |
| 任务切换 | glm-5.3-flash | kiana | 72 | 72 | 60 | 0 | 0 | 0 | 0 | 0 |
| 任务切换 | glm-5.3-flash | codex | 72 | 72 | 48 | 0 | 0 | 0 | 0 | 0 |
| 任务切换 | glm-5.3-flash | claude-code | 72 | 72 | 58 | 0 | 0 | 0 | 0 | 0 |
| 大型工程 | deepseek-v4.1-flash | kiana | 18 | 18 | 11 | 0 | 0 | 0 | 0 | 0 |
| 大型工程 | deepseek-v4.1-flash | codex | 18 | 18 | 10 | 0 | 0 | 0 | 0 | 0 |
| 大型工程 | deepseek-v4.1-flash | claude-code | 18 | 18 | 7 | 0 | 0 | 0 | 0 | 0 |
| 大型工程 | glm-5.3-flash | kiana | 18 | 18 | 9 | 0 | 0 | 0 | 0 | 0 |
| 大型工程 | glm-5.3-flash | codex | 18 | 18 | 4 | 0 | 0 | 0 | 0 | 0 |
| 大型工程 | glm-5.3-flash | claude-code | 18 | 18 | 3 | 5 | 0 | 0 | 0 | 0 |

运行逾期表示最后一次已知启动记录超过该运行的墙钟上限，最终的超时以明确的 actor 回执为准。未见回执、等待评分、正在运行及未绑定均保留计划席位。已收终态包含可复核的完成与错误状态。

## 完整三方配对

同一任务、模型、条件和重复次数下，三家都有可判定的交付结果才进入胜平负。已确认的产品超时、预算耗尽和产品运行错误计为未交付。基础设施或版本归属不明的项目单独对账。

| 轨道 | 模型 | 完整组 | 总组 | Kiana 对 Codex | Kiana 对 Claude Code | Codex 对 Claude Code |
|---|---|---:|---:|---|---|---|
| 仓库编程 | deepseek-v4.1-flash | 20 | 60 | 0 胜 / 20 平 / 0 负 | 0 胜 / 20 平 / 0 负 | 0 胜 / 20 平 / 0 负 |
| 仓库编程 | glm-5.3-flash | 23 | 60 | 5 胜 / 17 平 / 1 负 | 5 胜 / 17 平 / 1 负 | 4 胜 / 15 平 / 4 负 |
| 任务切换 | deepseek-v4.1-flash | 72 | 72 | 12 胜 / 53 平 / 7 负 | 3 胜 / 61 平 / 8 负 | 1 胜 / 60 平 / 11 负 |
| 任务切换 | glm-5.3-flash | 72 | 72 | 15 胜 / 54 平 / 3 负 | 9 胜 / 56 平 / 7 负 | 3 胜 / 56 平 / 13 负 |
| 大型工程 | deepseek-v4.1-flash | 13 | 18 | 1 胜 / 12 平 / 0 负 | 1 胜 / 12 平 / 0 负 | 1 胜 / 11 平 / 1 负 |
| 大型工程 | glm-5.3-flash | 10 | 18 | 4 胜 / 4 平 / 2 负 | 3 胜 / 6 平 / 1 负 | 2 胜 / 6 平 / 2 负 |

## 已重新核验的 SWE 对照

任务 `instance_NodeBB__NodeBB-00c70ce7b0541cfc94afe567921d7668cdc8f4ac-vnan` 已通过新登记的一对独立对照，保留原尝试。 [原 oracle](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/controls/attempt-001/oracle/result.json) · [v3 oracle](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/controls/attempt-002/oracle/result.json) · [v3 nop](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/controls/attempt-002/nop/result.json) · [登记](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/verifier-registration.json)

任务 `instance_flipt-io__flipt-c154dd1a3590954dfd3b901555fc6267f646a289` 已通过新登记的一对独立对照，保留原尝试。 [原 oracle](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/451e264a55dbfde5/controls/attempt-001/oracle/result.json) · [v3 oracle](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/451e264a55dbfde5/controls/attempt-002/oracle/result.json) · [v3 nop](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/451e264a55dbfde5/controls/attempt-002/nop/result.json) · [登记](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/451e264a55dbfde5/verifier-registration.json)


## SWE 候选派发前的镜像准备

镜像准备记录按题关联三个产品与两个模型。当前等待的席位保留原有计划状态。

| 任务 | 关联席位 | 当前等待席位 | 最近拉取状态 | 准备阶段证据 |
|---|---:|---:|---|---|
| `instance_NodeBB__NodeBB-f083cd559d69c16481376868c8da65172729c0ca-vnan` | 6 | 0 | succeeded | [冻结镜像拉取超时](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/tasks/9a01e7336b50f4f7/image-pull/legacy-timeout.json) |

## 复核入口

900 条逐格记录和 300 组三方配对保存在[机器可读快照](/data/kiana-evals/reports/formal-900-live.json)。每条记录关联输入 manifest 与可取得的原始回执、最终工件或独立验收证据。

- [swe-pro-six-high-suite-dec01 / protocol.json](/data/kiana-evals/runs/swe-pro-six-high-suite-dec01/protocol.json) · SHA-256 `70b71e8abaa02ac714ae22e15017639f11df1b8d28e971a3ca229f5cf5532fa7`
- [work-switch-formal-high-dec01-a / plan.json](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/plan.json) · SHA-256 `0a56186a4eb795f2078d86566313faeab40a26061b59a44df8f8943495a343b6`
- [work-switch-formal-high-dec01-a / trial_plan.json](/data/kiana-evals/runs/work-switch-formal-high-dec01-a/trial_plan.json) · SHA-256 `eff41492e763c58f5c28cdf953d1abc2055ea12981f73cb425808481b56f3b30`
- [heldout-engineering-high-a / plan.json](/data/kiana-evals/runs/heldout-engineering-high-a/plan.json) · SHA-256 `e8a81796f0d0f8e8b6adda663316447895f4fadbdb47e6692f3e69b9cb87d588`
- [evo-dvc-high-formal-dec01-a / plan.json](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/plan.json) · SHA-256 `ea9d0ec74f5062bbd375cbf0295f34628b5d9fef6c98bc1962a169fe8fa24287`
- [evo-dask-high-formal-dec01-a / plan.json](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/plan.json) · SHA-256 `3715fc9b2d709036beec9234b6230207c54c901adf174916852e38bd66e4a4c6`
