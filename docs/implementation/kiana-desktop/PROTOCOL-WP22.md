# WP22 桌面协议消费规范

本文是 WP21 v3 的 **consumer specification**。传输版本为 `v = 1`，语义版本为 `schema_version = 3`。[protocol/manifest.json](../../../protocol/manifest.json) 和 [protocol/fixtures/operation_map.json](../../../protocol/fixtures/operation_map.json) 是 wire 契约及操作映射的唯一权威。宿主 `--print-schema` 从 manifest 导出 schema。桌面生成类型时使用该导出。见 [schema.rs](../../../crates/kiana-host/src/schema.rs)。

## stdio 与握手

主进程通过 stdin/stdout 与 sidecar 交换 UTF-8 JSONL，每行一个紧凑 JSON，LF 结尾，单行 JSON 上限 8 MiB。用 `kiana-json` 规范化序列化。stdout 专用于协议，脱敏诊断写 stderr 或日志。见 [framing.rs](../../../crates/kiana-session-core/src/work_protocol/framing.rs)和[宿主生命周期](../../../crates/kiana-host/src/lifecycle.rs)。

主进程每次启动生成 32 随机字节的 token，经子进程环境变量 `KIANA_HOST_TOKEN` 注入宿主。宿主 CLI 的 `--token-env <VAR>` 选择变量名。token 只经内存、该环境变量和握手传递，禁止放进 argv、日志或 WebView。第一条命令为 `hello`，在 `params.protocol` 请求 `{min:1,max:1}`，在 `params.protocol_schema` 请求 `{min:3,max:3}`，以 `client.purpose` 标识 `desktop` 并在 `params.token` 提交同值。确认协商版本、capabilities 和 features 后才开放相应交互。错误 token 对应 `E_TOKEN_INVALID`，版本不兼容对应 `E_PROTOCOL_VERSION`，重复握手对应 `E_ALREADY_INITIALIZED`。桌面工作流要求 v3，legacy 投影留给兼容路径。见 [cli.rs](../../../crates/kiana-host/src/cli.rs)和 [manifest](../../../protocol/manifest.json)。

## 前台同步与断线

- 用 `ForegroundSnapshot` 建立基线，将 `watermark_seq` 作为 `last_seq`。快照包含 `schema_version`、`session_id`、`watermark_seq`、`focus`、`candidates`、`inbox_counts`、`work_views` 和 `incomplete`。无焦点使用 `{"resolution":"none"}`。
- `ForegroundDelta` 含 `from_seq`、`to_seq` 和 `events`。五类事件为 `focus_changed`、`entry_appended`、`inbox_added`、`inbox_read`、`receipt_status_changed`。审批、验收及事实变更经 `entry_appended` 引用，再按需 `detail.read`。
- 只有 `from_seq == last_seq` 才应用增量，再推进至 `to_seq`。重复事件按序号去重。遇到序号缺口、单批超过 500 个事件或 1 MiB、无法安全跳过的未知事件时，整批弃用并重取 `foreground.snapshot`。可安全跳过的事件保留水位推进。
- 断线及重同步期间保留最后有效视图，显示水位并禁用写动作。恢复后以宿主新快照重建。命令提交用 schema 定义的幂等键及对应 CAS，回显以宿主结果为准。见 [WP22 v2](../../plans/plan/v2/WP22-desktop-mvp.v2.md)和 [WP23 v2](../../plans/plan/v2/WP23-desktop-v1.v2.md)。

## 操作映射

每行按 `operation_id` 查表，读取 `wire_command`、`tauri_invoke` 和 `v1_status`。相同 wire 方法可承载不同操作，`work.command` 还须校验 `command` 闭集。当前 fixture 有 34 条 `in`、8 条 `out`，无 `na` 行。

| `v1_status` | 消费方式 |
|---|---|
| `in` | 属于 v1 范围，使用登记映射及协商能力。空 `tauri_invoke` 表示该行没有登记直接调用。 |
| `out` | 延后，展示只读或未接入状态。 |
| `na` | 纯本地行为，无 wire 调用。计划中本地等待语义与映射表的 `Wait` 操作须各自按原条目理解。 |

`approval.decide_batch` 是 manifest 单独声明的组合动作，`operation_map.json` 无对应操作行。批量仅拒绝，传 `items`（每项含 `approval_id` 和 `decision_seq`）、`reason` 及可选 `idempotency_key`，按条目呈现 CAS 结果。请求本身无 `decision` 字段。逐项审批用 `approval.decide`。见 [manifest](../../../protocol/manifest.json)、[操作映射](../../../protocol/fixtures/operation_map.json)和 [WP23 §操作映射](../../plans/plan/v2/WP23-desktop-v1.v2.md)。

## 错误、ack 与恢复

`UiError` 固定八个字段。`state`、`reason`、`message_key`、`message_args`、`trace_id` 必填，`doc_url`、`retry_after_ms`、`suggested_action` 可缺省或为 null。用 `message_key` 与 `message_args` 本地化，支持复制 `trace_id`，按服务器的 `retry_after_ms` 提示等待。缺失或未知状态保留待确认语义，隐藏堆栈与秘密。见 [manifest](../../../protocol/manifest.json)。

三套独立 ack 各自记录事实。

1. `InboxItem` 逐条走 `inbox.read` / `inbox.ack`。仅 read 消除收件箱未读，ack 不改写 read 或 Work 状态。
2. `ReadReceipt` 每轮记录阅读回执。传输侧的 `session.ack {seq}` 推进会话消费水位，收件箱与通知各自保留自己的动作。
3. 通知走 `notify.ack {id, fact}`，wire 值为 `seen`、`dismissed`、`acted`，对应 `Seen`、`Dismissed`、`Acted`。按 `(id, fact)` 首次写入生效，事实互不派生。

三个对账命名空间各自保留入口与适用版本。Work 生命周期的 `NeedsManualReconciliation` 对应 Work 复核，验收 `GateOutcome::NeedsManualReconciliation` 对应提交与证据复核，副作用结果未知时应保留审批或执行的 `OutcomeUnknown` 并进行副作用对账。Run 的 `Failed` 显示在 Run 层，保持独立的执行失败语义。结果未知时保持受控恢复，避免自动重放可能已经发生的副作用。见 [WP22 v2](../../plans/plan/v2/WP22-desktop-mvp.v2.md)和 [WP23 v2](../../plans/plan/v2/WP23-desktop-v1.v2.md)。

## 深链

`kiana://` 解析依据当前权威版本、保留期与访问权限，并返回五态 `LinkResolution`。

| 值 | 前台行为 |
|---|---|
| `Valid` | 打开并预选对象，设置 Work 焦点需显式动作。 |
| `Superseded` | 指向当前版本并标注旧版本失效。 |
| `Expired` | 显示过期状态，仅提供只读信息。 |
| `Forbidden` | 显示受控错误，避免泄露受限对象。 |
| `NotFound` | 显示受控错误，与无权限使用同样的对外提示。 |

深链、通知和托盘入口只开放导航。审批在主窗口经协议命令提交。见 [manifest](../../../protocol/manifest.json)和[桌面交互模块](../../plans/design/work-design/modules/31-desktop-work-interaction.md)。
