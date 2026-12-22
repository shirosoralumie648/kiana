# 技能首次交付回放（#126）

`skill_trial.py` 的显式 `first_attempt_mock` 套件使用既有 `Session` 的 scratch 目录、手动加载检查、CSV 输入和生成调用、固定文件名与交付字节检查，以及同一套严格 CSV 评分。回放以确定性 Python mock 提供工具与模型响应，使用合成的客户资料。错误动作名来自该轮实际加载的合成 `SKILL.md`。自修只在运行期间改用正确动作并重新写入临时报告，首轮、一致性检查和文件快照先行记录。

宿主在第一次运行前序列化并冻结合同，绑定输入 CSV 和评分文件的 SHA-256。从合同规定的列、记录与遮掩规则和实际技能激活证据，对首轮、最终产物分别复算。评分接收不可变字符串和布尔值。评分响应必须包含规定的全部布尔字段且与独立复算一致。每轮技能源文件设为只读并验证前后 SHA-256 一致。Mock 执行接口只提供已加载内容及临时产物操作，评分接口没有路径和写入能力。这里的进程内接口约束用于可信 Python fixture。面对能执行任意 Python 的外部 grader 或 executor，需要独立进程和文件系统权限隔离。

| 夹具 | 首轮 | 最终 | 三个 seed 的首轮／最终总体方差 |
|---|---|---|---|
| 原样成功 | 3/3 | 3/3 | 0／0 |
| `maks` 动作拼写错误，运行期间修为 `mask` | 0/3 | 3/3 | 0／0 |
| 模拟外部依赖断开 | 3 次环境错误 | 无产物 | 无有效评分 |
| Grader 最终响应带额外字段 | 已独立复算 3/3 | 3 次协议错误 | 不纳入有效评分 |

导出的 JSON 保存冻结合同及 SHA-256、fixture 哈希、mock 模型、每轮 seed、激活证据、首轮与最终产物、生成 trace、修正事件、环境错误和协议错误。首轮判定可通过冻结合同和首轮产物复算。该实验的 seed 只用于复现记录，确定性 mock 没有随机采样，所以方差不代表真实模型的稳定度。此结果用于离线实验记录。

## 复现

```sh
mkdir -p /tmp/kiana-skill-first
PYTHONPATH=evals/tools python3 -m unittest evals/tools/test_skill_trial.py evals/tools/test_skill_first_attempt.py
python3 evals/tools/skill_trial.py --suite first_attempt_mock --output /tmp/kiana-skill-first/report.json
```

实测 10 个测试通过，导出 12 轮记录。两次独立执行得到相同报告数据。原有三种试验套件仍通过既有 CLI 执行逻辑。
