# 用同一条样例核对 Work 修复前后的行为

先在 Work 所属会话冻结用户给出的样例，再对比该 Work 两个已获准的独立隔离 Run 所留下的回执。
这些命令只冻结样例、读回执和显示结论，不执行 shell、不签发新权限，也不会切换或覆盖当前工作树。

## 冻结样例

下面的例子比较无效日期在旧版返回空值、在修复后抛出 `ValueError` 的情况。

```text
/work paired freeze 42 {"baselineRevision":"git:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","casePath":"checks/invalid-date.py","caseSource":"from calendar_example import parse\ndef check(value):\n    return parse(value)","input":"31/02/2026","expected":{"kind":"raised","error":"ValueError"},"targetError":{"kind":"returned","value":null},"implementationPaths":["calendar_example.py"]}
```

用真实干净基线的 Git 指纹替换示例。登记的 `casePath` 用于定位样例。真正运行的是冻结的
`caseSource`，它必须定义 `check(value)`，并返回 JSON 可序列化值或抛出目标异常。
在 `implementationPaths` 指定与该行为有关的现存实现文件。用例可导入两个版本里的实现，
但不应修改工作区，也不应依赖外部服务。

冻结后，从结果中复制完整命令。只在已有执行审批覆盖、与用户工作树分离的两个 Work Run 内执行，
分别检查干净基线和候选。两次执行应使用完全相同的命令，候选仍需运行原有的回归套件。
内置复核示例目前需要 Python 3。运行同一输入两次可发现结果不一致，样例仍可能有更低频率的波动。

## 导入回执与查看

等到两个 Run 都结束，再提供各自的 Run ID 和宿主回执序号：

```text
/work paired verify 42 {"baseline":{"runId":"baseline-run","seq":3},"candidate":{"runId":"candidate-run","seq":5},"approvedIsolation":true}
/work paired show 42
```

`approvedIsolation` 是用户对原执行审批和隔离的确认。宿主签名绑定目录、版本、命令和输出，
但没有保存原沙箱策略。查看会重新核对签名和回执内容，并显示实际结果、预期、基线及候选版本。
本功能读取 Work 账本原有回执，缺少完整内联结果、版本变化、没有记录隔离目录、编译或依赖错误、
同一次试验内结果不一致时，会显示无法核实。导入入口不访问外部回执地址。

只有旧版呈现原错误、新版符合预期、候选的指定实现文件确有变化、原有记录的回归门通过时，
样例才列为这条行为的修复证据。两边都绿、两边都错、只改测试以及回归失败都会分别显示。
该记录覆盖这一条样例，Work 的验收及现有回归要求继续独立生效。
