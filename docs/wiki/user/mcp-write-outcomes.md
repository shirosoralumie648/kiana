# MCP 写入结果与读回

写请求可能已在服务端执行，客户端却在等待响应时超时。Kiana 在这种情况下展示
“结果未知”。默认情况下，同一会话中同一个工具和同一组参数再次提交时，Kiana 会暂缓派发。
先查看服务的状态页或联系服务维护者，确认原请求是否已生效。连接尚未建立或请求确定在派发前被取消时，
可以重新调用。声明只读或天然幂等的工具继续遵守各自的工具合同。

这项保护覆盖进程内当前扩展实例，匹配范围是会话、已注册工具和归一化的参数。
退出进程、换会话、换工具或改变业务参数都可能失去关联。JSON-RPC 请求编号只用来匹配响应。
服务端仍负责其幂等语义和可见性。

## 配置一个工具合同

维护者可以在服务器的全局或本机配置条目中设置 `kianaEffects`。只有确定服务端已经支持某个字符串参数
作为幂等键时，才填写 `idempotencyArgument`。建议该输入参数在服务端 schema 中声明为可选。
Kiana 会在首次调用设置键，同一会话内对相同未知操作再次调用时复用原键。Kiana 不会主动重发。

如工作约定要求核实一次写入的效果，可为该写工具额外配置一次读回。下面是服务器条目中的片段，
工具名和字段名均对应服务端原始定义：

```json
{
  "kianaEffects": {
    "ticket_set_owner": {
      "idempotencyArgument": "idempotencyKey",
      "readback": {
        "tool": "ticket_get",
        "writeSuccessField": "saved",
        "objectId": "id",
        "readObjectArgument": "id",
        "writeObjectArgument": "ticketId",
        "scope": {"project": "project"},
        "writeVersion": "version",
        "readVersion": "version",
        "expectedArgument": "owner",
        "observedField": "owner",
        "timeoutMs": 1500
      }
    }
  }
}
```

读回工具必须是同一服务器已注册的只读工具，并通过正常的工具权限。写工具的结构化结果必须明确报告
`saved: true`，并给出稳定对象编号和版本。读回使用写参数中约定的作用域，返回同一个编号和作用域、
所需字段以及可比较的非负整数版本。没有合同便不会多读。读回最多调用一次，走宿主的常规工具分发，
最长等待配置的时间，最多 30 秒。写入超时、读取失败或结果冲突均不会触发补写。

写调用与观察分别记录。查询到足够新、匹配的值时，会报告当时已观察到目标状态。版本够新但字段
不同会报告冲突。读不到对象、无法比较版本、查到旧副本、缺少字段、权限不足或读取超时时，
结果保留为未核实。查询详情提供本地调用编号和时间，不额外复制对象内容或令牌。

## 调用失败后的恢复提示

工具的原始错误仍是诊断依据。服务器返回的自然语言可能包含命令、管理页面或等待建议。
这些描述不会被 Kiana 当成宿主操作，也不会触发重连或重试。

