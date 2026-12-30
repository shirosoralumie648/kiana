# 故障排查

本页讲什么：按“现象 → 原因 → 处理”整理 Kiana 启动、权限、沙箱、MCP、daemon、IDE 与磁盘/日志相关问题，并给出可直接运行的诊断命令。

`--verbose` 控制交互式启动信息的详略。`KIANA_LOG` 控制进程 tracing 级别。 [磁盘与日志位置](#磁盘与日志位置)

## 快速诊断

```bash
# 只读环境体检：版本/平台/终端、配置可解析性、凭据是否配置（不显示值）、
# 会话目录与磁盘、沙箱后端、崩溃记录、滚动日志。全部 OK/WARN 退出 0，任一 FAIL 退出 1。
kiana doctor

# 查看变量分类、进程值与常量默认值，凭据值会被掩码
kiana doctor --env

# 预览脱敏统计，然后写入一个新的 ZIP 文件
kiana doctor --bundle-preview
kiana doctor --bundle ./kiana-doctor.zip

# 版本与帮助
kiana --version
kiana --help

# 有没有模型、模型是否可用
kiana --list-models
kiana --list-models sonnet

# 某个 provider 的凭据是否就绪
kiana auth check --provider anthropic --json

# MCP 服务器状态与错误
kiana mcp list
kiana mcp list --json

# 已安装的扩展包
kiana list
```

在已信任的项目根目录运行 `kiana doctor` 或 Agent 的 `/doctor`，如果项目内有 `node_modules/.bin/prettier`（Windows 为 `prettier.cmd`）和 Prettier 配置，报告会显示 `formatter.prettier`，建议先用 `--check` 检查一个改过的文件。诊断不会下载、运行或启用格式化工具。

这项检查只看当前目录。它先找 `.prettierrc` 等独立配置文件，没找到才读取不超过 4 MiB 的普通文件 `package.json`，识别顶层 `prettier` 配置对象。符号链接形式的清单、依赖声明、脚本和指向共享配置的字符串都不会触发提示。报告不验证配置是否适用于某个文件，也不展开文件匹配规则（#402）。

首次安装时，使用系统可用的默认沙箱且尚无会话记录，`sandbox` 和 `config.watch` 都显示 `OK`。缺少本机凭据文件时可以使用免密渠道，离线时遥测关闭也属于预期状态。已有会话却没有监听心跳、心跳损坏或过期、凭据文件为空和遥测导出失败仍会显示警告。沙箱后端不可用时请查看同一行的原因。用 `kiana doctor --strict` 同时检查警告和错误。

在 Agent 的 `/model` 中切换会话模型，`/runtime` 检查脱敏配置。系统终端中可用 `kiana doctor` 诊断、`kiana mcp` 管理 MCP、`kiana auth` 管理渠道凭据。

> 版本号差异见 [遥测、离线与外部服务](telemetry-and-offline.md) 开头的版本说明。

### 环境变量诊断

`kiana doctor --env` 输出按变量名排序的 `NAME CLASS ORIGIN VALUE` 表。`process` 表示变量存在于进程环境，`default` 表示注册表提供了常量默认值，`unset` 表示两者均缺失。凭据值显示为 `***`，未设置项的值显示为 `-`。内部变量在进程中存在时才显示。

该命令在读取设置前运行，用来核对传给 Kiana 的环境。排查会话内的覆盖时，还需检查生效配置层的 `env`，以及启动时报告的条目跳过原因。注册表中的弃用别名命中时，同一解析上下文对该别名显示一次 `Warning:`，按警告给出的正式名称更新即可。优先级和来源规则见 [设置](settings.md#进程环境与设置的优先级)。

### 脱敏诊断包

`kiana doctor --bundle-preview` 在本地收集诊断，列出归档条目与各类脱敏的次数。即使同时传入 `--bundle <path>`，预览也只打印统计。`kiana doctor --bundle <path>` 将诊断写入新的 ZIP 文件，目标已存在时请选用新路径。收集过程使用离线检查，通过生效设置检查显式启用的 LSP 服务器，并检查 Sidecar 程序是否可执行。导出成功时退出 0，各项健康结果见 `doctor_checks.json`。

| ZIP 条目 | 内容 |
| --- | --- |
| `manifest.json` | Kiana 版本、操作系统、架构、终端能力、配置和模型凭据状态摘要，以及 LSP 与 Sidecar 的安装探测结果 |
| `doctor_checks.json` | 自检状态、建议和适用的稳定错误码，以及从日志识别出的历史错误码与 IDE Local Daemon 错误码索引 |
| `logs/recent.log` | 最近的滚动日志尾段，最多保留 200 行，导出前应用脱敏规则 |
| `redaction_report.json` | 脱敏类别和各类替换次数，以及日志采集计数 |

规则覆盖常见模型和 GitHub API key、Bearer token、`ksh:` 句柄、HTTP/SOCKS 代理账密、`KIANA_HOST_TOKEN`、`KIANA_MCP_*` 的值和个人主目录。主目录部分替换成 `~`，保留其下路径。分享前可用 `unzip -l ./kiana-doctor.zip` 列出文件，再用 `unzip -p ./kiana-doctor.zip redaction_report.json` 查看统计。

## 启动失败

如果连 `kiana --version` 都无法执行，先核对[下载的架构和运行库](getting-started.md#运行环境)。Linux 提示 `GLIBC_2.35` 缺失或 Windows 提示找不到 `VCRUNTIME140.dll` 时，程序还没有读到用户设置，重置登录信息无助于解决问题。能启动后再用 `kiana doctor --offline` 排查配置。

### 现象总表

| 现象 | 常见原因 | 处理入口 |
| --- | --- | --- |
| 非交互启动退出 1，stderr 出现 `No models available...` | 没有可用 provider/模型/凭据 | `kiana --list-models`；`kiana auth login --provider <provider>`；`--model` |
| 交互模式启动但没有模型 | 同上；设置里的默认模型失效 | `kiana auth login --provider <provider>`；`/model`；检查 `settings.json` |
| 请求时出现 `No API key found for <provider>.` | 模型已选中，但该 provider 没有凭据 | `kiana auth check --provider <p>`；`kiana auth login --provider <p>` |
| 请求时出现 `Authentication failed for "<provider>". ...` | OAuth 凭据过期、刷新失败或网络不可达 | `kiana auth login --provider <provider>`；检查网络 |
| 启动退出 1，`Failed to load extension "<path>": ...` + `Hint: ... "kiana -ne"` | 扩展解析/执行失败 | `kiana -ne` 隔离；`kiana list`；`kiana packages` |
| `Warning: Invalid settings file <path>: ...` | settings JSON 语法/类型错误 | 修复或删除对应键 |
| `Error: Invalid httpIdleTimeoutMs setting: ...` 且退出 1 | `httpIdleTimeoutMs` 值非法 | 修正 settings 后重启 |
| `Error: failed to start daemon on <addr>: ...` | `--serve` 端口被占用/地址非法 | 更换 `--serve-addr` |

### 没有可用模型

现象：

- 非交互模式（`-p`、`--mode json`、`--mode rpc`，或 stdin/stdout 被重定向）退出码 1，并可能打印 `No models available. Use /login to log into a provider via OAuth or API key. See: ...`。其中 `/login` 是旧版提示。请在系统终端使用 `kiana auth login`。
- 交互模式仍能启动，但启动页会提示同样的信息，此时无法正常对话。
- `kiana --list-models` 输出同一段 `No models available...`，退出码 0。

原因：

1. 没有配置任何 provider 凭据，模型目录为空。
2. `settings.json` 的 `defaultProvider` / `defaultModel` 指向不存在的模型。
3. `models.json` 解析或字段校验失败；此时 stderr 会先给出坏文件路径和行列（`Failed to parse models.json: ... (line L column C)` 或 `Invalid models.json schema: ... (line L column C)`），并提示 `No models available. Fix models.json and retry.`，不会引导登录；`kiana --list-models` 会先打印 `Warning: errors loading models.json: ...`，`kiana doctor` 也会报告同一问题。
4. 当前运行处于离线模式且远端模型目录从未缓存过。

处理：

```bash
# 看当前能解析出的模型
kiana --list-models

# 用 provider/id 直接指定一个可用模型
kiana --model anthropic/claude-sonnet-4-5 -p "hello"

# 没有凭据时通过 Kiana CLI 登录
# Anthropic 需要开发者 API 密钥
kiana auth login --provider anthropic
```

补充：

- `--provider` 只用于配合 `--model` 搜索 provider，不能单独选模型。
- `--models` 控制 Kiana 会话的默认候选和循环范围，不解决“初始没有模型”的问题。
- 用 `kiana auth status --provider <provider>` 查看登录方式。非交互模式可预先登录，或从 stdin 提供密钥。云凭据需单独配置。在 SSH 中请粘贴完整的回调网址，详见[渠道登录方式](models-and-providers.md#渠道登录方式)。

### 有模型但没有凭据

现象：

- 发送消息后出现 `No API key found for <provider>.` 时，请在系统终端使用 `kiana auth login --provider 渠道名`。替换成实际渠道后重新启动。
- OAuth provider 返回 `Authentication failed for "<provider>". Credentials may have expired or network is unavailable. Run '/login <provider>' to re-authenticate.` 时，请用 `kiana auth login --provider <provider>` 重新认证。

原因：模型已选中，但 `auth.json`、环境变量或 OAuth 凭据中没有该 provider 的可用凭证；也可能是 OAuth token 过期且刷新失败。

处理：

```bash
# 查看状态（默认会刷新过期 OAuth；--no-refresh 只读检查）
kiana auth check --provider anthropic --json
kiana auth check --provider anthropic --no-refresh

# 查看将会使用的凭证（注意：输出包含密钥，不要贴到公开渠道）
kiana auth print-api-key --provider anthropic
```

`kiana auth check` 的状态与退出码：

| `status` | 退出码 | 含义 | 处理 |
| --- | --- | --- | --- |
| `ready` | 0 | 找到可用凭据 | 可以直接使用 |
| `not_ready` | 1 | provider 不存在（`provider_not_found`）或没有凭据（`credentials_not_configured`） | 检查 provider 名；运行 `kiana auth login --provider <provider>` 或设置环境变量 |
| `invalid` | 2 | 运行时/读取失败（`invalid_state`），无法判断 | 检查 settings、`models.json`、文件权限后重试 |

参数错误（例如缺少 `--provider`/`--model`）同样以退出码 2 结束，并打印 `Error: Auth checks require --provider <provider> or --model <model>`。

其他处理方式：

- 在终端运行 `kiana auth login --provider <provider>`。
- 使用 provider 对应的环境变量（完整列表见 `kiana --help` 的 Environment Variables 段），例如 `ANTHROPIC_API_KEY`、`OPENAI_API_KEY`、`DEEPSEEK_API_KEY`。
- 单次运行使用 `--api-key <key>`（会覆盖环境变量来源）。
- `--model <pattern>` 也可以让 `auth check` 通过模型反推 provider：`kiana auth check --model anthropic/claude-sonnet-4-5 --json`。

### 扩展加载失败

现象：启动退出码 1，stderr 出现：

```text
Error: Failed to load extension "<path>": <message>
Hint: Start without extensions using "kiana -ne".
```

原因：

- 扩展文件有 JS/TS 语法错误或解析失败。
- 扩展没有导出预期的默认工厂。
- 扩展在执行工厂时抛出异常（例如依赖缺失、运行时未初始化）。
- 扩展包的 peer dependency 不满足；这类问题也可能先以 `Extension package "<path>": <warning>` 的 Warning 出现。

处理：

```bash
# 1) 先确认是扩展问题：本次启动禁用扩展发现与全部内建扩展
kiana -ne

# 2) 列出已安装的包
kiana list

# 3) 用 TUI 禁用某个包资源（Tab 切换 global/project 作用域）
kiana config

# 4) 移除有问题的包
kiana remove <source>
# 或
kiana uninstall <source>
```

说明：

- `-ne` / `--no-extensions` 会同时关闭内建扩展（包括 MCP 与 `/llama`）；显式 `-e <path>` 仍会加载。要完全隔离，使用 `kiana -ne` 且不要同时给 `-e`。
- 通过 `-e` 临时加载的扩展出错时，从命令中移除该 `-e` 参数即可。
- 扩展错误属于运行时诊断；只要出现一条 `Failed to load extension`，启动就会以 1 退出，不会进入会话。

### 设置文件无效或启动即退出

现象：

- `Warning: Invalid settings file <path>: ...` 或 `Warning: Invalid <scope> settings: ...`：通常不阻止启动，相关设置回退到默认值。
- `Error: Invalid httpIdleTimeoutMs setting: <value>`：直接退出 1，不打印帮助。
- 系统/Managed/Enterprise 策略层（Unix 为 `/etc/kiana/...`，Windows 为 `%ProgramData%\kiana\...`）默认严格校验，未知字段会报成 `unknown field "<key>"` 的 Warning；用户/项目 settings 是宽松格式，未知键不会让整份配置报错。

原因：JSON 语法错误、字段类型不符、未知字段，或 `httpIdleTimeoutMs` 不是合法的毫秒值/`"disabled"`。

处理：

1. 按提示路径打开 settings 文件，修正 JSON。
2. 删除报错的键，先用默认值启动。
3. 用 `kiana config explain theme` 或 `kiana config explain defaultModel` 核对配置来源。受信项目会从 `.kiana/settings.local.json` 读取对应设置，此层可覆盖项目共享设置。 [完整层序](settings.md#层序与唯一真源)
4. 检查文件权限：`EACCES: permission denied, ...` 表示当前用户无法读写对应路径。

如果错误信息以 `Error:` 开头且进程直接退出，优先按提示修复；不要在带病设置上继续启动。

### `--serve` 无法启动

`Error: invalid --serve-addr` 表示地址格式无效。`Error: failed to start daemon` 常见于端口占用或使用了非回环地址。先用 `kiana --serve --serve-addr 127.0.0.1:0` 让系统分配端口，再从 stderr 读取实际地址。无 TTY 时可以启动事件服务。控制客户端提交模型请求时需要可用模型与凭据。 [Daemon 参数和端点](daemon.md)


## 沙箱后端不可用

现象：命令没有执行，工具结果以以下文本开头：

```text
BackendUnavailable: The command was not executed: the sandbox backend is unavailable (<reason>). Do not fall back to running it unsandboxed.
```

在工具结果中也可能直接看到稳定错误码（文件工具与 shell 都走同一套执行策略）：

```text
INVALID_CONFIG: invalid sandbox configuration: ...
READ_ONLY: <path> is not writable: the sandbox policy is read-only
OUTSIDE_WORKSPACE: <path> is outside the writable roots (...)
PROTECTED_PATH: <path> is inside the protected path ... (.git/.kiana cannot be modified by tools)
```

常见原因：

| 原因 | 典型 `reason` / 场景 |
| --- | --- |
| Linux 需要隔离，但 bubblewrap 与 Landlock 均不可用 | 安装 bubblewrap 并检查用户命名空间，或检查 Landlock ABI |
| Linux 自动降级到 Landlock | 会话可执行，但可写根内的只读子路径失去 OS 保护。stderr 有一次性警告，显式配置的会话另有 `sandbox_degraded` 运行时事件 |
| 显式选择的后端不可用 | 按错误原因修复后端，或将 `sandbox.backend` 设为 `auto` |
| macOS 上 Seatbelt 不可用 | 检查 `/usr/bin/sandbox-exec` 是否存在且可执行 |
| Windows 上需要 OS 沙箱 | 在 WSL2 中运行 Linux 版 Kiana |
| 沙箱配置值非法 | 根据 `kiana doctor` 的诊断修正 `sandbox.mode` 或 `sandbox.backend` |

先用 `kiana doctor` 确认 `mode=`、`backend=`、`platform=` 和 `origin=`。原生终端中用 `/permissions report` 查看沙箱报告。文本打印模式可用 `kiana -p '/sandbox status'` 查看本次会话解析出的沙箱配置。需要明确关闭 OS 隔离时
可用 `--no-sandbox`，只读权限模式仍约束会话。

```bash
# 查看 Linux 上的 bubblewrap
command -v bwrap

# 内核兼容且接受 Landlock 的隔离范围时显式选用
kiana --sandbox workspace-write --sandbox-backend landlock
```

bubblewrap 不在 PATH 时，可以在设置里将 `sandbox.bwrapPath` 指向可执行文件的绝对路径。
旧的 `KIANA_SANDBOX_POLICY`、`KIANA_SANDBOX` 和 `KIANA_BWRAP` 仅在会话没有类型化沙箱配置时生效。
`sandbox_degraded` 不写入会话 JSONL。
- MCP stdio 服务器在 `kiana` / `kiana-rpc` 会话内会按权限模式安装默认沙箱；后端不可用时 MCP 会连接失败。SDK/嵌入式宿主需自行注入 `SandboxManager` 或设置 `KIANA_SANDBOX_POLICY`。见下一节。

## MCP 连接失败

现象：

- 会话内某个 MCP 服务器的工具不可用，或状态显示连接失败。
- `kiana mcp list` 显示 `failed`、`disconnected`、`needs sign-in`，或末尾出现 `config error: ...`。
- JSON 模式下 `servers[].error` 或顶层 `errors[]` 有内容。

原因：

1. stdio 命令不存在、参数错误、工作目录不存在。
2. HTTP URL 不可达、证书错误、代理问题。
3. 服务器要求 OAuth 登录（`needs-auth`）。
4. `mcp.json` 语法错误或字段类型错误。
5. 项目未受信任，`.kiana/mcp.json` 被忽略。
6. 会话以 `--no-mcp` 启动。
7. 会话内 MCP stdio 沙箱后端不可用（见上一节）。

处理：

```bash
# 查看每个服务器的状态、工具和错误；任一启用的服务器未连接时退出码为 1
kiana mcp list
kiana mcp list --json

# OAuth 服务器：浏览器登录
kiana mcp login <server>

# 重新添加 / 修正服务器
kiana mcp add <server> -- <command> [args...]
kiana mcp add <server> --url <url>
kiana mcp remove <server>

# 临时确认是不是 MCP 导致的问题
kiana --no-mcp
```

`kiana mcp list` 的状态含义：

| 状态 | 含义 | 处理 |
| --- | --- | --- |
| `connected` | 已连接，后面会列出工具数 | 正常 |
| `needs-auth` | 服务器要求登录 | `kiana mcp login <server>` |
| `failed` | 连接失败，`error` 保存原因 | 检查命令/URL/凭据/沙箱 |
| `disconnected` | 连接曾建立但已断开，下次调用会重连 | 检查服务器进程是否退出 |
| `disabled` | 配置里 `enabled: false` | 在 `mcp.json` 中启用 |

其他说明：

- `kiana mcp list` 会真实连接每个启用的服务器；服务器无响应时命令会变慢。禁用的条目不会连接。
- 项目未受信任时，输出会附带：`<cwd>/.kiana/mcp.json is ignored because the project is not trusted. Start kiana in the project to trust it.` 可用 `--approve` 让本次运行读取项目资源。普通交互启动时，项目信任选择器可将决定保存到 `trust.json`；在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源。
- 项目未受信任时，项目 agents 和指令文件也会被忽略。`--approve` 只影响本次运行，不会写入 `trust.json`。若要保存逐项目决定，请在交互启动时处理项目信任选择器。
- `kiana mcp list` 在会话之外运行，不会安装会话级的默认 MCP 沙箱；它显示 `connected` 不代表会话内一定能启动 stdio 服务器。若会话内失败而 `mcp list` 正常，优先检查沙箱后端（`command -v bwrap`）。
- 配置写入位置：全局 `<agentDir>/mcp.json`；项目 `.kiana/mcp.json`（仅在项目受信任时读取）。`-l/--local` 让 `add`/`remove` 操作项目文件。

## 权限被拒

先区分“权限系统拒绝”和“文件工具要求先读后写”。

| 现象（逐字或前缀） | 原因 | 处理 |
| --- | --- | --- |
| `Permission mode 'read-only' does not allow <action> actions (tool '<tool>').` | 当前是 `read-only` 权限模式 | 改用 `--permission-mode default` 或 `accept-edits`；确实只读时不需要处理 |
| `Permission denied by rule for tool '<tool>' (<action>).` | 命中 `permissions` 或 `--deny` 的 Deny 规则（规则自带 `reason` 时直接显示该 reason） | 删除/放宽对应规则；Deny 永远优先于 Allow |
| `Permission denied: command is blocked as destructive (<reason>).` | 命令被判定为灾难性操作；非 bypass 模式一律拒绝 | 拆分为更小的安全命令；只有 `bypass` 模式不做该检查，且 managed 策略可能禁用 bypass |
| `Permission denied by the user: <reason>` / `Permission denied by the user.` | 用户在审批卡上拒绝 | 重新执行并在审批卡上允许，或预先加 `--allow` 规则 |
| `Permission required for this action: ...` / `... No interactive UI is available to approve this action.` | 非交互（`-p` / `--mode json`）遇到 `Ask`，没有审批界面。模型收到的说明含操作摘要、`Reason:`、不要重试的提示和可照抄的 `--allow` 参数 | 按说明里的 `--allow` 重跑；`curl` 等网络命令、显式 Ask 规则或非简单命令只靠 `--allow` 放行不了时改用 `--yes`，或用 `--permission-mode` / settings `permissions` 预先放行 |
| `READ_ONLY: ...` / `OUTSIDE_WORKSPACE: ...` / `PROTECTED_PATH: ...` | 文件写入被沙箱执行策略拒绝 | 参见对应处理：改权限模式、用 `--add-dir`、避免写 `.git`/`.kiana` |
| `ReadBeforeEdit: ... has not been read in this session...` | 不是权限规则；文件工具要求先读后写 | 先用 `read` 查看完整文件，再 `edit`/`write` |
| `EACCES: permission denied, ...` | 操作系统文件权限，不是 Kiana 权限规则 | 修正文件/目录权限或更换 `KIANA_CODING_AGENT_DIR` |

具体入口：

```bash
# 本次运行使用“工作区内编辑自动允许”
kiana --permission-mode accept-edits

# 追加可写工作区根
kiana --add-dir /path/to/another/repo

# 预先允许某条规则（规则语法见权限页）
kiana --allow '<rule>'

# --approve 只信任本次运行；持久化决定可在普通交互启动时通过项目信任选择器保存。
# 进入本地 Agent 会话后可用 /trust 更改信任范围。
```

补充：

- `accept-edits` 只自动允许工作区内的写；写 `.git` / `.kiana`、写工作区外仍会询问（非交互模式下即失败）。
- `.git` / `.kiana` 的安全确认不提供“总是允许”，每次都需要确认。
- `-p` 与 `--mode json` 可用 `--yes`（`-y`）把 `Ask` 处理为当次允许。显式拒绝规则和灾难性命令检查仍然生效。
- `-p` 与 `--mode json` 无人值守运行不提供 `AskUserQuestion`，系统提示会说明本次非交互、信息不全时按最合理默认继续并在最终回复末尾用 `我替你决定了什么` 小节列出；有交互 UI 或 ACP 时照常提供；旧版 RPC 客户端须先[协商普通问答](../11-extensions-and-sdk.md#rpc-普通问答)。
- 权限规则的完整语法、作用域与合并顺序见 [权限与审批](permissions.md)。

## Daemon 返回 401

先确认请求指向 stderr 中本次启动的地址，并使用本次启动的 bearer。 `/healthz` 可以检查监听器。请求 `/events/latest` 用 `Authorization: Bearer <token>`。

```bash
ADDR=http://127.0.0.1:8787
read -rsp 'Daemon bearer: ' KIANA_DAEMON_BEARER
printf '
'
curl -fsS "$ADDR/healthz"
curl -fsS -H "Authorization: Bearer $KIANA_DAEMON_BEARER" "$ADDR/events/latest?limit=5"
```

浏览器连接 `/events` 时，先向 `POST /events/ticket` 提交 bearer 并获取一次性票据，再用 `?ticket=` 连接。使用 `?token=` 会被拒绝。票据过期、已使用或来源变化时重新签发。控制接口还需 `--serve-control`、已配对会话及有效的 loopback Origin。 [Daemon 端点与配对](daemon.md)


## IDE 未发现

现象：

- 编辑器里没有 Kiana 的 IDE 集成（diff、上下文更新）。
- 找到 lockfile 但连接失败时，启动 stderr 出现 `Warning: failed to connect to IDE: <error>`。
- 连接成功但上下文推送失败时出现 `Warning: failed to send IDE context update: <error>`。

原因与检查：

| 条件 | 说明 |
| --- | --- |
| lockfile 位置 | 默认 `~/.kiana/ide/<port>.lock`；`KIANA_IDE_DIR` 可覆盖目录 |
| 进程存活 | `pid`（或 `ppid`）对应进程必须存活；两者都没有时不会连接 |
| workspace 匹配 | `workspacePath` 或 `workspaceFolders` 必须等于当前目录，或当前目录位于其下 |
| transport | 只实现 HTTP；lockfile 要求 `ws` 时直接报错 `IDE lockfile requests WebSocket transport, which is not implemented; use HTTP transport or no IDE` |
| 开关 | `KIANA_IDE=0/false/no/off` 会关闭 IDE 集成；默认开启 |
| 离线模式 | `--offline` / `KIANA_OFFLINE` 真值会跳过 IDE 连接 |

处理：

```bash
# 看有没有 lockfile
ls -la ~/.kiana/ide

# 查看单个 lockfile（注意：其中含 authToken，不要贴到公开渠道）
cat ~/.kiana/ide/<port>.lock

# 确认 IDE 插件仍在运行、打开的是同一个 workspace
```

补充：

- 没有 lockfile 时是静默跳过（`Ok(None)`），不会打印错误；这属于正常行为。
- 代码会自动清理无法解析、pid 已死、workspace 不匹配的 lockfile；手动删除陈旧文件也可以。
- 如果 IDE 插件只支持 WebSocket transport，当前版本无法连接；需要改用 HTTP transport 或关闭 IDE 集成。
- 用本地 Agent 的 `/ide status` 查看连接状态，或用 `/ide reconnect` 重新建立连接。设置键见 [Shell、IDE、Git 与 Review](settings.md#shellidegit-与-review)。
- 本地内建 `write` 和 `edit` 会先通过权限检查。`ide.diffTool=auto` 且 IDE 已连接时可用 `openDiff` 展示建议改动，IDE 拒绝后会停止写入。`native`、未连接、请求超时或传输故障时由工具继续按本地策略处理。远端文件工具和 `apply_patch` 没有此 IDE 审查。

## 磁盘与日志位置

`<agentDir>` 默认为 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖。`<cwd>` 是当前项目目录。

| 内容 | 默认路径 | 说明 |
| --- | --- | --- |
| agent 目录 | `~/.kiana/agent` | `KIANA_CODING_AGENT_DIR` 覆盖；settings/auth/trust 都在这下面 |
| 全局设置 | `<agentDir>/settings.json` | 主要设置文件 |
| 项目设置 | `<cwd>/.kiana/settings.json` | 项目受信任时读取 |
| 项目本地设置 | `<cwd>/.kiana/settings.local.json` | 仅在项目受信任时读取，支持 `theme`、`defaultModel` 等类型化设置，并参与 `permissions`、`hooks` 合并 |
| 凭据 | `<agentDir>/auth.json` | 含密钥，不要公开 |
| 项目信任 | `<agentDir>/trust.json`、`<agentDir>/trust.json.lock` | 目录 → 信任决定。读写前获取目录锁，遇锁占用最多尝试 10 次（含首次），间隔 20 ms，仍未取到锁则报错中止 |
| 项目 agents | `<cwd>/.kiana/agents` | 仅项目受信任时加载 |
| 项目指令 | `<cwd>/.kiana/SYSTEM.md`、`<cwd>/.kiana/APPEND_SYSTEM.md`，以及 `<cwd>` 和各祖先目录的 `AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md`、`CLAUDE.MD` | 仅项目受信任时加载 |
| 模型配置/缓存 | `<agentDir>/models.json`、`<agentDir>/models-store.json` | 后者是动态目录缓存 |
| 完整命令输出 | `<agentDir>/outputs/` | `bash` 等工具的完整输出文件（单文件上限 64 MiB，运行期间持锁）；启动时和 `sessions purge --apply` 按 `sessionRetention.cleanupPeriodDays` 清理过期文件，正在使用的不删 |
| MCP 配置 | `<agentDir>/mcp.json`；`<cwd>/.kiana/mcp.json` | 项目文件仅在受信任时读取 |
| 会话 | `<agentDir>/sessions/--<cwd>--/<timestamp>_<session-id>.jsonl` | 追加式 JSONL；目录名由 cwd 派生 |
| 滚动日志 | `<agentDir>/logs/kiana.log` | 默认开启，只写元数据；单文件 8 MiB，最多保留 5 个文件（含当前）；`KIANA_LOG` 控制级别 |
| 调试日志 | `<agentDir>/kiana-debug.log` | 保留的旧路径辅助函数；当前源码未找到写入调用，Agent 会话也没有 Kiana 的 `/debug` 命令 |
| 崩溃日志 | `<agentDir>/crashes.json` | 交互模式未捕获异常/致命错误时写入；最多保留 5 条。Agent 中用 `/bug [描述]` 生成本地脱敏报告草稿 |
| IDE lockfile | `~/.kiana/ide/<port>.lock` | 含 `authToken`，不要公开 |
| 旧 TUI 渲染日志 | `/tmp/tui/render-*.log` | 旧 Kiana TUI 在 `KIANA_TUI_DEBUG=1` 时写入；当前 Agent 会话不使用此开关 |

会话目录优先级：`--session-dir` > `KIANA_CODING_AGENT_SESSION_DIR` > `settings.sessionDir` > 默认目录。

磁盘处理：

- 用 `kiana sessions list --all` 查看会话。用 `kiana sessions purge` 预览保留策略将清理的文件，确认后用 `kiana sessions purge --apply` 执行。`compaction` 只压缩模型上下文，历史 `.jsonl` 条目仍保留。
- 不需要保存会话时用 `--no-session`。
- 把会话移到大磁盘：`kiana --session-dir /path/to/sessions`，或设置 `KIANA_CODING_AGENT_SESSION_DIR`。
- 磁盘满时通常会看到 Node 风格的 `ENOSPC: no space left on device, ...`。清理会话/缓存或更换 agent 目录后重试。
- 通用滚动日志写在 `<agentDir>/logs/kiana.log`，默认级别 `info`。用 `KIANA_LOG=error|warn|info|debug|trace|off` 调整（大小写不敏感；无法识别的值回退 `info`；`off` 完全关闭文件日志，也不会创建目录）。
- 轮转规则：当前文件写满 8 MiB 后改名为 `kiana.log.1`，旧的 `.1` 依次后移，最多保留 `kiana.log` 加 4 个轮转文件；超过保留数的最旧文件会被删除。到达轮转点时先轮转再写入，因此单次写入极大时当前文件可能短暂略超上限。
- 日志只记录元数据：启动时的版本/平台/pid/参数个数/离线状态、运行模式、设置诊断计数、退出码与日志自身的路径/级别。**不记录对话内容、文件内容、prompt、工具参数或任何凭据**；TUI/打印模式下也只写文件，不污染 stdout。
- 除此之外，daemon 日志写 stderr，崩溃摘要写 `crashes.json`。`KIANA_TUI_DEBUG=1` 是旧 Kiana TUI 的渲染诊断开关，当前 Agent 会话不使用它；排查 Kiana 进程请优先保存这些文件与 `logs/`。

隐私提醒：旧 Kiana TUI 的渲染转储可能包含屏幕上显示的会话内容；`crashes.json` 包含错误消息/堆栈，可能含代码与密钥。`auth.json`、`mcp.json`（含 env/header）、IDE lockfile 也可能含凭据。`logs/kiana.log` 与 `kiana doctor` 的输出只含元数据/计数，不打印凭据值：`auth.json` 只报告“已配置/未配置”，`settings.json`/`models.json` 的解析错误只保留错误类别、字段路径与行列位置，不回显文件片段。即便如此，仍建议在对外提交前整体检查一遍并脱敏。

## 会话文件损坏

用 `kiana sessions list` 定位会话，`kiana sessions doctor` 诊断文件，`kiana sessions repair` 预览修复，或用 `kiana sessions purge` 预览按保留策略清理的文件。确认修复或清理计划后，用对应命令的 `--apply` 执行。

```bash
kiana sessions list
kiana sessions doctor /path/to/session.jsonl
kiana sessions repair /path/to/session.jsonl --dry-run
kiana sessions repair /path/to/session.jsonl --apply
kiana sessions purge
```

`kiana sessions doctor --all` 可体检所有项目的会话，`kiana sessions repair` 可预览当前项目的修复计划。 [会话命令](sessions.md)

症状与判定：

- 打开会话时报 `Session file is not a valid kiana session: <path>`：文件非空，但首个能解析的行不是
  合法 header（`type` 为 `"session"` 且 `id` 是字符串）。前导空行/畸形行会被跳过，但第一行能解析的
  内容必须是 header。
- 文件能打开但少了若干条消息：加载器会跳过 JSON 解析失败的行，且不提示；要用体检 API 才能看到
  具体行数。
- 迁移（v1/v2 → v3）覆盖原文件前会自动备份为同目录 `<会话文件名>.bak-<UTC 时间戳>`，失败则中止
  迁移；每个会话只保留最近 5 个备份。细节见 [会话管理](sessions.md#会话存放在哪里)。

嵌入宿主也可以调用体检与修复 API。

```rust
use kiana_session_core::session_manager::{
    diagnose_session_dir, diagnose_session_file, repair_session_file,
};

// 单文件体检：Loadable { entry_count, malformed_lines } /
// InvalidSessionFile { malformed_lines } / Empty
let diagnosis = diagnose_session_file("/path/to/session.jsonl")?;
println!("{:?}", diagnosis.health);

// 整个会话目录体检：逐文件列出结论，并给出 loadable/invalid/empty/malformed 计数
let report = diagnose_session_dir("/path/to/sessions")?;
println!("{report:?}");

// 修复：成功时返回策略、备份路径、丢弃行数、保留条目数
let outcome = repair_session_file("/path/to/session.jsonl")?;
println!("{:?} dropped={} kept={}", outcome.strategy, outcome.dropped_lines, outcome.kept_entries);
```

修复策略（`SessionRepairStrategy`）：

| 策略 | 触发条件 | 动作 |
| --- | --- | --- |
| `NotNeeded` | 可加载且没有畸形行 | 不写盘、不备份 |
| `EmptyFileHeader` | 0 字节或只有空白行 | 写入新 header（没有数据可丢，不备份） |
| `RemovedMalformedLines` | header 合法但有畸形/假值行 | 先备份，再丢弃这些行 |
| `PrependedHeader` | 没有合法 header，但有可解析记录 | 先备份，再补写 header（尽量沿用原 header 的 `id`/`cwd`/`timestamp`） |
| `TruncatedToHeader` | 存在合法 header，但其前面有损坏内容 | 先备份，再截掉 header 之前的内容 |

安全保证：

- 除空文件外，修复前一定先备份；备份失败则不改原文件。
- 无法修复（例如整文件都是垃圾、没有一条可解析记录）返回 `SessionRepairFailed`，错误文本里带
  `backup kept at <路径>`，原文件与备份都保留。
- 修复是幂等的：再次运行得到 `NotNeeded`，不会重复备份或改写。
- 修复使用与会话 writer 相同的 lease，活跃写者持锁时会等待或拒绝，避免覆盖新追加的消息。
- 修复与备份保留原会话文件的权限，不会因原子替换把 `0600` 放宽成 umask 默认权限。

## 诊断命令参考

| 命令 | 作用 | 关键输出 / 退出码 |
| --- | --- | --- |
| `kiana doctor` | 只读环境自检：版本/平台/终端能力、settings 与 models 可解析性、凭据是否配置（不显示值）、会话目录、磁盘余量、沙箱后端、崩溃记录、滚动日志 | 每项 `OK`/`WARN`/`FAIL` 加一行建议；全部 `OK`/`WARN` 退出 0，任一 `FAIL` 退出 1 |
| `kiana doctor --help` | doctor 自身的帮助 | 退出 0；不创建日志/会话目录 |
| `kiana doctor --bundle-preview` | 预览诊断包内容及脱敏计数 | 预览成功退出 0，输出 JSON |
| `kiana doctor --bundle <path>` | 将脱敏诊断写入新的 ZIP 文件 | 归档成功退出 0，健康检查状态在归档中 |
| `kiana --help` | 列出公开 flag、子命令与 provider 环境变量 | 退出 0 |
| `kiana <command> --help` | 子命令帮助（`auth`、`mcp`、`doctor`、`install`、`update` 等） | 退出 0 |
| `kiana --version` | 版本号 | 输出 workspace 包版本 |
| `kiana --list-models [search]` | 列出可用模型，可用搜索串过滤 | 无模型时打印 `No models available...`，仍退出 0 |
| `kiana auth check --provider <p> --json` | 检查 provider 凭据 | `ready`/`not_ready`/`invalid`；退出 0/1/2 |
| `kiana auth check --model <provider/model> --json` | 通过模型反推 provider 后检查 | 同上；建议用 `provider/model` 精确写法 |
| `kiana auth print-api-key --provider <p>` | 打印匹配的 API key | 输出即密钥，注意保密 |
| `kiana auth print-bearer-token --provider <p>` | 打印 OAuth bearer token；默认 `--min-expiry 30m` | 会刷新过期 token |
| `kiana mcp list [--json]` | 连接并报告每个 MCP 服务器 | 任一启用的服务器未连接或配置读取失败时退出 1 |
| `kiana list` | 列出用户/项目 settings 中安装的包 | 用于扩展加载失败时的隔离 |
| `kiana config [-l]` | 打开已弃用的独立包资源配置界面 | `Tab` 切换 global/project。普通设置请用 `kiana config get` 或 `kiana config set` |
| `--verbose` | 强制展开交互式启动页详情（覆盖 `quietStartup`） | 仅交互模式；不是日志级别 |
| `kiana doctor --bundle <path>` | 收集脱敏诊断包 | 检查日志、配置与连接状态；Agent 会话不提供 Kiana 的 `/debug` 面板 |
| `kiana mcp list` | 查看 Kiana MCP 服务器状态 | 在系统终端中运行 |

## 稳定错误码

诊断包将自检代码附在相应检查项上。`observed_error_codes` 来自已脱敏的日志尾段，记录过去观察到的代码。`known_doctor_error_codes` 和 `known_ide_local_error_codes` 提供自检与 IDE 错误响应的查询索引。

### Doctor 与连接

| 错误码 | 现象 | 根因 | 验证命令或操作 | 修复步骤 |
| --- | --- | --- | --- | --- |
| `E_MODEL_AUTH_MISSING` | 凭据检查报告缺少 provider 凭据 | `auth.json` 缺失、为空或没有已配置条目，且未发现内置 provider 的环境变量凭据 | `kiana auth check --provider <provider> --no-refresh --json` | 若该 provider 未就绪，运行 `kiana auth login --provider <provider>` 或在启动 Kiana 的环境中配置对应凭据 |
| `E_MODEL_AUTH_INVALID` | 凭据文件无法加载 | `auth.json` 无法读取或根节点不是 JSON 对象 | `kiana doctor --json --offline`，查看 `auth` | 修复文件权限或结构，再通过 `kiana auth login --provider <provider>` 恢复所需凭据 |
| `E_SETTINGS_UNAVAILABLE` | 全局或项目设置未生效 | 对应的 `settings.json` 读取失败或内容无效 | `kiana doctor --json --offline`，查看 `settings.global` 或 `settings.project` | 按检查中的路径与位置修复权限、JSONC 或字段类型 |
| `E_MODELS_UNAVAILABLE` | 自定义模型/provider 未加载 | `models.json` 读取或解析失败 | `kiana doctor --json --offline`，查看 `models` | 修复模型配置，再运行 `kiana --list-models` |
| `E_SESSION_DIR_UNAVAILABLE` | 会话文件无法保存 | 会话目录不可写、父目录不可访问或目标是普通文件 | `kiana doctor --json --offline`，查看 `session_dir` | 修复目录与权限，或把 `sessionDir` 或 `KIANA_CODING_AGENT_SESSION_DIR` 改成可写目录 |
| `E_SANDBOX_DENIED` | 沙箱自检失败 | 沙箱策略有配置错误，或策略要求的后端不可用 | `kiana doctor --json --offline`，查看 `sandbox` | 按诊断修正 `sandbox.mode` 和 `sandbox.backend`，或安装平台对应的后端 |
| `E_UPDATE_INSTALL_UNWRITABLE` | doctor 报告安装目录不可写 | 当前进程无权写入安装目录 | `kiana doctor --json --offline`，查看 `updates` | 使用原包管理器更新，或请安装目录的管理员处理 |
| `E_UPDATE_CHECK_FAILED` | 无法获取最新版本 | 更新端点无法连接或返回异常 | `kiana doctor --json`，查看 `updates` | 检查网络、代理与更新服务，再重试 |
| `E_PROTOCOL_FIXTURE_INVALID` | Work 协议自检失败 | 安装包的协议清单或样例不可读、内容损坏或与内部版本不一致 | `kiana doctor --json --offline`，查看 `work_protocol_fixture` | 使用同一发行版重新安装 Kiana 及其协议文件 |
| `E_LSP_NOT_FOUND` | doctor 未找到显式启用的语言服务器程序 | 生效的 `tools.lsp.servers` 中没有启用的服务器，或至少一个配置的程序不可执行 | 检查生效的 LSP 配置，并运行 `command -v rust-analyzer`，将程序名换成配置中的命令。Windows 可用 `Get-Command rust-analyzer` | 需要显式配置时安装服务器，设置 `tools.lsp.servers.<name>.command` 并启用该条目，再重启 Kiana |
| `E_HOST_DISCONNECTED` | 外部 Host 客户端与 `kiana-host` 的连接中断 | 宿主进程已退出或传输已关闭 | `kiana-host --version`，再检查 Host 日志中的退出原因 | 修复宿主启动错误或恢复连接，再从客户端重新连接 |
| `E_DAEMON_HANDSHAKE_FAILED` | IDE 无法建立本地 daemon 会话 | daemon 未就绪、端点错误或握手版本/凭据不匹配 | 对 ready 帧的 `base_url` 请求 `GET /healthz`，然后用下方命令检查鉴权接口。stdio 客户端检查首个 `hello` 响应 | 先恢复 daemon 进程和正确端点，再刷新客户端凭据并让客户端与宿主使用兼容版本 |
| `E_SECRET_DETECTED` | 诊断包检测到凭据，或 IDE 阻止 Git 提交 | 采集内容或待提交内容包含疑似明文凭据 | 运行 `kiana doctor --bundle-preview` 查看类别统计。提交失败时按错误中的 `locations` 对照本地暂存差异 | 清除明文来源，轮换已暴露凭据，再重新生成归档或暂存修订后的文件 |

### IDE Local Daemon

以下 HTTP 路径中的 `<id>` 是 `GET /api/v1/spaces` 返回的 Space ID。将 `IDE_URL` 设置为当前宿主 ready 帧中的 `base_url`，将 `KIANA_HOST_TOKEN` 设置为当前宿主使用的令牌。可用下面的只读请求检查连接和鉴权，再按表中路径查询相应资源。

```bash
curl -fsS "$IDE_URL/healthz"
curl -sS -i -H "Authorization: Bearer $KIANA_HOST_TOKEN" "$IDE_URL/api/v1/spaces"
```

#### Space、文件、Git、终端

| 错误码 | 现象 | 根因 | 验证命令或操作 | 修复步骤 |
| --- | --- | --- | --- | --- |
| `E_TOKEN_INVALID` | IDE 请求返回 401 | 当前 daemon 没收到有效的 Bearer token | 执行上面的 Space 列表请求 | 更新客户端令牌并与当前 daemon 重连 |
| `E_WORKSPACE_UNTRUSTED` | 写入或 LSP 请求被拒 | 对应 Space 未受信任 | `GET /api/v1/spaces`，检查该 Space 的 `trusted` | 核实项目来源后，用 `--approve` 启动本次运行，或在普通交互启动时通过项目信任选择器保存决定；在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源，再重连 |
| `E_PATH_OUTSIDE_WORKSPACE` | 文件、LSP 或 RPC 请求越界被拒 | 目标经路径或符号链接解析后在授权根之外，或命中了受保护路径 | `GET /api/v1/spaces` 核对 `root_path`，用 `realpath <path>` 核对目标 | 在授权根下使用正确相对路径，或在 IDE 中另行打开并信任正确的 Space |
| `E_ETAG_CONFLICT` | 保存或批量替换返回 409 | 文件在读取与写入之间变更，请求携带的 ETag 已过期 | `GET /api/v1/spaces/<id>/file?path=<path>`，核对新 ETag 与冲突响应中的 `disk_etag` | 重新读取磁盘内容，与未保存的变更合并，再用新 ETag 提交 |
| `E_FILE_CHANGED` | 文件读取或写入时中止 | 文件或路径在操作过程中被替换/修改 | `GET /api/v1/spaces/<id>/file?path=<path>`，重新读取当前文件 | 暂停同时写入该文件的任务，重新打开并合并后重试 |
| `E_FILE_ENCODING` | 文件或匹配结果无法作为文本返回 | 内容不是有效 UTF-8 | `iconv -f UTF-8 -t UTF-8 <path> >/dev/null` | 用支持原编码的编辑器打开，确认后转换为 UTF-8 |
| `E_FILE_TOO_LARGE` | 读取、Git 或工作流操作拒绝过大的输入 | 文件超过对应端点的大小上限 | `wc -c <path>` | 缩小文件，或使用本地适合大文件的工具 |
| `E_DIRECTORY_NOT_EMPTY` | 删除目录返回 409 | 文件操作要求空目录 | `ls -la <directory>` | 核对并处理目录内容后再重试 |
| `E_PATH_EXISTS` | 创建或改名返回 409 | 目标已存在 | `ls -ld <destination>` | 选择未使用的目标名称 |
| `E_PERMISSION_DENIED` | daemon 无法访问工作区文件 | 操作系统拒绝访问文件或路径组件 | `ls -ld <path> <parent>` | 给运行 daemon 的用户所需的最小权限 |
| `E_CONTEXT_CAPACITY` | 无法固定更多上下文 | 已固定项达到容量上限 | 在 IDE 的上下文面板核对固定项 | 解除固定不再使用的条目，再固定所需文件 |
| `E_NOT_FOUND` | Space、文件、模型或控制资源不存在 | 标识符或相对路径已变更，资源已关闭或删除 | 重新请求对应列表，例如 `GET /api/v1/spaces` | 选择现有资源或重新打开工作区 |
| `E_INVALID_PARAMS` | 请求因参数无效而失败 | JSON、查询参数、路径格式或必填字段不符合端点契约 | 对照 [IDE Local API schema](../../../protocol/ide-local-v1.schema.json) 检查实际请求 | 修正请求字段与类型，再重试 |
| `E_IO` | 文件系统或 daemon 内部操作失败 | 系统调用或事务执行失败 | `kiana doctor --json --offline`，并检查 daemon 日志 | 按检查结果修复目录、磁盘空间或文件权限 |
| `E_NOT_SUPPORTED` | 当前平台拒绝某项 Space 操作 | 该平台没有对应的实现 | `kiana doctor --json --offline`，核对 `version` 的平台信息及响应消息 | 在兼容平台执行，或使用平台原生的文件操作 |
| `E_SPACE_SESSION_UNAVAILABLE` | Space 的会话功能不可用 | Space 与 daemon 当前会话不匹配 | `GET /api/v1/spaces`，核对活动项目与 daemon 启动时的工作目录 | 在正确目录启动宿主并重新打开 Space |
| `E_SEARCH_OUTPUT_LIMIT` | 搜索因输出过大中止 | 匹配集合超出安全上限 | `GET /api/v1/spaces/<id>/search`，用同一查询加上更窄的目录筛选 | 缩小查询范围，再逐批查看 |
| `E_REPLACE_LIMIT` | 批量替换未执行 | 匹配数、文件数或内容大小超过处理上限 | 先用 `GET /api/v1/spaces/<id>/search` 检查匹配范围 | 按目录或更精确的模式拆分替换 |
| `E_REPLACE_ROLLBACK_FAILED` | 批量替换失败，部分文件无法恢复 | 回滚时文件状态再次变更或写回失败 | `git status --short`，逐个核对 IDE 中受影响的文件 | 暂停写入，从已核对的版本或备份恢复所需内容，再分批重试 |
| `E_GIT` | Git 操作执行失败 | Git 不可用、命令运行失败或 Space 不是 Git 仓库 | `git --version` 与 `git -C <root> status --short` | 使用可运行的 Git 和正确的仓库，处理本地 Git 报错 |
| `E_GIT_CONFLICT` | 提交、暂存或撤销无法应用 | 索引/文件已有新变更，原操作的前提已过期 | `git -C <root> status --short` 和 `git -C <root> diff --stat` | 刷新差异、复核变更后重新应用 |
| `E_GIT_OUTPUT_LIMIT` | Git 差异等输出被拒绝 | 端点产出的数据过大 | `git -C <root> diff --stat` | 逐文件查看差异或缩小文件范围 |
| `E_SECRET_DETECTED` | Git 提交返回 422 | 扫描器在提交内容中发现疑似凭据 | 查看响应 `locations`，在本机核对对应的暂存行 | 清除明文、按需要轮换已暴露的凭据并重新暂存 |
| `E_LSP_UNAVAILABLE` | IDE 无法返回语言功能结果 | 对应会话或语言服务器未就绪、启动失败或桥接请求超时 | 运行 `kiana doctor --bundle ./lsp-doctor.zip`，查看归档的 `lsp` 检查与 IDE 的 LSP 日志 | 恢复当前会话，安装或修复所需服务器后重试 |
| `E_LSP_METHOD_UNSUPPORTED` | 单个 LSP 请求被拒 | IDE 桥接不支持所请求的方法 | 核对 LSP 请求的 `method` 与 [IDE Local API schema](../../../protocol/ide-local-v1.schema.json) | 使用该版本支持的方法，或更新宿主与客户端 |
| `E_BUSY` | 终端或控制请求暂时不可用 | 并发终端数或服务队列已达到上限 | 在 IDE 中检查活动终端或挂起请求 | 关闭闲置终端，或等现有请求完成后退避重试 |
| `E_UNAVAILABLE` | IDE 无法新建终端 | daemon 无法启动 PTY 或指定的 shell | `command -v <shell>`，并查看宿主日志 | 使用可执行的 shell，修复运行用户的终端环境后重试 |


#### 关系与符号检索接口的扫描范围

`GET /api/v1/spaces/<id>/relations` 支持 `path` 与 `symbol` 查询参数。未显式指定 `path` 时，响应中的 `files`、`symbols` 和 `analysis_level` 只反映本次实际检查过的文件，不能当作全工作区已查完的证明。

- 不扫描全目录的显式 `path` 查询只检查指定文件；其余不带 `path` 的查询把已有修改记录、文件触碰记录和固定上下文文件放入候选集，并在候选集为空或带 `symbol` 时补充目录发现。
- 目录发现保持固定预算：最多收集 64 个文件、最多向下发现 6 层子目录（根目录记为第 0 层），跳过 `.git`、`.kiana`、`target`、`node_modules` 等目录以及符号链接；候选集中已占用的文件数同样计入 64 的上限。达到 64 文件上限后的剩余条目由前瞻检查（peek，最多检查 256 个文件/子目录条目）判断是否还有漏查文件。
- 扫描发现预算内确实还有未检查的文件（达到 64 文件上限）、更深目录含有未检查文件（达到深度上限）或目录无法读取时，响应设置 `degraded: true`，并在 `notes` 中写入 `partial workspace scan` 汇总说明以及 `discovery_truncated reason=file_limit`、`discovery_truncated reason=depth_limit` 或 `discovery_incomplete reason=unreadable` 原因。即使已经命中部分同名符号也会标明不完整。
- 前瞻检查不沿用深度上限，且必须确认剩余子树为空才算查完：例如恰好 64 个根目录文件占满额度、剩余源文件位于深度 7 的子目录里时，前瞻仍能跨深度发现它并报 `reason=file_limit`；若某次前瞻的预算（256 项）在确认子树为空之前耗尽、仍有条目未检查（例如超出预算的深层空目录链），则报 `discovery_incomplete reason=lookahead_incomplete`（截断的这次前瞻不另报 `reason=file_limit` 或 `reason=depth_limit`），响应同样 `degraded: true`。前瞻遇到无法读取的目录（无论是达到 64 文件上限后遇到不可读子树，还是深度上限之外存在不可读目录）同样不能确认子树为空，报 `discovery_incomplete reason=unreadable`（这次前瞻不另报 `reason=file_limit` 或 `reason=depth_limit`），响应同样 `degraded: true`。
- 恰好 64 个文件且已全部收集（前瞻确认剩余目录确实没有未收集文件）、超深目录链在前瞻预算内确认为空、或仅因单文件超过 1 MiB 跳过 AST 索引时，不报告目录扫描截断（超大文件仍按原有规则写入自身的 `skipped AST indexing` 说明并置 `degraded`）。提示只说明停止原因，不列出未扫描文件或目录的具体路径，也不自动扩大扫描预算。
- 旧客户端无需新增字段：只读既有的 `degraded` 与 `notes` 即可识别“本次只查了部分文件”；查到目标文件时可改用带 `path` 的精确查询确认。

#### 模型、Fleet、Work 和工作流

| 错误码 | 现象 | 根因 | 验证命令或操作 | 修复步骤 |
| --- | --- | --- | --- | --- |
| `E_METHOD_NOT_ALLOWED` | Fleet 请求返回 405 | 路径存在，但 HTTP 方法不支持 | 核对请求方法和端点声明的允许方法 | 用对应的方法重新发送请求 |
| `E_MODEL_CONFIG_BUSY` | 无法开始修改模型配置 | 模型配置锁未能在等待期内取得 | 检查 IDE 中是否还有模型配置编辑请求，查看 daemon 日志 | 等另一项写入结束，再重新读取配置并重试 |
| `E_MODEL_CONFIG_UNREADABLE` | IDE 无法读取模型配置 | 模型配置文件不可读或内容无效 | `kiana doctor --json --offline`，查看 `models` | 修复配置文件权限或解析错误 |
| `E_MODEL_CONFIG_WRITE` | IDE 无法保存模型配置 | 模型配置目录不可写、磁盘不足或原子替换失败 | `ls -ld <agentDir>` 与 `df -h <agentDir>` | 恢复目录写入权限或释放磁盘空间，再重试 |
| `E_PROVIDER_EXISTS` | 新建 provider 返回冲突 | provider ID 已在配置或目录中使用 | `GET /api/v1/models`，查看已有 provider | 编辑现有 provider，或使用新的唯一 ID |
| `E_MODEL_REFRESH` | 配置已保存，运行中的模型目录未刷新 | daemon 重新加载模型目录时失败 | `kiana doctor --json --offline`，再请求 `GET /api/v1/models` | 修正加载错误，重新连接或重启宿主并核对目录 |
| `E_MODEL_DISCOVERY` | 无法获取 provider 的模型列表 | provider 端点、网络或凭据异常 | `kiana auth check --provider <provider> --no-refresh --json` | 核对端点、代理和凭据，再重新发现模型 |
| `E_FLEET_BUSY` | Fleet 服务暂时拒绝请求 | Fleet 队列已满或服务正在退出 | 请求 `GET /api/v1/fleet/tree` 检查服务是否响应 | 等待请求完成后退避重试。服务已退出时重新连接宿主 |
| `E_FLEET_MAILBOX_FULL` | 发给 worker 的新消息被拒 | 目标 worker 的收件队列已满 | `GET /api/v1/fleet/tree`，确认目标 worker 和状态 | 让 worker 处理积压后再发送 |
| `E_FLEET_PERMISSION` | Agent、Fleet 或工作流操作被拒 | 角色、操作边界或当前会话权限不允许该操作 | `GET /api/v1/agents` 与 `GET /api/v1/charters`，并查看错误详情 | 用有权限的角色执行，或按策略通过允许的执行路径提交 |
| `E_FLEET_RESTORED` | 恢复后的 worker 无法移交任务 | 该 worker 没有实时委派预算 | `GET /api/v1/fleet/tree`，核对恢复状态 | 恢复原 worker 后再移交 |
| `E_FLEET_ROLE_CONFLICT` | 无法修改或删除 Fleet 角色 | 角色已被保护、仍被使用或与现有条目冲突 | `GET /api/v1/agents`，核对角色配置和依赖 | 按响应说明解除冲突，或另建自定义角色 |
| `E_WORK_BUDGET` | Worker 委派或执行请求被拒 | 委派未通过 Work 计划预算，或所需预算不可用 | 查看对应 Work 的计划和预算状态，以及错误详情 | 通过受治理的计划委派，由有权限的参与者调整预算 |
| `E_WORK_CHARTER` | Work 操作因章程约束被拒 | 操作超出获准章程范围 | `GET /api/v1/charters`，对照当前 Work 的章程 | 采用章程允许的操作，或先通过授权流程更新章程 |
| `E_WORK_CONTRACT_CONFLICT` | 无法更新 Work 的约定版本 | 客户端的约定版本已过期 | 重新打开 Work，核对当前约定版本及冲突响应 | 合并更新后用最新版本重提 |
| `E_WORK_PLAN_CONFLICT` | Work 无法继续执行或更新计划 | 计划版本、状态或依赖条件已变化 | 重新打开 Work 计划，核对此次请求的版本和阻塞项 | 刷新计划并解决阻塞后再提交 |
| `E_WORK_INVALID` | Work 操作的参数或状态不合法 | 请求不符合当前 Work 的操作契约 | 对照错误详情检查 Work ID、参数和当前阶段 | 修正请求，或等待 Work 进入可执行阶段 |
| `E_WORK_PERMISSION` | 请求对 Work 的修改被拒 | 当前角色无权执行该项受治理操作 | 核对 Work 中的调用者身份、角色和章程 | 由授权的角色执行，或申请所需权限 |
| `E_WORK_UNAVAILABLE` | Work 项目服务无法处理请求 | 目标 Work 不可用，或项目状态无法加载 | 重新打开 Work 并核对当前状态与 daemon 日志 | 确认正确项目和 Work，恢复失败的服务后重试 |
| `E_INVALID_WORKFLOW` | 工作流定义或输入被拒 | 结构、引用或参数不符合工作流约束 | `GET /api/v1/workflows/<workflow-id>`，并核对错误给出的字段 | 修正定义或输入，再提交 |
| `E_WORKFLOW_STATE` | 启动、补丁或重放被拒 | 请求与当前工作流执行状态冲突 | `GET /api/v1/workflows`，并查看 IDE 中活动执行状态 | 刷新状态并选择当前阶段允许的操作 |
| `E_WORKFLOW_NODE` | 工作流节点执行失败 | 某节点的命令、依赖或输入失败 | 在 IDE 中查看失败节点与其执行日志 | 修复节点依赖或输入，再重放失败节点 |

#### 共享控制面（`POST /rpc` 与 stdio）

控制面错误出现在响应的 `error.code`。消息参数和 `data` 可以帮助定位冲突字段、替代方法或可重试间隔。握手与路径相关错误可先用上面的 daemon 连通性命令验证。

| 错误码 | 现象 | 根因 | 验证命令或操作 | 修复步骤 |
| --- | --- | --- | --- | --- |
| `E_ALREADY_INITIALIZED` | 第二次握手失败 | 同一连接或客户端已完成初始化 | 对照该连接上已有的 `hello` 响应 | 复用初始化结果，或用新连接重新握手 |
| `E_NOT_INITIALIZED` | 第一个业务请求被拒 | 客户端未成功完成 `hello` | 查看首个 `hello` 请求和响应 | 连接后先完成握手，再发送业务请求 |
| `E_PROTOCOL_VERSION` | 握手协商失败 | 客户端与宿主的传输协议版本不匹配 | 比较 `kiana-host --version` 与客户端版本，核对 `hello` | 安装兼容客户端和宿主并重新握手 |
| `E_UNSUPPORTED_SCHEMA` | 某请求或帧被拒 | 帧或方法使用不兼容的 schema | 将请求/响应版本与 `kiana-host --print-schema` 对照 | 使用宿主支持的版本或同步更新客户端与宿主 |
| `E_INVALID` | 控制请求无法执行 | 帧、调用上下文或操作状态无效 | 查看响应附带的数据，并核对最近的请求帧 | 修正帧或重新获取上下文，再按当前状态发出请求 |
| `E_CONFLICT` | 更新未生效 | 请求的前提与当前资源状态、审批或版本冲突 | 重读对应资源，比较响应中的最新状态或修订号 | 合并修改并按最新前提重新提交 |
| `E_CAPABILITY_DENIED` | 已连接客户端无法执行某动作 | 协商能力或调用范围不足 | 核对 `hello` 返回的能力及客户端作用域 | 请求适当的能力，或改用已授权的客户端 |
| `E_CAPACITY` | 无法继续创建资源或订阅 | 达到控制面容量上限 | 检查活跃订阅及 `hello` 返回的限制 | 释放闲置资源后重试 |
| `E_DEPRECATED_METHOD` | 旧控制方法失败 | 方法在当前协议中已弃用 | 核对响应中的替代方法与 `kiana-host --print-schema` | 迁移到替代方法 |
| `E_FEATURE_DEFERRED` | 已知操作不可执行 | 当前构建或状态未开放该功能 | 核对 `hello` 能力和响应中的说明 | 使用可用功能，或在支持该操作的构建中重试 |
| `E_METHOD_NOT_FOUND` | 找不到 RPC 方法 | 方法名称错误或宿主版本不支持 | 用 `kiana-host --print-schema` 查看方法名 | 修正名称或升级到支持该方法的宿主 |
| `E_NOT_IMPLEMENTED` | 已识别的请求无法执行 | 当前宿主未实现对应操作 | 核对 `hello` 能力和宿主版本 | 使用当前支持的方法或兼容版本 |
| `E_LINE_TOO_LONG` | 控制帧因大小被拒 | 请求超过协商的最大行字节数 | 对照 `hello` 中的限制，用 `wc -c <request-file>` 检查帧大小 | 缩小或拆分请求并重新发送 |
| `E_BACKPRESSURE` | 流或请求出现背压 | 消费端处理不及，队列积压 | 查看订阅积压与连续响应的重试间隔 | 降低请求频率并加快消费；必要时重新订阅 |
| `E_RATE_LIMITED` | 控制请求返回节流错误 | 客户端或源地址超过请求预算 | 检查响应中的 `Retry-After` 或 `retry_after_ms` | 等待指定时间，降低请求并发与频率 |
| `E_SESSION_BUSY` | 会话暂时拒绝新的操作 | 会话已有活跃操作或其他写者 | 查看宿主日志及活跃会话，并核对 `retry_after_ms` | 等当前操作完成，再按服务端的间隔重试 |
| `E_TIMEOUT` | 请求未在期限内完成 | 宿主、依赖或传输迟迟未返回 | 执行上面的健康检查，并对照宿主日志的同一请求 | 恢复不可用依赖，核实操作状态后再重试 |
| `E_SEQ_GAP` | 事件序号出现断点 | 客户端游标落后于可连续回放的位置 | 比较最后应用的序号、当前响应的序号与水位 | 重新获取快照，按新的游标恢复事件流 |
| `E_RESYNC_REQUIRED` | 增量同步被拒 | 本地投影和远端状态不再共享有效的基线 | 检查快照修订与事件游标 | 丢弃过期投影，重新拉取快照并订阅 |
| `E_RETENTION_EXPIRED` | 无法按旧游标读取 | 所需事件已超出保留窗口 | 比较请求游标与响应中的最低保留位置 | 读取当前快照，从新位置继续 |
| `E_IDEMPOTENCY_EXPIRED` | 旧写入无法按原请求重放 | 幂等结果的保留期已过 | 查看现有资源，核实原操作是否已生效 | 确认仍需执行后，用新的幂等键提交 |
| `E_IDEMPOTENCY_MISMATCH` | 重试被拒 | 同一幂等键已绑定不同的请求内容 | 对照原始请求与重试请求的参数 | 重试时保持原始参数；执行新操作时使用新幂等键 |
| `E_FOCUS_REPAIR_REQUIRED` | 当前 Work 无法继续写入 | 会话聚焦引用需要修复 | 刷新当前 Work 的聚焦状态，查看响应中的修复信息 | 按客户端的修复提示恢复聚焦后再写入 |
| `E_HANDOFF_INCOMPLETE` | 无法读取或接受交接 | 前一参与者尚未完成交接数据 | 查看 Work 的交接状态与缺少的字段 | 完成交接并刷新接收端状态 |
| `E_STALE_CLAIM` | 已领取项的更新被拒 | 持有的领取标识或 epoch 已失效 | 重新获取项目，比较当前领取记录 | 使用当前领取记录，或重新领取后再操作 |
| `E_UI_REQUEST_GONE` | 审批或其他交互请求失效 | 请求已处理、取消或过期 | 更新客户端中的待处理请求列表 | 对仍有效的请求操作，或发起新的交互 |

## 限制与排查边界

- Linux 支持 bubblewrap 与 Landlock。macOS 使用 Seatbelt 的共享 `/private/tmp` scratch。Windows 原生运行需要沙箱时会拒绝执行，可改在 WSL2 中运行。
- 当前 Agent 会话没有 Kiana 的 `/debug` 命令或渲染转储入口。`KIANA_LOG=debug` 可提高 Kiana 通用滚动日志级别；`KIANA_TUI_DEBUG=1` 仅供旧 Kiana TUI 的内部渲染诊断。
- `--verbose` 只影响启动信息的详略；排查 Kiana 进程可使用 `KIANA_LOG=debug` 并运行 `kiana doctor`。
- `kiana doctor --offline` 和诊断包使用本地检查。普通 doctor 可按更新策略查询版本。用 `kiana auth check` 和 `kiana --list-models` 检查模型配置与凭据，用 `kiana mcp list` 检查 MCP 的实际连接。
- daemon token 只打印到 stderr，不持久化、不轮换；生产部署需要额外的认证与 TLS 代理。
- **项目 agents 或指令未加载**。检查项目是否受信。用 `--approve` 启动本次运行，或在普通交互启动时通过项目信任选择器保存决定。在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源。
- **`trust.json.lock` 被占用**。可能有另一个 kiana 进程正在读取或写入信任决定。等待当前操作完成后重试。若持续失败，确认是否仍有进程在读写，再检查是否有残留锁。

## 相关页面

- [遥测、离线与外部服务](telemetry-and-offline.md)
- [权限与审批](permissions.md)
- [沙箱与执行隔离](sandbox.md)
- [MCP 服务器](mcp.md)
- [Daemon 事件服务](daemon.md)
- [IDE 集成](ide.md)
- [配置与设置](settings.md)
- [CLI 参考](cli.md)
