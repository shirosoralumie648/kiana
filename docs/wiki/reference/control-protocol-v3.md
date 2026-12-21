# 控制面协议 v3

协议方法、能力、类型和限额以 manifest 为准，由 `kiana-session-core::work_protocol`、`kiana-server::v3_control`、`kiana-host` 与 `kiana protocol migrate` 共同实现。
[Manifest](../../../protocol/manifest.json) · [方法示例](../../../protocol/fixtures/methods/methods.jsonl)

## 分帧与握手

传输使用 UTF-8 JSONL，一行一个 JSON 对象，以 LF 结束。请求使用
`{v,id,method,params}`，响应为 `{v,id,result}` 或 `{v,id,error}`，`id` 用于对应请求。
分帧版本 `v=1`，控制面数据 `schema_version=3`。单行上限 8 MiB，在途请求上限 64。

连接先发 `hello`。`protocol` 和 `protocol_schema` 分别协商传输与数据版本，
`client` 描述用途及 locale。响应给出协商后的版本、能力、特性、有效限额和序列水位。
按连接授予 `read`、`control` 或 `administer` 能力，按方法和资源继续检查权限。

Work 事件信封有 15 个字段（`ENVELOPE_EVENT_FIELDS=15`）：

```text
schema_version kind type work_uid contract_hash revision owner_epoch seq
watermark origin ids invalidates evidence_refs payload trace_id
```

## 前台视图与读分区

`foreground.snapshot` 提供 session、焦点、Work 摘要、收件箱计数、`incomplete` 和
`watermark_seq`。后续 `foreground.delta` 通过 `from_seq`、`to_seq` 与 `events`
更新视图。增量包含 `focus_changed`、`entry_appended`、`inbox_added`、`inbox_read` 和
`receipt_status_changed` 五类事件。

Work 读模型共有 **17 个读分区、19 个方法**。其余连接、配置和控制方法单独登记。

下表说明当前 live adapter 的数据来源；可见内容仍受会话和资源授权约束。Work 控制状态优先取当前持久化记录，旧记录用于兼容；缺少真实数据时不能把空项当作执行或验收成功。

| 读分区 | 方法 | 当前数据来源与限制 |
| --- | --- | --- |
| `header` | `work.header` | Work 持久化记录的目标、生命周期、版本及当前分支已记录的路由决定。 |
| `frontier` | `plan.frontier` | 当前控制状态的计划版本及步骤；无步骤时可用目标形成单节点。 |
| `plan_diff` | `plan.diff` | 当前记录和截至 Work 游标的持久化日志中的计划版本；旧记录使用保存的版本。 |
| `receipts` | `receipts.list`、`receipts.get` | 当前及兼容 Work 记录投影的真实运行回执。 |
| `evidence` | `evidence.preview` | 已结束运行记录的工具证据，以及可用的本地 artifact；按摘要验证并受预览限制。 |
| `acceptance` | `acceptance.get` | 持久化验收证明和生命周期，必要时参考当前分支的 `kiana.work.verification` 记录。 |
| `decisions` | `decisions.list` | 当前分支审批、验收记录和持久化控制变更历史。 |
| `facts` | `facts.list` | Work 控制状态中记录的事实版本及证据引用。 |
| `budget` | `budget.get` | 控制状态的预算上限和已结束运行记录的用量成本。 |
| `compile` | `compile.report` | 当前分支符合身份约束的 `kiana.work.compile` 事件，按运行编号读取；未找到返回 `E_NOT_FOUND`。 |
| `sub_pm` | `sub_pm.tree` | 当前实现返回 Work 编号和空的子节点列表，尚不投影真实树。 |
| `handoff` | `handoff.get` | 目标、生命周期和已记录工具证据生成的交接视图；目标为空时不可用。 |
| `return_view` | `return_view.get` | 目标、当前验收状态和最近一条决策；未读回执与过期事实目前为空。 |
| `inbox` | `inbox.list`、`inbox.list.counts` | 当前分支待审批项、Work 状态和实际回执，结合分支中的已读或确认标记；counts 由这些条目汇总。 |
| `memory_candidates` | `memory_candidates.list` | Work 控制状态中记录的记忆候选。 |
| `portfolio` | `portfolio.list` | 协议登记此方法，但当前 live adapter 尚未实现对应列表投影。 |
| `detail` | `detail.read` | 按类型读取对应的证据、回执、验收相关视图、预算、交接、审批或恢复审计预览；不存在的对象返回 `E_NOT_FOUND`。 |

`compile.report` 必须提供 `work_uid` 和 `run_id`。只有当前会话分支的 `kiana.work.compile` 事件中 `sessionId` 与当前会话一致、`workUid` 与报告及所请求 Work 一致、`runId` 与报告及所请求运行一致时，报告才可读取；运行编号不能为空。没有独立 Run 的 PM 对话使用以 `turn-` 开头的请求编号。客户端也可以传 `run_id="@latest"`，按当前分支的事件顺序读取该 Work 最后一条身份匹配的编译报告。`detail.read` 的 compile report 也使用同一来源。

`plan.diff` 省略 `to_revision` 时使用当前 `graph_revision`，省略 `from_revision` 时使用 `to_revision` 的前一版本（最小为 0）。也可显式指定任一或两个非负整数版本：

