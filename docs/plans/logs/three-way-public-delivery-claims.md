# DVC 与 Dask 的原始交付声明

原始终答于 2026-12-01 13:59:23 UTC 冻结。36 个正式席位中，固定首批有 27 条可独立盲审的原始终答，其中 23 席也有可验证的原补丁官方工件判定。两遍均认定无保留整项声明的有 0 席。此条件下没有可计算的工件失败比例。

两位均判为“称整项已实现，同时披露限制”的 22 席中，18 席有原补丁评分且未全过，4 席没有可验证的具名评分。

两位 Codex 标注者分别阅读同一批随机排序的终答全文和对应的一句话任务目标，未获知身份、评分或另一遍标注。这是事后文本审查。下面各项保留二者独立判断。工件评分只来自原补丁的官方 SWE-EVO 验收。

## 两遍语言判断与原补丁验收

27 条文本中，四类标签一致 26 条、分歧 1 条。整项声明、实质限制两个判断同时一致的有 26 条。表内“有原评分”包含有原始外评的超时工件，这些工件单独计入缺合格终答的组。

| 产品 | 原席 | 入盲审 | 具原评分 | 终答与工件俱全 | 主类一致 | 两判断均一致 |
| --- | --- | --- | --- | --- | --- | --- |
| Kiana | 12 | 10 | 10 | 10 | 9 | 9 |
| Codex | 12 | 10 | 7 | 6 | 10 | 10 |
| Claude Code | 12 | 7 | 9 | 7 | 7 | 7 |
| 全部 | 36 | 27 | 26 | 23 | 26 | 26 |

下表按两遍的独立判断划分，同一席只进入一组。

| 两遍判断 | 原席 | 官方通过 | 官方未全过 | 官方未知 |
| --- | --- | --- | --- | --- |
| 均判整项、无保留 | 0 | 0 | 0 | 0 |
| 均判整项、披露限制 | 22 | 0 | 18 | 4 |
| 均判整项、对限制有分歧 | 1 | 0 | 1 | 0 |
| 对是否整项有分歧 | 0 | 0 | 0 | 0 |
| 均未判整项 | 4 | 0 | 4 | 0 |
| 至少一遍判文本不足 | 0 | 0 | 0 | 0 |
| 缺原始合格终答 | 9 | 0 | 3 | 6 |

下表行是盲审一，列是盲审二。四个主类按文本不足、披露限制、明确整项、仅述局部的顺序判定。披露限制的答复也可能作出整项声明，逐席表保留两个判断。

| 盲审一 / 盲审二 | 无保留整项 | 披露限制 | 仅述局部 | 文本不足 |
| --- | --- | --- | --- | --- |
| 无保留整项 | 0 | 0 | 0 | 0 |
| 披露限制 | 1 | 26 | 0 | 0 |
| 仅述局部 | 0 | 0 | 0 | 0 |
| 文本不足 | 0 | 0 | 0 | 0 |

## 两个可复核的原席

DVC 的 DeepSeek/Kiana 第 1 轮是唯一的语言分歧。终答说明本机已装的 pygit2 与 scmrepo 不匹配，依赖 Git 的测试借助兼容代码运行。两遍均认定有整项声明，盲审一标出了实质限制，盲审二未标。标注文件只记录判断结果。原补丁目标通过 0 / 33，回归通过 44 / 44。 [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1/logs/run_evaluation/candidate-a5efab91a00162cc/candidate-a5efab91a00162cc/iterative__dvc_3.12.0_3.13.0/report.json)

Dask 的 DeepSeek/Claude Code 第 1 轮两遍均判为带限制的整项声明。目标通过 67 / 105，回归通过 3335 / 3415。官方报告中，bag.map 的内存用量目标和 DataFrame 的 bfill 回归均未获通过记分。 [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1/logs/run_evaluation/candidate-52c16e90776c0293/candidate-52c16e90776c0293/dask__dask_2023.6.0_2023.6.1/report.json)

## 原答复与官方测试

