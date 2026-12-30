# MCP 服务器

本页介绍 MCP 的配置作用域、项目批准与管理员策略、stdio 和 Streamable HTTP 传输、OAuth 登录，以及子进程的沙箱和环境变量规则。

## 快速开始

```bash
# 添加一个 stdio 服务器（-- 之后是启动命令与参数）
kiana mcp add files -- npx -y @modelcontextprotocol/server-filesystem /tmp/docs

# 添加一个 Streamable HTTP 服务器
kiana mcp add example --url https://example.com/mcp

# 查看状态、工具与错误
kiana mcp list

# 对需要 OAuth 的 HTTP 服务器发起浏览器登录
kiana mcp login example
```

`kiana mcp` 无需启动会话。`add` 和 `remove` 编辑配置，`list` 和 `login` 可连接服务器，`get` 查看生效配置，`logout` 删除已保存的 OAuth 凭据。退出码 `0` 表示成功或显示帮助，`2` 表示作用域或传输选项错误，`1` 表示其他失败。

## 会话里的服务器面板

同一连接上的提示模板变更按通知顺序生效；较旧响应（含失败）不能覆盖较新的模板或诊断。断开或更换连接后旧响应失效。连接初始化期间收到工具或提示模板变更时，发布的目录包含该变更。工具列表刷新失败时标明暂用旧列表，恢复后保留错误原文并标为历史；其他错误独立保留。

输入 `/mcp`，或者点底栏的 MCP 状态。每行都标出来源、连接状态和工具数。用 ↑↓ 选中服务器，按 Enter 查看工具名称和最近一次错误。修好配置依赖后选「重连」。选「本会话停用」会断开连接并撤下工具，选「恢复连接」即可恢复。停用状态不写入配置。未信任的项目只提示已跳过，面板不会解析清单或启动其中的进程。

选「添加服务器」后输入名称，再输入 HTTP(S) 地址或本地命令。程序和参数按空白分隔，不经过 shell。路径带空格时可输入 JSON 数组，如 `["node","/opt/my tools/server.js"]`。不要把凭据放进命令或地址。需要自定义请求头时请使用下方的配置方式。

选择用户或项目范围后，默认选中「取消」。核对来源后再选择「测试并保存」。测试会启动程序或访问地址。项目级操作还会请求对该项目服务器的批准。握手成功或确认需要 OAuth 后才添加配置，已有名称不会被覆盖。新服务器的工具直接进入本会话，调用时仍受现有权限策略约束。

需要授权时选「登录」。本地浏览器完成回调后自动重连。通过 SSH 使用时可把浏览器最终跳转到的完整回调地址粘贴到面板，按 Enter 提交。地址不回显，也不会进入模型对话。Esc 取消登录。选「退出登录」清除此服务器的凭据。

在 Agent 标签也可以输入 `/mcp reconnect <server>` 或 `/mcp login <server>`。把 `<server>` 换成面板显示的服务器名称。按 Enter 后打开该服务器的详情并执行对应操作，登录仍通过浏览器或面板回调完成。从 Work 切到 Agent 时，面板使用 Agent 项目的配置和权限。

Host 客户端在 JSON Lines 请求 `{"type":"get_state","includeResources":true}` 中可选择读取 `data.resources`。该快照包括 `mcp.servers`、`mcp.errors`、`untrustedProjectMcp`、`skills` 和 `skillErrors`，不附带服务器命令、请求头或凭据配置。未指定此参数时响应保持原样。

## 配置文件与作用域

MCP 配置按 `user` → `project` → `local` 的顺序合并。

| 作用域 | 路径 | 何时读取 | 写入方式 |
| --- | --- | --- | --- |
| `user`（用户全局） | `<agentDir>/mcp.json`，默认 `~/.kiana/agent/mcp.json` | 总是 | `--scope user`（默认） |
| `project`（项目共享） | `<cwd>/.kiana/mcp.json` | 项目受信任时 | `--scope project` |
| `local`（当前项目的本机私有配置） | `<agentDir>/mcp.local.json` | 总是，仅加载当前项目键 | `--scope local` |

`<agentDir>` 可用 `KIANA_CODING_AGENT_DIR` 覆盖；项目配置目录名固定为 `.kiana`。

项目信任：

- `--approve` / `-a` 在本次运行中信任项目本地文件；`--no-approve` / `-na` 忽略它们。
- 在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源。可用 `--approve` 为本次运行信任项目；普通交互启动时可通过项目信任选择器保存决定到 `trust.json`。
- `kiana mcp add --scope project` 写入后会检查信任状态。项目未受信任时会提示当前文件暂不生效，命令仍返回 `0`。
- `kiana mcp list/get/login/logout` 依据 `trust.json` 中的信任决定读取项目共享配置。读取出错时返回 `1`。

合并规则：

- 项目作用域中的完整条目替换同名用户条目。
- 项目条目如果**没有** `command`、`url`、`type`，只作为覆盖条目，只能设置 `enabled`、`exposure`、`toolExposure`。例如在某个项目里关闭全局服务器：
  ```json
  {
    "mcpServers": {
      "internal-tools": { "enabled": false }
    }
  }
  ```
