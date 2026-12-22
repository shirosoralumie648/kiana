# 观察 Work 的间歇故障是否复发

对已经独立验收的 Run，可以记录特别想观察的原错误，然后导入已有 CI 结果。
交付验收与后续观察分别展示。导入不会运行测试、访问 CI 服务或产生模型费用。

## 建立观察

在 Work 的所属会话执行：

```text
/work observe mark 42 run-example {"testId":"e2e::checkout","environment":"linux-node22","originalError":"checkout-timeout/v1","source":"ci/project","endsAtMs":1924992000000,"requiredPasses":4}
```

将 Work、Run、测试、环境、来源、错误特征、截止时间和样本条件替换为自己的值。
`endsAtMs` 为 Unix 毫秒。`originalError` 需要使用导出 CI 结果时采用的同一个结构化错误特征。
候选版本来自该 Run 的持久独立验收，标记结果会显示它。只有能绑定已验收 Run 和候选版本的 Work 才能建立观察。
同一 Run 的观察条件在第一次标记时冻结。

## 导入与查看

命令末尾直接粘贴一行 JSON 数组，每条对象代表一个已有 CI 结果：

```text
/work observe import 42 run-example [{"source":"ci/project","observationId":"attempt-11","executionGroup":"execution-9","candidate":"git:example","testId":"e2e::checkout","environment":"linux-node22","finishedAtMs":1893456000000,"receipt":"ci://project/jobs/11","cached":false,"outcome":{"kind":"passed"}}]
/work observe show 42 run-example
```

`candidate` 必须与标记时显示的验收候选版本完全一致。`finishedAtMs` 填 CI 结果的完成时刻，
用 Unix 毫秒。请使用来源中稳定的观测 ID，并让同一次执行中的重试共享 `executionGroup`。
复用缓存时填 `"cached":true`，同一回执在再次导出时保留原 `receipt`。
失败使用 `"outcome":{"kind":"failed","fingerprint":"checkout-timeout/v1"}`，跳过使用
`"outcome":{"kind":"skipped"}`。这些材料标为用户自报。Kiana 不会访问回执地址。

观察开始边界和截止时间会出现在标记结果里。开始边界来自已保存的验收或 Run 时间。
缺少历史时间时，从建立观察的时刻开始。换版本、环境不同、跳过、其他失败、缓存或重试重复都会单列。
到期样本不足会明确显示。达到样本数时只显示观察期内未复发；观察窗内原错误一旦出现就显示首次复发时刻和回执，
后续通过也会保留该记录。样本数应按测试和观测条件确定，重复执行的相关性会影响推断。
