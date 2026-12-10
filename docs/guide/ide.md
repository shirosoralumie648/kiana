# Desktop IDE 与外部 IDE 集成

Kiana 提供两类 IDE 体验：

1. **Kiana Desktop Agent-native IDE（推荐）**：由本地回环宿主 `kiana-host --protocol http` 驱动的原生桌面工作台，在同一窗口内集成 Monaco 编辑器、共享 `kiana-lsp`、Glass-Box Cockpit 四层透明驾驶舱、`@pierre/diffs` 逐块差异审查、`ghostty-web` 终端与目录信任机制。
2. **外部 IDE 集成（MCP 锁文件协议）**：当你在 VS Code 或其他外部编辑器中使用终端 `kiana` 时，通过 `~/.kiana/ide/*.lock` 发现编辑器并经 MCP Streamable HTTP 同步选区、确认写入差异和读取诊断。

---

## 一、Kiana Desktop Agent-native IDE

### 架构与本地宿主（`kiana-host --protocol http`）

Desktop 桌面应用在启动时拉起本地 `kiana-host` 进程（也可手动运行用于开发或调试）：

```bash
KIANA_HOST_TOKEN='<secret>' kiana-host --protocol http \
  --listen 127.0.0.1:0 \
  --token-env KIANA_HOST_TOKEN \
  --print-ready-json \
  --cwd /path/to/workspace
```

安全边界：

- **仅回环监听**：`kiana-host --protocol http` 拒绝绑定非回环地址，仅监听本机 `127.0.0.1`。
- **Origin 与令牌校验**：HTTP 宿主要求 `KIANA_HOST_TOKEN` 非空，也可用 `--token-env <VAR>` 指定其他非空环境变量。将示例里的 `<secret>` 换成实际令牌。受保护的端点校验 `Origin` 与 Bearer Token。只有 WP21 stdio 在未配置令牌时生成 32 字节随机令牌。
- **工作区信任（Workspace Trust）**：文件读取、写入、LSP、搜索与终端操作均受限于当前已授权工作区根路径；打开未受信文件夹时，顶部横幅提示 **Trust Folder**，用户确认前自动隔离项目本地配置、Hooks 与 MCP。

### 核心工作台组件

| 能力 | 实现组件 | 用户体验 |
| --- | --- | --- |
| 代码编辑与语言智能 | **Monaco Editor** + 共享 **`kiana-lsp`** | 多标签页编辑、语法高亮、定义跳转、悬停提示、实时错误诊断、全局 Search Everywhere；检测到磁盘并发修改时弹出冲突提示，保护未保存草稿 |
| Git 差异与逐块审查 | **`@pierre/diffs`** + 文件树 | 查看工作区暂存/未暂存改动与文件增删统计，支持对单个 hunk 执行 **Accept（保留）**、**Revert（回退）** 以及 **Undo（撤销）** |
| 嵌入式终端 | **`ghostty-web`** | 内置 GPU/WASM 级终端仿真器，自动落在当前工作区目录，可直接运行构建与测试命令 |
| 模型与预检 | 统一模型设置页 | 支持三层模型目录、一键探测本机 Ollama（`http://127.0.0.1:11434/v1`）/ LM Studio / vLLM `/v1/models`、Preflight 实时预检与七档思考强度（`off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max`）。Fleet 的 `ultra` 是当前模型可用最高档位的别名。 |
| 脱敏诊断导出 | Doctor Bundle 导出器 | 导出前预览打包文件与脱敏计数，一键生成与 `kiana doctor --bundle` 等价的脱敏 ZIP |

### Glass-Box Cockpit 四层透明驾驶舱

Desktop IDE 与终端 TUI 共用同一套 Glass-Box Cockpit 投影模型，把代理的规划、执行、上下文与验收过程彻底白盒化：

