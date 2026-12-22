# 等待可选材料（#121）

`personal_home::team::advise_soft_dependency` 在原调度器确认步骤已就绪后，读取调用方提供的待到达材料、可能改变的决定、预计到达、截止、成本和明确回退。只有调用方已核对准备动作是本机可丢弃草稿、预算足够且准备成本低于预计返工时，才建议先准备。截止时返回预先提供的回退方式。建议不触发等待、写入或交付。

`python3 evals/tools/team_schedule_replay.py --output /tmp/kiana-triage/team-schedule.json` 实际生成临时草稿和报告，检查晚到材料没有覆盖最终报告。以下用离散时间及费用单位，三组各自预算为 6。

| 策略 | 最终正确 | 合计等待 | 返工 | 费用 | 外部提交 |
|---|---:|---:|---:|---:|---:|
| 直接开始 | 2/4 | 1 | 1 | 13 | 0 |
| 总是等待 | 4/4 | 20 | 0 | 12 | 0 |
| 分步准备 | 4/4 | 12 | 0 | 12 | 0 |

及时到达且确实改变结论时，分步准备减少等待与返工。无关材料及时到达时，直接开始在 3 单位完成，分步准备仍需 5 单位。迟到或不返回时，该评测预先规定正确输出为附限制的部分交付。策略权衡取决于剩余预算、可丢弃部分和等待是否有收益，本回放没有验证生产环境中的可撤销性或费用。

使用 [并行建议报告](team-parallel-advice.md) 中的 Rust 导出命令可额外回放四条 `rust-advice` 结果。Rust 为每个夹具独立输出实际动作，Python 读取并应用到相同临时产物验收。

复跑时四组的事前预测相同，策略只在材料实际到达后才知道它是否有用。Rust 建议组最终正确 4/4，合计等待 12，返工 0，费用 12，对外提交 0。可用以下命令检查一项已就绪的步骤，将 run、step 换成本地任务和步骤编号，两个时间替换为实际的 Unix 毫秒时间戳。

```sh
kiana work team advise '{"kind":"pending","run":"run-1","step":"summary","extra":{"expected":"上周对照","decision":"解释增长原因","deadlineMs":1800000300000,"arrivalEstimateMs":1800000100000,"remaining":6,"doNowCost":3,"redoCost":2,"draftCost":1,"localDiscardableDraft":true,"draftAssumption":"只做本地排版","fallback":"标明缺少上周对照并交现有数值"}}'
```