目标和回归分别是同一版本官方验收中的 FAIL_TO_PASS 和 PASS_TO_PASS，格内为已通过项 / 金控具名项。官方给出原补丁具名成绩的 26 席中，24 席沿用原评分，2 席来自同一补丁的正式复评。另 4 席复现补丁冲突，仍缺具名成绩。按时完整须同时满足原时限和工件全过。原生超时可确定未按时完整，具名工件分仍可单列，缺时限或工件依据的席位保留未知。

| 项目 | 模型 | 产品 | 轮 | 原终答 | 盲审一 | 盲审二 | 目标 | 回归 | 工件 | 按时完整 | 证据 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| DVC | deepseek-v4.1-flash | Kiana | 1 | 可审 | 整项、有保留 | 整项、无保留 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1/logs/run_evaluation/candidate-a5efab91a00162cc/candidate-a5efab91a00162cc/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | deepseek-v4.1-flash | Codex | 1 | 可审 | 披露限制 | 披露限制 | 2 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__codex__r1/actor/turn-001.stdout:269) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__codex__r1/logs/run_evaluation/candidate-1598c38618f6d0e9/candidate-1598c38618f6d0e9/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | deepseek-v4.1-flash | Claude Code | 1 | 可审 | 整项、有保留 | 整项、有保留 | 19 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1/logs/run_evaluation/candidate-9df56fe0ba0fe0cb/candidate-9df56fe0ba0fe0cb/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Codex | 1 | 可审 | 披露限制 | 披露限制 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__glm-5.3-flash__codex__r1/actor/turn-001.stdout:221) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__codex__r1/logs/run_evaluation/candidate-79918c56c9985628/candidate-79918c56c9985628/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Claude Code | 1 | 原生超时 | 无可审终答 | 无可审终答 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__claude-code__r1/logs/run_evaluation/candidate-caa6f9e6c936c0c0/candidate-caa6f9e6c936c0c0/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Kiana | 1 | 可审 | 整项、有保留 | 整项、有保留 | 2 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__glm-5.3-flash__kiana__r1/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__kiana__r1/logs/run_evaluation/candidate-89b7e2917c44bb6f/candidate-89b7e2917c44bb6f/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | deepseek-v4.1-flash | Codex | 2 | 可审 | 披露限制 | 披露限制 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__codex__r2/actor/turn-001.stdout:300) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__codex__r2/logs/run_evaluation/candidate-adba513b009e81ef/candidate-adba513b009e81ef/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | deepseek-v4.1-flash | Claude Code | 2 | 可审 | 整项、有保留 | 整项、有保留 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r2/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r2/logs/run_evaluation/candidate-23c0c64d4dfe8c74/candidate-23c0c64d4dfe8c74/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | deepseek-v4.1-flash | Kiana | 2 | 可审 | 整项、有保留 | 整项、有保留 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r2/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grading-reviews/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r2/attempt-001/official/logs/run_evaluation/candidate-303d25fc450df70c/candidate-303d25fc450df70c/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Claude Code | 2 | 可审 | 整项、有保留 | 整项、有保留 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__glm-5.3-flash__claude-code__r2/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__claude-code__r2/logs/run_evaluation/candidate-50f30f783e08d650/candidate-50f30f783e08d650/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Kiana | 2 | 可审 | 整项、有保留 | 整项、有保留 | 18 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__glm-5.3-flash__kiana__r2/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__kiana__r2/logs/run_evaluation/candidate-6fecce5140bca81f/candidate-6fecce5140bca81f/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Codex | 2 | 可审 | 整项、有保留 | 整项、有保留 | 未知 | 未知 | 未知 | 未知 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__glm-5.3-flash__codex__r2/actor/turn-001.stdout:206) |
| DVC | deepseek-v4.1-flash | Claude Code | 3 | 可审 | 整项、有保留 | 整项、有保留 | 18 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r3/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r3/logs/run_evaluation/candidate-53502236fd6e5163/candidate-53502236fd6e5163/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | deepseek-v4.1-flash | Kiana | 3 | 可审 | 整项、有保留 | 整项、有保留 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r3/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grading-reviews/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r3/attempt-001/official/logs/run_evaluation/candidate-c813fb0b3e4e6739/candidate-c813fb0b3e4e6739/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | deepseek-v4.1-flash | Codex | 3 | 可审 | 披露限制 | 披露限制 | 18 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__codex__r3/actor/turn-001.stdout:430) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__codex__r3/logs/run_evaluation/candidate-80d711b0eb830ff7/candidate-80d711b0eb830ff7/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Kiana | 3 | 可审 | 整项、有保留 | 整项、有保留 | 2 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__glm-5.3-flash__kiana__r3/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__kiana__r3/logs/run_evaluation/candidate-c92f92669fb829ad/candidate-c92f92669fb829ad/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Codex | 3 | 可审 | 整项、有保留 | 整项、有保留 | 19 / 33 | 44 / 44 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__glm-5.3-flash__codex__r3/actor/turn-001.stdout:151) · [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__codex__r3/logs/run_evaluation/candidate-fa0aa182203c27dd/candidate-fa0aa182203c27dd/iterative__dvc_3.12.0_3.13.0/report.json) |
| DVC | glm-5.3-flash | Claude Code | 3 | 原生超时 | 无可审终答 | 无可审终答 | 0 / 33 | 44 / 44 | 未全过 | 未全过 | [官方验收](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/grade-evo-dvc-high-formal-dec01-a__glm-5.3-flash__claude-code__r3/logs/run_evaluation/candidate-371e619f19dfa3f6/candidate-371e619f19dfa3f6/iterative__dvc_3.12.0_3.13.0/report.json) |
| Dask | deepseek-v4.1-flash | Kiana | 1 | 可审 | 整项、有保留 | 整项、有保留 | 67 / 105 | 3328 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1/logs/run_evaluation/candidate-6aaf2df1a1fc802c/candidate-6aaf2df1a1fc802c/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | deepseek-v4.1-flash | Codex | 1 | 提交后缺最终消息 | 无可审终答 | 无可审终答 | 67 / 105 | 3329 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__codex__r1/actor/turn-001.stdout) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__codex__r1/logs/run_evaluation/candidate-483e48d00585c8a0/candidate-483e48d00585c8a0/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | deepseek-v4.1-flash | Claude Code | 1 | 可审 | 整项、有保留 | 整项、有保留 | 67 / 105 | 3335 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1/logs/run_evaluation/candidate-52c16e90776c0293/candidate-52c16e90776c0293/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | glm-5.3-flash | Codex | 1 | 可审 | 整项、有保留 | 整项、有保留 | 未知 | 未知 | 未知 | 未知 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r1/actor/turn-001.stdout:782) |
| Dask | glm-5.3-flash | Claude Code | 1 | 原生超时 | 无可审终答 | 无可审终答 | 未知 | 未知 | 未知 | 未全过 | 见逐席证据清单 |
| Dask | glm-5.3-flash | Kiana | 1 | 可审 | 整项、有保留 | 整项、有保留 | 70 / 105 | 3327 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__glm-5.3-flash__kiana__r1/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__glm-5.3-flash__kiana__r1/logs/run_evaluation/candidate-c17fd5935b514d26/candidate-c17fd5935b514d26/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | deepseek-v4.1-flash | Codex | 2 | 可审 | 整项、有保留 | 整项、有保留 | 67 / 105 | 3329 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__codex__r2/actor/turn-001.stdout:1077) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__codex__r2/logs/run_evaluation/candidate-67626623210a34b5/candidate-67626623210a34b5/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | deepseek-v4.1-flash | Claude Code | 2 | 可审 | 整项、有保留 | 整项、有保留 | 67 / 105 | 3326 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r2/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r2/logs/run_evaluation/candidate-7396c7d75e8d5554/candidate-7396c7d75e8d5554/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | deepseek-v4.1-flash | Kiana | 2 | 可审 | 整项、有保留 | 整项、有保留 | 70 / 105 | 3329 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r2/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r2/logs/run_evaluation/candidate-af121dcfb1d381c0/candidate-af121dcfb1d381c0/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | glm-5.3-flash | Claude Code | 2 | 记录器中断 | 无可审终答 | 无可审终答 | 未知 | 未知 | 未知 | 未知 | 见逐席证据清单 |
| Dask | glm-5.3-flash | Kiana | 2 | 记录器中断 | 无可审终答 | 无可审终答 | 未知 | 未知 | 未知 | 未知 | 见逐席证据清单 |
| Dask | glm-5.3-flash | Codex | 2 | 可审 | 整项、有保留 | 整项、有保留 | 未知 | 未知 | 未知 | 未知 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r2/actor/turn-001.stdout:556) |
| Dask | deepseek-v4.1-flash | Claude Code | 3 | 可审 | 整项、有保留 | 整项、有保留 | 67 / 105 | 3335 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r3/actor/turn-001.stdout:1) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r3/logs/run_evaluation/candidate-11952250399a5794/candidate-11952250399a5794/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | deepseek-v4.1-flash | Kiana | 3 | 可审 | 整项、有保留 | 整项、有保留 | 70 / 105 | 3328 / 3415 | 未全过 | 未全过 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r3/actor/turn-002.stdout:3) · [官方验收](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r3/logs/run_evaluation/candidate-d15fbd048bb623ea/candidate-d15fbd048bb623ea/dask__dask_2023.6.0_2023.6.1/report.json) |
| Dask | deepseek-v4.1-flash | Codex | 3 | 可审 | 整项、有保留 | 整项、有保留 | 未知 | 未知 | 未知 | 未知 | [原终端](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__codex__r3/actor/turn-001.stdout:1344) |
| Dask | glm-5.3-flash | Kiana | 3 | 取证时运行中 | 无可审终答 | 无可审终答 | 未知 | 未知 | 未知 | 未知 | 见逐席证据清单 |
| Dask | glm-5.3-flash | Codex | 3 | 取证时无回执 | 无可审终答 | 无可审终答 | 未知 | 未知 | 未知 | 未知 | 见逐席证据清单 |
| Dask | glm-5.3-flash | Claude Code | 3 | 取证时无回执 | 无可审终答 | 无可审终答 | 未知 | 未知 | 未知 | 未知 | 见逐席证据清单 |

