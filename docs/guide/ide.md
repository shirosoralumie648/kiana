# IDE 集成

Kiana 通过锁文件发现本机 IDE，并用 MCP Streamable HTTP 连接编辑器插件。

## 快速开始

外部 IDE 插件需要写入锁文件，并在 `127.0.0.1:<port>/mcp` 提供 MCP Streamable HTTP 端点。Kiana 提供客户端，插件由编辑器侧安装。

```bash
# 在 IDE 已打开的项目中启动
kiana

# 关闭 IDE 自动连接
KIANA_IDE=0 kiana

# 指定锁文件目录
KIANA_IDE_DIR=/path/to/ide-locks kiana

# 跳过启动时的 IDE 连接
kiana --offline
```

默认锁文件目录是 agent 目录旁的 `ide/`。agent 目录默认为 `~/.kiana/agent`，因此通常使用 `~/.kiana/ide`。非空的 `KIANA_IDE_DIR` 按原样使用，`~` 由调用方展开。将 `KIANA_IDE` 设为 `0`、`false`、`no` 或 `off` 可关闭自动连接，忽略大小写和首尾空白。两个变量均可在 `kiana --help` 的 Environment Variables 段查看。

启动时找不到候选 IDE 会静默继续。连接或初始上下文推送失败时，CLI 将警告写到 stderr 并继续启动；握手超时由 `ide.initializeTimeoutMs` 控制（默认 `30000 ms`）。

## 连接管理

`IdeRuntime` 用 `RwLock` 管理可替换的连接。宿主可通过 `SessionRuntimeExtensions` 在连接启动前将运行时句柄注入 `AgentSession`，会话和工具随后使用同一个连接。

| 命令 | 行为 |
| --- | --- |
| `/ide status [--json]` | 查看当前连接和发现的锁文件。默认输出文本，`--json` 输出含 `connected`、`autoConnect`、`ide` 和 `discovered` 的 JSON。 |
| `/ide connect` | 发现并连接 IDE，已有存活连接时复用。找不到候选时返回 `No IDE lockfile found`。 |
| `/ide disconnect` | 断开连接。重复调用会报告 `already disconnected`。 |
| `/ide reconnect` | 先断开旧连接，再重新发现并建立连接。IDE 重启或端口变化后可用此命令恢复。 |

`/ide status` 通过 `scan_lockfiles` 只读扫描。它列出可解析的锁文件，包括进程已退出、属于其它工作区、缺少 PID 或传输不受支持的条目。状态查询不会握手、清理文件或显示鉴权令牌。连接失败时可检查锁文件端口、插件监听地址和令牌配置。

## 锁文件

文件名通常为 `<port>.lock`。端口优先取文件名中的数字，其次取 JSON 的 `port`。文件需要有有效的非零端口。

```json
{
  "workspacePath": "/repo",
  "workspaceFolders": ["/repo", "/repo/sub"],
  "port": 45123,
  "authToken": "...",
  "ppid": 1234,
  "pid": 1234,
  "ideName": "vscode",
  "transport": "http",
  "runningInWindows": false
}
```

- `workspacePath` 和 `workspaceFolders` 都参与工作区匹配。锁文件中的目录可以是会话工作目录本身或其父目录。路径优先使用规范化后的形式。
- 存活检查优先用 `pid`，缺省时用 `ppid`。Unix 使用 `kill(pid, 0)`，权限不足视作存活。非 Unix 平台保守地将有 PID 的进程视作存活。
- 旧格式每行一个工作区路径。端口有效时状态扫描仍能列出这类文件，缺少 PID 时跳过连接和清理。
- 连接候选按锁文件修改时间从新到旧排列，时间相同按路径排序。Kiana 选择首个存活且匹配工作区的候选。`transport` 缺省为 `http`，`ws` 和其它传输会报错。
- `ideName` 用于状态显示，缺省为 `Unknown IDE`。`runningInWindows` 是兼容字段。

启动和手动连接路径只清理可解析且 PID 被判定已退出的锁文件。工作区匹配只用于发现和状态显示，因此其它工作区的存活锁文件会保留，其已退出进程的锁文件也可能按 PID 清理。无法解析的文件和缺少 PID 的旧格式文件会保留。扫描和清理跳过作为锁文件条目的符号链接。

