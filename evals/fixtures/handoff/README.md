# PM 交接对照

用 Python 3.11 及以上、Git、已构建的 Kiana 和本机支持 JSON Schema 的模型服务。只连接 IPv4 回环地址。服务和本轮量化文件的版本在 [local-trials.json](../local-trials.json)。

```bash
export KIANA_TEST_BIN="$PWD/target/debug/kiana"
export KIANA_EVAL_MODEL=Qwen3-0.6B-Q8_0 KIANA_EVAL_PORT=14961
# 启用本地验证时再设置 KIANA_EVAL_KEY_FILE
python3 -B evals/tools/run_engineering_calibration.py handoff --output /tmp/handoff.json
python3 -B -m unittest discover -s evals/tools -p 'test_handoff*.py'
```

`--protocol letter` 复现初试的输出说明，默认 `json` 明确要求 JSON 字符串。各自独立跑完两次重复。四组任务全量配对，另有固定任务书补回约束和仅润色的对照、简单任务的单人组。每次新建私有目录和 Git 快照，禁用产品遥测，不转发外部模型密钥，只授权固定样例的一个目标文件。项目正文无法覆盖宿主角色。工具调用由本地适配器根据固定动作生成。模型只选择任务书与两段预先审核的候选代码，不能运行任意命令。

`task_cards.json` 固定任务族、独立验收和要求编号。`results.json` 为逐行压紧的两轮记录。每个报告共享模型名、工具名和 schema 摘要。每条记录给出宿主请求摘要、实际模型调用摘要、角色、重复编号、委派状态、候选及逐条验收。`mask` 低位起与要求顺序一一对应。调用 `handoff_stats.summarize([dict(row, model=report["model"]) for row in report["rows"]])` 即可按轮次重算。`elapsed_ms` 含启动、派工、读写、推理和验收。`cost_usd` 只计外部 API 账单，`local_compute_usd` 未计价。未完成样本仍占计划行。`first_observed_gap` 标示最早可见的缺口，不能单凭它确定失败原因。

[分组结果与局限](../../../docs/wiki/reference/handoff-trials.md)