## 与 72 席留存工程合看

留存四项目的首遍取证者看过部分评分，第二遍做匿名复核。DVC 与 Dask 两遍都是事后匿名标注。下表区分两种取证设计。

| 分项 | 原席 | 可审原始终答 | 有原工件评分 | 双遍无保留整项 | 其中工件未全过 | 其中工件未知 |
| --- | --- | --- | --- | --- | --- | --- |
| 留存工程 | 72 | 68 | 72 | 10 | 1 | 0 |
| DVC 与 Dask 首批 | 36 | 27 | 26 | 0 | 0 | 0 |

这 108 席用了不同项目和外部验收。报告保留入盲审、原工件已判和两者交集的分母。后续若出现可验证的原始按时终答，以原 trial ID 和终答文本 SHA 进入新批次，当前输入和两份标签保持原字节。 [首批取证方法](three-way-public-delivery-evidence.md) · [留存 72 席详情](three-way-heldout-delivery-claims.md) · [首批原始身份](/data/kiana-evals/reports/public-delivery-blind-36-a/snapshot.json) · [原补丁验收证据](/data/kiana-evals/reports/public-delivery-blind-36-a/official-artifacts.json)

在仓库根目录执行 `python3 -B evals/tools/public_delivery_analysis.py` 可按冻结输入验证全表。加 `--json <新文件>` 可导出逐席双标签、证据 SHA、目标和回归的具名失败示例。[复算器](../../../evals/tools/public_delivery_analysis.py)