- `mcp.local.json` 以规范化的项目绝对路径为顶层键，每个项目对象包含自己的 `mcpServers`。本机条目必须是完整定义，整条替换低优先级的同名条目。可把含 `env`、`headers` 或 `oauth.clientSecret` 的项目专用配置放在这里。
- `auth.provider` 可用于用户和本机私有配置。项目共享文件中的 `auth` 会被拒绝。
- 服务器名经 `-`/`_` 归一后不能与已有服务器命名空间冲突。
- 扩展也可以通过 `kiana.registerMcpServer()` 注册服务器；这类条目的 `scope` 为 `extension`，改动不会写回文件。

### 项目服务器批准

受信任项目的共享服务器还需单独批准。普通 Agent 终端首次发现待审批的连接时，会逐个显示配置文件、命令及参数，或 HTTP 地址。敏感参数和地址中的凭据会遮盖。底栏和 `/mcp` 列表显示「等待你批准」。请选择以下操作。

- 「允许」保存当前项目这份配置的批准，立即连接并刷新工具。服务要求 OAuth 时，终端进入现有登录流程。
- 「这次不用」跳过本次会话的这份配置。
- 「不再询问」保存对这份配置的决定。它保持断开，也可以随时在 `/mcp` 主动批准。

打开 `/mcp` 可以重新检查、批准或撤销。撤销会断开本会话的连接并撤下工具。已打开的其他会话会在下一次请求前复核审批。重新打开面板或重新启动会话时，程序重读项目配置。有效配置改动后，旧批准失效，核对页面显示发生变化的字段。若文件刚好在确认过程中发生变化，面板要求重新核对。

审批保存在 `<agentDir>/mcp-project-approvals.json`，其中只有版本、项目路径、服务器名、决定和配置摘要。旧版 `permissions.enabledMcpjsonServers` 和 `permissions.enableAllProjectMcpServers` 保留原样，但新版会请用户重新批准，因为旧设置没有记录用户核对过的配置。`permissions.disabledMcpjsonServers` 和管理员策略仍然优先。项目提供的设置文件不能自行授予批准。

非交互会话和 `kiana mcp list/login` 不会连接尚未批准的项目服务器。通用 Host 状态只报告连接状态，不包含审批页的命令、参数、地址或凭据。

### 管理员策略

`allowedMcpServers` 只从 System、Managed 或 Enterprise 层读取。`deniedMcpServers` 跨设置层合并。规则可写服务器名，或使用 `serverName`、`serverCommand`（匹配完整启动命令及参数）、`serverUrl`（支持 `*`）对象。配置了允许列表时，未命中的服务器会被阻止，空列表会阻止全部服务器。

拒绝优先于允许。相互重叠的 allow 和 deny 规则会产生冲突诊断，`kiana mcp list` 会显示 `blocked by policy: <规则或原因>`。`kiana mcp login` 在连接前检查策略，会话在启动时读取策略并在每次工具调用前用会话快照复核。

## `kiana mcp` 命令

### `add`

```text
kiana mcp add <server> [options] -- <command> [args...]
kiana mcp add <server> [options] --url <url>
```

选项：