1. **Layer 1 · Mission Pulse Bar（任务脉搏条）**：常驻顶部状态条，实时显示当前活跃模型、请求/实际生效思考档位（标注保守收窄）、工作流运行态、连接状态与上下文占用。
2. **Layer 2 · Execution Timeline & ExecCell（执行流与内联审批）**：将连续工具调用折叠为可展开的 ExecCell，实时流式呈现思考过程、命令输出与改动摘要；遇到需人工确认的操作时就地呈现 **Inline Approval Card（内联审批卡）**，支持一次允许、持久化规则或拒绝，同时支持一键纠偏（Steer）。
3. **Layer 3 · Inspector Drawer & Context X-Ray（右侧透视抽屉）**：
   - **Plan / Workflow DAG**：查看当前计划步骤与运行期可热编辑的工作流节点图，支持修改并重跑失败节点。
   - **Changes**：汇总工作区所有变更文件并跳转 `@pierre/diffs` 逐块审查。
   - **Fleet & RoleCharter**：查看 Git Worktree 隔离的子代理集群树，直接查看或微调活跃角色的 `RoleCharter`。
   - **Context X-Ray**：以 `en` / `zh-CN` 展示层 i18n 分段透视 7 层 `DYNAMIC_BOUNDARY` 系统提示词、Token 占比与 4 类 **Cache Miss 归因**（正常新增后缀 / 压缩重付 / 上游 TTL 过期 / 模型或前缀变更），展开可检查实际发往模型的英文原文与动态区 `output_language`。
4. **Layer 4 · Four-Layer Acceptance（四层独立验收事实）**：对 Work 任务严格分列 `Run terminal`、`ReceiptStatus`、`Verdict + GateOutcome` 与 `WorkLifecycle` 四层状态，不合并掩盖为模糊的“已完成”。

---

## 二、外部 IDE 集成（MCP 锁文件协议）

在外部编辑器中使用终端 `kiana` 时，Kiana 通过锁文件发现本机 IDE，并用 MCP Streamable HTTP 连接编辑器插件。

### 快速开始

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

默认锁文件目录是 agent 目录旁的 `ide/`。agent 目录默认为 `~/.kiana/agent`，因此通常使用 `~/.kiana/ide`。非空的 `KIANA_IDE_DIR` 按原样使用，`~` 由调用方展开。将 `KIANA_IDE` 设为 `0`、`false`、`no` 或 `off` 可关闭自动连接，忽略大小写和首尾空白。

启动时找不到候选 IDE 会静默继续。连接或初始上下文推送失败时，CLI 将警告写到 stderr 并继续启动；握手超时由 `ide.initializeTimeoutMs` 控制（默认 `30000 ms`）。

### 连接管理

`IdeRuntime` 用 `RwLock` 管理可替换的连接。宿主可通过 `SessionRuntimeExtensions` 在连接启动前将运行时句柄注入 `AgentSession`，会话和工具随后使用同一个连接。

| 命令 | 行为 |
| --- | --- |
| `/ide status [--json]` | 查看当前连接和发现的锁文件。默认输出文本，`--json` 输出含 `connected`、`autoConnect`、`ide` 和 `discovered` 的 JSON。 |
| `/ide connect` | 发现并连接 IDE，已有存活连接时复用。找不到候选时返回 `No IDE lockfile found`。 |
| `/ide disconnect` | 断开连接。重复调用会报告 `already disconnected`。 |
| `/ide reconnect` | 先断开旧连接，再重新发现并建立连接。IDE 重启或端口变化后可用此命令恢复。 |

`/ide status` 通过 `scan_lockfiles` 只读扫描。它列出可解析的锁文件，包括进程已退出、属于其它工作区、缺少 PID 或传输不受支持的条目。状态查询不会握手、清理文件或显示鉴权令牌。

### 锁文件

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
- 连接候选按锁文件修改时间从新到旧排列，时间相同按路径排序。Kiana 选择首个存活且匹配工作区的候选。`transport` 缺省为 `http`，`ws` 和其它传输会报错。
- 启动和手动连接路径只清理可解析且 PID 被判定已退出的锁文件，跳过符号链接。

### 连接协议

