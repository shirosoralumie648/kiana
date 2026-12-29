# VS Code 扩展与外部 IDE 集成

需要独立编辑器和内置会话面板，请看 [Kiana IDE 安装与使用](kiana-ide.md)。分不清终端 CLI、独立 Kiana IDE 与 VS Code 扩展，或想直接双击打开离线安装页时，用仓库里的[下载引导页](../../download.html)（需先保存到本地再双击打开的离线 HTML：在 GitHub 网页点链接只看得到源码；仓库未开 GitHub Pages，Raw 地址 `https://raw.githubusercontent.com/shirosoralumie648/kiana/dev/docs/download.html` 也返回 `text/plain` 并带 `nosniff` 头、只显示纯文本源码。请在 Raw 页按 `Ctrl+S`（macOS `Cmd+S`）另存为 `kiana-download.html` 后本地双击，或用仓库主页 `Code → Download ZIP` 下载解压后打开）。

## 一、VS Code 扩展

扩展在 VS Code 集成终端中启动 Kiana CLI。VSIX 只包含扩展本身，**不含** Kiana CLI 或模型，也不提供模型凭据。使用扩展不需要配置本页后半部分介绍的 MCP 锁文件服务。扩展目前未上架 VS Code Marketplace，不能从扩展商店直接搜索安装。

### 安装与要求