| 选项 | 适用传输 | 说明 |
| --- | --- | --- |
| `--scope <scope>` | 两者 | `user`（默认）、`project` 或 `local` |
| `-l`, `--local` | 两者 | 已弃用，仍指向项目共享文件。共享配置用 `--scope project`，本机私有配置用 `--scope local` |
| `--transport <type>` | 两者 | `stdio` 或 `http`。省略时根据启动命令或 URL 推断 |
| `--url <url>` | HTTP | Streamable HTTP 服务器 URL；与 `--` 后的命令二选一 |
| `--env <KEY=VALUE>` | stdio | 为子进程设置环境变量；可重复，同名后写覆盖先写 |
| `--cwd <dir>` | stdio | 子进程工作目录；相对路径按会话工作目录解析 |
| `--header <KEY=VALUE>` | HTTP | 额外请求头；可重复，同名后写覆盖先写 |
| `--bearer-token-env-var <NAME>` | HTTP | 追加 `Authorization: Bearer ${NAME}` 请求头；变量值在连接时读取 |
| `--oauth-client-id <id>` | HTTP | 预注册的 OAuth client id |
| `--oauth-client-secret <secret>` | HTTP | OAuth client secret；可写 `${NAME}` 或 `!command` |
| `--oauth-callback-port <port>` | HTTP | 固定 OAuth 回调端口 |
| `--oauth-client-name <name>` | HTTP | 动态注册时发送的 client name |
| `--exposure <mode>` | 两者 | `codemode`（默认）/ `deferred` / `direct` / `hidden` |
| `--description <text>` | 两者 | 服务器能力说明，符合条件时用作[系统提示中的服务器摘要](#系统提示中的服务器摘要) |

示例：

```bash
# stdio：带环境变量与工作目录
kiana mcp add docs \
  --env DOCS_ROOT=/srv/docs \
  --cwd /srv/docs \
  -- npx -y @modelcontextprotocol/server-filesystem /srv/docs

# HTTP：固定请求头（单引号防止 shell 展开 ${API_TOKEN}）
kiana mcp add api \
  --url https://example.com/mcp \
  --header 'X-API-Key=${API_TOKEN}'

# HTTP：用环境变量生成 Authorization 头（这会让该服务器不再走 OAuth）
kiana mcp add api \
  --url https://example.com/mcp \
  --bearer-token-env-var API_TOKEN

# 写入项目共享配置
kiana mcp add files --scope project -- npx -y @modelcontextprotocol/server-filesystem .

# 写入当前项目的本机私有配置
kiana mcp add private-api --scope local --transport http https://example.com/mcp
```

约束与行为：

- `--url` 与 `--` 后的命令必须二选一；同时提供会报错。
- `--transport http` 也接受服务器名后的 URL。`--scope` 和 `--transport` 支持 `--flag value` 与 `--flag=value`。`sse` 会报错。
- HTTP 专属选项（`--header`、`--bearer-token-env-var`、`--oauth-client-id`、`--oauth-client-secret`、`--oauth-callback-port`、`--oauth-client-name`）不能用于 stdio；stdio 专属选项（`--env`、`--cwd`）不能用于 `--url`。错误文本如 `--env only applies to stdio servers.`。
- 参数与配置校验都在写文件之前完成；非法输入不会留下半个条目。
- 写入在文件锁内执行读、改、原子替换。其他服务器和项目的配置内容会保留，文件格式可能随写入调整。
- `add` 成功后输出 `Added` 或 `Replaced`，并提示用 `kiana mcp list` 检查；没有 `Authorization` 头的 HTTP 服务器还会提示 `kiana mcp login <server>`。这条提示不看 `auth` 字段，配置了 `auth.provider` 的服务器应先用 `kiana auth login --provider <provider>` 配置凭据。
- 第一个 `--` 之前的 `--help` 或 `-h` 会显示 MCP 帮助并退出。`--` 之后的参数原样传给服务器启动命令。`kiana mcp` 和 `kiana mcp help` 也会显示帮助。

### `remove`

```bash
kiana mcp remove <server> [--scope <scope>]
```

`--scope` 与 `add` 的取值相同，默认 `user`。`-l` 和 `--local` 仍可指定项目共享文件，并会发出弃用警告。目标文件里没有条目时，若命令能在其他作用域找到它，错误会指出其来源文件。

### `list`

```bash
kiana mcp list
kiana mcp list --json
```

`list` 并发连接启用且通过治理检查的服务器，按生效配置顺序输出报告。禁用、待批准、被拒绝或被策略阻止的条目只报告状态。

人类可读输出包含：服务器名、状态、exposure、作用域、传输描述、工具列表、错误。失败判定：

- 配置读取或校验出错、服务器被拒绝或阻止、可连接的服务器未连通时，返回 `1` 并仍输出完整报告。
- 只有 `connected`、`disabled` 或 `pending approval` 状态且配置有效时，返回 `0`。

`--json` 输出顶层 `servers`、`errors`，以及项目未受信任且存在项目配置时的 `note`。`servers[]` 的关键字段：

| 字段 | 说明 |
| --- | --- |
| `name` / `scope` / `source` | 服务器名、`global`（对应 `--scope user`）/ `project` / `local` / `extension`、来源 |
| `enabled` | 是否启用 |
| `exposure` | 默认 exposure |
| `transport` / `config` | 脱敏后的传输描述、环境变量、请求头和 OAuth 凭据字段 |
| `state` | 连接状态，或 `disabled`、`pending approval`、`rejected`、`blocked` |
| `approval` | 项目共享条目的批准状态，取值为 `allowed`、`denied` 或 `pending` |
| `policy` | 策略状态，取值为 `allowed`、`denied` 或 `unspecified`。仅有旧式用户全局配置且无策略时可省略 |
| `blockedBy` | 管理员策略或项目拒绝的原因 |
| `tools` | 服务器返回的工具名 |
| `toolExposure` | 与默认 exposure 不同的工具覆盖 |
| `resources` | 服务器提供 resources 时为 `true` |
| `error` | 未连接时的最近错误 |

治理诊断可通过 JSON 顶层的 `diagnostics` 查看。同一配置和连接结果的 JSON 按稳定顺序输出。

### `get`

```bash
kiana mcp get <server> [--json]
```

`get` 显示合并后生效的单台服务器配置和治理状态，无需建立连接。`--json` 返回一个与 `list` 条目同形的对象。无连接检查且通过治理时，`state` 为 `configured`。指定服务器不存在时返回 `1`。

`list` 和 `get` 的文本及 JSON 输出将敏感环境变量、敏感请求头、`!command` 配置值和 `oauth.clientSecret` 显示为 `***`，同时遮盖能识别的敏感启动参数。显示的服务器 URL 移除用户信息、查询串和片段。脱敏只影响显示内容。

### `login` / `logout`

```text
kiana mcp login <server> [options]
kiana mcp logout <server>
```

- `login` 只适用于“使用 OAuth”的 HTTP 服务器：配置里有 `url`、没有 `auth`、且 `headers` 中没有名为 `Authorization` 的键（大小写不敏感）。
- `--timeout` 是整次登录的秒数上限，默认 `300`，必须是正数。
- `--oauth-scope <scope>` 覆盖配置中的请求 scope。多个 scope 用空格分隔并用引号包住整个值，服务器挑战要求的 scope 仍会合并进去。
- `--oauth-callback-url <url>` 覆盖本次 OAuth 回调地址。可用回环地址，例如 `http://127.0.0.1:43210/callback`。
- `--oauth-auth-server-metadata-url <url>` 覆盖本次授权服务器元数据文档地址，使用 HTTPS 或回环 HTTP。
- `login` 会先连接：已经登录成功时直接输出 `Already signed in to MCP server "<name>" (<N> tools).` 并返回 0；连接失败但不是 `needs-auth` 时输出失败原因并返回 1。
- 进入登录流程后，默认监听 `127.0.0.1` 的回环回调地址，打开浏览器完成授权码 + PKCE 流程。stdin 是终端时，也允许粘贴回调 URL；非交互环境只能等浏览器回调或超时。
- 登录成功后重新连接并输出工具数；超时或未完成时报 `Sign-in to MCP server "<name>" was cancelled or not completed within <N> seconds.`。
- `logout` 删除该服务器保存的 OAuth 凭据；没有凭据时输出 `No stored credentials for MCP server "<name>".` 并返回 0。对非 OAuth 服务器执行 `login`/`logout` 会报：`MCP server "<name>" does not use OAuth. Only HTTP servers without an Authorization header do.`

三个 OAuth 选项都支持 `--flag value` 和 `--flag=value`，仅覆写本次登录的内存设置。`mcp.json` 与 `mcp.local.json` 保持原样。URL 必须是合法的 HTTP(S) 地址，空值或无效地址会在连接之前返回非零退出码，且不会写盘。

## `mcp.json` 参考

顶层是 `mcpServers` 对象，键为服务器名。服务器名只允许字母、数字、`_`、`-`（`^[A-Za-z0-9_-]+$`）。

配置对象还可以有 `autoEnableCodemode`（boolean，默认 `true`）：任一可用服务器使用 `codemode` exposure 时，MCP 扩展会在会话开始时自动激活 `codemode` 工具。`false` 会关闭自动激活。高优先级作用域中的同名键覆盖低优先级值。可直接编辑 `mcp.json` 或 `mcp.local.json` 中的当前项目对象。

```json
{
  "mcpServers": {
    "files": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp/docs"],
      "env": { "LOG_LEVEL": "info" },
      "cwd": ".",
      "exposure": "codemode",
      "enabled": true,
      "description": "Read files under /tmp/docs",
      "timeout": 60
    },
    "api": {
      "url": "https://example.com/mcp",
      "headers": { "X-API-Key": "${API_KEY}" },
      "oauth": { "callbackPort": 43210 },
      "toolExposure": { "search": "direct" }
    }
  }
}
```

### stdio 字段

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `command` | string，必填 | 启动命令；支持 `~` 展开 |
| `args` | string[] | 命令参数；每项支持 `~` 展开 |
| `env` | object<string,string> | 子进程环境变量；值可写 `${NAME}` 或 `!command` |
| `cwd` | string | 工作目录；相对路径按会话工作目录解析 |
| `type` | string | 可省略；显式写 `"stdio"` 时保留 |

### Streamable HTTP 字段

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `url` | string，必填 | 只接受 http/https |
| `headers` | object<string,string> | 请求头；值可写 `${NAME}` 或 `!command` |
| `oauth` | object | OAuth client 设置，见下文 |
| `auth` | object | `{ "provider": "<name>" }`，用 Kiana provider 的 token 代替 OAuth；可写在用户或本机私有配置 |
| `type` | string | 可省略；`"http"` 或 `"streamable-http"` |

`type: "sse"` 会被拒绝：`legacy SSE transport is not supported; use the streamable HTTP URL`。当前只支持 stdio 与 Streamable HTTP 两种传输。

### 公共字段

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `exposure` | `codemode` / `deferred` / `direct` / `hidden` | `codemode` | 默认工具暴露方式 |
| `toolExposure` | object<tool, exposure> | — | 单个工具的 exposure 覆盖；精确名优先，其次按插入顺序匹配含 `*` 的模式 |
| `enabled` | boolean | `true` | `false` 时保留条目但不连接 |
| `description` | string | — | 服务器能力说明，见[系统提示中的服务器摘要](#系统提示中的服务器摘要) |
| `timeout` | number | `60` | 每次请求的超时秒数，必须为正数 |
| `enabledTools` / `enabled_tools` | string[] | — | 只启用匹配 glob 的工具（支持 `*`、`?`、`[]`、`**`；非法模式按字面量匹配） |
| `disabledTools` / `disabled_tools` | string[] | — | 禁用匹配 glob 的工具；exclude 优先于 include |
| `writeContracts` | object[] | — | 写合同声明：把读工具返回的对象 ID/版本与写工具的条件参数连起来。仅在全局或本机作用域的配置条目生效；字段与行为见[协作文档：写入前带上读取版本](mcp-write-outcomes.md#协作文档写入前带上读取版本) |

`oauth` 对象字段：

| 字段 | 说明 |
| --- | --- |
| `clientId` | 预注册的 client id |
| `clientSecret` | client secret；可写 `${NAME}` 或 `!command` |
| `callbackPort` | 回环回调端口，1–65535 |
| `callbackUrl` | 已注册的回调地址；必须是 `localhost`、`127.0.0.1` 或 `[::1]` 上的 http URI，且不带查询串/片段 |
| `scope` | 请求的 scope，空格分隔 |
| `clientName` | 动态注册时的 client name，非空 |
| `clientRegistration` | `dcr`（默认）或 `cimd` |
| `authServerMetadataUrl` | 代替自动发现使用的授权服务器元数据 URL；必须是 https，或回环地址上的 http |

校验规则（`kiana mcp add` 与运行时读取都会执行）：

- `url` 必须是可解析的 http/https URL。
- `headers`、`env` 必须是“字符串到字符串”的对象。
- `args` 必须是字符串数组。
- `timeout` 必须是正数；`enabled` 必须是布尔；`description` 必须是字符串。
- `exposure` / `toolExposure` 的值只能是 `codemode`、`deferred`、`direct`、`hidden`；旧别名 `codemode-deferred` 会先规范化为 `codemode`。
- `auth.provider` 必须是非空字符串；带 `auth` 的服务器要求 https，或 http + 回环主机。
- `oauth.clientRegistration` 为 `cimd` 时不能同时设置 `clientId` 或 `clientName`。
- `oauth.callbackUrl` 与 `oauth.callbackPort` 都写明端口时必须一致。
- `oauth.clientRegistration` 为 `cimd` 且设置了 `callbackUrl` 时，主机必须是 `localhost` 或 `127.0.0.1`（不能是 `[::1]`），路径必须是 `/callback`。

加载 `mcp.json` 时还会检查顶层 `autoEnableCodemode` 是否为布尔；类型错误只记一条配置错误，同一文件里的服务器条目仍会继续加载。
- `writeContracts` 由 MCP 扩展在工具列表就绪后校验：必须是数组，读/写工具必须在该服务器的 `tools/list` 中且未被过滤或隐藏，对应输入 schema 必须真的声明了对象 ID 与条件版本参数；不满足时拒绝启用该条合同，并在配置错误中给出 `writeContracts:` 开头的中文提示。字段格式与限制见[协作文档：写入前带上读取版本](mcp-write-outcomes.md#协作文档写入前带上读取版本)。

## stdio 与 Streamable HTTP

### stdio

`command`/`args` 启动一个本地子进程，JSON-RPC 通过 stdin/stdout 按行传输：

- 子进程环境不是“全量继承”，而是白名单 + 配置里的 `env`，见[沙箱与环境变量](#沙箱与环境变量)。
- 单行 JSON-RPC 消息上限为 8 MiB；stdout 不是合法协议消息时按协议错误处理。
- stderr 被捕获。连接失败时，错误信息会附带 stderr 尾部（最多 2,000 个 UTF-16 码元），`kiana mcp list` 会把它打印出来。
- 服务器通过 MCP logging 发送的通知在脱敏后追加到 `<agentDir>/mcp.log`。落盘前会遮盖能识别的凭据，包括 token、私钥及 `*_SECRET=`、`*_TOKEN=`、`*_PASSWORD=` 赋值。日志仍按 5 MiB 阈值轮转到 `mcp.log.1`。
- 进程关闭有分级超时：先尝试正常关闭，再强制终止；宿主正常退出时会清理登记的子进程组。

### Streamable HTTP

- `url` 指向 MCP 的 Streamable HTTP 端点；HTTP 传输没有本地子进程，沙箱配置对它没有意义。
- `headers` 中的 `${NAME}`/`!command` 在建立连接时解析；解析失败会让该服务器连接失败，而不是静默发送空值。
- 没有 `auth` 且没有 `Authorization` 头时，服务器可能走 OAuth；否则按配置发送请求头，或使用 Kiana provider token。
- 建立连接时，Kiana 会重试瞬时网络错误，包括没有 HTTP 状态的 fetch 错误、408、429 和除 501 外的 5xx。
- 工具调用收到会话过期的 404 时，Kiana 会重新建连并再调用一次。如果工具已经发出、收到回复前连接就关闭，Kiana 会返回断线错误。此时工具可能已经执行，手动重试前应先确认结果。
- 只读请求遇到瞬时 HTTP 错误，或其使用的旧连接因另一请求而关闭时，可以重试一次。401 会先尝试刷新 token，刷新失败后进入 `needs-auth`。

### 工具暴露（exposure）

| 值 | 行为 |
| --- | --- |
| `codemode`（默认） | 可从 codemode 脚本调用；不作为普通工具声明给模型，也不列进 codemode 描述 |
| `deferred` | 在 `tool_search` 加载前不声明给模型 |
| `direct` | 像普通工具一样声明给模型，也可从 codemode 调用 |
| `hidden` | 注册但不可达 |

注意触达工具（codemode / tool_search）的激活规则：

- 只要有启用的服务器使用 `codemode`（默认值），MCP 扩展就会自动把 `codemode` 工具加入激活集合。`mcp.json` 顶层 `autoEnableCodemode: false` 可以关闭这一自动激活，此时需要自己通过 `--tools +codemode` 或 `defaultTools` 启用。按模型默认开启与 MCP 自动激活相互独立：`autoEnableCodemode: false` 只关闭 MCP 触发的自动激活，显式 `--tools +codemode`/`defaultTools` 仍可开启；`--exclude-tools` 和普通 `--tools` 名单仍可关闭。
- 只要有启用的服务器使用 `deferred`，MCP 扩展就会自动激活 `tool_search`；这个自动激活没有对应的关闭开关。
- 因此默认的 `codemode` 服务器无需额外参数即可从 codemode 脚本调用；想让 MCP 工具直接出现在模型工具表中，才需要 `--exposure direct`（或 `toolExposure` 单独设置）。
- 旧别名 `codemode-deferred` 在配置校验时按 `codemode` 处理。

### 系统提示中的服务器摘要

内置 MCP 扩展在 `BeforeAgentStart` 通过 `systemPromptSections` 写入 `mcp_servers`。该段列出已启用、通过治理检查且配置了 `codemode` 或 `deferred` 暴露方式的服务器，包括经 `toolExposure` 配置的方式。

每台服务器占一行：`- mcp__<命名空间> (<codemode|tool_search>)[: 摘要]`。摘要取非空 `description` 的首行，缺省时取已收到的 `initialize` 响应中 instructions 的首行。已连上的服务器在服务器行下列出可经 codemode 或 `tool_search` 调用的工具，每行 `  - mcp__<服务器>__<工具>[: 一句用途]`；用途取工具 `description` 的首行，没有时取 `title`。`direct` 和 `hidden` 工具不列在此段。

工具少时同时列出全部工具名和一句用途；空间不够时先省略用途、保留全部工具名。整段放不下时从后省略整台服务器，并写 `- … N more servers; find their tools with searchTools()`；连第一台服务器的工具名都放不下时保留该服务器行、尽量列出工具名，剩下的写 `  - … N more tools; use searchTools() to find them`。每条摘要最多 250 个 UTF-16 码元，整段最多 4096 个 UTF-16 码元。纯 `direct` 或 `hidden` 服务器不出现在此段。

在 `-p`（文本与 JSON 输出）下，第一次模型请求前会等待已启用的 MCP 服务器连上，最多等 10 秒（内置扩展的 `startup_wait_ms` 选项，默认 10000）。等待期间连上的服务器，其工具和 instructions 会出现在第一次请求里；超时仍未连上的服务器会被告知模型尚未连上，任务继续执行。交互界面（TUI）只等待 `direct` 服务器，避免拖慢首屏。

服务器自己写的 instructions 不论使用哪种 exposure，都会在服务器连上后通过一条 `mcp-instructions` 自定义消息交给模型一次。之后服务器中途连上、断开、重新连上或工具列表变化时，会在之后的轮次（下一次用户请求前）通过追加的提示消息告知模型，不改写之前已发送的消息或系统提示段落。

扩展可以通过 `systemPromptSections` 设置命名段落。值为 `null` 时删除对应段落。没有符合条件的 MCP 服务器时，扩展会删除 `mcp_servers` 段落。

## OAuth

### 何时使用 OAuth

同时满足以下条件时，MCP 连接会创建 OAuth provider：

1. 配置里有 `url` 键（正常 HTTP 服务器都满足）。
2. 没有 `auth` 字段（配置校验要求 `auth` 必须是带非空 `provider` 的对象，`null` 或空对象会被拒绝）。
3. `headers` 的键里没有大小写不敏感的 `authorization`。

因此 `--bearer-token-env-var` 或手写 `Authorization` 头都会关闭该服务器的 OAuth；`auth.provider` 也会关闭 OAuth，改用 provider token。

### 登录流程

- 默认使用动态客户端注册（`dcr`）；`oauth.clientRegistration: "cimd"` 使用 Kiana 的 Client ID Metadata Document，基地址为 `KIANA_API_BASE_URL/oauth`。授权服务器必须声明支持 Client ID Metadata Documents 与公共客户端；否则会报错并提示改用 `dcr`。未配置 `KIANA_API_BASE_URL` 时 CIMD 也会失败并提示改用 `dcr`。
- 回调默认监听 `127.0.0.1` 的随机端口，路径 `/callback`；可用 `oauth.callbackPort` 或 `oauth.callbackUrl` 固定。
- 授权使用 PKCE。登录成功后凭据写入 `<agentDir>/mcp-auth.json`，键按服务器命名空间、服务器 URL 与授权服务器 issuer 区分。
- 连接时先使用存储的 access token；临近过期且有 refresh token 时刷新。跨进程刷新用锁文件互斥，锁在 `<agentDir>`；过期/中断的锁可被接管。
- 收到 401 时会先尝试刷新；`insufficient_scope` 不会靠刷新解决，需要重新登录。
- 凭据是本地 JSON 文件，没有额外加密；不要把 `mcp-auth.json` 提交到版本库或分享。

### CLI 管理与交互终端

- `kiana mcp login <server>` 适合在会话外完成授权；运行中的会话在下一轮会检测处于 `needs-auth` 服务器的凭据变化并重连。
- `kiana mcp list`、`get`、`login` 与 `logout` 是 Kiana 当前的 CLI 管理入口。在 Agent 中用 `/mcp` 查看实时状态、登录、重连或暂停服务器。
- 可通过 `kiana mcp add/remove` 管理服务器配置，通过 `permissions` settings 管理项目批准。修改启用状态后，新会话会按当前配置加载服务器。
- `kiana mcp logout <server>` 只删除该服务器的 OAuth 凭据；没有凭据也返回 0。
- 配置 `auth.provider` 后，请先用 `kiana auth status --provider <provider>` 核对渠道，再用 `/login`、`kiana auth login --provider <provider>` 或相应平台凭据配置可用的认证。`kiana mcp login` 只负责 MCP 自己的 OAuth。详见[渠道登录方式](models-and-providers.md#渠道登录方式)。

## 沙箱与环境变量

### 沙箱

标准会话在解析项目信任后为 MCP stdio 子进程提供会话级 `SandboxManager`。有效的 `sandbox.*`
设置和沙箱参数参与解析。自动模式把 `read-only` 解析为只读，把 `workspace`、`default`、
`accept-edits`、`bypass` 解析为工作区可写。可写根包括会话目录和有效配置允许的附加目录。
旧 `KIANA_SANDBOX_POLICY`、`KIANA_SANDBOX` 只在没有配置 `sandbox.*` 或选择沙箱参数时兼容。参见
[沙箱与执行隔离](sandbox.md#mcp-stdio)。

隔离策略要求可用后端时，启动失败会使 stdio 连接进入失败状态。HTTP 传输没有本地子进程。
`kiana mcp` 管理子命令提前分发，不使用会话里解析的管理器。SDK 和嵌入式宿主应显式提供符合其
隔离要求的沙箱管理器。扩展接受显式注入、可选的宿主默认管理器和兼容环境配置，缺少沙箱配置时
由宿主负责进程权限。

### 环境变量白名单

stdio 子进程默认只继承以下变量（`LC_*` 按前缀）：

| 类别 | 变量 |
| --- | --- |
| 基础 | `PATH`、`HOME`、`SHELL`、`LANG`、`TMPDIR`、`TMP`、`TEMP` |
| 代理 | `http_proxy`、`https_proxy`、`no_proxy`、`all_proxy`、`HTTP_PROXY`、`HTTPS_PROXY`、`NO_PROXY`、`ALL_PROXY` |
| 区域 | 所有 `LC_*` |

同时，名字匹配 `*_KEY`、`*_TOKEN`、`*_SECRET`、`*_PASSWORD`、`*_CREDENTIAL*` 的变量默认被剥离（比较前转大写）。配置里的 `env` 最后写入，可以覆盖白名单变量，也可以显式传入敏感变量。

因此：

- provider 的 API key 不会自动泄漏给 MCP 子进程。
- 需要额外变量时，用 `--env KEY=VALUE` 或 `mcp.json` 的 `env` 显式列出。
- 如果命令在子进程里找不到（`spawn ... ENOENT`），先检查它依赖的变量或可执行文件路径是否在 `PATH` 内。

`env`、`headers`、`oauth.clientSecret` 的值支持 `${NAME}`（也支持 `$NAME`）与 `!command` 占位。环境变量模板每次读取，变量缺失或为空时解析失败。`!command` 子进程也先清空继承环境，再填入同一白名单。其 stdout 去掉首尾空白后作为值，空输出视为失败。解析失败时错误中的命令显示为 `<command>`。

## 会话内使用

### 工具名

MCP 工具注册为 `mcp__<server>__<tool>`：

- 非 `[A-Za-z0-9_]` 字符会变成 `_`，因此服务器 `my-server` 的工具名是 `mcp__my_server__<tool>`。`--tools`/`--exclude-tools` 里要使用清洗后的名字。
- 名字超过 64 个字符，或与已有工具名冲突时，截断并追加 8 位哈希后缀。
- 至少一个未 `hidden` 的服务器提供 resources 时，还会注册 `list_mcp_resources`、`list_mcp_resource_templates`、`read_mcp_resource` 三个资源工具。

### prompt 命令

服务器提供的 MCP prompt 在 Kiana 会话的命令解析器中注册为 `/mcp__<server>__<prompt>`，参数支持 `name=value` 与位置参数；必填参数缺失、未知参数或参数过多都会报可读错误。在交互会话中用 `Ctrl+P` 查看实际注册的命令。未列出的命令请通过提供该解析能力的 CLI 或嵌入宿主使用。

### 工具选择与过滤

| 选项 | 对 MCP 工具的影响 |
| --- | --- |
| 默认 | 按服务器 `exposure` 决定是否声明给模型 |
| `--tools` 普通名单 | 不按 MCP 注册表过滤（除非名单里出现 `mcp__` 开头的条目）；但名单会排除未列出的非 MCP 扩展工具。要让默认 `codemode` 服务器可用，名单里需要同时包含 `codemode`（`deferred` 需要 `tool_search`）；`direct` 工具也要被名单收录或另行激活 |
| `--tools +name/-name` | 只增删默认名单里的工具，不会自动关闭 MCP |
| `--exclude-tools` | 对所有工具生效，包括 MCP 工具 |
| `--no-tools` | 关闭所有工具，包括 MCP |
| `--no-builtin-tools` | 只关内建工具；MCP 工具仍按 exposure 规则存在 |
| `--no-mcp` | 不连接任何 MCP 服务器，不暴露 MCP 工具 |
| `--no-extensions` | 关闭扩展发现与内置扩展，包括 MCP（`--no-mcp` 只关 MCP）；显式 `-e` 加载的扩展仍会运行 |

### 工具定义刷新与结果校验

调用 MCP 工具前会核对当前连接的输入与返回约定。服务器通过 `notifications/tools/list_changed` 更新参数或 `outputSchema` 后，刷新前取得的旧工具定义会在派发前被拒绝，需要按新定义重新准备调用；已经发出的调用仍按派发时那一版定义校验结果。新定义返回的类型确实不符合自己的 `outputSchema` 时仍会报校验失败；只修改工具说明、schema 标题/描述或 JSON 键序不会触发。未声明 `outputSchema` 时保持 `not_checked`。写工具不会为了修正校验而自动重放。

### 结果形态

- MCP 工具文本结果超过 20 KiB 时保留首尾、切掉中间，全文写入模型可读的临时文件。
- `structuredContent` 给 codemode 等程序化调用者，内容是服务器返回结果的 JSON（去掉 `_meta`），不截断。
- 图片块原样保留；其它二进制资源会存到临时文件，并通过资源链接提示用 `read_mcp_resource` 读取。
- 服务器返回 `isError` 且没有任何文本时，会补一条 `MCP tool <server>/<tool> returned an error`。

## 限制与排查

| 现象 | 检查与处理 |
| --- | --- |
| `list` 显示 `failed`，错误后带一段 stderr | 错误文本已附带 stderr 尾部；检查启动命令、参数、`cwd`、依赖与 `env` |
| `spawn ... ENOENT` | 子进程的 `PATH` 中找不到命令；用绝对路径，或确保 `PATH` 在默认白名单内 |
| `list` 显示 `needs-auth` | OAuth 服务器运行 `kiana mcp login <server>`；配置了 `auth.provider` 的服务器运行 `kiana auth login --provider <provider>`。同时确认配置里没有多余的 `Authorization` 头 |
| `login` 报 `does not use OAuth` | 该服务器有 `auth` 或 `Authorization` 头；`auth.provider` 使用 `kiana auth login --provider <provider>`，`Authorization` 服务器不需要 OAuth 登录 |
| 登录超时 | 默认 300 秒；浏览器无法访问回环回调地址、回调端口被占用或授权未完成都会超时 |
| 回调端口报 `EADDRINUSE` | 换 `oauth.callbackPort`，或去掉固定端口让系统分配 |
| 项目服务器被忽略 | 项目未受信任。用 `--approve` 信任本次运行，或在普通交互启动时通过项目信任选择器保存决定；在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源 |
| 项目服务器等待审批 | 在 Agent 终端打开 `/mcp` 核对并批准。若服务器被本机设置拒绝，请检查 `permissions.disabledMcpjsonServers` |
| 服务器显示 `blocked by policy` | 查看 `mcp list` 中的规则标签和冲突诊断 |
| `config error: server "..." ...` | JSON 形状或字段校验失败；按本页“校验规则”修正 |
| MCP 工具调用报 `has been updated` | 服务器通过 `notifications/tools/list_changed` 更新了参数或返回约定；按刷新后的工具定义重新准备调用，不要自动重放写操作 |
| 写入被拦截，提示缺少或过期的读取回执 | 先用合同声明的读工具读取该对象；冲突后自动重读失败或写入结果未知都会让旧回执过期。检查读工具是否可用、结果是否带版本 |
| 写入冲突后提示重读失败 | 旧写入未重发，旧回执已过期；修复读工具或等其可用后重新读取对象，再基于新版本重新起草并确认 |
| 配置错误里有 `writeContracts:` | 按本页“校验规则”和[协作文档：写入前带上读取版本](mcp-write-outcomes.md#协作文档写入前带上读取版本)修正合同；不满足条件的合同不会启用，也不会把写工具标成已防覆盖 |
| MCP 工具不出现在模型工具表 | `codemode` 服务器的工具本来就不直接声明，要经 codemode 脚本调用；`autoEnableCodemode: false` 时还要手动启用 `codemode`。要直接声明给模型，改用 `--exposure direct`；`deferred` 工具由 `tool_search` 按需加载 |
| MCP 工具被过滤 | 检查 `--exclude-tools`、`--no-tools`；使用普通 `--tools` 名单时确认 `codemode`/`tool_search` 也在名单里，并检查名单中是否出现了 `mcp__` 条目 |
| 服务器连接被沙箱拒绝 | 后端不可用会 fail-closed；安装 bubblewrap，或显式设置 `KIANA_SANDBOX=none`（仅在你接受无沙箱时） |
| `mcp.log` 很大 | 服务器 logging 通知持续写入；超过 5 MiB 会轮转到 `mcp.log.1`，可定期清理 |
| `mcp-auth.json` 解析失败 | 凭据文件损坏时不会当作空表；修复/删除该文件后重新登录 |
| `add` 只打印帮助、不写文件 | 给服务器传的 `--help` 或 `-h` 应放在 `--` 之后 |
| `list` 很慢 | 已启用且通过治理检查的服务器会真实连接，不可达服务器可能等到超时。可用 `get` 查看单台服务器的配置和治理状态 |

当前实现边界：

- 只验证 Linux x86_64；macOS/Windows 未构建、未实测。
- 旧版 SSE 传输不支持；只支持 stdio 与 Streamable HTTP。
- `kiana mcp list/login/logout` 不安装会话级默认沙箱，只认 `KIANA_SANDBOX_POLICY`（见上文）。
- `mcp-auth.json` 是本地明文 JSON，没有系统密钥链集成。
- 需要 provider token 的服务器应写在用户或本机私有配置中。
- 沙箱错误路径（如 `backendUnavailable`）在 MCP 侧表现为连接失败文本，没有独立的错误码字段。

## 相关页面

- [内置工具](tools.md)：`--tools`、`--exclude-tools`、`--no-tools` 的完整工具选择规则。
- [权限与审批](permissions.md)：MCP 工具属于 `mcp` 动作类别，默认模式下需要审批。
- [沙箱](sandbox.md)：bubblewrap / Landlock 后端、策略与 fail-closed 行为。
- [配置与设置](settings.md)：`KIANA_CODING_AGENT_DIR`、项目信任与 settings 分层。
- [交互模式（TUI）](interactive-mode.md)介绍当前会话操作。可在 Agent 标签用 `/mcp` 管理和登录服务器，也可以在终端用 `kiana mcp` 管理配置和登录。
- [MCP 写入结果与读回](mcp-write-outcomes.md)：`kianaEffects`、`writeContracts`、读取回执、冲突差异与重确认。
- [CLI 参考](cli.md)：`--no-mcp`、`--no-extensions` 等启动选项。
- [CLI 参考](cli.md#kiana-import)：`kiana import` 可把其他工具的 MCP 连接导入为 Kiana 的 `mcp.json`。