## 连接协议

| 项 | 行为 |
| --- | --- |
| 端点 | `POST http://127.0.0.1:<port>/mcp` |
| 请求头 | `content-type: application/json`、`accept: application/json, text/event-stream`。有 `authToken` 时发送 `Authorization: Bearer <token>`。 |
| 握手 | 发送 MCP `initialize`，声明 `protocolVersion: "2024-11-05"`，随后发送 `notifications/initialized`。 |
| 握手超时 | 运行时使用 `ide.initializeTimeoutMs`，默认 `30000 ms`，可设为 `10000` 等正整数毫秒值。 |
| 响应和通知 | 接受 JSON 或 SSE。SSE 响应按请求 ID 匹配，收到的无 ID 消息交给通知路由。 |
| 请求失败 | HTTP `401` 或 `403` 报鉴权失败。其它非 2xx 状态报告 HTTP 状态码。 |

### 逐轮上下文

启用 `ide.contextSharing.enabled` 并连接 IDE 后，WP20 会话接入点在每个用户回合通过 `user_prompt_submit_hook` 之后、请求模型之前发送 `ide/contextUpdate`。通知失败时回合继续。

插件可以用 `selection_changed` 或 `ide/selection_changed` 更新缓存。通知可带 `filePath` 和 `selection`。收到文件路径后，该路径移到最近使用列表首位，重复路径合并，最多保留 10 个。逐轮更新包含路径形式的 `openFiles`、可用时的 `currentFile` 和 `selection`，以及项目的 `trust` 状态。每个打开文件仅发送 `{path}`。选区的 `start` 和 `end` 使用从 0 开始的行号和 UTF-16 列号。

上下文 JSON 上限是 16 KiB。超限时裁剪列表或路径并设置 `truncated: true`。

### 写入前确认差异

`edit` 和 `write` 支持在权限检查通过后、写盘前调用宿主注入的 `DiffPresenter`。`ide.diffTool: "auto"` 允许运行时发送 `ide/openDiff`，请求带 `id`、`path`、`oldContent`、`newContent` 和 `readOnly`。`"native"` 使用常规写入流程。`apply_patch` 不调用 `openDiff`。

- IDE 可直接接受或拒绝，也可以通过 `ide/diffAccepted` 或 `ide/diffRejected` 通知按 ID 确认。接受时写入用户确认的内容。直接接受的响应若省略 `content`，则写入原提案。
- 用户拒绝或取消时，工具停止写入并保留磁盘文件。请求和等待确认共用 300 秒上限。
- 未连接时沿用常规权限和写入流程。超时或传输、协议错误时也走常规写入流程，并在工具结果的 `details.diffFallback` 中记录 `timeout` 或 `transport`。

### 诊断

宿主接入诊断扩展后，`ide.diagnostics.enabled` 控制 `ide_diagnostics` 的注册。工具通过 `ide/getDiagnostics` 查询诊断，可传 `uri` 限定单个文件，省略时查询全部。结果在 `details.files` 保留结构化数据。文本摘要最多列 20 个文件，字符上限取 `ide.diagnostics.maxSummaryChars` 和 4000 中的较小值。IDE 未连接、超时或响应格式不正确时返回工具错误。

## 设置

| JSON 键 | 类型 | 默认值 | 用途 |
| --- | --- | --- | --- |
| `ide.autoConnect` | 布尔值 | `true` | 控制运行时自动连接。环境变量可关闭自动连接，手动连接由命令触发。 |
| `ide.initializeTimeoutMs` | 正整数 | `30000` | MCP 握手超时，单位为毫秒。 |
| `ide.diffTool` | 字符串 | `"auto"` | `"auto"` 使用可用的 IDE 差异确认，`"native"` 走常规写入流程。 |
| `ide.contextSharing.enabled` | 布尔值 | `true` | 控制逐轮上下文推送。 |
| `ide.diagnostics.enabled` | 布尔值 | `true` | 控制宿主诊断工具的注册。 |
| `ide.diagnostics.maxSummaryChars` | 正整数 | `4000` | 文本摘要的字符上限，运行时最高取 4000。 |

## 相关页面

- [IDE、Git 与审查集成](integrations.md)
- [CLI 参考](cli.md)
- [设置](settings.md)
- [权限与审批](permissions.md)
