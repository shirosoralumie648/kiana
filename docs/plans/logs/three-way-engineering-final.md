# 六个大型工程的三方正式成绩

两种模型、三款 CLI 各在六个工程上运行三轮，共 108 次。94 次有可判定的按时交付结果，44 次按时通过全部验收。外部验收共评定 101 份正式工件，52 份全部通过。工程快照时间为 2026-12-01T15:53:07.404260+00:00。

在 Click、DiskCache、NetworkX、TinyDB 上，有 8 份通过验收的工件，其原回执未能核实请求的模型或推理档位。这些工件计入工件通过数，按时交付栏保留未知。独立请求复核另有逐席结论。[72 席冻结数据及请求复核](</data/kiana-evals/reports/formal-engineering-sealed-108/heldout-72.json>)

下表中，按时通过的分母是可判试次，工件全过的分母是获得独立验收的工件。最后一列依次列出三轮均按时通过、三轮均可判、计划运行的项目数。同一项目的三轮为重复测量。

## 四个保留工程（72 席）

共有 44/62 次按时通过，52/72 份已验工件全部通过。

| 网关模型 | 产品 | 计划试次 | 按时通过 / 可判 | 工件全过 / 已评 | 三轮均过 / 均可判 / 计划工程 |
|---|---|---:|---:|---:|---:|
| DeepSeek V4.1 Flash | Kiana | 12 | 11/11 | 12/12 | 3/3/4 |
| DeepSeek V4.1 Flash | Codex CLI | 12 | 10/12 | 10/12 | 2/4/4 |
| DeepSeek V4.1 Flash | Claude Code | 12 | 7/8 | 11/12 | 2/2/4 |
| GLM 5.3 Flash | Kiana | 12 | 9/12 | 9/12 | 2/4/4 |
| GLM 5.3 Flash | Codex CLI | 12 | 4/12 | 4/12 | 0/4/4 |
| GLM 5.3 Flash | Claude Code | 12 | 3/7 | 6/12 | 0/1/4 |

## 两个公开版本升级工程（36 席）

共有 0/32 次按时通过，0/29 份已验工件全部通过。

| 网关模型 | 产品 | 计划试次 | 按时通过 / 可判 | 工件全过 / 已评 | 三轮均过 / 均可判 / 计划工程 |
|---|---|---:|---:|---:|---:|
| DeepSeek V4.1 Flash | Kiana | 6 | 0/6 | 0/6 | 0/2/2 |
| DeepSeek V4.1 Flash | Codex CLI | 6 | 0/6 | 0/6 | 0/2/2 |
| DeepSeek V4.1 Flash | Claude Code | 6 | 0/6 | 0/6 | 0/2/2 |
| GLM 5.3 Flash | Kiana | 6 | 0/5 | 0/5 | 0/1/2 |
| GLM 5.3 Flash | Codex CLI | 6 | 0/3 | 0/3 | 0/0/2 |
| GLM 5.3 Flash | Claude Code | 6 | 0/6 | 0/3 | 0/2/2 |

公开工程按 DVC 3.12.0 → 3.13.0、Dask 2023.6.0 → 2023.6.1 的官方目标及回归测试验收。官方矩阵保留原评分记录。同一份补丁在独立复评取得的分项成绩可计入工件验收。原次交付的时限与产品终态按原回执认定。[DVC 原矩阵](</data/kiana-evals/reports/formal-engineering-sealed-108/dvc-final.json>) · [Dask 原矩阵](</data/kiana-evals/reports/formal-engineering-sealed-108/dask-final.json>)

Dask 2023.6.0→2023.6.1 的 GLM 5.3 Flash / Codex CLI 第 3 轮以产品错误结束。原补丁经复评，目标获分 0/105，回归获分 264/3415。该轮按时交付计为失败。[原回执](</data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/receipt.json>) · [官方复评](</data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grading-reviews/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/attempt-001/official/logs/run_evaluation/candidate-ef6f1e8e6dee7bbe/candidate-ef6f1e8e6dee7bbe/dask__dask_2023.6.0_2023.6.1/report.json>)

Dask 的 GLM 第 2 轮有两次宿主记录中断。Claude Code 在截止后仍运行，记超时。Kiana 缺少足以判定是否按时结束的证据，交付未知。两份事后留存的工作区有独立验收记录，计入 108 席的仍为原试次。[逐项测试、原补丁复评与留存工件](</data/kiana-evals/reports/formal-engineering-sealed-108/details.md>)

[108 份原试次的状态与证据](</data/kiana-evals/reports/formal-engineering-sealed-108/ledger.json>) · [逐席机器成绩](</data/kiana-evals/reports/formal-engineering-sealed-108/results.json>) · [文件摘要](</data/kiana-evals/reports/formal-engineering-sealed-108/seal.json>)
