# 隔天恢复评测记录

用同一次 `kiana work auto` 评测中断前、恢复后分别留存的两份 `state.json` 比较尝试记录。只用隔离评测项目的状态文件，不要复制整个状态目录、真实用户数据或凭据。工具只读快照，不启动 Work 或调用模型。

```sh
python3 evals/suites/work-resume/score.py before/state.json after/state.json --point running --change unchanged
```

`--point` 选刚拆完单（`planned`）、正在执行（`running`）或等用户回答（`waiting-user`）。`--change` 选无关提交（`unrelated`）、接口变化（`interface`）、规则过期（`stale-rule`）或没有变化（`unchanged`）。输出的 12 格中只有所选一格标记提供了快照。两个标签均由采集者指定。Work auto 遇到疑问会按假设继续，等待用户的断点需另外取证。

## 读结果

- 以中断前自动验收通过（`accepted`）的工单为准，与 Work auto 的完成判断一致。人工验收（`accepted_manual`）单独区分，不计入自动验收。
- `snapshot_comparison` 中的 `tickets_with_new_attempts` 是有新增尝试的工单数，`recorded_new_attempts` 是新增尝试总次数。比如同一张单从 1 次变成 3 次，分别记 1 张和 2 次。`lost_acceptance` 列出恢复后失去自动验收状态的工单，即使计数没变也记录。
- 夜里没有变化时，以上两种异常任一出现都会写入 `unchanged_alerts`，保留报告并返回 3。返回 0 只表示已比较且没有触发此告警。输入不可比较时返回 1，不输出报告。参数用法错误返回 2。

只接受 v1→v1、v1→v2 和 v2→v2。两份状态的项目、目标、状态目录、创建时间、并行和返工上限须一致，工单集合非空且每张单的编号和目标相符。任一工单尝试数回退都拒绝比较。v2 恢复时可能撤销一次尚未启动的尝试，这种情况需要另查执行记录。工具不输出待启动任务的令牌。

计数变化不能证明实际执行次数。#501 仍需独立核验新进程、断点和夜间变化、他人提交是否保留、执行者是否重叠、是否先核对现状、是否沿用过期信息、是否记住用户要求，以及不中断对照结果。
