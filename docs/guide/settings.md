# 设置（settings）

本页讲什么：kiana 的设置文件放在哪里、多个文件如何叠加、怎样修改设置、`/settings` 面板能改什么，以及常用设置键的完整参考。所有键都来自当前代码的 settings schema 与运行期读取路径。

## 快速开始

最常用的三种改法：

```bash
# 1. 在交互界面里打开设置面板
#    输入 /settings，回车

# 2. 直接编辑用户设置文件
$EDITOR ~/.kiana/agent/settings.json

# 3. 修改普通设置后，在交互界面输入 /reload
#    修改 permissions、hooks、env 或回答语言后，输入 /new 或重启 kiana
```

一个最小的用户设置示例：

```json
{
  "defaultProvider": "openai",
  "defaultModel": "gpt-4o-mini",
  "defaultThinkingLevel": "medium",
  "theme": "system",
  "tuiMode": "regular",
  "compaction": {
    "enabled": true,
    "reserveTokens": 16384
  },
  "permissions": {
    "mode": "default"
  }
}
```

注意：

- 设置文件是严格 JSON，不支持注释和尾逗号。
- 文件内容应为 JSON 对象；顶层数组虽然会被按“下标键对象”展开，但不建议使用。
- 不带子命令的 `kiana config` 打开资源启用与禁用界面。编辑设置可以使用 `/settings` 或直接修改文件。

`--remote <ssh-location>` 在启动时选择执行文件和 shell 工具的 SSH 工作区。
`--remote-cwd` 可覆盖 SSH 地址中的目录。会话和模型请求仍由本机进程管理。
参见[远端执行守护进程](../../crates/kiana-env/README.md)。

## 设置文件与优先级

用户可编辑的设置文件有三个：

| 文件 | 路径 | 用途 | 生效条件 |
| --- | --- | --- | --- |
| 用户（全局）设置 | `~/.kiana/agent/settings.json` | 个人偏好，作用于所有项目 | 默认读取；`KIANA_CODING_AGENT_DIR` 可改配置目录 |
| 项目设置 | `<项目>/.kiana/settings.json` | 项目共享配置，通常提交到仓库 | 仅在项目受信任时读取 |
| 项目本地设置 | `<项目>/.kiana/settings.local.json` | 机器本地配置，通常加入 `.gitignore` | 仅在项目受信任时读取，可覆盖项目的主题、默认模型、规则和其他设置 |

`<agentDir>` 默认为 `~/.kiana/agent`，可用环境变量 `KIANA_CODING_AGENT_DIR` 覆盖。

### 层序与唯一真源

叠加规则：

1. **用户 → 项目**：同一个键以项目值为准。
2. **嵌套对象递归合并**：例如用户设置 `compaction.enabled`，项目只设置 `compaction.reserveTokens`，两者都会生效。
3. **普通数组整体替换**。高层数组替换低层数组。权限规则、部分资源列表等跨层合并并去重。纯 `+name` / `-name` 的 `defaultTools` 列表在继承列表上增删工具。
4. **项目本地覆盖项目设置**。受信项目的 Local 层参与全部设置的合并，包括 `theme` 和 `defaultModel` 等类型化键。
5. **对象字段的 `null` 等同于本层缺省**。低层已有的值继续生效。
6. **命令行 flag 参与内存指纹但不写回**。通过 `--settings`、`--config-json` 和 `--config` 提供的设置进入 `CliFlag` 层，参与本次运行的配置指纹。专用选项（如 `--model`、`--permission-mode`）在对应功能中优先于同键的通用配置覆盖。

此外还存在系统/管理员层文件（不是日常编辑的三个文件）：

| 路径 | 说明 |
| --- | --- |
| `/etc/kiana/settings.json` | 主机级配置 |
| `/etc/kiana/managed-settings.json` | 管理员下发的托管配置 |
| `/etc/kiana/enterprise-settings.json` | 企业策略配置 |

下面的顺序由低优先级到高优先级。

```text
Builtin (0) < EnvDefault (5) < System (10) < Managed (20) < Enterprise (30)
  < User (40) < Project (50) < Local (60) < Profile (65) < CliFlag (70) < Session (80)
```