| 项 | 行为 |
| --- | --- |
| 端点 | `POST http://127.0.0.1:<port>/mcp` |
| 请求头 | `content-type: application/json`、`accept: application/json, text/event-stream`。有 `authToken` 时发送 `Authorization: Bearer <token>`。 |
| 握手 | 发送 MCP `initialize`，声明 `protocolVersion: "2024-11-05"`，随后发送 `notifications/initialized`。 |
| 握手超时 | 运行时使用 `ide.initializeTimeoutMs`，默认 `30000 ms`，可设为 `10000` 等正整数毫秒值。 |
| 响应和通知 | 接受 JSON 或 SSE。SSE 响应按请求 ID 匹配，收到的无 ID 消息交给通知路由。 |
| 请求失败 | HTTP `401` 或 `403` 报鉴权失败。其它非 2xx 状态报告 HTTP 状态码。 |

#### 逐轮上下文

启用 `ide.contextSharing.enabled` 并连接 IDE 后，会话在每个用户回合通过 `user_prompt_submit_hook` 之后、请求模型之前发送 `ide/contextUpdate`。通知失败时回合继续。

插件可以用 `selection_changed` 或 `ide/selection_changed` 更新缓存。通知可带 `filePath` 和 `selection`。收到文件路径后，该路径移到最近使用列表首位，重复路径合并，最多保留 10 个。逐轮更新包含 `openFiles`、可用时的 `currentFile` 和 `selection`，以及项目的 `trust` 状态。上下文 JSON 上限是 16 KiB，超限时裁剪列表或路径并设置 `truncated: true`。

#### 写入前确认差异

`edit` 和 `write` 支持在权限检查通过后、写盘前调用宿主注入的 `DiffPresenter`。`ide.diffTool: "auto"` 允许运行时发送 `ide/openDiff`，请求带 `id`、`path`、`oldContent`、`newContent` 和 `readOnly`。`"native"` 使用常规写入流程。`apply_patch` 不调用 `openDiff`。

- IDE 可直接接受或拒绝，也可以通过 `ide/diffAccepted` 或 `ide/diffRejected` 通知按 ID 确认。接受时写入用户确认的内容。
- 用户拒绝或取消时，工具停止写入并保留磁盘文件。请求和等待确认共用 300 秒上限。
- 未连接、超时或传输/协议错误时回退到常规写入流程，并在工具结果的 `details.diffFallback` 中记录原因。

#### 诊断

宿主接入诊断扩展后，`ide.diagnostics.enabled` 控制 `ide_diagnostics` 的注册。工具通过 `ide/getDiagnostics` 查询诊断，可传 `uri` 限定单个文件，省略时查询全部。文本摘要最多列 20 个文件，字符上限取 `ide.diagnostics.maxSummaryChars` 和 4000 中的较小值。

### 外部 IDE 设置键

| JSON 键 | 类型 | 默认值 | 用途 |
| --- | --- | --- | --- |
| `ide.autoConnect` | 布尔值 | `true` | 控制运行时自动连接外部 IDE。环境变量可关闭自动连接，手动连接由命令触发。 |
| `ide.initializeTimeoutMs` | 正整数 | `30000` | MCP 握手超时，单位为毫秒。 |
| `ide.diffTool` | 字符串 | `"auto"` | `"auto"` 使用可用的 IDE 差异确认，`"native"` 走常规写入流程。 |
| `ide.contextSharing.enabled` | 布尔值 | `true` | 控制逐轮上下文推送。 |
| `ide.diagnostics.enabled` | 布尔值 | `true` | 控制宿主诊断工具的注册。 |
| `ide.diagnostics.maxSummaryChars` | 正整数 | `4000` | 文本摘要的字符上限，运行时最高取 4000。 |

## 相关页面

- [快速开始](getting-started.md)
- [交互模式（TUI）](interactive-mode.md)
- [IDE、Git 与审查集成](integrations.md)
- [CLI 参考](cli.md)
- [设置](settings.md)
- [权限与审批](permissions.md)
