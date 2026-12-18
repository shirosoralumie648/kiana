# Daemon 事件服务（`--serve`）

本页介绍终端事件服务。VS Code 扩展直接在集成终端启动 `kiana --app agent` 或 `kiana --app work`，不需要启用本服务。`--serve` 面向需要订阅会话事件或使用配对控制协议的外部客户端。跨进程继续同一项目的规则见[个人 PM 会话](agent-and-work.md#重启和记忆)。

`kiana --serve` 在本机发布一个会话的事件。客户端可用 SSE 或 WebSocket 订阅，用 HTTP 获取落盘事件。添加 `--serve-control` 开启配对及 WP21 v3 控制。

## 启动

```bash
kiana --serve --serve-addr 127.0.0.1:8787
```

默认绑定 `127.0.0.1:0`，由系统选择可用端口。可指定数字 loopback 地址和端口，例如 `127.0.0.1:8787` 或 `[::1]:8787`。服务拒绝非 loopback 地址，并检查请求的 Host 和 Origin。

启动时 stderr 会打印监听地址和 bearer。默认用系统随机源生成 32 字节并以十六进制显示。显式指定 `--serve-token` 可覆盖，空串仍触发自动生成。收到 Ctrl-C 后正常关闭。无 TTY 时可启动事件服务，提交模型请求仍需模型与凭据。 [CLI 源码](../../../crates/kiana-coding-agent/src/app/background.rs)

## 事件端点

| 方法与路径 | 用法 |
| --- | --- |
| `GET /healthz` | 返回 `ok`，免凭据 |
| `GET /events/latest?limit=N` | 使用 `Authorization: Bearer <token>` 获取最新 durable 事件。默认 200 条，上限 10000 |
| `POST /events/ticket` | 使用同一个 bearer，发送空请求体，返回 `ticket` 和 `expires_in_seconds` |
| `GET /events` | 用 bearer 请求头或 `?ticket=<ticket>` 订阅 SSE 或升级到 WebSocket |
| `POST /pair` | 在 `--serve-control` 模式下以配对码建立控制会话 |
| `POST /rpc` | 用配对会话发送 WP21 v3 请求，首个方法为 `hello` |

```bash
ADDR=http://127.0.0.1:8787
read -rsp 'Daemon bearer: ' KIANA_DAEMON_BEARER
printf '\n'
curl -fsS "$ADDR/healthz"
curl -fsS -H "Authorization: Bearer $KIANA_DAEMON_BEARER" "$ADDR/events/latest?limit=20"
curl -fN -H "Authorization: Bearer $KIANA_DAEMON_BEARER" "$ADDR/events?since=0"
```

浏览器的 `EventSource` 和 WebSocket 可先向 `POST /events/ticket` 发送 bearer 请求，再连接 `/events?ticket=<ticket>&since=<seq>`。票据有效期为 30 秒且只能使用一次，并绑定签发时的来源 IP 和 Origin。重连前须重新申请。使用 `?token=` 传递 bearer 的请求会被拒绝。 [事件路由](../../../crates/kiana-server/src/daemon.rs) · [票据校验](../../../crates/kiana-server/src/daemon/security.rs)

使用 curl 可检查票据签发。浏览器客户端发出签发和订阅请求时使用同一个 Origin。

```bash
curl -fsS -X POST -H "Authorization: Bearer $KIANA_DAEMON_BEARER" "$ADDR/events/ticket"
```

## 配对与控制

以 `kiana --serve --serve-control --serve-addr 127.0.0.1:8787` 启动，读取 stderr 中的配对码。向同一个 loopback 地址的 `POST /pair` 发送 `Content-Type: application/json`、同源 `Origin` 和 `{"code":"<pairing-code>"}`。保存响应 JSON 中的 `client_id` 和响应设置的会话 cookie。事件订阅使用独立的 bearer 或票据。

向 `POST /rpc` 发送 JSON 请求时，携带配对获得的会话 cookie、以 `client_id` 为值的 `X-Kiana-Client` 头部，以及与 daemon 同源的 loopback `Origin`。先用 `hello` 协商 `v = 1` 与 `schema_version = 3`，再调用声明的控制方法。配对码有效期为 60 秒且使用一次即失效。初始控制会话有效期为 15 分钟。 [控制协议实现](../../../crates/kiana-server/src/daemon/control.rs) · [WP21 方法及握手定义](../../../protocol/manifest.json)

## 事件、续传与落盘

会话事件将载荷中的事件种类发布为信封的 `type`。例如 `message_update` 会生成同名 SSE `event:` 和 WebSocket 消息类型。 `message_update`、`tool_execution_update` 和 `bash_execution_update` 进入 volatile 通道。其余会话事件进入 durable 通道，写入 `<agentDir>/daemon-events/<session-id>.jsonl`。

```json
{"seq":42,"channel":"volatile","type":"message_update","data":{"type":"message_update"}}
```

SSE 通过 `id:`、`event:` 与 `data:` 传送同一信封。WebSocket 每条消息包含一个 JSON 对象。连接初始收到 `server.connected`，SSE 活跃期间可收到 `server.heartbeat`。

记录已消费的序号，在 `/events?since=<seq>` 或 SSE 的 `Last-Event-ID` 中提交，以补放后续 durable 事件。`/events/latest` 返回 `events`、`since` 及 `has_more`。接收 `server.gap` 后可重新取最新页，再从该页的 `since` 续传。 [事件传输](../../../crates/kiana-server/src/daemon/transport.rs) · [故障排查](troubleshooting.md#daemon-返回-401)