```json
{"v":1,"id":"diff-1","method":"plan.diff","params":{"work_uid":"example","from_revision":0,"to_revision":0}}
```

版本超出当前版本或所需历史版本不存在时返回 `E_NOT_FOUND`；参数不是非负整数时返回 `E_INVALID_PARAMS`。版本是否仍可读取取决于持久化历史，不应假设每个编号都存在。

## 写入与错误

`work.command` 发送 `work_uid`、`command`、`payload` 和 `idempotency_key`。
按动作附带所需的版本前置条件，例如 `expected_revision`、`expected_owner_epoch` 或
`acceptance_key`。响应 `CommandAccepted` 给出命令 ID、状态、服务端时间和 trace ID。
客户端根据后续事实事件或重新读取确认执行结果。

`UiError` 定义八个字段，供客户端呈现错误或空态。必填字段为 `state`、`reason`、`message_key`、`message_args`、
`trace_id`，可选字段为 `doc_url`、`retry_after_ms`、`suggested_action`。
`state` 可为 `empty`、`error`、`offline`、`expired` 或 `conflict`。
客户端根据 `message_key` 和 `message_args` 本地化显示，按 `doc_url` 提供恢复说明。
[Focus](#focus) · [Approval](#approval) · [Acceptance](#acceptance) · [Resync](#resync)

## Focus

`focus.use`、`focus.renew` 和 `focus.release` 都要求 `expected_focus_epoch`，首次无焦点时使用
`0`。默认租约 600 秒，每 60 秒续租。epoch 不匹配时返回 `E_CONFLICT`，客户端应读取当前持有者和
epoch，再决定下一步。`E_FOCUS_REPAIR_REQUIRED` 表示需先修复焦点状态。焦点门控会话输入，
审批和验收各自有独立的版本检查。

## Approval

通过 `approval.decide` 提交 `approval_id`、当前 `decision_seq` 和选择的 `decision`。
该序号用于比较后提交。冲突或过期时刷新审批状态，显示当前决策后再允许操作。
`approval.decide_batch` 的结果按审批项返回。

对内置 `write` 和 `edit` 的多行文本，若 `affected_resources` 中的范围声明
`edit_preview_json=true` 且 `safe_review=true`，`args.arguments_json` 是可无损还原的 JSON 字符串。
它保留换行、回车与制表符。客户端应以纯文本完整展示，不执行其中的内容。
只提供允许一次与拒绝。参数超限、被遮蔽、缺失或无法显示时只允许拒绝。
提交时沿用响应的 `decision_scope` 作为 `scope`，不根据预览重新计算授权范围。

本机 IDE 可为同一项目的终端提供专用审批入口。终端与 IDE 竞争同一记录，
冲突后读取最新状态。入口的存活与目录绑定见 [ADR-021](../decisions/ADR-021-KIANA-IDE.md)。

## 编辑器设置

`config.get` 传入 `key=editor` 并省略 `scope` 时，`values.editor` 按显示顺序返回
自动压缩、自动重试和默认权限的字段描述。每项包含 `key`、`label`、`description` 和
`value`，可选的 `options`、`disabled` 表示枚举与禁用状态。
`version` 用于检测个人设置的并发更改。此投影不扩大 `config.set` 的可写范围。

## Acceptance

通过 `acceptance.get` 读取当前验收视图。验收写入通过 `work.command` 并携带动作要求的
`acceptance_key`，把决定绑定到所见版本。冲突时重新读取当前验收视图，再由用户决定。
旧 `work.verify`、`work.accept` 和 `work.reject` 返回 `E_DEPRECATED_METHOD`，
响应提供替代动作。

## Resync

从快照水位开始，按 `seq` 应用增量并去重。游标不连续、收到要求重取的 `overflow`，
或单批超过 500 个事件或 1 MiB 时，暂停增量应用并重取 `foreground.snapshot`。
已落在本地水位之前的重复批次丢弃。未知事件只推进游标，未知枚举保留其原始值。
重连后先协商再取快照，快照恢复前客户端仅提供只读浏览。
[回放数据](../../../protocol/fixtures/replay)

## 兼容与迁移

`hello` 省略 `protocol_schema` 或支持的最大 schema 小于 3 时使用 legacy 投影。兼容计数为
**39 个命令**，包括 33 个类型化命令和 6 个 `work.*` 分发命令。`work.deny` 是别名。
兼容事件使用旧的 `{v,seq,type,payload}`，旧命令与别名以 manifest 的 `legacy_surface` 为准。

### 迁移与回滚

`kiana protocol migrate [--rollback] [--dry-run]` 是迁移 CLI 契约。迁移保留
`host-events/<session>.jsonl`，新日志写入 `host-events-v3/<session>.jsonl`，
首次写入从旧末尾序号加一。迁移标记 `migration-v3.json` 记录输入摘要和序号，
输入相同可重复运行。旧历史以不完整的时间线投影呈现。
用 `--rollback --dry-run` 预览回滚，执行 `--rollback` 时只删除 v3 日志与迁移标记。

## 安全边界

同一 OS 用户的进程属于互信域，同用户恶意软件在威胁模型范围之外。保护范围包括跨用户、
浏览器跨 Origin、误连、凭据泄漏和路径穿越。控制面按连接能力和资源权限投影，
外部文本在展示前清洗，secret 值限制在执行边界。
[安全模型与 MVP 绑定规则](../../../SECURITY.md)