`EnvDefault` 是进程环境提供的内存默认层。`Profile`、`CliFlag` 和 `Session` 也是内存层。策略键（`allowManagedPermissionRulesOnly`、`allowManagedHooksOnly`、`disableBypassPermissionsMode`、`allowedMcpServers`、`deniedMcpServers`）在合并后由管理员层强制生效，后续层无法放宽。Windows 上系统与管理员文件位于 `%ProgramData%\kiana\`。

`SettingsManager` 将各层解析成同一份有效配置（`MergedConfig`）。普通设置的类型化视图和会话初始化时使用的权限、hooks、工作区根目录均来自该配置。逐项来源记录可用于查看生效值来自哪一层，配置指纹也纳入内置默认值。`$schema` 和 `settingsVersion` 保存在各自的文件中。合并后的 `profiles` 按名称保留配置档，选中的配置档形成独立的 `Profile` 层。

### 单次运行覆盖和 `--no-config`

`--settings`、`--config-json` 和 `--config` 按命令行出现顺序应用到同一个 `CliFlag` 层。同一标量键以最后一次赋值为准。去掉对应 flag 即可撤销覆盖，已有设置和会话无需迁移。语法见 [CLI 参考](cli.md#单次运行配置)。

`--no-config` 从启动阶段起跳过 User、Project、Local 文件，并把设置管理器设为只读。内置默认值、进程环境默认值、System、Managed、Enterprise 和显式 CLI 覆盖仍可生效。只在被跳过层中定义的 profile 无法选择。写入设置时会报 `settings are read-only (--no-config)`。

### Profiles

在设置文件的 `profiles` 对象中定义可按名称启用的设置组合。

```json
{
  "profiles": {
    "base": { "theme": "dark" },
    "ci": { "extends": "base", "defaultModel": "gpt-4o-mini" }
  }
}
```

用 `kiana --profile ci` 或 `KIANA_PROFILE=ci kiana` 选择。两者同时设置时，`--profile` 优先。空的 `KIANA_PROFILE` 视为未设置。未知 `--profile` 名称会以 `Error: unknown profile "nope"` 退出，未知的 `KIANA_PROFILE` 名称只提示一次 `Warning: unknown profile "nope" (from KIANA_PROFILE)` 并继续。

同名 profile 以最高来源层的完整定义为准。启用后的设置层位是 `Local < Profile < CliFlag`，管理员策略仍然生效。Profile 的信任跟随定义层（`defined_in`）。项目受信时，Project 和 Local 中的 profile 才可选，这两个层直接声明的普通设置也会参与合并。

`extends` 接受单个名称或名称数组。按照数组顺序合并父 profile，后面的父级优先，最后合并所选 profile 自身。从所选 profile 起最多八层。继承失败时，错误会显示对应的名称或完整链。

- `profile extends cycle: a -> b -> a`
- `profile extends depth exceeds 8: a -> b -> c -> d -> e -> f -> g -> h -> i`
- `profile extends unknown profile: "x" (from "y")`

Profile 内的 `profiles`、`$schema` 和 `settingsVersion` 会被忽略，每个键产生一条 `profile-forbidden-key` 警告。`extends` 在解析继承时消费。

回滚时去掉 `--profile`、清除 `KIANA_PROFILE`，或删除相应的 `profiles` 成员。已有设置和会话无需迁移。

## 如何编辑

### `/settings` 面板

在交互界面输入 `/settings` 打开设置面板：

- 面板只读取一次当前值；打开期间外部修改不会自动刷新。
- 多数面板项写入用户设置文件（默认 `~/.kiana/agent/settings.json`）。切换界面语言时，若受信项目已覆盖 `ui.locale`，则更新该项目的 `.kiana/settings.json`。
- 多数修改立即作用于当前会话；少数（如 `collapseChangelog`、`enableInstallTelemetry`、`quietStartup`）在下一次读取时生效。
- 面板支持按标签模糊搜索（只过滤标签，不搜索描述），一次显示 10 行。

| 按键 | 作用 |
| --- | --- |
| `Up` / `Down` | 移动选中项 |
| `Enter` / `Space` | 循环切换取值，或打开子菜单 |
| 直接输入字符 | 输入搜索词（搜索框为空时，`Space` 仍是切换取值） |
| `Esc` | 关闭子菜单或整个面板 |

### 直接编辑文件

- 用户设置：`~/.kiana/agent/settings.json`。
- 项目设置：`<项目>/.kiana/settings.json`（需要项目受信；kiana 内部的写入路径会做信任检查）。
- 项目本地：`<项目>/.kiana/settings.local.json`（需要项目受信；高于项目设置）。

编辑后：

- 在交互界面执行 `/reload` 会重新读取设置文件，包括受信项目的 `settings.local.json`，并重载键位文件。
- 文件中的权限设置、hooks、会话 `env` 和模型回答语言在构建会话时装配。修改后可用 `/new` 新建会话，或重启 Kiana。
- 如果文件不是合法 JSON，该作用域会保留上一次的值（首次启动则使用默认值），加载错误会被记录，不会阻止会话启动。

### 写入行为

- 保存时以原子方式替换文件，按修改项更新内容，保留其他字段和未知键。若磁盘内容在读取后发生变化，写入会报告冲突。
- 设置管理器在项目未受信时拒绝保存项目设置与项目本地设置，错误文案为 `Project is not trusted; refusing to write project settings`。
- 权限审批里的 `Always allow (this machine)` 会向 `settings.local.json` 的 `permissions.rules` 追加规则；`Always allow (this project)` 会向项目 `settings.json` 追加规则（两者都要求项目受信）。`Always allow (this session)` 只记在内存里。

### settingsVersion 与迁移/回滚

`settingsVersion` 缺省时按版本 0 读取，当前版本为 1。读取旧对象时，Kiana 在内存中处理[弃用键](#弃用键)、移除顶层 `null` 字段，并补上版本号。

CLI 首次启动交互式会话时自动尝试迁移 User 和受信项目的 Local 文件。Project 文件可在下一次保存该作用域的设置时随写入升级。普通读取、`/reload`、`doctor`、非交互模式和 SDK 会话创建只在内存中迁移。用户、项目或项目本地文件的版本较新时，已有设置仍可读取，该文件进入只读状态。管理员配置版本较新时会阻止会话创建。

自动迁移写回前在设置文件旁备份原始字节，文件名形如 `settings.json.bak.v0.20261127T120000123Z`。后缀包含旧版本和精确到毫秒的 UTC 时间，同毫秒重名时追加 `-1`、`-2` 等编号。每个文件最多保留 3 份版本备份。自动迁移写回和回滚会在 `<agentDir>/audit/config.jsonl` 追加操作记录。

```text
kiana config backups --scope user|project|local
kiana config rollback --scope user|project|local [--to <version>] [--force]
```

例如，用 `kiana config backups --scope user` 查看用户设置的备份，每个备份输出一行 JSON，包含 `version`、`path`、`createdAt` 和 `sha256`。用 `kiana config rollback --scope user --to 0` 按原始字节恢复版本 0 的最新备份。省略 `--to` 会选择该作用域的最新备份。

| 退出码 | 含义 |
| --- | --- |
| `0` | 成功，或显示 `--help` |
| `1` | 文件操作或其他运行错误 |
| `2` | 回滚冲突，输出预期和实际的 SHA-256 或相应的缺失提示 |
| `3` | 参数错误、作用域不支持（例如 `auth`）或没有匹配的备份 |

回滚会用迁移审计记录里的 SHA-256 核对当前文件。确认要覆盖冲突时可加 `--force`，当前文件的字节也会保留为备份。回滚后，在已打开的会话中按上文的生效时机重载设置。再次启动交互式会话时，符合自动迁移条件的旧文件会重新升级。

### `$schema` 与编辑器补全

将仓库内的 [`schemas/settings.schema.json`](../../schemas/settings.schema.json) 复制到设置文件旁，并在支持 JSON Schema 的编辑器中打开设置文件。

```json
{
  "$schema": "./settings.schema.json",
  "theme": "system"
}
```

编辑器可使用该文件补全字段和枚举值、显示说明并检查类型。Schema 中的 `default` 来自 Kiana 的静态内置默认值。进程环境和各设置层可在运行时改变生效值。JSON Schema 允许自定义顶层键，管理员文件的运行时诊断采用严格规则。

## `/settings` 面板能改什么

面板项与其对应设置如下。面板项名称按界面英文标签列出。

### 模型、会话与请求

| 面板项 | 设置键 | 可选值 |
| --- | --- | --- |
| Auto-compact | `compaction.enabled` | `true` / `false` |
| Automatic retry | `retry.enabled` | `true` / `false` |
| Skip branch summary prompt | `branchSummary.skipPrompt` | `true` / `false` |
| Steering mode | `steeringMode` | `one-at-a-time` / `all` |
| Follow-up mode | `followUpMode` | `one-at-a-time` / `all` |
| Transport | `transport` | `sse` / `websocket` / `websocket-cached` / `auto` |
| Session share destination | `sessionShareDestination` | `auto` / `gist` / `radius` |
| HTTP idle timeout | `httpIdleTimeoutMs` | `30 sec` / `1 min` / `2 min` / `5 min` / `disabled` |
| Cache warming | `cacheWarming` | `off` / `streaming` / `idle` |
| Hide thinking | `hideThinkingBlock` | `true` / `false` |
| Default thinking level per model | `modelThinkingLevels` | 子菜单：为单个模型设置或清除覆盖等级 |
| Skill commands | `enableSkillCommands` | `true` / `false` |

### 终端与显示

| 面板项 | 设置键 | 可选值 |
| --- | --- | --- |
| Show images | `terminal.showImages` | `true` / `false`；仅当终端支持图片时出现 |
| Image width | `terminal.imageWidthCells` | `60` / `80` / `120`；仅当终端支持图片时出现 |
| Auto-resize images | `images.autoResize` | `true` / `false` |
| Block images | `images.blockImages` | `true` / `false` |
| Mermaid diagrams | `markdown.mermaid` | `off` / `final` / `streaming` |
| TUI mode | `tuiMode` | `regular`（默认） / `fullscreen` |
| Fullscreen exit output | `fullscreenExitOutput` | `transcript` / `resume-hint` |
| Fullscreen scrollbar | `fullscreenScrollbar` | `auto` / `always` / `hidden` |
| Fullscreen copy on select | `fullscreenCopyOnSelect` | `true` / `false` |
| Fullscreen wheel scrolling | `fullscreenWheelScrollLines` | `auto` / `1` / `2` / `3` / `5` / `10`（当前值不在列表时会追加显示） |
| Theme | `theme` | 已发现主题 + `automatic`（分别选择浅色/深色主题） |
| Language | `ui.locale` | `English` / `简体中文`，切换后即时刷新面板和主界面 |
| Show hardware cursor | `showHardwareCursor` | `true` / `false` |
| Editor padding | `editorPaddingX` | `0` / `1` / `2` / `3` |
| Output padding | `outputPad` | `0` / `1` |
| Autocomplete max items | `autocompleteMaxVisible` | `3` / `5` / `7` / `10` / `15` / `20` |
| Clear on shrink | `terminal.clearOnShrink` | `true` / `false` |
| Terminal progress | `terminal.showTerminalProgress` | `true` / `false` |
| Desktop notifications | `notifications.enabled` | `true` / `false` |

标准快捷键为 `Alt+B` 打开 Inspector Drawer，`Alt+W` 切换抽屉焦点，`Alt+K` 打开命令面板，
`Alt+O` 展开 ExecCell，`Alt+S` 实时纠偏。见 [TUI 驾驶舱](interactive-mode.md#tui-透明驾驶舱glass-box-cockpit)。
使用 `/fleet` 查看集群与派发任务，`/workflow` 管理工作流，`/charter` 查看和选择角色授权书。

### 启动与行为

| 面板项 | 设置键 | 可选值 |
| --- | --- | --- |
| Shell path | `shell.path` | 新会话中 Bash 工具的可执行文件路径，留空恢复默认 |
| Bash command prefix | `shellCommandPrefix` | 新会话的 Bash 命令前缀，留空清除 |
| External editor | `externalEditor` | `Ctrl+G` 调用的编辑器命令，留空恢复默认 |
| Cache miss notices | `showCacheMissNotices` | `true` / `false` |
| Collapse changelog | `collapseChangelog` | `true` / `false` |
| Quiet startup | `quietStartup` | `true` / `header` / `false` |
| Anonymous usage analytics | `enableAnalytics` | `true` / `false` |
| Install telemetry | `enableInstallTelemetry` | `true` / `false`（默认） |
| Default project trust | `defaultProjectTrust` | `Ask` / `Always trust` / `Never trust` |
| Double-escape action | `doubleEscapeAction` | `tree` / `fork` / `none`。WP14 接线后增加 `rewind` |
| Tree filter mode | `treeFilterMode` | `default` / `no-tools` / `user-only` / `labeled-only` / `all` |
| Warnings | `warnings` | 子菜单：`Anthropic extra usage` 开关 |

要同时保存默认模型和该模型的思考强度，打开 `/model`（或在编辑器按 `Ctrl+L`），选好模型和档位后按 `Ctrl+S`。只需修改或清除某个模型的默认强度时，使用上表的 **Default thinking level per model**。

## 顶层键参考

下表“已知默认”列出各设置的默认行为。`—` 表示该键缺省时由读取方决定行为。编辑器使用的 JSON Schema 还收录兼容键 `queueMode` 和 `websockets`、版本元数据、管理员策略键，以及下文的 `permissions`、`hooks`、`cron` 和 `continuity`。

### 模型与思考

| 键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `defaultProvider` | string | — | 默认 provider；与 `defaultModel` 配对使用 |
| `defaultModel` | string | — | 默认模型 ID；`/model` 选择器按 `Ctrl+S` 可写入 |
| `defaultThinkingLevel` | `off` / `minimal` / `low` / `medium` / `high` / `xhigh` / `max` | — | 全局默认思考等级 |
| `modelThinkingLevels` | record<string, 同上枚举> | — | 按模型覆盖思考等级；键为精确的 `provider/id`，不做 glob |
| `enabledModels` | string[] | — | `Ctrl+P` / `/scoped-models` 使用的模型 pattern 列表；可用 glob 与模糊匹配 |
| `thinkingBudgets` | object | — | 各思考等级的 token 预算，见下表 |
| `alwaysThinkingEnabled` | bool | `true` | `false` 将隐式默认思考等级设为 `off`，必需推理的模型使用所支持的最低档。显式思考等级或正数预算优先 |
| `fallbackModels` | string[] | `[]` | 按顺序尝试的 `provider/model` 引用，连续 3 次过载后进入候选链。CLI 可用 `--fallback-model` 全量覆盖 |
| `fastMode` | bool | `false` | 为支持快速模式的模型请求更快的服务档位 |
| `fastModePerSessionOptIn` | bool | `false` | 为 `true` 时，新会话需要显式启用快速模式 |
| `textVerbosity` | `low` / `medium` / `high` | 未设置 | 支持的 Responses 模型可通过该键设置输出详细程度，缺省按模型及适配器默认值决定 |

### 会话、上下文与网络

| 键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `transport` | `auto` / `sse` / `websocket` / `websocket-cached` | `auto` | 支持多种传输的 provider 的首选传输方式 |
| `output_language` | string | `auto` | 模型回答语言。`auto` 跟随用户当前输入 |
| `sessionShareDestination` | `auto` / `gist` / `radius` | `auto` | `/share` 的上传目标；`auto` 优先 Radius，否则 GitHub Gist |
| `steeringMode` | `all` / `one-at-a-time` | `one-at-a-time` | 流式回复中 Steering 队列的取用方式 |
| `followUpMode` | `all` / `one-at-a-time` | `one-at-a-time` | Follow-up 队列的取用方式 |
| `compaction` | object | 见下表 | 自动上下文压缩 |
| `branchSummary` | object | 见下表 | 切换分支时的摘要 |
| `retry` | object | 见下表 | 请求重试与 provider 超时 |
| `sessionDir` | string | — | 会话存储目录；优先级 `--session-dir` > `KIANA_CODING_AGENT_SESSION_DIR` > `sessionDir` > 默认目录 |
| `sessionRetention` | object | 见下表 | 会话文件清理策略 |
| `cacheWarming` | `off` / `streaming` / `idle` | `off` | 缓存预热策略 |
| `httpProxy` | string | — | HTTP/HTTPS 代理地址；启动时从全局设置读取 |
| `httpIdleTimeoutMs` | number 或 `"disabled"` | `300000`（5 分钟） | 等待响应头/响应体的最大空闲间隔；`disabled` 表示不限制 |
| `websocketConnectTimeoutMs` | number 或 `"disabled"` | — | WebSocket 连接超时；`disabled` 表示不限制 |
| `http` | object | 见下表 | HTTP 的额外 CA 与 mTLS 客户端身份 |
| `credentials` | object | 见下表 | provider 凭据存储 |
| `memory` | bool 或 object | 见下表 | 会话记忆、用途范围、限额与写入审批 |

### 界面与终端

| 键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `theme` | string | — | 主题名，或 `light/dark` 自动形式；未设置时主题控制器使用 `system` |
| `tuiMode` | `regular` / `fullscreen` | `regular` | 交互界面布局。启动时优先采用显式 `--tui-mode`，其次是读屏模式的 `regular`，再采用此设置 |
| `fullscreenExitOutput` | `transcript` / `resume-hint` | `transcript` | 退出全屏时是否把 transcript 重绘到主屏；恢复提示在任何正常退出都会打印 |
| `fullscreenScrollbar` | `auto` / `always` / `hidden` | `auto` | 全屏滚动条 |
| `fullscreenCopyOnSelect` | bool | `true` | 全屏下选中即复制 |
| `fullscreenWheelScrollLines` | number 或 `"auto"` | `auto` | 滚轮每格滚动行数 |
| `hideThinkingBlock` | bool | `false` | 隐藏 assistant 的 thinking 块 |
| `showCacheMissNotices` | bool | `false` | 在 transcript 中显示 cache 成本与 provider 恢复诊断 |
| `quietStartup` | bool 或 `"header"` | `false` | 关闭启动期详细输出；`header` 只保留启动 header |
| `collapseChangelog` | bool | `false` | 更新后显示精简 changelog |
| `terminal` | object | 见下表 | 终端显示能力与图片设置 |
| `images` | object | 见下表 | 图片发送行为 |
| `ui` | object | 见下表 | 界面语言和粘贴折叠 |
| `workbench` | object | 见下表 | Work 工作台开关和只读模式 |
| `diff` | object | 见下表 | 差异渲染 |
| `statusLine` | object | 见下表 | 附加页脚状态栏 |
| `terminalTitle` | object | 见下表 | 终端标题 |
| `accessibility` | object | 见下表 | 线性阅读模式 |
| `notifications` | object | 见下表 | 桌面通知开关 |
| `markdown` | object | 见下表 | Markdown 渲染 |
| `warnings` | object | 见下表 | 单项警告开关 |
| `editorPaddingX` | number | `0` | 编辑器水平内边距（面板可选 0–3） |
| `outputPad` | number | `1` | 消息、工具输出与命令输出的水平内边距 |
| `autocompleteMaxVisible` | number | `5` | 自动补全下拉最多可见项 |
| `showHardwareCursor` | bool | `false` | 使用终端硬件光标；`KIANA_HARDWARE_CURSOR=1` 可作为回退 |
| `doubleEscapeAction` | `fork` / `tree` / `rewind` / `none` | `tree` | 空编辑器连按两次 `Esc` 的动作。设置 `"doubleEscapeAction": "rewind"` 可在 WP14 TUI 路由接入后打开回退选择器 |
| `treeFilterMode` | `default` / `no-tools` / `user-only` / `labeled-only` / `all` | `default` | 打开 `/tree` 时的默认过滤 |

### 启动、Shell 与统计

| 键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `externalEditor` | string | — | `Ctrl+G` 使用的外部编辑器命令；空时依次回退 `VISUAL`、`EDITOR`、`nano`（Windows 为 `notepad`） |
| `shell` | object | 见说明 | Shell 路径、命令前缀、login 模式、跨命令 cwd、超时、输出上限与快照 |
| `background` | object | `maxConcurrency: 8`，`retentionMs: 604800000` | 后台任务并发上限及终态保留时间（毫秒）。`retentionMs: 0` 表示不保留 |
| `npmCommand` | string[] | — | 包管理使用的 npm 命令 argv 覆盖 |
| `defaultProjectTrust` | `ask` / `always` / `never` | `ask` | 没有扩展或已保存决定时的项目信任策略 |
| `enableInstallTelemetry` | bool | `false` | 安装或更新后的匿名版本上报，可由 `KIANA_TELEMETRY` 覆盖 |
| `enableAnalytics` | bool | `false` | 使用统计开关；开启且缺少 `trackingId` 时会生成一个 |
| `trackingId` | string | — | 统计 ID |
| `deviceId` | string | — | 设备 ID；需要时自动生成 |
| `lastChangelogVersion` | string | — | 上次已读的 changelog 版本，用于判断新条目 |

`shell.path` 非空时展开 `~`。默认启用 `shell.persistCwd` 与 `shell.snapshot.enabled`，`shell.login` 默认关闭。`shell.defaultTimeoutMs` 为 `120000`，`shell.maxTimeoutMs` 为 `600000`，`shell.maxOutputChars` 为 `30000`。快照默认存放在 `<agentDir>/shell-snapshots`，`shell.snapshot.timeoutMs` 为 `10000`。 [Shell 运行时](../shell-runtime.md)

### 资源、工具与 codemode

| 键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `packages` | `(string 或 object)[]` | — | 已安装的包；对象形式支持 `source`、`autoload`、`extensions`、`skills`、`prompts`、`themes` |
| `extensions` | string[] | — | 额外扩展文件或目录 |
| `skills` | string[] | — | 额外 skills 文件或目录 |
| `prompts` | string[] | — | 额外 prompt template 文件或目录 |
| `themes` | string[] | — | 额外主题文件或目录 |
| `enableSkillCommands` | bool | `true` | 把 skills 注册为 `/skill:<name>` 命令 |
| `defaultTools` | string[] | — | 默认工具选择。纯工具名列表替换内置默认（`read`、`bash`、`edit`、`write`、`grep`、`find`、`ls`）；纯 `+name` / `-name` 列表在继承列表上增删 |
| `tools` | object | 见下表 | 内建工具的单项配置 |
| `web` | object | 见下表 | 网页抓取与搜索设置 |
| `sandbox` | object | 见下表 | 操作系统沙箱模式、后端、文件系统与网络 |
| `codemode` | object | 见下表 | codemode 工具描述与内联预算 |
| `instructions` | object | 见下表 | 项目指令的加载与提示视图 |

### 沙箱

| 键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `sandbox.mode` | `auto` / `read-only` / `workspace-write` / `danger-full-access` | `auto` | `auto` 根据调用类型、权限模式和兼容环境变量解析 |
| `sandbox.backend` | `auto` / `bubblewrap` / `landlock` / `seatbelt` / `none` | `auto` | 选择平台后端，`none` 请求关闭操作系统沙箱 |
| `sandbox.bwrapPath` | string 或 null | 未设置 | bubblewrap 可执行文件路径 |
| `sandbox.filesystem.writableRoots` | string[] | `[]` | 追加现有可写目录，使用绝对路径。会话工作区仍由策略决定 |
| `sandbox.filesystem.readOnlySubpaths` | string[] | `[]` | 在可写根内保持只读的子路径 |
| `sandbox.filesystem.protectDefaults` | bool | `true` | 保留默认敏感路径保护，支持范围由后端决定 |
| `sandbox.network.enabled` | bool | `false` | 允许受管子进程使用网络 |

本次运行可用 `--sandbox`、`--sandbox-backend` 或 `--no-sandbox` 覆盖。
[凭据与执行安全](security.md#执行边界)

### 持久记忆

`memory: true` 启用记忆，`memory: false` 关闭记忆。对象形式可设置以下各项。没有 `memory` 键时，
`KIANA_MEMORY` 和 `KIANA_MEMORY_AUTO_EXTRACT` 分别提供启用和自动提取的缺省值，两者默认关闭。启用状态由显式 SDK 接线选项、`--memory` / `--no-memory`、合并设置、环境变量依次决定。

| 键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `memory.enabled` | bool | 对象内为 `true` | 控制会话记忆是否启用 |
| `memory.autoExtract` | bool | `false` | 启用后台自动提取 |
| `memory.root` | string | `<cwd>/.kiana/memory` | 项目记忆根 |
| `memory.userRoot` | string | `~/.kiana/memory` | 用户记忆根 |
| `memory.scopes.user` | bool | `true` | 启用用户范围 |
| `memory.scopes.project` | bool | `true` | 项目范围常开，传 `false` 时会报告诊断 |
| `memory.limits.maxIndexLines` | integer | `200` | 索引行数上限，范围 1–2,000 |
| `memory.limits.maxIndexBytes` | integer | `25000` | 索引字节上限，范围 1,024–1,000,000 |
| `memory.limits.maxTotalBytes` | integer | `2000000` | 单个范围的正文预算，范围 1–100,000,000 字节 |
| `memory.recall.maxSelected` | integer | `5` | 每次最多召回的条数，范围 1–20 |
| `memory.recall.tokenBudget` | integer | `2000` | 召回 token 预算，范围 200–32,000 |
| `memory.extraction.minSessionAgeMs` | integer | `300000` | 抽取前会话的最短闲置时间，范围 0–604,800,000 ms |
| `memory.extraction.maxRunsPerDay` | integer | `12` | 每日抽取次数上限，范围 1–144 |
| `memory.extraction.maxBytesPerDay` | integer | `4000000` | 每日写入字节上限，范围 1,024–1,000,000,000 |
| `memory.lockTimeoutMs` | integer | `2000` | 写锁等待时间，范围 100–60,000 ms |
| `memory.redactSecrets` | bool | `true` | 写入前脱敏，始终生效 |
| `memory.writes.requireApproval` | bool | `true` | 写入记忆需要审批 |
| `memory.writes.rememberApproval` | bool | `true` | 在当前会话内记住审批 |
| `memory.writes.autoApproveSources` | string[] | `["extraction"]` | 自动批准的来源，支持 `extraction` 和 `tool` |

覆盖记忆根时使用绝对路径。项目、项目本地、Profile 和会话层的根目录覆盖会被忽略。
抽取和整理沿用当前会话模型。启用记忆后可在 TUI 中运行 `/dream` 手动整理，
或用 `/memory` 查看和维护记忆。`memory.model` 和 `memory.consolidationModel` 尚无独立配置。
[CLI 记忆管理](cli.md#kiana-memory)

### 工具配置

| 键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `tools.applyPatch` | object 或 string[] | `[]` | 用 `apply_patch` 替代匹配模型的 `edit`。数组等价于对象中的 `models` |
| `tools.applyPatch.models` | string[] | `[]` | 模型 ID 匹配模式，支持不区分大小写的 `*` |
| `tools.applyPatch.requireRead` | bool | `false` | 修改已有文件前先读取文件。兼容 `require_read` |
| `tools.applyPatch.freeform` | bool | `false` | 设为 `true` 会产生诊断，工具继续使用 patch schema |
| `tools.find.sort` | `mtime` / `path` | `mtime` | 按修改时间从新到旧，或按路径排序 |
| `tools.find.maxScanEntries` | integer | `10000` | 为 `mtime` 排序读取元数据的匹配条目上限 |
| `tools.ls.maxEntries` | integer | `500` | 默认最多返回的目录条目 |
| `tools.lsp.servers` | record<string, object> | `{}` | 按名称注册 stdio 语言服务器，供 `lsp` 工具、编辑器和 `kiana doctor` 使用 |
| `tools.lsp.diagnosticsOnEdit` | bool | `true` | 文件写入后向匹配的语言服务器收集最新诊断，最多附加 20 条错误或警告 |

常用 patch 拼写为 `tools.applyPatch`、`tools.apply_patch` 和旧顶层 `apply_patch`。工具的兼容解析器
也接受顶层 `applyPatch`。在会话设置中使用 `tools` 下的键，两个嵌套拼写同时出现时 `tools.apply_patch` 优先。

`tools.lsp.servers.<name>` 要求字符串 `command`。可选的 `args` 与 `fileExtensions` 为字符串数组，
`env` 与 `extensionToLanguage` 为字符串映射，缺省为空。`startupTimeout`、`requestTimeout` 和
`shutdownTimeout` 为毫秒整数，默认分别是 `10000`、`15000` 和 `5000`。
`write`、`edit` 和 `apply_patch` 每次成功调用后最多等待 1.5 秒，补丁涉及的文件共用这个时限。
把 `diagnosticsOnEdit` 设为 `false` 可关闭此反馈。

`tools.read` 的 schema 包含 `lineNumbers`、`unchangedStub`（布尔），`maxFileBytes`、
`maxOutputBytes`、`maxOutputTokens`（整数），`encoding`（字符串），以及
`pdf.maxPages`、`pdf.inlinePages`、`pdf.extractThresholdBytes`（整数）。
文本读取器的内建默认值依次为 `true`、`true`、256 KiB、50 KiB、25,000 token 和 `auto`。
PDF 读取器默认每次最多 20 页，最多内联 10 页。`pdf.extractThresholdBytes` 缺省未设置。

### 网页抓取与搜索

| 键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `web.fetch.maxContentBytes` | integer | 10 MiB（内建） | 响应体上限 |
| `web.fetch.maxMarkdownChars` | integer | `100000`（内建） | Markdown 字符上限 |
| `web.fetch.extractModel` | string | 未设置 | 内容提取的模型引用 |
| `web.fetch.proxy` | string | 未设置 | 抓取代理 |
| `web.fetch.preapprovedHosts` | string[] | 内建精确主机名列表 | 额外预批准的抓取主机 |
| `web.fetch.rateLimit.maxRequests` | integer | 未设置 | 限流窗口内的请求数 |
| `web.fetch.rateLimit.windowMs` | integer | 未设置 | 限流窗口，单位为毫秒 |
| `web.search.braveApiKey` | string | `BRAVE_API_KEY` | Brave Search 凭据 |
| `web.search.googleCseApiKey` | string | `GOOGLE_CSE_API_KEY` | Google 自定义搜索凭据 |
| `web.search.googleCseCx` | string | `GOOGLE_CSE_CX` | Google 搜索引擎 ID |
| `web.search.bingApiKey` | string | `BING_API_KEY` | Bing Search 凭据 |
| `web.search.maxUses` | integer | `8` | 当前会话的搜索调用预算 |

内建 `web_search` 读取 `web.search`，凭据和搜索引擎 ID 可回退到表中的环境变量。
`web.fetch` 的键已纳入 schema。当前内建抓取工具采用代码中的传输与内容上限，未读取这些覆盖值。

### 凭据与 HTTP TLS

| 键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `credentials.store` | `file` / `keyring` / `auto` / `ephemeral` | `file` | 选择已保存凭据的后端 |
| `http.caFile` | string 或 null | 未设置 | 受信设置中的附加 CA，合并到系统信任根。可同时加载 `NODE_EXTRA_CA_CERTS` |
| `http.clientCert` | string 或 null | 未设置 | PEM 客户端证书路径，须与 `http.clientKey` 配对 |
| `http.clientKey` | string 或 null | 未设置 | 未加密的 PEM 客户端私钥路径，Unix 上应设为 `0600` |
| `http.clientKeyPassphrase` | string 或 null | 未设置 | schema 兼容键。设置密码短语时，TLS 解析器拒绝该客户端身份 |

TLS 解析器支持 `CLAUDE_CODE_CLIENT_CERT` / `CLAUDE_CODE_CLIENT_KEY` 作为客户端身份回退。
显式设置的证书和私钥优先作为一组加载。设置中无法加载的 TLS 材料会报错，环境变量中的加载失败会产生警告。
这些设置通过 `resolve_tls_options` 与 `configure_http_dispatcher_with_tls` 生效。CLI 构建须接入这两个入口。
[凭据与执行安全](security.md)

### Hooks、IDE、Git 与管理员策略

| 键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `disableAllHooks` | bool | `false` | 暂停普通 hooks，策略层可暂停全部 hooks |
| `hooksRequireApproval` | bool | `false` | 启用普通 hook 的逐条内容审批 |
| `hookTrust` | string[] | `[]` | User 层保存的已批准 hook 内容哈希 |
| `allowedHttpHookUrls` | string[] | 未设置 | HTTP hook 的全局 URL allowlist，空数组拒绝全部请求 |
| `httpHookAllowedEnvVars` | string[] | 未设置 | HTTP hook 请求头插值的全局环境变量 allowlist |
| `security` | object | 未设置 | HTTP hook allowlist 的兼容命名空间，支持相同的 `allowedHttpHookUrls` 与 `httpHookAllowedEnvVars` 键，顶层键优先 |
| `ide` | object | 见集成指南 | 外部 IDE 的发现和运行配置 |
| `git` | object | 见集成指南 | Git 交互与快照配置 |
| `review` | object | 见集成指南 | 审查来源及执行配置 |
| `allowManagedPermissionRulesOnly` / `allow_managed_permission_rules_only` | bool | `false` | Allow 和 Ask 仅采信管理员层，Deny 跨层合并 |
| `allowManagedHooksOnly` / `allow_managed_hooks_only` | bool | `false` | 只采用管理员 hooks |
| `disableBypassPermissionsMode` / `disable_bypass_permissions_mode` | bool | `false` | 禁止进入 `bypass` 权限模式 |
| `allowedMcpServers` / `allowed_mcp_servers` | array | 未设置 | 管理员允许的 MCP 服务器匹配列表，空列表阻止所有服务器 |
| `deniedMcpServers` / `denied_mcp_servers` | array | 未设置 | MCP 服务器拒绝列表，优先于允许列表 |

[Hooks](hooks.md) · [IDE、Git 与审查集成](integrations.md) · [权限](permissions.md#管理员策略) · [MCP 管理员策略](mcp.md#管理员策略)

### 其他

| 键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `$schema` | string | — | 提供给编辑器的可选 JSON Schema 引用 |
| `settingsVersion` | 非负整数 | `0` | 文件格式版本，当前为 `1` |
| `env` | object | — | 按变量名合并，高层覆盖同名变量。字符串保持原样，数字和布尔值转为字符串，例如 `1.0` 变成 `"1"`，`true` 变成 `"true"`。 |
| `profiles` | object | — | 按名称合并配置档，高层整体替换同名配置档。每个配置档必须是对象，内部原样保留。 |

`env` 的变量名须为非空字符串，且不能含 `=` 或 NUL 字符。非法变量名，以及值为 `null`、数组或对象的变量条目，都会触发警告并被忽略。`profiles` 的非对象成员也会触发警告并被忽略。两个键的顶层值须为对象或 `null`，其他类型会触发警告并忽略整个键。顶层 `null` 表示当前层未提供该键，低层的值继续保留。

`env` 在创建会话时解析，注入 bash 工具和 MCP stdio 的子进程。模板从创建会话时捕获的环境读取变量，缺失值会使该项跳过并产生警告。会话环境覆盖不会写入 Kiana 进程环境。

- 用户、系统、企业、托管、CLI 和会话层是可信来源。只有可信来源可以使用命令模板或向模型认证提供环境变量。配置档按定义它的来源判断信任，继承的条目保留其来源限制。
- 项目和项目本地层可以向子进程提供普通变量。路径、加载器、凭证、代理以及 `KIANA_*` 等拒绝名单中的变量和模板引用会被跳过。五个会话保留名在所有来源中都会被跳过。
- bash 先清理继承环境，再注入 settings `env`，最后注入会话元数据。MCP stdio 按继承环境、settings `env`、服务器自带的 `env` 的顺序应用，同名变量以最后一项为准。
- 会话环境的诊断和调试视图隐藏变量值。掩码格式为 `NAME=*** (origin=user, len=1)`。
- 调用方传入预构建的模型运行时，模型认证沿用该运行时已有的配置，并产生一次警告。会话环境仍会用于 bash 和 MCP stdio 子进程。

#### 进程环境与设置的优先级

- A 类提供设置缺省值。`KIANA_OUTPUT_LANGUAGE` 通过 `EnvDefault` 层提供模型回答语言，空串或全空白视为未设置。`KIANA_CLEAR_ON_SHRINK` 和 `KIANA_HARDWARE_CURSOR` 仍在各自的设置读取路径中作回退。
- B 类由进程环境控制。所有 settings 层的 `env` 一旦出现 B 类变量名，该条会被忽略并产生警告。`KIANA_TELEMETRY` 在进程环境中存在时优先，`1`、`true`、`yes`、`on`（大小写不敏感）开启安装遥测，其他值关闭。变量缺失时读取 `enableInstallTelemetry`。
- Selector 类用于选择配置档，例如 `KIANA_PROFILE`。Credential 类包含 provider 凭据与相关认证变量。Internal 类包含内部开关、诊断变量及子进程注入名。运行 `kiana doctor --env` 可查看注册表对应的进程环境和常量默认值，凭据值会被掩码。

移除 `env` 条目并新建会话即可撤销对应覆盖，已有设置和会话无需迁移。

### 弃用键

严格校验读取迁移前的配置文本，用 `deprecated-key` 警告标出旧键的位置，并建议使用下表中的现行键。策略层中的弃用诊断同样是警告，字段类型仍按原有规则校验。

| 弃用键 | 现行键 | 迁移规则 |
| --- | --- | --- |
| `queueMode` | `steeringMode` | `steeringMode` 缺失时移动旧值。两键并存时保留 `steeringMode` 和旧键。 |
| `websockets` | `transport` | `transport` 缺失时将 `true` 转为 `websocket`、`false` 转为 `sse`，并删除旧键。已有 `transport` 时保留两键。 |
| `shellPath` | `shell.path` | 写入设置时迁入 `shell.path`，已有目标值优先。 |
| `shellCommandPrefix` | `shell.commandPrefix` | 写入设置时迁入 `shell.commandPrefix`，已有目标值优先。 |
| `retry.maxDelayMs` | `retry.provider.maxRetryDelayMs` | 目标缺失或为 `null` 时迁移旧键的数值。已有非 `null` 的目标值优先，旧键总会移除。 |
| `skills`（对象形式） | `skills`（数组形式） | 非空的 `customDirectories` 数组替换 `skills`，否则移除旧对象。`enableSkillCommands`、`activationTtlSeconds` 和 `activationTtl` 分别填入缺失的顶层 `enableSkillCommands`、`skillActivationTtlSeconds` 和 `skillActivationTtl`。 |

## 嵌套键参考

### `instructions`

资源加载器通过 `Settings::raw("instructions")` 读取此配置块。字段缺省时使用下表默认值，无法解析的字段生成诊断并回退。加载顺序、导入边界与迁移示例见[项目指令](project-instructions.md)。

| 键 | JSON 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `enabled` | 布尔值 | `true` | 启用指令发现。 |
| `files` | 字符串数组 | `["AGENTS.override.md", "AGENTS.md", "AGENTS.MD", "CLAUDE.md", "CLAUDE.MD"]` | 逐目录选择候选。每项为纯文件名。 |
| `projectFiles` | 字符串数组 | `[]` | 在 user、project 和按需子目录的主候选之后检查这些相对路径。可包含子目录，按路径分量消去 `.` 和 `..` 后须留在所在目录内。 |
| `managedFile` | 字符串或 `null` | `null` | 显式管理指令路径，空字符串也表示未指定。 |
| `exclude` | 字符串数组 | `[]` | globset 排除模式，匹配候选路径、可用的 cwd 相对路径和 realpath。 |
| `requireTrust` | 布尔值 | `true` | project 层和按需子目录要求项目信任。设为 `false` 可关闭这道信任门。 |
| `maxBytes` | 非负整数 | `32768` | 每批指令的总字节预算，`0` 表示不限。 |
| `maxFileBytes` | 非负整数 | `4194304` | 单文件字节上限，`0` 表示不限。 |
| `escape` | 字符串枚举 | `"xml"` | 支持 `"xml"` 和 `"off"`。 |
| `imports` | 布尔值 | `true` | 处理文件中的导入。 |
| `maxImportDepth` | 非负整数 | `5` | 根文件深度为 `0`，直接导入为 `1`。`0` 关闭导入。 |
| `maxImportFiles` | 非负整数 | `64` | 每批成功导入的文件数上限，`0` 表示不限。 |
| `includeSubdirectories` | 布尔值 | `true` | 允许成功的 `read` 触发子目录指令发现。 |
| `additionalDirectories` | 布尔值 | `false` | 启用 `--add-dir` 目录顶层候选发现。 |

### `planning`

| 字段 | 默认值 | 含义 |
| --- | --- | --- |
| `planMode` | `approval` | `off` 关闭计划模式入口，`advisory` 可直接批准退出，`approval` 由用户审批，`strict` 仅可手动批准编辑或继续规划 |
| `tracking` | `update_plan` | 用 `update_plan`、`todo_write` 或 `task_tools` 跟踪，或用 `off` 关闭跟踪 |
| `plansDirectory` | `<agentDir>/plans` | Markdown 计划目录。相对路径以会话工作目录解析，结果须位于工作区根、额外工作区目录或 agent 目录 |
| `maxInProgress` | `1` | 同时进行中的步骤上限，范围 1–4 |
| `requireReconcile` | `true` | 禁止把已完成的同名步骤改回未完成状态。允许从列表移除步骤 |
| `context.inject` | `auto` | 计划模式中注入步骤，`always` 也在模式外注入，`off` 关闭步骤注入。注入取决于跟踪工具是否对模型可见 |
| `context.maxSteps` | `20` | 注入步骤上限，范围 1–100 |
| `context.includeCompleted` | `false` | 是否在注入中包含已完成步骤 |
| `approval.ttlSeconds` | `600` | 审批有效期，范围 60–86,400 秒。超时继续规划 |
| `approval.clearContextOnAccept` | `false` | 保留字段，当前批准后保留上下文 |
| `approval.defaultChoice` | `keep_planning` | 计划审批预选项，可设 `accept_manual` 或 `accept_auto`。`strict` 始终预选继续规划 |
| `readOnlyShell.enabled` | `true` | 启用只读权限模式下的 Bash 分类器 |
| `readOnlyShell.allow` | 内置只读命令前缀 | 字面 argv 前缀列表，见[权限设置](permissions.md#计划模式与只读命令) |
| `readOnlyShell.deny` | 内置拒绝命令前缀 | 字面 argv 前缀列表，优先于 allow |

`planning` 按设置层递归合并。显式配置的 shell 前缀数组跨层累加并去重。只配置其中一个数组时，另一个仍使用内置默认值。Managed 层设定有效 `planMode` 后，更高层对此字段的覆盖会被忽略。启动环境变量和专用 flag 进入 `CliFlag`，也受此锁定规则约束。详见[命令行计划模式](cli.md#计划模式)。

| 诊断 code | 含义 |
| --- | --- |
| `planning.invalid_value` | 字段类型、枚举值或取值范围无效 |
| `planning.unknown_key` | 遇到未知的规划字段。管理员层出现未知规划字段时，启动会报错 |
| `planning.managed_locked` | 更高层尝试覆盖托管的 `planMode` |
| `planning.plans_directory_outside_workspace` | 计划目录超出允许范围，有效路径回退为 `<agentDir>/plans` |
| `planning.task_tools_unavailable` | 选择 `task_tools` 时会话工具表缺少 `task` |

### `compaction`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | 上下文过大时自动压缩 |
| `reserveTokens` | number | `16384` | 为 prompt 与回复保留的 token |
| `keepRecentTokens` | number | `20000` | 压缩时保留的最近 token |
| `modelOverrides` | record<`provider/id`, object> | — | 按模型覆盖 token 设置；键为精确 `${provider}/${id}` |
| `modelOverrides[].reserveTokens` | number | — | 缺省时沿用父级 |
| `modelOverrides[].keepRecentTokens` | number | — | 缺省时沿用父级 |

### `branchSummary`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `reserveTokens` | number | `16384` | 分支摘要预留 token |
| `skipPrompt` | bool | `false` | 跳过摘要前的确认提示 |

### `retry`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | 启用自动重试 |
| `maxRetries` | number | `3` | 最大重试次数 |
| `baseDelayMs` | number | `2000` | 基础退避延迟（毫秒） |
| `maxAgentDelayMs` | number | `60000` | agent 层退避上限（毫秒） |
| `provider.timeoutMs` | number | — | provider 请求超时（毫秒） |
| `provider.maxRetries` | number | — | provider 层最大重试次数 |
| `provider.maxRetryDelayMs` | number | `60000` | provider 层最大重试延迟（毫秒） |

加载时会移除旧键 `retry.maxDelayMs`。当 `retry.provider.maxRetryDelayMs` 缺失或为 `null` 时，迁移会用旧键的数值填充它。

### `terminal`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `showImages` | bool | `true` | 在终端内联渲染图片 |
| `imageWidthCells` | number | `60` | 内联图片宽度（终端列） |
| `clearOnShrink` | bool | `false` | 内容变少时清除空行；可能引起闪烁 |
| `showTerminalProgress` | bool | `false` | 在终端标签栏显示 OSC 9;4 进度 |
| `hyperlinks` | bool 或 `"auto"` | — | 终端超链接能力 |
| `images` | `kitty` / `iterm2` / `auto` / `false` | — | 强制图片协议或关闭图片；`true` 不是合法值 |
| `trueColor` | bool 或 `"auto"` | — | 强制真彩能力 |

### `images`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `autoResize` | bool | `true` | 把大图缩放到 2000×2000 以内 |
| `blockImages` | bool | `false` | 阻止图片发送给模型 |

### `ui`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `locale` | string | — | 界面语言标识；缺失时回退旧键 `language`，再回退 `"en"` |
| `outputLanguage` | string | — | 模型回答语言，顶层 `output_language` 缺省时使用 |
| `paste.enabled` | bool | `true` | 超过任一阈值时折叠粘贴。设为 `false` 时直接插入全文 |
| `paste.maxLines` | number | `10` | 折叠前允许的行数 |
| `paste.maxChars` | number | `1000` | 折叠前允许的字符数 |

模型回答语言依次采用显式会话参数、合并设置中的顶层 `output_language`、`ui.outputLanguage`、旧键 `ui.output_language`，再回退到 `KIANA_OUTPUT_LANGUAGE` 和 `auto`。空串和纯空白值视为未设置。

界面语言由 `ui.locale` 控制。`/settings` 的 `Language` 项会写入该键并立即重载翻译器，内置语言包为 en/zh。详见 [国际化（i18n）](i18n.md)。

`ui.paste` 为对象。`maxLines`、`maxChars` 先截去小数，再钳制为至少 `1`，
极大值饱和到 `u64::MAX`。调整值会记录诊断，非数值回退默认值。省略 `ui.paste` 时保留
10 行、1000 字符和原有折叠标记格式。交互模式已接入 `ui.paste` 与持久化 `PasteStore`。
见 [粘贴与图片附件](interactive-mode.md#粘贴与图片附件)。

### `workbench`

| 嵌套键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | 启用 WP15 工作台模式。当前对无头 Work 分发生效 |
| `readonly` | bool | `false` | 工作台的只读开关。只有 `enabled: true` 时才读取其有效值 |

省略 `workbench` 时保留旧版界面与无头 Work 兼容路径，G7 与审批相关的拒绝规则仍然生效。
见 [Work 工作台](interactive-mode.md#work-工作台) 和 [无头 Work](headless.md#work-读取与写入)。

### `diff`

| 嵌套键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `syntaxHighlight` | bool | `false` | 按语言和当前主题着色 |
| `wordLevel` | bool | `false` | 标出行内词级变化 |
| `contextLines` | integer | `3` | 每组变更保留的上下文行数 |
| `showLineNumbers` | bool | `true` | 显示行号 |

`contextLines` 在 schema 中允许 `0` 至 `9007199254740991`，设置读取器直接使用有效整数，
无额外钳制。默认值保留原有 diff 样式。这组键已可加载，当前 TUI 的 diff 入口仍使用原有渲染参数。

### `statusLine`

| 嵌套键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `type` | string 枚举 | `"none"` | `"none"` 保留原有页脚，`"items"` 显示条目，`"command"` 显示命令输出 |
| `items` | string[] | `[]` | 按数组顺序显示，例如 `model`、`git-branch`、`context-used` |
| `command` | string 或 `null` | `null` | `"command"` 模式所用命令，须为非空字符串 |
| `timeoutMs` | number | `5000` | 命令超时毫秒数。截去小数，钳制到 `[100, 30000]` |
| `refreshIntervalMs` | integer | `2000` | 命令刷新间隔，单位为毫秒。仅命令模式使用 |
| `includeOps` | bool | `false` | 在命令的 stdin JSON 中附加 `ops` 运维数据 |

`timeoutMs` 调整时会记录诊断，非数值回退默认值。`refreshIntervalMs` 在 schema 中允许
`0` 至 `9007199254740991`，设置读取器无额外钳制。

WP15 的命令模式要求当前目录在项目信任存储中的有效决定为 `true`。命令从 stdin 接收
`model`、`provider`、`cwd`、`sessionId`、`contextUsedPercent`（开启 `includeOps` 时附加 `ops`），
页脚显示 stdout 的前三条非空行。超时或失败时保留上次成功的输出。

### `terminalTitle`

| 嵌套键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | 开启终端标题更新 |
| `template` | string | `"{app} - {model} - {cwd}"` | 标题模板，支持应用名、模型和工作目录占位符 |

两个键均可省略，TUI 按配置更新终端标题。

### `accessibility`

| 嵌套键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `linearMode` | bool | `false` | WP15 线性阅读布局 |

进程环境变量 `KIANA_A11Y` 属于 Class B。变量存在时覆盖 `accessibility.linearMode`，
`1`、`true`、`yes`（不区分大小写）开启，其余值（含空字符串）关闭。变量未设置时使用合并后的
JSON 配置。省略该配置且不设置环境变量时保留默认布局。当前已注册环境变量并提供配置读取器，
线性布局待接入，现有读屏入口仍为 `KIANA_SCREEN_READER`。见 [CLI 环境变量](cli.md#环境变量)。

### `notifications`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | 通知总开关。当前 TUI 用它控制回合结束与后台任务完成的 OSC 9 通知 |
| `osc9` | bool | `false` | WP15 的 OSC 9 独立通道开关，须显式启用。当前 TUI 发送路径尚未读取此键 |

旧配置可继续通过 `notifications.enabled` 控制实际通知。用户主动打断的回合不发送完成通知。
OSC 9 由支持该序列的终端本地处理，与 `KIANA_OFFLINE` 无关。

### `thinkingBudgets`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `minimal` / `low` / `medium` / `high` | number | — | 各思考等级的 token 预算 |

### `markdown`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `codeBlockIndent` | string | 两个空格 | 代码块缩进 |
| `mermaid` | `off` / `final` / `streaming` | `streaming` | Mermaid 渲染时机 |

### `warnings`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `anthropicExtraUsage` | bool | `true` | Anthropic 订阅认证额外用量警告 |

### `codemode`

| 嵌套键 | 类型 | 已知默认 | 说明 |
| --- | --- | --- | --- |
| `mode` | `on` / `only` | `on` | codemode 工具描述的呈现方式 |
| `inlineBudget` | number | `3000` | 内联工具声明的 token 预算 |

### `sessionRetention`

| 键 | 默认 | 作用 |
| --- | --- | --- |
| `cleanupPeriodDays` | `30` | 将超过给定天数未更新的会话纳入清理计划。设为 `0` 禁用会话保留策略 |
| `maxSessionsPerProject` | `500` | 每个项目按更新时间保留的最大数量，至少为 `1` |
| `dryRun` | `true` | 默认只报告清理计划 |
| `trashFirst` | `true` | 先将清理项移入 `.trash/<run-id>/`。关闭后实际清理会直接删除 |
| `keepNamed` | `[]` | 按大小写敏感的会话 ID 完全匹配或标题前缀匹配保留。此规则优先于清理规则 |

### `continuity.checkpointRetention`

| 键 | 默认 | 作用 |
| --- | --- | --- |
| `retentionDays` | `30` | 清理陈旧且可确认已孤立的 checkpoint 项目。设为 `0` 禁用清理 |
| `maxBytes` | `1073741824`（1 GiB） | checkpoint 存储清理的容量目标。活动项目仍会保留 |
| `maxCheckpointsPerSession` | `100` | 单会话 checkpoint 列表展示上限。设为 `0` 时不限 |

### `telemetry`

以下是 WP19 遥测配置，由会话启动时的设置映射、周期导出循环和可选滚动日志桥直接消费。
这里的 OpenTelemetry 导出与 `enableInstallTelemetry` 控制的安装版本上报分别配置。

| 键 | 默认 | 作用 |
| --- | --- | --- |
| `telemetry.enabled` | `true` | OTLP 导出总开关 |
| `telemetry.traces` / `telemetry.metrics` / `telemetry.logs` | 见下文 | 分别为 trace、metric 和 log 设置导出目标与队列 |
| `telemetry.contentCapture` | `false` | 是否采集消息内容。环境变量 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` 存在时优先 |
| `telemetry.contentCaptureMaxChars` | `4096` | 内容采集的字符上限 |
| `telemetry.includeHostname` | `false` | 是否在遥测资源中加入主机名 |
| `telemetry.logs.bridge` | `false` | 将运行日志接入 OTLP logs |
| `telemetry.exportIntervalMs` | `30000` | 周期导出间隔，范围为 1000–600000 ms |