当宿主检测到连接关闭或需要登录，且当前交互式会话有对应服务器的管理命令时，结果会附上
`/mcp reconnect <server>` 或 `/mcp login <server>`。其他情况下会提示联系用户或服务管理员。
在原生 Agent 终端输入提示中的命令会在该服务器的 [MCP 面板](mcp.md#会话里的服务器面板)执行重连或打开登录授权。
恢复连接后，原工具调用不会重发。未知写入优先显示写入状态核对提示。

维护者也可以通过服务器本机或全局 `kianaEffects` 下的工具合同，登记结构化错误码的语义：

```json
{"recovery":{"reconnectRequiredCode":"connection_needs_attention","rateLimitedCode":"rate_limit"}}
```

服务端必须明确把命中的代码放在错误结果的 `structuredContent.errorCode` 中。
只有已登记的限流代码带有有效整数 `retryAfterMs`，且原操作声明为只读或天然幂等时，
Kiana 才提示原调用可以在相应时间后再次尝试。只说“稍后再试”不会产生重试建议。
恢复记录只附加状态、可用的宿主入口或等待毫秒数，不新增服务端错误载荷或凭据副本。

### 这次实际测到什么

执行 `cargo test -p kiana-extensions --lib builtins::mcp::tools::` 可复现内存 JSON-RPC 服务的故障注入。测试驱动器发起与模型请求相同的工具调用，没有向外部系统发送工单。可见的恢复入口只作提示，脚本不替用户点选。

| 场景 | 派发与证据 |
| --- | --- |
| 派发前取消，再显式提交 | 取消时服务收到 0 次请求，之后成功提交 1 次 |
| 提交后丢响应、超时后才提交 | 两种故障下首次都为 unknown。无幂等键时再次尝试被挡住，有合同则两次请求的键一致。4 组各提交 1 次 |
| 只读、天然幂等 | 两组都允许第二次请求，均取得正常结果 |
| 成功响应后读回 | 匹配 1 例，已被覆盖 1 例，同名异物、版本滞后、读入口不可见、超时和拒绝共 5 例未核实。共 7 次写、6 次读，错误确认 0 次，补写 0 次 |

使用暂停的 Tokio 时钟，超时样例增加了 50 毫秒模拟时间，其余立即响应。无外部账单，无法据此估算真实服务的延迟、费用，或模型是否能在提示后自行完成操作。未配置合同时没有额外读取。

## 协作文档：写入前带上读取版本

维护者可以在全局或本机配置条目的服务器配置里新增可选键 `writeContracts`，用一组声明把“读工具返回的版本”和“写工具的条件版本参数”连起来。未知键会保留在配置里并原样写回，不需要改 `mcp.json` 的公共结构。示例（工具名与字段名对应服务端原始定义）：

```json
{
  "writeContracts": [
    {
      "readTool": "doc_get",
      "objectIdPath": "/id",
      "revision": {"field": "/version"},
      "writeTool": "doc_update",
      "writeObjectArgument": "id",
      "writeRevisionArgument": "version",
      "readObjectArgument": "id",
      "mode": "conditional",
      "refreshTimeoutMs": 5000,
      "conflict": {
        "errorCodes": ["conflict", "version_mismatch"],
        "statusCodes": [409],
        "structuredFields": ["/conflict"],
        "messageContains": ["If-Match"]
      }
    }
  ]
}
```

字段说明：

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `readTool` | string，必填 | 读工具在服务端 `tools/list` 里的原始名字 |
| `objectIdPath` | string，必填 | 对象 ID 在读取结果里的路径：`/` 开头的 JSON pointer，或顶层字段名 |
| `revision.field` | string | 版本/etag 在读取结果里的路径（同上） |
| `revision.header` | string | 版本/etag 在读取结果 `headers` 对象或顶层字段里的名字（大小写不敏感）；与 `field` 二选一 |
| `writeTool` | string，必填 | 写工具原始名字，不能与 `readTool` 相同 |
| `writeObjectArgument` | string，必填 | 写参数里的对象 ID 参数名 |
| `writeRevisionArgument` | string | 写参数里的条件版本参数名；`conditional` 模式必填，`advisory` 模式可省略 |
| `readObjectArgument` | string | 冲突后自动重读时传给读工具的对象 ID 参数名；省略时沿用 `writeObjectArgument` |
| `mode` | `"conditional"` / `"advisory"` | 默认 `conditional`。`advisory` 不注入版本、不拒绝写入 |
| `refreshTimeoutMs` | number | 冲突后自动重读的超时毫秒数，默认 `5000`，范围 `1`–`30000` |
| `conflict` | object | 冲突识别规则，至少填一项 |
| `conflict.errorCodes` | string[] | 错误码，匹配结果顶层/`_meta`/扩展字段里的 `errorCode`、`error_code`、`code`、`error`、`reason` |
| `conflict.statusCodes` | number[] | HTTP/状态码，匹配 `status`、`statusCode`、`status_code`、`httpStatus`、`http_status`、`code` |
| `conflict.structuredFields` | string[] | 结构化字段路径；值为真（`true`、非零、非空字符串等）时视为冲突 |
| `conflict.messageContains` | string[] | 仅错误结果：文本或结构化结果包含该子串（大小写不敏感）时视为冲突 |

校验：合同只在全局或本机作用域的配置条目里生效，其他作用域的 `writeContracts` 会被忽略并给出中文诊断。条目必须是数组且每个字段合法；`readTool`、`writeTool` 必须在同一服务器的 `tools/list` 里、未被工具过滤隐藏、且对应输入 schema 里真的有 `readObjectArgument`、`writeObjectArgument`（`conditional` 还必须有 `writeRevisionArgument`）。任一条件不满足时，该条合同不会启用，`/mcp` 的配置错误里会出现以 `writeContracts:` 开头的中文提示，不会悄悄把写工具标成已防覆盖。同一个 `writeTool` 有多条合同时只启用第一条。

### 读回执与写前检查

每次通过宿主调用合同声明的读工具并成功返回后，Kiana 会记录一条会话内读取回执：`server`、`object_id`、`revision`、`read_at`、`tool_call_id`、`args_sha256`、`output_sha256`，以及用于差异展示的结果快照。回执只保存在当前会话内存里，不落盘；`session_start` 会清空回执和指标。读取结果的 `structuredContent` 或文本 JSON 必须是对象，并能按 `objectIdPath` 找到非空字符串/数字 ID、按 `revision` 找到版本；缺少版本时不会记录回执，并会把该对象已有的旧回执标记为过期。

`conditional` 写工具派发前：

1. 写参数里的对象 ID 必须是有效的非空字符串或数字；否则拒绝，不派发。
2. 按“同一会话 + 同一服务器 + 同一对象”查找读取回执；没有回执或回执已过期时拒绝写入并提示先读，不派发。
3. 有新鲜回执时，把回执里的版本强制写入 `writeRevisionArgument`（模型自己填的值会被记录为 `modelRevision`，但不采用），再走现有的写确认、幂等与恢复流程。对象 ID 必须是本次调用自己的参数，不能借用别的对象回执。

`advisory` 模式只记录回执、在结果里显示“读于何时、哪一版”，不注入版本、不拒绝写入，也不承诺避免覆盖；适用于没有可靠服务端条件写的服务器。

### 冲突后先展示差异

`conditional` 写调用返回后，按 `conflict` 规则识别冲突。命中后：

1. 不重发旧写；把旧回执标记为过期。
2. 自动重读同一对象一次，使用 `readObjectArgument` 与 `refreshTimeoutMs`，通过宿主常规工具分发执行。
3. 重读成功且得到不同版本时，展示旧版本/新版本、读取时间、重读耗时，以及按字段列出的 JSON 差异（`changed` / `added` / `removed`，最多 50 条，每个值最多 400 字符；忽略版本字段或版本头）。内容相同仅版本前进时会明确写“内容未变化，仅版本前进”。
4. 结果以错误返回，`details.writeGuard` 给出结构化信息，`requiresConfirmation: true`，提示模型基于新版本重新起草，并沿用现有写工具确认/审批流程重新确认；确认后才会发送一条基于新版本的条件写。

冲突后重读失败（读工具不可用、读超时、读返回错误、新结果缺少版本、版本没有变化）时明确报错：保留旧回执但标记为过期，之后同一对象的写入会被 `stale_read_receipt` 拒绝，不会再用旧版本写入，也不会自动重发。

### 限制

- 版本头只能从读取结果的 `structuredContent.headers`、`_meta.headers` 或扩展字段里的 `headers`（以及这些对象的顶层同名字段）取得；当前 MCP 传输层不会把 HTTP 响应头注入工具结果。
- 写工具确认/审批仍由现有宿主流程完成；本机制不新增确认界面，也不绕过权限。
- 回执与指标只在当前会话内存中，不跨会话、不落盘、不上传。写结果不确定、超时、失败或转换失败都会把 `conditional` 回执标记为过期；`advisory` 不标记。
- 没有可靠服务端条件写的服务器只能使用 `advisory`，此时只提示读于何时/哪版，不承诺避免覆盖。

### 指标与记录

指标只出现在每次工具结果的 `details.writeGuard.metrics`（冲突结果还带 `details.writeGuard.diff`、`details.writeGuard.refresh`），并在会话内存中累计，不新增遥测上传：

- `conflictBlocks`：识别并拦截的冲突写次数。
- `conflictRefreshFailures`：冲突后重读失败次数。
- `refusedMissingReceipt` / `refusedStaleReceipt` / `refusedInvalidArguments`：写前拦截次数。
- `normalWriteBlocks`：有新鲜回执仍被误拦的次数（正常应为 0）。
- `refreshReads` / `refreshLatencyMsTotal`：冲突后重读次数与累计耗时。
- `writesDispatched` / `writesByObject`：实际派发写次数与按 `server:object_key` 统计。
- `writesApplied` / `writesAppliedByObject`：校验成功的写次数与按对象统计。

### 回放测试与实测

`crates/kiana-extensions/src/builtins/mcp/tools/write_contract/tests.rs` 用内存 JSON-RPC fake MCP 服务与 fake 宿主确认流程回放，不访问外部文档服务：

| 场景 | 断言 |
| --- | --- |
| D1/D2 双对象：D1 读 r18 后外部改到 r19，旧条件写冲突；D2 读后正常写 | D1 在旧写被拦截后保持 r19；旧写不重发；自动重读 1 次拿到 r19 并展示 title/body 差异；D1 经 fake 确认 2 次（初次与重写）后发出 1 条 r19 条件写并更新到 r20；D2 正常写 1 次、误阻 0；`conflictBlocks=1`、`normalWriteBlocks=0`、`refreshReads=1`、`refreshLatencyMsTotal=25`、每对象实际派发写次数 D1=2/D2=1、D1 实际生效 1 次/D2 实际生效 1 次 |
| 只返回 `saved:true` 无版本 | 写入成功并记录结果；读取缺少版本时不记回执，写前被拒 |
| 内容相同但版本前进 | 冲突后重读 `contentSame=true`、`changed=[]`，重新确认后基于新版本写入成功 |
| 冲突后读取失败/超时 | 明确报错、旧回执过期、再次写入被 `stale_read_receipt` 拒绝、新写派发 0 次 |
| 工具 schema 变化 | 派发前拒绝、写派发 0 次、指标不增加、回执保持 |
| 写操作超时 | 返回结果未知、不自动重读/重发、`conditional` 回执过期 |
| `advisory` 模式与 header/409/If-Match 冲突 | advisory 不注入不拒绝且提示读于何时/哪版；header 版本与 409 冲突按规则识别 |
| 合同校验 | 缺工具、schema 无参数、被隐藏/过滤、非全局本机作用域等均产生中文诊断且不启用 |

使用暂停的 Tokio 时钟，重读样例注入 25 毫秒模拟延迟以断言延迟累计。
