# Work 执行历史和并排比较

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 本地 Work 运行历史、原件和终态运行的并排比较 |
| 负责维护者 | `crates/kiana-session/src/work_engine/` |
| 最后核对 | 2026-12-23 |
| 权威性 | 历史、原件与对照证据以 Work 账本接口和本地回归为准 |

Work 的执行历史从账本保存的 Run 和工具回执生成。宿主只读接口 `WorkEngine::history` 同时提供按运行、调用序号排列的时间线，以及按现有计划步骤组织的目标视图。没有可靠的归类时，调用仍出现在未分类列表。可以通过 `HistoryOverlay::revise` 修正目的说明、把一次检查关联给多个目标，并选择旧版显示。此覆盖层在本地独立文件按 Work 与对话保存，独立于执行账本，归类和解释都属于人工标记。

每行保留 Run、调用序号、工具调用编号、证据编号和原件可用性。 `WorkEngine::history_original` 使用选中的 Work 和这两个定位字段查询，校验保存的内容摘要后返回原件。跨 Work、重复/错误序号、失效存档或只有摘要时会说明原件不可用。打开历史不会改变执行状态、审批或验收，也不能凭一段解释确认部署。

## 并排比较

`WorkEngine::compare_history` 接收同一 Work 的两个终态 Run。调用方声明两边的实际输入版本，并按稳定步骤、父步骤和逻辑次序登记调用锚点。每列可登记多次尝试，字段比较采用最后一次。失败与恢复仍可从各次源回执查看。

当前支持四个预登记字段，地区集合、筛选模式、结果计数及检查状态。不同的调用返回时间不构成差异，地区列表先按集合处理，平行分支在同一逻辑位置的差异并列显示。报告标出最早观测差异和两边来源，不能单凭差异判定根因。输入版本不同、原件不可用或没有指定字段时提示无法比较。模型方案或配置的真实差异尚未保存时只能显示 profile 是否改变。

在本地会话使用这些终端命令。Work 参数可用数字 ID 或稳定 UID。

```text
/work run-log <work> [revision]
/work run-log <work> goal <goal> [revision]
/work run-original <work> <run> <sequence>
/work run-compare <work> <JSON request>
/work run-annotate <work> <latest revision> <JSON note>
```

使用 `unclassified` 展开未分类区。修改后自动保存新版本，旧版本仍可用。修订命令只接受当前版本，避免覆盖其他会话中的修改；清除一条标注时传空目标和空说明。修改仅在交互式入口可用。

```text
/work run-annotate 8 0 {"location":{"runId":"run-a","sequence":12},"goals":["export"],"explanation":"导出阶段依赖下载失败。"}
/work run-compare 8 {"beforeRun":"run-a","afterRun":"run-b","beforeInputVersion":"data-v4","afterInputVersion":"data-v4","steps":[{"id":"plan","order":0,"field":"regions","before":[{"runId":"run-a","sequence":1}],"after":[{"runId":"run-b","sequence":2}]}]}
```

`run-log`、`run-original` 和 `run-compare` 为只读命令。当前提供按目标展开的文本命令，原时间线可继续使用。

```sh
cargo test --locked --offline -j 2 -p kiana-session --lib work_engine::history::tests -- --nocapture
```

测试使用真实生产投影和原件摘要检查，回放 12 个交错调用及共享检查，以及计划值变化、重试后筛选变化、平行顺序互换和原件缺失四组比较。固定夹具可以验证定位和拒绝猜测，尚未测量真人读取速度。

实测找回 12/12 条回执原件，保留 1 次共享检查，拒绝 1 条外部 Run 索引。并排比较依次定位到计划字段、筛选字段、无可见偏差和字段不可用。这四次投影在本机各约 0.33–0.47 毫秒，无模型调用或 API 费用。