每个信号可设置 `endpoint`、`protocol`、`headers`、`timeoutMs` 和 `maxQueuedPerSignal`。
`telemetry.{traces,metrics,logs}.maxQueuedPerSignal` 默认 2048 条，范围为 64–65536，溢出时丢弃并计数。默认协议为 `http/protobuf`，
也可使用 `http/json` 或 `grpc`，默认超时 5000 ms。信号专用的 `OTEL_EXPORTER_OTLP_<SIGNAL>_*`
优先于通用 `OTEL_EXPORTER_OTLP_*`，随后读取该信号的设置和默认值。默认端点基址为
`http://localhost:4318`，通用 HTTP 基址按信号补齐路径，信号专用端点环境变量按原值使用。
[OTLP 环境变量](cli.md#环境变量)

### `updates`

| 键 | 作用 |
| --- | --- |
| `updates.check` | 控制自动检查版本，默认开启。版本检查缓存有效期为 20 小时 |
| `updates.channel` | 选择检查的发布通道 |
| `updates.source` | 更新源的交付要求。Wave C-1 尚无该可用设置键，类型化输入提供 `updates.manifestUrl` |
| `updates.manifestUrl` | 原生发布清单 URL，随原生自更新接线生效 |
| `updates.autoPrompt` / `updates.dismissedVersion` | 控制交互升级提示并记录已忽略版本 |

更新源与签名前置见 [发布流程](../release/release-process.md#7-自更新闭环)。

### `packages[]`

| 嵌套键 | 类型 | 说明 |
| --- | --- | --- |
| `source` | string | 包来源；对象形式必填 |
| `autoload` | bool | 是否自动加载 |
| `extensions` / `skills` / `prompts` / `themes` | string[] | 只加载包内指定资源 |

## 运行期按原始 JSON 读取的键

下列四个键通过有效配置中的原始 JSON 读取，并收录在编辑器使用的 JSON Schema 中。

| 键 | 形状 | 说明 |
| --- | --- | --- |
| `permissions` | object | 权限模式与规则，见下表 |
| `hooks` | `{ EventName: [{ matcher, hooks: [...] }] }` | hooks 配置；事件名开放 |
| `cron` | bool 或 `{ enabled, dir, intervalSecs }` | 定时任务；默认关闭 |
| `continuity` | bool 或 `{ enabled, dir, execution, checkpoints, background, work, acceptance, checkpointRetention }` | WP14 启动默认值为交互仅 checkpoints，无头/SDK 关闭。显式 `false` 关闭所有分项 |

其他组件也会从有效配置读取下列键。

| 键 | 形状 | 说明 |
| --- | --- | --- |
| `loopGuard` | `{ enabled, stopOnDetection, softToolCallsPerTurn, hardToolCallMultiplier, globalWindow, thresholds }` | 循环保护；缺省使用保守默认 guard |
| `budget` | `{ maxTurns, maxTokens, maxWallClockMs, maxCostUsd, warnRatios }` | 回合/token/墙钟/费用预算；未配置任何 cap 时不启用 |
| `tools.applyPatch.models` / `tools.apply_patch.models` | string[] | 对指定模型暴露 `apply_patch` 而不是 `edit` |
| `skillActivationTtlSeconds` / `skillActivationTtl` | number | 技能激活有效期（秒）；也接受 `skills.activationTtlSeconds` |
| `language` | string | 旧的 UI 语言键；`ui.locale` 缺失时回退读取 |

### 启用 Work / 审批 / 验收（Preview）

Work 账本、后台任务、审批 Broker 与验收记录依赖 continuity。默认关闭；单一启用方式
是在 `settings.json` 写入：

```json
{
  "continuity": { "enabled": true }
}
```

或使用部署侧覆盖 `KIANA_CONTINUITY=1`（目录可用 `KIANA_CONTINUITY_DIR` 指定）。
启用后：

- `/work list|status|runs|create|use|submit|verify|rework|approvals|approve|deny` 可用；
- `/work verify` 走统一 Verification Gate；无证据只能得到 `unverified`；
- G7 收口后旧命令 `/work accept`、`/work reject` 及旧 RPC 方法 `work.verify`、`work.accept`、
  `work.reject` 已拒绝/移除，返工改用 `/work rework <id> --reason <text>`，验收走统一工作台协议
  （见 [无头模式 Work 读取与写入](headless.md#work-读取与写入)）；
- RPC 客户端可使用 `work.approvals`、`work.approve`、`work.deny`。

交互界面用 `/fleet` 查看和派发集群运行，`/workflow` 管理工作流，
`/charter` 查看和选择角色授权书。详细用法见 [斜杠命令](interactive-mode.md#斜杠命令)。

安全边界不随 continuity 改变：PermissionEngine、凭据安全地板与（显式配置的）沙箱
仍然生效。Worker 审批默认仍是 Headless（Ask→Deny）；需要人工审批时必须显式选择
Interactive，并确保存在审批 UI/RPC 客户端。

### `permissions` 对象

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `mode` / `defaultMode` | `read-only` / `workspace` / `default` / `accept-edits` / `bypass` / `off` | 权限模式；未知值按 `default` 处理（fail-closed）；`mode` 优先于 `defaultMode` |
| `rules` | 规则数组 | 支持 `{tool, decision, reason}`、`{command, decision, reason}`、`{path, decision, reason}`、`{glob, actions, decision}`、`{domain, decision}`，以及 `{allow: [...]}` / `{deny: [...]}` / `{ask: [...]}` 简写 |
| `allow` / `deny` / `ask` | 规则数组 | 简写形式 |
| `authorization` | object | 可选的 Cedar 策略和 OAP 工具护照 |
| `addDirs` / `workspaceRoots` / `additionalDirectories` | string[] | 额外可写根目录 |
| `blockReadsOutsideWorkingDirectories` / `block_reads_outside_working_directories` | bool 或字符串 `"true"` / `"false"` | 启用后拒绝分析不完整的读或执行请求，以及读路径越界的请求（执行请求中的中性路径豁免）。仅 strict 层严格校验 |
| `blockWritesOutsideWorkingDirectories` / `block_writes_outside_working_directories` | bool 或字符串 `"true"` / `"false"` | 启用后拒绝分析不完整的写或执行请求，以及写路径越界的请求（执行请求中的中性路径豁免）。仅 strict 层严格校验 |
| `denyInsteadOfPrompting` / `deny_instead_of_prompting` | bool 或字符串 `"true"` / `"false"` | 启用后把所有询问改为拒绝，同时关闭批准持久化入口。仅 strict 层严格校验 |
| `enabledMcpjsonServers` / `disabledMcpjsonServers` | string[] | MCP 服务器开关 |
| `allowedMcpServers` / `deniedMcpServers` | array | 管理员 MCP allowlist / denylist；deny 永远合并并优先 |
| `disableBypassPermissionsMode` | bool | 禁止 `bypass` 模式；管理员层可强制 |
| `allowManagedPermissionRulesOnly` | bool | 只保留管理员层的 allow/ask 规则；deny 仍合并 |
| `allowManagedHooksOnly` | bool | 只保留管理员层 hooks |

三个边界键的两种拼写同时出现时，以 camelCase 为准。字符串值不区分大小写。仅 System、Managed 和 Enterprise 层使用严格 schema 校验；引擎收到无效值时按开启处理，并产生 `invalid-boundary-value` 诊断。

以下 `settings.json` 示例为 `./src/**` 的读取和对 `docs.example.com` 的网络请求添加放行规则，并开启越界读写拦截。

```json
{
  "permissions": {
    "rules": [
      { "glob": "./src/**", "actions": ["read"], "decision": "allow" },
      { "domain": "docs.example.com", "decision": "allow" }
    ],
    "blockReadsOutsideWorkingDirectories": true,
    "blockWritesOutsideWorkingDirectories": true,
    "denyInsteadOfPrompting": false
  }
}
```

没有 `permissions` 配置（也没有环境变量或命令行覆盖）时，产品会直接安装 `workspace` 模式的工作区审批引擎，而不是枚举里的 `Default`；只有显式 `mode: "off"`（或 `off` 的同义值）才会关闭权限引擎。

`permissions` 通过合并后的有效配置读取。规则数组跨层合并并去重。各层对 `mode` 的覆盖遵循层序，最终权限还受管理员策略约束。无效的 Allow 文本规则会丢弃，可恢复的 Ask / Deny 规则会按原决策收紧。详见[规则诊断](permissions.md#规则诊断)。

#### Cedar 与 OAP

`permissions.authorization` 由宿主配置。任一管理员层配置该对象时，使用优先级最高的管理员对象。其余情况下从 User、CLI 或宿主会话覆盖中选取一个完整对象。文件设置中的相对路径以配置文件所在目录为基准。CLI 和内存配置中的文件引用须使用绝对路径。

```json
{
  "permissions": {
    "authorization": {
      "principal": "operator",
      "cedar": {
        "policyFile": "tools.cedar",
        "managedForbids": "forbid (principal, action == Action::\"execute\", resource);"
      }
    }
  }
}
```

Cedar 使用 `LeadAgent::"<principal>"`（默认 `LeadAgent::"lead"`）或 `Subagent::"<子会话 ID>"` 标识调用者。动作使用 `Action::"read"`、`"write"`、`"execute"`、`"network"`、`"mcp"` 或 `"other"`，资源使用 `Tool::"<工具名>"`。上下文提供 `cwd`、`builtin`、`paths`、`readPaths`、`hosts`、`network` 和 `analysisIncomplete`。

`policy` 与 `policyFile` 二选一。配置普通策略时需要匹配 `permit`。`managedForbids` 与 `managedForbidsFile` 二选一，只接受静态 `forbid`。只配置这组字段时，未命中拒绝的请求继续经过现有权限判断。命中 `forbid` 的拒绝会包含策略 ID。

可在同一对象的 `oap` 字段配置已签发的 `passport` 或 `passportFile`，并在 `trustedIssuers` 中配置签发方 ID 到十六进制 Ed25519 公钥的映射。签发方可使用 Rust API `OapPassport::sign` 创建凭证。签名覆盖调用者身份、受众 `kiana-tool-authorization`、签发与过期时间、状态及工具作用域。每项作用域同时绑定动作和工具名。配置护照后，调用需要有效签名、匹配的调用者和作用域。主会话的护照不会授权子代理。

新会话读取策略文件。配置错误、求值错误和无效护照都会拒绝对应调用。现有权限模式、审批和沙箱继续生效，`bypass` 或 `off` 无法跳过已配置的 Cedar 或 OAP 判定。

## 未知键保留

- User、Project 和 Local 按宽松模式加载，未知顶层键保存在内存的原始值区（`extra`）中。
- 写回采用“只覆盖本会话修改过的字段”的选择性持久化，因此磁盘上其它字段以及未修改的未知键会保留。
- `env` 和 `profiles` 使用上文的类型校验和分层合并规则。其余已知键的非 `null` 值如果类型不符，宽松加载仍保留原始值，由读取方按各自规则处理。
- System、Managed 和 Enterprise 启用严格诊断。未知字段及类型、值错误会记录文件、行列和字段路径，常规设置合并会跳过有这类错误的策略层。该层的部分限制性规则仍可生效。

## 项目信任对项目设置的影响

项目设置与项目本地设置都要求项目受信任。判定顺序：

1. 命令行 `--approve` / `--no-approve`（仅本次运行）；
2. 项目里没有需要信任的资源 → 视为受信；
3. 扩展的 `project_trust` 事件；
4. `trust.json` 中该目录（或最近父目录）的已保存决定；
5. `defaultProjectTrust` 为 `always` 或 `never` 时直接采用，`ask` 时继续；
6. 没有交互 UI 时按不受信处理；
7. 有 UI 时弹出选择器。选择持久化选项时保存决定，取消选择时按不受信处理。

各状态的影响：

| 状态 | 项目设置 | `settings.local.json` | 项目 MCP / 扩展资源 | 项目 agents / 指令文件 |
| --- | --- | --- | --- | --- |
| 受信 | 参与设置合并，可写入 | 参与设置合并，可写入 | 读取 | 读取 |
| 不受信 | 忽略；写入报错 | 忽略；写入报错 | 忽略 | 忽略 |

- `--approve` / `--no-approve`：只影响本次进程，不写 `trust.json`。
- `/trust`：把选择写入 `<agentDir>/trust.json`，选择器提示需重启 kiana 后生效。
- `trust.json` 是扁平对象，键为目录路径，值为 `true`、`false` 或 `null`；最近的父目录决定会被继承。
- 不受信项目最危险的情形是项目设置里的 `permissions.mode: bypass` 或 `settings.local.json` 中的授权；当前实现会在读取与写入两侧都跳过/拒绝。

### 什么会让项目需要信任

满足任一条件即触发项目信任判定。

- `<cwd>/.kiana/` 下存在 `settings.json`、`mcp.json`、`extensions`、`skills`、`prompts`、`themes`、`SYSTEM.md`、`APPEND_SYSTEM.md` 或 `agents`。条目存在即可触发（文件或目录均可）。
- 从 `<cwd>` 逐级向上到根目录，任一级存在 `AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md` 或 `CLAUDE.MD` 文件。
- `<cwd>` 或任一祖先目录存在项目级 `.agents/skills`。用户主目录下的 `.agents/skills` 属于用户级技能，单凭它不会触发判定。

`settings.local.json` 只在项目受信后读取，单独存在时不会触发判定。没有命令行覆盖且没有触发项时，第 2 步直接判为受信，跳过 `trust.json`，因此文件损坏也不影响启动。

## 限制与排查

- **改了文件没生效**。普通设置可用 `/reload` 重新读取，包括受信项目的 Local 层。修改文件中的权限设置、hooks、会话 `env` 或模型回答语言后，请新建会话或重启。`/reload` 在流式回复或压缩期间会被拒绝。
- **项目设置被忽略**：检查项目是否受信。可运行 `/trust`，或用 `--approve` 临时信任；`defaultProjectTrust=never` 会直接拒绝。
- **写项目设置报 `Project is not trusted...`**：先信任项目；不受信项目不能给自己写入权限或其它设置。
- **`settings.local.json` 里的设置没反应**。检查项目信任、JSON 格式，以及当前 profile 或命令行参数是否覆盖了同一键。对于 `defaultModel`，可新建会话验证启动时选择的模型。
- **JSON 写坏**：该作用域回退默认值或保留上一次的值，加载错误会被记录；修正 JSON 后 `/reload`。
- **语言项**：内置语言包只有 `en` 与 `zh`，其它 locale 回退英文；界面文案覆盖仍不完整，详见 [国际化（i18n）](i18n.md)。
- **权限设置没生效**。在编辑器中核对 `permissions` 对象的键名和类型，并检查上文的层序及生效时机。更多规则见 [权限与审批](permissions.md)。
- **管理员策略优先**：`allowManagedPermissionRulesOnly`、`disableBypassPermissionsMode` 等策略键无法被用户/项目设置放宽。
- **统计开关**：`enableAnalytics`、`trackingId`、`deviceId` 的设置与 ID 生成路径可核对；实际上报链路未在本次核对中验证（未验证）。
- **平台范围**：当前只在 Linux x86_64 上验证；macOS/Windows 的路径与终端行为未实测。
- **默认值写法**：表中 `—` 表示没有可确认的全局默认值，由运行期决定；不要假设为 `false`、`0` 或空数组。

## 相关页面

- [交互模式（TUI）](interactive-mode.md)
- [权限与审批](permissions.md)
- [Hooks](hooks.md)
- [CLI 参考](cli.md)
- [国际化（i18n）](i18n.md)
