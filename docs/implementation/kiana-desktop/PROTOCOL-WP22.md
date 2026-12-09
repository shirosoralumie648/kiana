# WP22 桌面协议消费规范

本文是 WP21 v3 的 **consumer specification**。传输版本为 `v = 1`，语义版本为 `schema_version = 3`。[protocol/manifest.json](../../../protocol/manifest.json) 和 [protocol/fixtures/operation_map.json](../../../protocol/fixtures/operation_map.json) 是 wire 契约及操作映射的唯一权威。宿主 `--print-schema` 从 manifest 导出 schema。桌面生成类型时使用该导出。见 [schema.rs](../../../crates/kiana-host/src/schema.rs)。

## 回环 HTTP 与握手

原生壳为每个 sidecar 生成 32 随机字节的 bearer，经子进程环境变量 `KIANA_HOST_TOKEN` 注入 `kiana-host --protocol http --listen 127.0.0.1:0 --print-ready-json`。壳从 stdout 读取就绪帧，核对 PID、回环地址及 v3 schema。宿主 stderr 由壳收集诊断。 [sidecar 监管](../../../crates/kiana-desktop-core/src/sidecar/http.rs) · [宿主参数](../../../crates/kiana-host/src/cli.rs)

受限主 WebView 通过 `get_daemon_endpoint` 获取 loopback HTTP、WebSocket 地址和内存中的 bearer。前端向 daemon 发 HTTP 请求，在 `Authorization` 请求头携带 bearer。JavaScript 仅向相同 loopback origin 发送请求。打开事件或终端 WebSocket 前，前端以 bearer 请求 `POST /events/ticket`，再将一次性票据放进 `?ticket=`。壳的其他原生命令可查询宿主状态、重启、读取日志、选择目录、报告同步状态和验证更新。 [WebView 客户端](../../../desktop/ui/src/api/kianaClient.ts) · [Tauri 命令](../../../desktop/src-tauri/src/commands.rs) · [窗口 CSP](../../../desktop/src-tauri/tauri.conf.json)

WP21 请求走 `POST /rpc`。客户端先发送 `hello`，在参数中请求传输版本 1 和 schema 3，使用 `client.purpose = "daemon-rpc"`。`kiana-host` 的独立 stdio 入口仍以 JSONL 嵌入其他消费者。 [宿主 HTTP 路由](../../../crates/kiana-server/src/daemon/local_http.rs) · [WP21 manifest](../../../protocol/manifest.json)

## 前台同步与断线

- IDE 事件通过带票据的 `GET /events` WebSocket 接收。客户端单独记录其 durable 水位。遇到缺口时，先从 `GET /events/latest` 恢复，再用该页的水位重新订阅。
- WP21 会话事件通过 `POST /rpc?stream=1` 调用 `sessions.subscribe`，并以 SSE 接收结果。切换会话或重建基线时请求 `foreground.snapshot`，以 `watermark_seq` 初始化会话水位。
- 两条流各自续传和重同步。Work 变更提交使用对应协议的幂等键及 CAS，回显以宿主响应为准。 [事件订阅与恢复](../../../desktop/ui/src/api/kianaClient.ts)

## 操作映射

每行按 `operation_id` 查表，读取 `wire_command` 和 `v1_status`。相同 wire 方法可承载不同操作，`work.command` 还须校验 `command` 闭集。当前 fixture 有 34 条 `in`、8 条 `out`，无 `na` 行。

| `v1_status` | 消费方式 |
|---|---|
| `in` | 属于 v1 范围，按登记的 wire 方法及协商能力调用宿主。 |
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
