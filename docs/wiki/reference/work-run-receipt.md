# Work 运行回执（work-run.json）

每次 Work 运行可以保存并导出一份完整回执，包含目标、工单、执行者选择、验收与退回、每次尝试的用量和花费、事件、用户打扰和最终汇报。回执只记录调用方实际提供的内容，不从时间戳或其它字段猜测。

样例见 [work-run.example.json](work-run.example.json)。实现见 [run_receipt.rs](../../../crates/kiana-session/src/personal_home/portfolio/run_receipt.rs)、[validate.rs](../../../crates/kiana-session/src/personal_home/portfolio/run_receipt/validate.rs) 和脱敏入口 [work_ops.rs](../../../crates/kiana-session/src/work_ops.rs)。

## 存储与命令

- 保存位置：`<personal-pm>/work-runs/<runId>/work-run.json`。目录逐层以 `0700` 建立，文件以 `0600` 原子写入，拒绝符号链接和非普通文件。
- `runId` 是一次运行的编号，不是 Work 的 `run_id`。它必须非空、不超过 128 字节、不等于 `.` 或 `..`，且不含 `/`、`\` 或控制字符。
- 写入前和导出时都脱敏。导出不改动已保存的文件。
- 导出：`kiana work export <runId> [--out <path>]`。默认把脱敏后的规范 JSON 写到标准输出；`--out` 同时以 `0600` 原子写入指定文件。
- 校验：`kiana work export --verify <path>`。摘要、结构、必填字段、验收判定、结论引用或花费不变量任一不符时返回非零。

## 文件格式

```json
{"digest":"<sha256>","payload":{...},"receiptVersion":1}
```

- `receiptVersion`：当前为 `1`。
- `digest`：`payload` 的规范 JSON 的 SHA-256。规范 JSON 与 `canonical_lexical_json` 一致：对象键按字典序排列、无多余空白、数字按 JS 规则写出。
- `payload`：下表字段，写盘和导出只使用 `kiana-json` / 规范 JSON。

| 字段 | 内容 |
| --- | --- |
| `runId` | 本次运行的编号 |
| `goal` | 本次运行的目标，不能为空 |
| `tickets[]` | 工单：`id`、`objective`、`acceptanceCriteria[]`、`after[]`、`delivery`、`changes[]` |
| `attempts[]` | 每次执行尝试，见下文 |
| `totals` | 各次尝试的合计，见下文 |
| `selection[]` | 选人记录：`ticketId`、`candidates[]`、`chosen`、`reason`；`chosen` 必须在候选内 |
| `acceptance[]` | 验收记录，见下文 |
| `events[]` | 事件：`atMs`、`kind`、`affectedTickets[]`；由调用方通过记录器写入，事件采集与模拟时钟接入前保持空数组 |
| `userInterruptions[]` | 用户打扰：`atMs`、`question`；由调用方通过记录器写入，没有打扰时保持空数组 |
| `finalReport` | 最终汇报或 `null`，见下文 |

工单的 `delivery` 为 `null` 或 `{deliverable, outOfScope[], sources[]}`。`changes[]` 每项为 `{atMs, summary}`，没有变更时写空数组，不从更新时间推断。

### 尝试与用量

`attempts[]` 每项字段：`ticketId`、`attempt`（同一工单从 1 开始且不重复）、`workId`、`runId`、`executor`、`model`、`strength`、`startedAtMs`、`finishedAtMs`、`terminal`、`stopReason`、`usage`、`usageStatus`。`strength` 等调用方没有的值写 `null`，`model` 写 `"unknown"`，不写 `0`。

`usage` 字段为 `inputTokens`、`outputTokens`、`cacheReadTokens`、`cacheWriteTokens`、`totalTokens`、`costUsd`、`toolCalls`、`turns`。未知值写 `null`。`turns` 可以单独缺失，不改变完整状态。

- `usageStatus: "complete"`：五项 token、工具次数和 `costUsd` 都有值。
- `usageStatus: "unknown"`：上述字段全部为 `null`（`turns` 可以单独有值）。
- `usageStatus: "incomplete"`：只有部分字段有值。

`totals` 使用同样的数值字段并带 `usageStatus`：

- 没有尝试：`usageStatus: "unknown"`，全部数值为 `null`。
- 所有尝试都是 `complete`：`usageStatus: "complete"`，token、工具次数和花费为各次之和；只有全部尝试都有 `turns` 时才给出 `turns` 合计，否则为 `null`。校验时 `costUsd` 允许 `1e-9` 的浮点误差。
- 其余情况（任一尝试为 `unknown` 或 `incomplete`）：`usageStatus: "incomplete"`，全部数值为 `null`，不给出不完整的总额。

### 验收与退回

`acceptance[]` 每项字段：`ticketId`、`attempt`、`criterion`、`family`、`checked`、`holds`、`detail`、`evidence[]`、`judgedBy`、`verdict`、`returned`、`returnReason`。

- `family` 取验收家族名（`file_exists`、`file_non_empty`、`file_json_valid`、`file_json_exact`、`file_csv_columns`、`file_written`、`tests_passed`、`run_answered`、`undecidable`）。
- `verdict` 必须与 `checked`/`holds` 一致：未检查为 `unverified`，检查不成立为 `failed`，成立为 `passed`。
- `judgedBy` 记录判定者；旧数据没有判定者时写 `"unknown"`。
- `returned: true` 时必须带非空 `returnReason`；`returned: false` 时 `returnReason` 为 `null`。
- `evidence[]` 每项至少包含 `seq`、`sha256`、`artifact` 之一，未给出的字段为 `null`。
- `tests_passed` 未通过时，`detail` 在 `status=...` 后附下一步提示：运行器确认的准备环境、编译、测试运行或收尾/报告阶段，或“失败阶段未知”并指向原执行记录。阶段来自执行回执的 `failureStage`（`setup`/`compile`/`test`/`finish`/`unknown`），只由运行器自己确认，仅作诊断提示，不受签名保护，也不根据输出关键词推断。

### 最终汇报

`finalReport` 为 `null` 表示没有报告，不编造内容。有报告时为 `{text, conclusions[]}`：`text` 为原文，不能为空；每条结论 `{sentence, evidenceIds[]}` 的句子不能为空，且每个证据编号必须能解析到本次回执的一条验收证据：

- `seq:<n>` 对应 `evidence[].seq`
- `sha256:<hex>` 对应 `evidence[].sha256`
- `artifact:<path>` 对应 `evidence[].artifact`

## 脱敏

写盘与导出共用同一套规则，回执的 schema 键（例如 `totalTokens`）保持不变，只替换值：

- 环境变量中以 `_KEY`、`_TOKEN`、`_PASSWORD`、`_SECRET` 结尾的密钥值（长度至少 8）。
- 凭据样式文本（如 `api_key=...`、`token=...`、`password=...`、`Bearer ...`、私钥块）替换为 `[redacted]`。
- 绝对路径和 Windows 盘符路径替换为 `[path]`；`artifact:` 前缀保留并脱敏后缀。
- 当前进程 `USER`、`USERNAME` 以及 `HOME`、`USERPROFILE` 目录名替换为 `[user]`，按最长匹配优先，替换结果不会再次匹配。

若 `runId` 本身会被脱敏，写入或导出会被拒绝，避免目录名与文件内容不一致。