1. 先在工作区所在主机安装并配置好 `kiana` CLI 和模型渠道（没有 CLI 时扩展的命令会找不到可执行文件）。CLI 安装见[快速开始](getting-started.md#1-安装)或[下载引导页](../../download.html)（需先保存到本地双击的离线 HTML，GitHub 网页链接只看源码；可在 Raw 页 `Ctrl+S`/`Cmd+S` 另存为 `.html`，方法见本文开头）。
2. 从 [GitHub 最新发布页](https://github.com/shirosoralumie648/kiana/releases/latest)取得 `kiana-vscode-<版本>.vsix`（文件名里是 `<版本>`，不带 `v`，例如 `kiana-vscode-0.1.0.vsix`）。历史 `v0.1.0` 发布页已附带 VSIX；后续正式版由发布流水线一并上传。
3. 扩展要求 VS Code **1.85** 或更新版本。在 VS Code 扩展视图的「更多操作」（右上角 `…`）中选择「从 VSIX 安装…」，选中刚下载的文件；也可以在终端运行 `code --install-extension kiana-vscode-0.1.0.vsix`（把文件名换成实际下载的版本）。

在工作区所在主机安装 `kiana` 即可打开 Agent、[个人工作台](work-teams.md)和项目 Work。还没有配置模型时，在个人工作台输入 `:work agenda` 就能查看[本机安排](agent-and-work.md#管理自己的安排)。要对话或委派执行，再配置模型渠道。

**装了扩展后提示找不到 `kiana`（常见排查）**：

- 先在启动 VS Code 的那个环境里跑 `kiana --version`（Linux/macOS）或 `Get-Command kiana`（Windows）。注意 VS Code 图形界面启动时不一定加载了你 `.zshrc`/`.bashrc` 里后来才加的 `PATH`（尤其是 `~/.kiana/bin`），终端里能跑不代表扩展宿主进程能找到。Windows 上用 `Get-Command kiana` 查到的一般是 `kiana.cmd` 启动脚本，不是同目录下的 `kiana.exe`。
- Windows 上官方 `install.ps1`（包括线上 `v0.1.0`）只在 `$HOME\.kiana\bin`（通常是 `C:\Users\你的用户名\.kiana\bin`）放 `kiana.cmd` 等 `.cmd` 启动器，**不会**在该目录生成 `kiana.exe`；真正的可执行文件在 `$HOME\.kiana\releases\{版本}\bin\kiana.exe`，当前版本号写在 `$HOME\.kiana\current` 文本文件里。留空 `kiana.executablePath` 时，扩展会先在扩展宿主 `PATH` 的各绝对目录里找 `kiana.exe`，找不到再按顺序找 `kiana.cmd` 并解析成上面的真实 `kiana.exe` 再启动终端；手动把 `kiana.executablePath` 填成 `...\bin\kiana.cmd` 绝对路径也会同样解析。
- 若自动查找仍失败，打开 VS Code 用户设置（`settings.json`），把 `kiana.executablePath` 设为真实可执行文件的绝对路径（JSON 字符串里 Windows 反斜杠要写成两个，也可以直接用正斜杠）：
  - Windows：`C:/Users/你的用户名/.kiana/releases/{版本}/bin/kiana.exe`（把 `{版本}` 换成 `current` 文件里的版本号；PowerShell 可用 `$v = (Get-Content "$HOME\.kiana\current" -Raw).Trim(); Join-Path $HOME ".kiana\releases\$v\bin\kiana.exe"` 直接算出真实路径）。**不要**填 `C:\Users\你的用户名\.kiana\bin\kiana.exe`，安装器不会生成这个文件。
  - macOS：`/Users/你的用户名/.kiana/bin/kiana`（在「关于本机」里核对用户名；也可在用户目录终端运行 `echo "$HOME/.kiana/bin/kiana"` 查看完整路径）。
  - Linux：`/home/你的用户名/.kiana/bin/kiana`（同样可用 `echo "$HOME/.kiana/bin/kiana"` 核对实际路径）。
- 使用 Remote SSH、WSL 或 Dev Container 时，`kiana` 和 `kiana.executablePath` 都必须配在**远程那一侧**（扩展运行在远程扩展宿主里，而不是你本地笔记本的 Windows 目录里）。

### 命令与终端

在受信任的窗口中按 `Ctrl+Shift+P`（macOS 使用 `Cmd+Shift+P`），运行下列命令。Explorer 的「更多操作」菜单也提供 Agent 和个人工作台入口。

| 命令 | 行为 |
| --- | --- |
| **Kiana: 打开 Agent** | 在所选项目目录中打开 Kiana Agent，直接处理编程请求。 |
| **Kiana: 打开 Work（个人 PM）** | 通过 `kiana work desk` 打开个人工作台。按 `F7` 组队，`F8` 查帮助，或用 `/web` 打开同一会话的本机网页。 |
| **Kiana: 打开项目 Work** | 通过 `kiana --app work` 恢复所选项目的 Work 会话，标题显示 Project PM。 |

在项目终端输入 `:work home` 会回到这一个项目的首页。要接着处理其他项目或个人安排，从命令面板打开标有 Personal PM 的工作台。

侧栏「进行中」会列出活动工单、最近有结果的工单和未读失败汇报。没有回执的失败也会保留在侧栏，显示尚无验收结果；打开侧栏不会自动把汇报标成已读。选择失败汇报可在 Work 面板查看对应工单。处理并确认后，该汇报会从侧栏待处理列表移到近期结果中；真正没有工单时仍显示空提示。

每次运行命令都会新建一个集成终端。Agent 和 Work 可同时使用。同一对话在另一个窗口或终端打开时，新窗口只读跟随并自动同步新内容，输入 `/takeover` 请求接手；原窗口活动结束并完成核对后转为只读。多根工作区的 Agent 和项目 Work 会先提示选择目录。个人工作台在受信任的空窗口也能打开。扩展把所在主机的用户主目录设为[终端初始目录](https://code.visualstudio.com/api/references/vscode-api#TerminalOptions)，管理目录由 Kiana 按个人档案确定。Agent 和项目 Work 需要至少一个可供终端访问的项目目录。关闭对应终端会结束该 Kiana 进程；重载 VS Code 窗口后，需要重新运行命令。Agent 和 Work 的使用方式见[使用 Agent 和 Work](agent-and-work.md)。

### 配置

在 VS Code 用户设置中搜索 `@ext:kiana.kiana-vscode`。扩展提供两个机器级设置：

| 设置 | 用途 |
| --- | --- |
| `kiana.executablePath` | Kiana 可执行文件的绝对路径。留空时，扩展从扩展宿主 `PATH` 查找（Windows 先找 `kiana.exe`，再找 `kiana.cmd` 并解析到 `releases\<版本>\bin\kiana.exe`；手动填 Windows 的 `kiana.cmd` 绝对路径也会解析成真实 `kiana.exe`）。 |
| `kiana.model` | 可选的启动模型，格式为 `渠道/模型名`。留空时沿用 Kiana 配置。 |

例如：

```json
{
  "kiana.executablePath": "/home/me/.local/bin/kiana",
  "kiana.model": "opencode-go/glm-5.3"
}
```

`kiana.executablePath` 必须指向可执行文件。不要在设置中填写命令行、额外参数或密钥。模型认证由 Kiana 管理。扩展从用户设置读取这两个值，不采用项目提供的启动设置，也不会替用户批准工具调用。使用 Remote SSH、WSL 或开发容器时，请在远程环境安装程序并设置可供远程扩展宿主使用的路径。

### 工作区信任与适用范围

扩展只在受信任的工作区启用命令，不支持虚拟工作区。工作区应使用本地或 VS Code Remote 文件系统，并且 Kiana 必须能从终端访问对应目录。安装和调用扩展不会自动启用后文的 MCP 集成服务。

### 回复中的文件跳转

**已做**（#756，最后核对 2026-12-29）回复中的反引号路径和行号支持中文目录、空格及 `#`。含目录分隔符或已知文件扩展名的根目录路径可直接跳转；其他根目录文件可加 `./` 明确引用。带明确行号的文件名也可跳转。网址和普通代码如 `console.log`、`user.name` 不生成文件跳转。无目录的根文件按常见扩展名启发式识别，像 `config.json` 这样的代码成员与同名根文件无法仅凭文本区分。点击后只在当前可信项目根目录内解析真实文件并跳到指定行；不存在或无法读取的文件、无效行号不会打开，并会显示原因提示。`ide/tests/conversation-links.test.mjs` 覆盖渲染入口和 VS Code 扩展动作入口。Closes #756。

### 项目规则

保存项目规则时，适用路径可用逗号或换行分隔；glob 花括号里的逗号保留在同一条路径中，例如 `src/**/*.{ts,tsx}`。留空仍按开场加载处理，路径是否合法由保存接口校验。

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

宿主接入诊断扩展后，只有 `ide.diagnostics.enabled` 为真且 IDE 已连接时才注册 `ide_diagnostics`。未连接时该工具不出现在模型可见的工具表中；IDE 连接或断开后，空闲会话会重建扩展以刷新工具表。工具通过 `ide/getDiagnostics` 查询诊断，可传 `uri` 限定单个文件，省略时查询全部。文本摘要最多列 20 个文件，字符上限取 `ide.diagnostics.maxSummaryChars` 和 4000 中的较小值。若连接在注册后断开，调用会返回带连接指引的工具错误。

### 外部 IDE 设置键

| JSON 键 | 类型 | 默认值 | 用途 |
| --- | --- | --- | --- |
| `ide.autoConnect` | 布尔值 | `true` | 控制运行时自动连接外部 IDE。环境变量可关闭自动连接，手动连接由命令触发。 |
| `ide.initializeTimeoutMs` | 正整数 | `30000` | MCP 握手超时，单位为毫秒。 |
| `ide.diffTool` | 字符串 | `"auto"` | `"auto"` 使用可用的 IDE 差异确认，`"native"` 走常规写入流程。 |
| `ide.contextSharing.enabled` | 布尔值 | `true` | 控制逐轮上下文推送。 |
| `ide.diagnostics.enabled` | 布尔值 | `true` | 允许宿主在 IDE 已连接时注册诊断工具；未连接时不注册。 |
| `ide.diagnostics.maxSummaryChars` | 正整数 | `4000` | 文本摘要的字符上限，运行时最高取 4000。 |

## 三、JetBrains IDE（ACP）

PyCharm、IntelliJ IDEA、WebStorm 等 JetBrains 自家 IDE 通过 Agent Client Protocol（ACP）接入 Kiana：运行 `kiana ide install jetbrains` 把 Kiana 条目写进 `~/.jetbrains/acp.json` 的 `agent_servers`，再到 AI Chat 的 Configure ACP Agents 里选择 Kiana。安装、撤销、当前能力和限制见 [JetBrains IDE 接入（ACP）](jetbrains.md)。

## 相关页面

- [快速开始](getting-started.md)
- [JetBrains IDE 接入（ACP）](jetbrains.md)
- [交互模式（TUI）](interactive-mode.md)
- [IDE、Git 与审查集成](integrations.md)
- [CLI 参考](cli.md)
- [设置](settings.md)
- [权限与审批](permissions.md)
