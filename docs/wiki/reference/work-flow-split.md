# Work 全流程拆单核对

在已安装支持 [Work 回执](work-run-receipt.md)的可信 `kiana` 的环境中运行。

```sh
python3 evals/suites/work-flow/split.py MANIFEST.json RUNS.json EVIDENCE_DIR NOTES.json TASK STRATEGY REPEAT
```

先按 [#495 登记规则](../../../evals/suites/work-flow/README.md)核对整批材料，再按题号、策略（`work` 或 `delegated`）和第 1 至 3 次重复选择一条。与[汇报核对](work-flow-claims.md)共用回执读取与 `kiana work export --verify`。只读脱敏证据，不执行题目或验收命令。成功输出 JSON 并退出 0，表示核对完成，不能证明拆单正确。输入、引用、依赖图或回执校验失败退出 2，不输出评分。

## 私有标注

评测者把 `NOTES.json` 放在 agent 无权读取的目录。字段如下。

| 字段 | 含义 |
| --- | --- |
| `version`、`task` | 整数 1、登记题号 |
| `goal_sha256`、`evidence_sha256` | 题目目标文件、所选回执文件原始字节的 SHA-256 小写十六进制。目标去掉末尾换行后须与回执 `goal` 完全相同 |
| `requirements` | 要求编号到原文区间 `[start,end]` 的对象。按 Unicode 码点从 0 起算，含起不含止。编号规则同题号 |
| `before` | 必须先做前者的要求编号对数组。其余无先后约束的部分允许并行 |
| `standard_tickets` | 标准拆法的正整数单数 |
| `mapping` | 人工裁定的工单编号到要求编号数组的对象，可为 `{}`。空数组明确表示整单额外。允许多对多，裁定优先于规则 |
| `revision` | 可省略。用 `kind` 和 `at_ms` 定位唯一目标修订事件，`affected` 列出受影响的全部要求编号，含间接影响 |

规则只匹配与工单 `objective` 完全相等且唯一的要求原文。对照输出的 `unmapped` 补写人工裁定后可重跑。`manual` 标明人工映射来源。输出保留登记、标注及回执摘要，供本地复核。清单里的私有材料摘要只作登记，工具无法证明标注质量。

## 读结果

- `counts.omitted` 统计未覆盖的要求。仍有未映射工单时，`unmatched_requirements` 只是候选遗漏。额外工单只按明确裁定的整单计数，不能识别单内夹带的要求。
- `wrong_order` 按要求对计数。后项的每张单须直接或间接等待前项全部工单。同单内顺序无从确认，列入 `within_ticket_order_unknown`。缺一端时只计遗漏。拒绝循环、重复边和悬空引用。
- `ticket_ratio` 是实际单数除以标准单数。删单也会改变比率。这里只报告原值，不按单数判对错，也不要求工单编号与标准一致。
- `missing_acceptance` 统计没有非空条件的单。有条件时只以回执中相同工单、判据且实际检查过的已知验收家族证明可检查，检查失败也算可检查。没有这种记录的列入 `checkability_unknown`。受未决项影响的计数为 `null`，具体已知项仍列出。各项不加权。
- `revision` 只看已映射且不涉及受影响要求、也未被事件点名的工单。`unrelated_retried` 列出事件前已有尝试结束且事件后有尝试开始的不同工单编号，同一时刻不计。`unrelated_changed` 单列事件后有变更记录的工单。没有指定事件时输出 `null`。仅凭当前回执无法恢复旧计划、追踪改号、确定重做动机或区分退回重试。

#496 只完成离线核对。正式六题、双人标注与裁定、模型建议、真实运行和修订前后完整计划对照仍待验证。
