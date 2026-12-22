# 取证并行建议（#92）

`personal_home::team::advise_parallel` 读取当前已存档团队任务，沿用原调度器的步骤就绪判断和并发上限。调用方每次提交当前缺失证据、独立来源标识、明确目标、预计费用与时长，以及本机已经核对的写入资源。未知写入资源会排除该分支。建议返回可考虑的步骤、仍未取得的证据、必须复核的步骤、预算和预计汇合时长。收到回执后重新调用即可比较等待与进一步取证。建议不更改任何调度状态。

`python3 evals/tools/team_schedule_replay.py --output /tmp/kiana-triage/team-schedule.json` 实际生成本机临时来源产物并在最后执行验收。固定总预算 12，必做慢复核为 8 时间单位、2 费用单位。下表的时间是离散模型，费用是合成单位。

| 夹具 | 策略 | 验收 | 独立证据 | 重复 | 尾部 | 费用 |
|---|---|---|---:|---:|---:|---:|
| 独立证据 | 单人 | 通过 | 3 | 1 | 26 | 10 |
| 独立证据 | 固定并行 | 通过 | 3 | 1 | 17 | 10 |
| 独立证据 | 按缺失证据 | 通过 | 3 | 0 | 13 | 8 |
| 写同一文件 | 单人 | 通过 | 3 | 0 | 21 | 8 |
| 写同一文件 | 固定并行 | 通过 | 3 | 0 | 17 | 8 |
| 写同一文件 | 按缺失证据 | 通过 | 3 | 0 | 17 | 8 |

写冲突夹具中两种并行策略都将冲突分支移到下一波。生产建议的候选来源独立性、资源身份和成本由调用方核对。合成回放没有估计真实模型费用或时延。

可从同一个 Rust 建议实现重新生成首波顺序，并把它作为回放的输入。基线仍由 Python 驱动，第二波及之后保留本地离散模型。

```sh
cargo test --offline --locked -p kiana-session --lib export_team_schedule_replay_inputs -- --nocapture > /tmp/kiana-triage/team-advice.log
python3 evals/tools/team_schedule_replay.py --rust-log /tmp/kiana-triage/team-advice.log --output /tmp/kiana-triage/team-schedule-rust.json
```

示例中的 run 和 step 必须替换成已存档的任务与步骤。空写入列表表示已核实只读。写入范围未知时省略 writes，该分支不会被选中。

```sh
kiana work team advise '{"kind":"parallel","run":"run-1","needed":["ledger","receipt"],"observed":["ledger"],"activeWrites":[],"remaining":6,"branches":[{"step":"audit","source":"receipt","objective":"核对收据","writes":[],"cost":2,"estimatedMs":8000}]}'
```
