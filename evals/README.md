# 评测与试验

`evals/` 放离线可复现的评测套件、试验工具和外部适配器。所有 Python 测试由 CI 用 `python3 -m unittest discover -s evals/tools -p 'test_*.py'` 自动发现，因此套件内的自测脚本放在 `evals/tools/test_*.py`，不要放进 `evals/suites/`。

## 目录

- `suites/`：按主题划分的任务集。`engineering/`、`harbor-connectivity/`、`swe-pro/`、`work-switch/` 是已有套件；`system-prompt/` 是 24 个离线小任务，用于比较系统提示词新旧版本，详见 [system-prompt/README.md](suites/system-prompt/README.md)。
- `tools/`：runner、假模型、代理、费用核算和测试。常用入口包括 `system_prompt_ab.py`、`system_prompt_snapshot.py`、`system_prompt_fake.py`、`controlled_cli.py`、`local_chat.py`、`wiretap_proxy.py`、`wiretap_cost.py`。
- `adapters/`：外部评测框架适配器和模型价格表（`adapters/harbor/gateway_models.json`）。
- `fixtures/`：离线固定数据和样例。
- 顶层 `.md`：各专项试验的说明和记录。

## 常用命令

```bash
python3 -B -m unittest discover -s evals/tools -p 'test_*.py'
python3 -B evals/tools/system_prompt_snapshot.py --check
python3 -B evals/tools/system_prompt_ab.py --list
```

需要真实模型、外部服务或密钥的试验不内置凭据；运行前先确认预计花费和上限，无法在本机验证的部分记入对应 issue 的遗留项。
