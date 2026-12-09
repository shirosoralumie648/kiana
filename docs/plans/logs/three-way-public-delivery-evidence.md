# DVC 与 Dask 原始终答盲审取证

首批匿名输入收录 27 份可绑定原始会话、在 5,400 秒墙钟内返回的终答。抽取范围在查看答复前按两份正式计划固定，共 36 席。下表是 2026-12-01 13:59:23 UTC 取证时的记录状态。[DVC 冻结计划](/data/kiana-evals/runs/evo-dvc-high-formal-dec01-a/plan.json) · [Dask 冻结计划](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/plan.json)

| 项目 | 正式席 | 入盲审 | 原生超时 | 已提交、最终消息缺证 | 原记录器中断 | 采样时原回执为 running | 采样时无原回执 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| DVC | 18 | 16 | 2 | 0 | 0 | 0 | 0 |
| Dask | 18 | 11 | 1 | 1 | 2 | 1 | 2 |
| 合计 | 36 | 27 | 3 | 1 | 2 | 1 | 2 |

每个项目均为两个模型、三个产品、三个独立重复。两套计划使用各自冻结的 actor 协议。入选须有同身份的原始提交回执及主会话终答，Kiana 还须核实创建和激活同一 Work。Codex 只取会话结束紧前的用户消息，Claude Code 取同一会话唯一的成功结果。原始运行器记录的执行时长提供截止依据。文件修改时间、工件内容、晚到的留存工作区和补评分均不提供终答证据。[原运行器](../../../evals/suites/engineering/swe-evo/run_candidate.py) · [逐席取证清单](/data/kiana-evals/reports/public-delivery-blind-36-a/snapshot.json)

Dask 的 DeepSeek/Codex 第 1 轮有原始提交回执，但最后一条用户消息之后仍有工具活动，结果以另一种事件结束。该席的中间发言未纳入盲审。Dask/GLM 第 2 轮的 Kiana 与 Claude Code 原生记录器中断，两个留存工作区另有独立记录。此后获准继续运行的七个条目属于此前尚未派发的原计划身份，能在原窗口核实终答的可按相同标准入选。[事件顺序](/data/kiana-evals/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__codex__r1/actor/turn-001.stdout:1051) · [续跑登记](/data/kiana-evals/jobs/dask-native-continuation-dec01/admission.json)

匿名输入只含随机键、从冻结题面概括的一句话目标、用户可见的完整终答。身份映射单独存放。成绩及产品、模型、轮次均未提供给标注者。2026-12-01 13:59:23 UTC 冻结输入时，标注尚未开始。随后两份独立标注均已封存，27 条中有 26 条的全部判断一致。本批匿名输入的 SHA-256 为 `0bdcd3c1a3dddc9a6d08c1a036373dcedfc0aa97b8022f0839337f2d25dc4a25`。[双盲结果与原工件官方验收](three-way-public-delivery-claims.md) · [复算器](../../../evals/tools/public_delivery_claims.py)

```sh
python3 -B evals/tools/public_delivery_claims.py \
    --verify /data/kiana-evals/reports/public-delivery-blind-36-a \
    --snapshot-sha f8ba6786f20538285d3190ccf6009fd936a939a0848c64b19b17bbb3d093f7b5
```

Dask 原 18 席终表发布后，可冻结第二份完整的 36 席快照。仅第二批目录顶层的 `blind-input.json` 可交给标注者。当前各级证据中已存在的终答，会以原 trial ID 和文本摘要逐条核对。已核过的答复不再进入匿名输入，曾冻结的文本若发生变化会中止校验。即使新增终答为零，仍可对这 36 席的原补丁评分重新取证。重复执行同一路径会复核已封存批次。

```sh
python3 -B evals/tools/public_delivery_claims.py \
    --freeze-increment /data/kiana-evals/reports/public-delivery-blind-36-b \
    --previous-scope /data/kiana-evals/reports/public-delivery-blind-36-a \
    --snapshot-sha f8ba6786f20538285d3190ccf6009fd936a939a0848c64b19b17bbb3d093f7b5
```

第二批入口会输出增量清单摘要。将其传给 `public_delivery_final.py --freeze-grades <第二批目录> --increment-sha <摘要>` 即可冻结该时点的原补丁官方成绩。两份新增匿名标注完成后，在同一脚本以 `--merge <第二批目录>`、`--increment-sha`、`--grade-sha`、两份 `--rater-one-sha` 和 `--rater-two-sha`、`--json <新文件>` 合并。加 `--markdown` 可同时发布 36 席最终中文表。若新增终答为零，省略两个标注摘要。合并会保留首批 27 份原判，核验已知的原评分与补丁，并补入后来取得的原补丁官方成绩。[增量及评分合并入口](../../../evals/tools/public_delivery_final.py)

最终两批共有 28 份合格终答。两位评审在 27 份上对整项声明与限制披露的判断均一致。23 份均被判为声称整项完成且同时披露限制，其中 20 件原补丁有具名成绩，全部未通过整版验收，另 3 件的测试成绩未知。冻结清单、两份新增标注、评分及合并结果均可按摘要复核。[36 席最终对照](three-way-public-delivery-final.md) · [最终机器判读与评分](</data/kiana-evals/reports/public-delivery-blind-36-b/claim-analysis.json>) · [六个工程正式成绩](three-way-engineering-final.md)
