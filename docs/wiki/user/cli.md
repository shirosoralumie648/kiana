# CLI 参考

本页是 `kiana` 与 `kiana-host` 的命令行参考。按用途列出启动选项、模式、子命令以及退出码与输入输出约定。

第一次使用请先看 [快速开始](getting-started.md)。个人档案、章程、登记、派工、批量接单、对账和跨设备分享见 [Agent 与 Work](agent-and-work.md)。[浏览器工作台](personal-desk-web.md)提供本机界面。

## 常用命令

```bash
kiana --app agent                       # 直接执行指令
kiana work                              # 进入原生终端，输入 /web 可同步打开浏览器
kiana work --classic                    # 使用完整的经典会话客户端
kiana work -p "/work home"              # 退出已选事务的焦点，保留工作，下次打开管家首页
kiana work team skills                  # 查看 PM 和 Sub-PM 的内置管理技能
kiana work team flat "简报组" "准备周报" --member "编辑" "简报" "写明本周变更"  # 只保存
kiana work team flat --stdin < plan.json  # 导入核对过的分工建议，只保存团队与流程
kiana work team brief                   # 查看负责人、待验收和直接阻塞
kiana work team brief <任务编号> <步骤编号>  # 本地查看相邻交接
kiana work team list                    # 查看团队、流程编号及任务
kiana work team new product             # 创建产品研发组，不启动任务
kiana work team run <团队编号> main "评审新设置页"   # 在运行中的工作台排队
kiana work team show <任务编号>          # 查看这次交付
kiana work team --json                  # 私有数据，包含角色资料和产物
kiana work --web                        # 在本机启动浏览器工作台
kiana work --web --model PROVIDER/MODEL_ID  # 用列表中的渠道和模型启动
kiana work --web --personal-settings  # 允许本次链接读写个人记忆、安排和汇报偏好
kiana work --web --device-handoffs      # 允许确认账号频道的提议及回报
kiana work link gallery                 # 将当前项目登记为 gallery
kiana work charter gallery --json       # 查看长期目标和需遵守的约定
kiana work --project-dir .         # 允许本次终端在 F6 核对并接收本项目工单、查看现场答复
kiana work --web --project-dir .   # 授权本次链接接单、答复规划问题、核对版本和查看执行者答复
kiana work take <派工编号> --source-dir ../billing  # 从当前项目接单，核对账单项目的直接前置验收版本
kiana work portfolio --json             # 查看目标、前置关系和回执
kiana work portfolio gallery --json     # 只看已登记的 gallery，也可以换成完整派工编号
kiana work result <派工编号>            # 在原项目读取执行者答复，未验收时 JSON 标有 accepted: false
kiana work report gallery --json        # 在原目录核对工作区与已验收版本，更新本机核对记录
kiana work decision <派工编号>          # 在原项目查看待答复的规划问题与本次编号
kiana --app work                        # 打开当前项目的 PM 或继续原来的 Work
kiana --app work -p '/work list'        # 读取该目录下的工作列表
kiana                                   # 交互式 TUI 驾驶舱（默认 regular 主屏模式）
kiana -p "List all .ts files in src/"   # 一次性运行
kiana -c "What did we discuss?"         # 继续上一个会话
kiana -r                                # 选择要恢复的会话
kiana --model sonnet:high "Solve this"  # 指定模型和思考级别
kiana --permission-mode read-only -p "Review src/"
kiana config explain theme --json       # 解释配置键生效层
kiana doctor --bundle /tmp/diag.zip     # 导出脱敏 ZIP 诊断包
kiana connect --dry-run --json          # 校验出站 Mesh 连接计划
kiana sync status --json                # 检查配置与记忆同步边界
kiana auth check --provider anthropic --no-refresh
kiana --list-models
kiana mcp list
kiana-host --protocol http --listen 127.0.0.1:0 --print-ready-json
```

`kiana work` 与 `kiana work desk` 都会进入个人工作台。用 `kiana work --web` 启动网页，或用 `kiana work -p "/work profile"` 读取偏好。[团队命令](work-teams.md)可单独编辑和排队。保持原生工作台或网页宿主运行才能调度。带名称的子命令仍各自处理登记、派工和项目管理。`kiana --app work` 继续打开当前项目的 PM。

先运行 `kiana --list-models`，用前两列替换 `PROVIDER` 和 `MODEL_ID`。也可以写成 `kiana work --provider PROVIDER --model MODEL_ID`。要检查本轮生效的选择，可加 `--mode text -p "/status --runtime --json"`。`--offline` 可以放在 `work` 前或后。它会关闭相应的后台联网操作，仍可发起你主动请求的模型调用。首次配置见[选择对话模型](personal-desk-web.md#选择对话模型)。

在工作台终端，`:runtime` 显示当前模型、接口和遥测。`:work agenda` 查看[个人安排](agent-and-work.md#管理自己的安排)，`:work agenda add 今天 出发前取票` 添加待办。若本轮引用个人事实并提出了委托，用 `:work brief` 核对草稿，`:work brief send <编号>` 加入清单或 `:work brief discard <编号>` 放弃。跨设备草稿另用 `:work brief share <编号>` 明确发送到账号频道。确认在本次交互会话中进行，具体边界见[核对用过个人记忆的委托](agent-and-work.md#核对用过个人记忆的委托)。

调用子命令时，把全局选项 `--offline`、`--no-config`、`--ephemeral` 放在子命令名前，例如 `kiana --offline sessions list --json`。子命令名后面的参数由各子命令单独解析。`--ephemeral` 会禁止 `sessions`、`work` 等需要持久化状态的子命令。

主程序用法：

```text
kiana [options] [--] [@files...] [messages...]
```

## 启动方式

### 运行模式如何选择

| 模式 | 进入条件 | stdout 内容 |
| --- | --- | --- |
| Interactive（交互） | stdin 和 stdout 都是 TTY，且没有选择无头模式 | TUI 界面 |
| Print（文本） | 有效输出为 `text`，且满足任一无头条件（`-p`、隐含无头模式的参数，或 stdin/stdout 任一不是 TTY） | 最终 assistant 文本 |
| JSON 结果 | `--output-format json` | 每条提示一行 `result` |
| JSON 事件流 | `--output-format stream-json`，或未显式指定输出格式时使用 `--mode json` | 会话头、事件、控制消息与逐提示 `result` |
| RPC | `--mode rpc`、`kiana rpc` 或 `kiana-rpc` | RPC 协议字节 |
| ACP | `--mode acp` 或 `--acp` | Agent Client Protocol 的 stdio 数据 |

补充约定：

- `--mode text` 只是“输出模式为文本”，不会强制非交互；是否为交互仍取决于 TTY 与 `-p`。
- 在默认的文本输入下，管道 stdin 会作为初始提示的一部分，并使运行进入无头模式。
- `kiana-rpc` 等价于在参数前追加 `--mode rpc`。用户再传 `--mode text|json` 会覆盖它；需要 RPC 的
  调用方不应再传 `--mode`。`kiana-rpc --help` 与 `kiana --help` 相同。

### 启动相关选项

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--help`, `-h` | 无 | 按常用、配置、Work、诊断分组查看中文帮助。子命令用 `kiana <command> --help` |
| `--help=full` | 无 | 查看完整参数、环境变量和示例。与简明帮助一样，无需读取项目、凭据或设置。 |
| `--version`, `-v`, `-V` | 无 | 打印 workspace 包版本并退出 `0`（见 [快速开始](getting-started.md#版本说明)） |
| `--app <agent\|work>` | `agent` / `work` | 选择[产品入口](agent-and-work.md)。`--app work` 在当前项目内恢复 PM 会话，需要本地持久化账本。显式会话选择优先。私人管家工作台请运行 `kiana work` |
| `--tui-mode <mode>` | `regular` / `fullscreen` | 覆盖 `tuiMode`。两者都未指定时，Agent 用普通屏幕，Work 用全屏 |
| `--worktree[=<name>]` | 可选 Git 工作树名。命名必须用等号 | 在项目的托管 Git 工作树中启动。无名时自动命名。要把紧随其后的参数作为提示，在前面加 `--`。也可用 [`kiana worktree`](#kiana-worktree) 管理工作树 |
| `--remote <ssh-location>` | `ssh://user@host[:port][/path]` 或 `user@host:/path` | 通过 SSH 在目标机器执行工作区工具 |
| `--remote-cwd <dir>` | 远端目录 | 要求 `--remote`，覆盖地址中的工作目录 |
| `--ephemeral` | 无 | 零落盘内存模式：凭据与会话状态仅保留在进程内存中，禁用落盘类子命令（如 `work`/`sessions`/`doctor`/`config`） |
| `--` | 无 | 结束选项解析，其后 token 全部按消息 / `@file` 处理 |

### 单次运行配置

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--settings <file-or-json>` | 文件路径、内联 JSON 对象或 `-` | 相对路径以当前目录为准。用位置参数提供提示词时可从管道 stdin 载入设置。stdin 只能用于配置、提示词或协议（流式输入、RPC）其中一项 |
| `--config <key=value>` | 点分键路径，可带数组下标 | 按 JSON 字面量解析值，解析失败时用字符串。`key:=value` 按原样取字符串，例如 `--config 'theme:=123'` |
| `--config-json <json>` | JSON 对象 | 将对象合并到本次运行的 CLI 配置层 |
| `--profile <name>` | 配置档名 | 选择 `profiles` 中的配置档，优先于 `KIANA_PROFILE`。未知名称退出 `1` |
| `--no-config` | 无 | 跳过用户、项目和项目本地设置，把设置管理器设为只读。管理员配置和显式 CLI 覆盖仍可生效。附带值时退出 `1` |

前三项可交替重复，按 argv 顺序应用。后出现的同键标量优先，嵌套对象递归合并。数组下标只针对本次 CLI 层中的数组。专用 flag 优先于相应的通用设置，例如 `--permission-mode` 优先于 `--config permissions.mode=...`。`-c` 是 `--continue` 的短选项。

```bash
kiana --profile ci --settings ./overrides.json --config theme=dark
cat overrides.json | kiana --settings - -p "Review src/"
kiana --no-config --config-json '{"quietStartup":true}' -p "Review src/"
```

配置层和配置档继承规则见 [设置](settings.md#设置文件与优先级)。

## 会话

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--continue`, `-c` | 无 | 继续当前目录最近的会话 |
| `--recover <action>` | `continue` / `discard` | 非交互恢复上次中断任务（需同时指定 `--continue`/`-c`，隐含无头运行且不读 stdin；`restart` 仅限交互界面） |
| `--resume`, `-r` | 无 | 打开会话选择器；未选择时打印 `No session selected` 并以 `0` 退出。stdout 不是终端时不开选择器，改为输出当前项目的会话文字清单，并用 `kiana --session <id>` 提示如何打开 |
| `--session <path\|id>` | 会话文件路径或部分 UUID | 打开指定会话 |
| `--session-id <id>` | 精确的项目会话 ID | 已存在则打开；不存在时打印 `Warning` 并以该 ID 新建；只允许字母数字与 `-` `_` `.`，且首尾必须是字母数字 |
| `--fork <path\|id>` | 会话文件路径或部分 UUID | 复制源会话为新会话 |
| `--session-dir <dir>` | 目录 | 覆盖会话存储目录 |
| `--no-session` | 无 | 不保存会话（临时） |
| `--memory` / `--no-memory` | 无 | 为当前会话启用或关闭持久记忆。重复指定时最后一项生效，优先于 settings 和环境变量 |
| `--name`, `-n <name>` | 名称 | 设置会话显示名；空值报 `--name requires a non-empty value` 并退出 `1` |
| `--export <file> [output]` | 输入会话文件；可选输出路径 | 导出 HTML 后退出；输出路径取自第一个位置消息参数（`@file` 不计入） |

会话目录优先级：

```text
--session-dir > KIANA_CODING_AGENT_SESSION_DIR > settings.sessionDir > 默认 <agentDir>/sessions
```

互斥与冲突（都会在启动前报错并退出 `1`）：

- `--fork` 不能与 `--session`、`--continue`、`--resume`、`--no-session` 同时使用。
- `--session-id` 不能与 `--session`、`--continue`、`--resume` 同时使用。
- `--recover` 不能与 `--resume`/`-r`、`--session`、`--session-id`、`--fork`、`--worktree`、`--ephemeral`、`--serve`/`--serve-control`、`@file`、位置消息、`--input-format stream-json`、`--mode rpc`、`--mode acp`/`--acp`、`--settings -`/`--api-key-stdin` 等冲突选项同时使用；参数冲突在读取 stdin 前报错退出 `2`（详见 [headless](headless.md#continuity-与交互命令)）。
- 非法 `--session-id` 会报：只允许字母数字、`-`、`_`、`.`，且必须以字母数字开头和结尾。

其他解析边界：

- `--name` 缺值时报错；它会把下一个 token 当作值消费，即使这个 token 以 `-` 开头。
- `--fork` 可以与 `--session-id` 一起用；如果目标 ID 在当前项目已存在，会报
  `Session already exists with id '<id>'` 并退出 `1`。
- `--export` 不要求模型可用；导出成功时 stdout 打印 `Exported to: <路径>`。
- `--export` 的输出路径取自**全局第一个位置消息参数**，不是限定在 `--export <file>` 之后；`@file` 走 file_args、不计入 messages。因此 `kiana out.html --export in.jsonl` 也会把 `out.html` 当作输出路径，常规写法是紧跟 `--export <file>` 再写一个路径。
- 省略 `--export` 的输出路径时，文件名由导出模块生成（本页不固化具体命名，未验证）。

示例：

```bash
kiana --continue "上次改到哪了？"
kiana --resume
kiana --session ~/.kiana/agent/sessions/--path--/session.jsonl
kiana --session-id refactor-auth --name "Refactor auth module"
kiana --fork abc123 --name "Try another approach"
kiana --export session.jsonl output.html
```

## 模型

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--provider <name>` | provider id | 与 `--model` 配合，缩小模型搜索范围；单独使用会报 `--provider requires --model` |
| `--model <pattern>` | 模型 pattern 或 ID | 支持 `provider/id` 与可选 `:<thinking>`，例如 `sonnet:high`、`openai/gpt-4o` |
| `--fallback-model <provider/model>` | 完整模型引用 | 可重复，按声明顺序完整覆盖 settings 的 `fallbackModels` |
| `--account <alias>` | 字符串 | 为 Agent 文本请求选择已经保存的 OpenRouter 账号。见[账号绑定](accounts.md#在-agent-文本命令中固定-openrouter-账号) |
| `--api-key <key>` | 字符串 | 本次运行的 API key；默认从 provider 环境变量读取，不写入磁盘 |
| `--api-key-stdin` | 无 | 从 stdin 读本次 API key。用参数提供提示内容，不能与 `--api-key`、RPC、ACP、`--input-format stream-json` 或 `--settings -` 一起使用 |
| `--thinking <level>` | `off` / `minimal` / `low` / `medium` / `high` / `xhigh` / `max` | 设置思考级别；非法值只打印 `Warning`，不中止启动 |
| `--models <patterns>` | 逗号分隔的 pattern | 为会话指定候选模型范围，支持 glob 与模糊匹配。`Ctrl+P` 打开命令面板，输入 `/model` 选择模型 |
| `--list-models [search]` | 可选搜索串 | 列出可用模型后退出；搜索串不能以 `-` 或 `@` 开头，否则退化为无搜索 |

未指定 `--model` 时，初始模型来自 settings 的 `defaultProvider` / `defaultModel`，或 `--models`
范围内的默认模型/第一项；显式 `--thinking` 最后覆盖以上来源的思考级别。`--api-key` 要求先选出
模型；没有 `--model` / `--models` 时会报 `--api-key requires a model ...` 并退出 `1`。
`--fallback-model` 在末尾或紧跟其他 flag 时，打印一行用法并退出 `2`。
空字符串会产生 `empty --fallback-model ignored` 警告，启动继续。候选切换仅作用于发生过载的回合。

示例：

```bash
kiana --model sonnet:high "Solve this problem"
kiana --model openai/gpt-4o "Refactor this module"
kiana --provider openai --model gpt-4o-mini
kiana --models "github-copilot/*"
kiana --models sonnet:high,haiku:low
kiana --thinking high
kiana --list-models sonnet
```

## 工具

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--no-tools`, `-nt` | 无 | 禁用所有工具（内建与扩展） |
| `--no-builtin-tools`, `-nbt` | 无 | 只禁用内建工具，保留扩展/自定义工具 |
| `--tools`, `-t <tools>` | 逗号分隔的 allowlist / pattern | 只启用匹配的工具；MCP 工具默认保留，除非条目以 `mcp__` 开头；`+name` / `-name` 用于在默认集合上增删 |
| `--exclude-tools`, `-xt <tools>` | 逗号分隔的 denylist / pattern | 禁用匹配的工具；作用于所有工具，包括 MCP |
| `--no-mcp` | 无 | 关闭内建 MCP 支持：不连接服务器，也不暴露 MCP 工具 |
| `--agents <json\|@file>` | 内联 JSON 或 `@文件路径` | 为本次会话定义[子 Agent 配置](subagents.md)。JSON 对象用名称作键，JSON 数组中每项填写 `name` |

内建工具名（`kiana --help=full` 的 Built-in Tools）：

| 名称 | 作用 | 默认 |
| --- | --- | --- |
| `read` | 读文件 | 启用 |
| `bash` | 执行 bash 命令 | 启用 |
| `powershell` | 执行 PowerShell 命令（Windows） | Windows 工具；默认集合不含，需显式启用 |
| `edit` | 查找/替换编辑 | 启用 |
| `write` | 写文件（创建/覆盖） | 启用 |
| `grep` | 搜索文件内容 | 只读，默认启用 |
| `find` | 按 glob 查找文件 | 只读，默认启用 |
| `ls` | 列出目录 | 只读，默认启用 |
| `notebook_edit` | 编辑 Notebook | 在本地会话使用默认工具且未设置 `defaultTools` 时启用 |
| `apply_patch` | 应用补丁 | 在指定模型上替代 `edit` |
| `lsp` | 查询语言服务器 | 默认关闭 |

说明：

- `--tools read,grep,find,ls` 把内建工具限制为这四个，并过滤未列出的扩展工具；MCP 工具仍会保留
  （除非 allowlist 里出现 `mcp__` 条目）。不要把它当成完整的只读权限边界，真正禁止写入要用
  `--permission-mode read-only`。
- `--tools` 的普通名单与 `+name` / `-name` 修饰符不能混用；`+name` / `-name` 只接受精确工具名，
  不接受 `*` 模式。
- `codemode` 与 `tool_search` 是内建扩展工具；未列入模型默认名单的模型默认不激活 `codemode`
  （当前默认名单为空），用 `--tools +codemode` 或 `--tools tool_search` 显式启用。
- `web_fetch` 默认激活；`web_search` 只有在注册时检测到 `BRAVE_API_KEY`、`BING_API_KEY` 或
  `GOOGLE_CSE_API_KEY` + `GOOGLE_CSE_CX` 才默认激活。两者都可用 `--tools` / `--exclude-tools`
  覆盖。
- `--no-mcp` 只关闭 MCP；`--no-extensions` 会关闭包括 MCP 在内的所有内建扩展。

示例：

```bash
kiana --tools read,grep,find,ls -p "Review the code in src/"
kiana --tools +codemode
kiana --tools read,bash,codemode,'mcp__radius__*'
kiana --exclude-tools bash
kiana --no-mcp
```

### SSH 远端工作区

```bash
kiana --remote ssh://user@build-host:2222/srv/project
kiana --remote user@build-host:/srv/project
```

`--remote` 通过 SSH 启动目标机器上的 `kiana-env`。内建文件与 shell 工具操作远端工作区，
会话、模型请求和模型凭据保留在本地。`--remote` 与 `--worktree`、`--ephemeral` 互斥。
由于远端工具读不到本机文件，超过 64 KiB 的管道 stdin 会被拒绝并以退出码 `1` 退出，
见 [无头模式 stdin](headless.md#stdin)。
通过 `--offline` 或 `KIANA_OFFLINE=1` 启用离线模式时，Kiana 会在建立 SSH 连接前拒绝 `--remote`。
有关主机密钥、守护进程选择和诊断，见 [kiana-env](../reference/kiana-env/README.md)。

## 权限

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--permission-mode <mode>` | `read-only` / `workspace` / `default` / `accept-edits` / `bypass` | 覆盖本次运行的权限模式 |
| `--allow <rule>` | 规则文本 | 追加允许规则；可重复 |
| `--deny <rule>` | 规则文本 | 追加拒绝规则；可重复；deny 永远优先 |
| `--ask <rule>` | 规则文本 | 追加询问规则，可重复。`deny` 永远优先 |
| `--yes`, `-y` | 无 | 无头模式下把没有外部回调或 UI 处理的 `Ask` 当作 Allow once，`Deny` 照常生效 |
| `--add-dir <dir>` | 目录 | 追加可写工作区根和指令导入允许根。可重复，指令发现规则见下文 |
| `--trust-project`, `--approve`, `-a` | 无 | 本次运行信任项目设置（含 `settings.local.json`）、agents、hooks、MCP、扩展、技能（含项目级 `.agents/skills`）、提示词、主题、`SYSTEM.md`、`APPEND_SYSTEM.md` 及项目、祖先与按需子目录指令。不写 `trust.json` |
| `--no-trust-project`, `--no-approve`, `-na` | 无 | 本次运行忽略项目设置（含 `settings.local.json`）、agents、hooks、MCP、扩展、技能（含项目级 `.agents/skills`）、提示词、主题、`SYSTEM.md`、`APPEND_SYSTEM.md` 及默认信任门下的项目、祖先与按需子目录指令。不写 `trust.json` |

主启动器的项目信任覆盖只适用于本次启动时的工作目录。恢复会话、切换运行环境或协议客户端指定其他目录时，Kiana 比较规范化路径，路径不同就按相应项目的信任记录重新判断。安装、更新和移除包等子命令独立解析参数，请使用 `--approve` / `-a` 或 `--no-approve` / `-na`。

| 沙箱选项 | 取值 | 说明 |
| --- | --- | --- |
| `--sandbox <mode>` | `auto` / `read-only` / `workspace-write` / `danger-full-access` | 覆盖本次运行的 `sandbox.mode` |
| `--sandbox-backend <backend>` | `auto` / `bubblewrap` / `landlock` / `seatbelt` / `none` | 覆盖本次运行的 `sandbox.backend` |
| `--no-sandbox` | 无 | 请求 `danger-full-access` 和 `none`。与前两项一起使用时退出 `1` |

沙箱限制受管子进程的执行环境。工具权限和项目信任由各自的规则决定。[沙箱与执行隔离](sandbox.md)

模式行为：

| 模式 | 行为 |
| --- | --- |
| `read-only` | 工作区内可读，拒绝写入。仅通过只读分类的内建 Bash 命令可执行，内建搜索与抓取仍可用。详见[计划模式与只读命令](permissions.md#计划模式与只读命令) |
| `workspace`（默认） | 工作区内读/写/可分析执行允许；区外与不可分析调用询问；MCP 询问；无 UI 时询问转拒绝 |
| `default` | 读允许；其余询问 |
| `accept-edits` | 工作区内写允许；区外写、执行、网络、MCP/其它询问 |
| `bypass` | 模式默认放行，仍记录决策。显式 Deny 与工作区边界拒绝仍生效，后者口径待产品确认 |

`--allow`、`--deny` 和 `--ask` 使用同一套规则语法。

| 写法 | 匹配对象 |
| --- | --- |
| `tool:<pattern>` 或裸工具名 | 工具名；`*` 用于开头/结尾通配 |
| `command:<words>` 或含空白的文本 | 命令前缀，Allow 仅匹配简单命令。以 `*` 结尾时是通配规则 |
| `path:<prefix>` 或绝对路径形态 | 路径前缀；`~`、`$`、`./`、Windows 盘符与 UNC 都识别 |
| `tool:` / `command:` / `path:` 的 `=` 形式 | 同上 |
| `glob:actions=read,write:<pattern>` | 动作列表必填且非空，用 `read`、`write` 指定要匹配的路径动作 |
| `domain:<host>` | 规范化后精确匹配域名，通配符无效 |
| `Tool(content)` | 按工具解析内容，例如 `Bash(git status)` 匹配精确命令，`Read(./src/**)` 匹配读路径 glob，`WebFetch(domain:example.com)` 匹配域名。详见 [括号语法](permissions.md#括号语法) |

示例：

```bash
kiana --permission-mode read-only -p "Review src/"
kiana --permission-mode accept-edits
kiana --permission-mode bypass
kiana --allow 'command:git status'
kiana --deny 'path:~/secrets'
kiana --allow 'tool:mcp__*'
kiana --allow 'Read(./src/**)'
kiana --allow 'domain:api.example.com'
kiana --ask 'WebFetch(domain:docs.example.com)'
kiana --deny 'glob:actions=write:./secrets/**'
kiana --add-dir ../shared-lib
```

优先级与启用条件（当前实现）：

1. 命令行 `--permission-mode` 覆盖 settings 和 env。
2. settings 的 `permissions` 对象优先于环境变量；`permissions.mode` / `permissions.defaultMode`
   决定该对象里的模式。只要对象生效（例如包含规则、目录或工作区边界键），环境变量就不再参与。
3. 环境变量 `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE`；两者都设置时按数组顺序先命中者
   优先（即 `KIANA_PERMISSIONS` 优先）。
4. 三个来源都没有时，会话默认启用 `workspace` 模式。

其他行为：

- 未给 `--permission-mode` 时，`--allow`、`--deny`、`--ask` 或 `--add-dir` 会叠加到会话现有策略。
  没有 settings 或环境变量配置时，会话使用 `workspace` 模式。直接用这些 flag 构造引擎时，
  工厂回退到 `default` 模式。显式关闭权限层后，需要用 `--permission-mode` 重新启用。
- CLI 的 `--allow`、`--deny` 和 `--ask` 规则仅对当前进程生效。
- 规则产生 Error 诊断或 glob 编译错误时，CLI 打印 `Invalid --allow rule "...": ...` 形式的错误，
  其中 flag 与实际输入一致，详情包含诊断 code。解析丢弃整条规则且没有 Error 诊断时，只打印
  `Invalid --allow rule "..."` 形式的错误。`--print` 等无头模式遇到这些启动错误时退出码为 `1`。
  可恢复的 Warning 可以保留收紧后的规则，详见 [规则诊断](permissions.md#规则诊断)。
- `Ask` 由外部回调、审批 UI、`--yes` 按顺序处理，均不可用时拒绝。`--yes` 的 Allow once
  会写入 `permission_decided` 审计事件。权限规则及模式仍先于这些审批选项生效。
  见 [外部权限回调](headless.md#外部权限回调)。
- settings 的 `permissions.disableBypassPermissionsMode` 可以禁止 `bypass`；managed 策略还可以
  限制可用的 allow 规则和 MCP 服务器列表。

完整的审批作用域、持久化与沙箱行为见 [权限与审批](permissions.md)；schema 外的 `permissions`
字段见 [设置](settings.md)。

## 计划模式

| Flag | 行为 |
| --- | --- |
| `--plan` | 启动时进入计划模式并使用 `read-only` 权限。无头启动请求使用 `advisory`，实际档位仍受托管设置约束 |
| `--planning <mode>` | 设置本次运行的档位 `off`、`advisory`、`approval` 或 `strict` |
| `--plans-dir <dir>` | 覆盖本次运行的计划文件目录，使用 `planning.plansDirectory` 的路径校验 |

`--permission-mode plan` 是已弃用的 `--plan` 兼容写法。启动计划模式与 `--permission-mode bypass`、`--planning off` 冲突。无头模式中使用 `advisory` 可批准已有计划。`approval` 和 `strict` 的退出工具需要交互 UI。

`KIANA_PLANNING=0` 关闭规划，`KIANA_PLANNING=1` 默认选 `approval`。`KIANA_PLANNING_MODE` 接受上述四个档位，环境层的 `0` 优先于该字段。显式 `--plan` 可以覆盖环境层的关闭值。用 `KIANA_PLANS_DIR` 设置目录。专用 flag 和通用 CLI 配置覆盖环境变量，托管的 `planning.planMode` 优先。详见[规划设置](settings.md#planning)。

## 扩展资源

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--extension`, `-e <path>` | 扩展文件或 `builtin:<name>` | 追加扩展；可重复 |
| `--no-extensions`, `-ne` | 无 | 关闭扩展发现与内建扩展；显式 `-e` 路径仍生效 |
| `--skill <path>` | skill 文件或目录 | 追加 skill；可重复 |
| `--no-skills`, `-ns` | 无 | 关闭 skills 发现与加载 |
| `--prompt-template <path>` | prompt 模板文件或目录 | 追加 prompt template；可重复 |
| `--no-prompt-templates`, `-np` | 无 | 关闭 prompt template 自动发现。显式 `--prompt-template` 和内置 `/init` 仍可用 |
| `--theme <path>` | 主题文件或目录 | 追加主题；可重复 |
| `--use-theme <name[/name]>` | 主题名 | 本次运行的初始交互主题 |
| `--no-themes` | 无 | 关闭主题发现与加载 |
| `--no-context-files`, `-nc` | 无 | 关闭所有层的项目指令发现、导入与按需子目录加载 |
| `--system-prompt <text>` | 文本或已存在文件的内容 | 替换默认 system prompt |
| `--append-system-prompt <text>` | 文本或已存在文件的内容 | 追加到 system prompt；可重复 |

说明：

- 内建扩展名为 `llama.cpp`、`codemode`、`tool-search`、`mcp`；可以用 `builtin:<name>` 显式加载。
  `--no-mcp` 只关闭其中的 MCP，`--no-extensions` 会关闭全部内建扩展。
- 不加 flag 时的资源发现目录：

| 资源 | 全局 | 项目（受信时） |
| --- | --- | --- |
| extensions | `<agentDir>/extensions` | `<cwd>/.kiana/extensions` |
| skills | `<agentDir>/skills` | `<cwd>/.kiana/skills` |
| prompts | `<agentDir>/prompts` | `<cwd>/.kiana/prompts` |
| themes | `<agentDir>/themes` | `<cwd>/.kiana/themes` |

- `--system-prompt` 与 `--append-system-prompt` 的每一项都按“指向已存在的文件则读取内容，否则按
  字面文本”解析。显式 `--system-prompt` 优先于自动发现的受信项目 `.kiana/SYSTEM.md` /
  `<agentDir>/SYSTEM.md`；没有显式给 `--append-system-prompt` 时，还会自动读取受信项目的
  `.kiana/APPEND_SYSTEM.md` 或全局 `<agentDir>/APPEND_SYSTEM.md`（存在时）。
- 资源路径也可以写进 settings 的 `extensions` / `skills` / `prompts` / `themes` / `packages`
  键；详见 [设置](settings.md)。
- `--add-dir` 可重复传入目录。设置 `instructions.additionalDirectories: true` 后，Kiana 在 cwd 祖先链之后按传入顺序检查这些目录的顶层候选。该设置默认为 `false`，`--add-dir` 仍可提供导入允许根。加上 `--no-context-files` 会关闭指令发现和导入，工具仍可按权限访问追加目录。[项目指令](project-instructions.md)

示例：

```bash
kiana -e ./my-extension.ts
kiana -e builtin:codemode
kiana --skill ./skills/review
kiana --prompt-template ./prompts/release.md
kiana --theme ./themes/night.json --use-theme night
kiana --no-context-files
kiana --append-system-prompt "回答时先给结论。"
kiana --append-system-prompt ./APPEND_SYSTEM.md
```

## 输出模式

| Flag | 取值 | 说明 |
| --- | --- | --- |
| `--print`, `-p` | 无 | 进入非交互模式 |
| `--mode <mode>` | `text`（默认）/ `json` / `rpc` / `acp` | `json` 是 `stream-json` 输出的旧入口，`rpc` 启动独立协议，`acp` 启动编辑器协议 |
| `--acp` | 无 | 等同于 `--mode acp` |
| `--output-format <format>` | `text` / `json` / `stream-json` | 显式值优先于 `--mode json`，两者均省略时默认为 `text` |
| `--input-format <format>` | `text`（默认）/ `stream-json` | `stream-json` 要求有效输出为 `stream-json`，与位置提示和 `@file` 互斥 |
| `--json-schema <schema-or-file>` | 内联 JSON 对象 / `@path` / 文件路径 | 默认无 schema。只支持 `json` 或 `stream-json` 输出，启动时校验 |
| `--permission-prompt-tool <tool>` | `stdio` / `mcp__<server>__<tool>` | 默认无外部回调。回调优先于 UI 和 `--yes`。`stdio` 要求 `--input-format stream-json`，MCP 形式要求工具已配置且可用 |
| `-o <file>`, `--output-last-message <file>` | 文件路径 | 默认不写文件。启动时绑定目标，仅成功轮写入 |
| `--export <file> [output]` | 输入会话文件；可选输出路径 | 导出 HTML 后退出；不进入会话 |

从 `--output-format` 到 `-o/--output-last-message` 的五个选项都隐含非交互，且与
`--mode rpc` 互斥。取值或组合校验失败时退出 `1`。

### text

- 离线运行 `--print "/work list"`、`--print "/work"` 和 `--print "/work bogus"`，分别显示账本状态、活动工作状态和用法，退出码为 0、0 和 1。三条命令均不请求模型。Windows 开发版也使用程序默认的主线程栈，无需调整启动参数。重新打开同一项目的 Work 后，`/work list` 仍会列出已有工单。Windows 上关闭写入会话后，`work list --json` 可以读取已有账本。会话仍在写入时会拒绝读取。
- `kiana --print "/context"` 在 stdout 输出上下文摘要，`kiana --print "/context all"` 还显示请求分段和指令诊断。会话需有可用模型用于估算，报告本身无需请求模型。
- `kiana --print "/init"` 在无界面模式展开提示模板，让模型分析仓库并创建 `AGENTS.md`，工具执行受当前权限限制；`/compact`、`/model`、`/plan` 等仍按无头命令规则拒绝。
- 普通提示的 stdout 只写最后一条 assistant 消息的 text 块，每块后追加换行。
- 诊断、警告、错误写 stderr。
- 最后一条 assistant 的 `stopReason` 为 `error` / `aborted` 时退出 `1`；`length` 或本地预算 cap
  也会在写出文本后退出 `1`。

### json

- 每条提示只向 stdout 写一行 `result`。`/context`、`/permissions` 等可本地执行的面板命令
  把文本放入成功结果。

### stream-json

- stdout 依次写出可用的会话头、会话事件及每条提示的 `result`。stdio 权限回调的控制消息也在此流传输。
- 两种 JSON 输出均将诊断写到 stderr，正常结束时按最后一条 `result.is_error` 返回 `0` 或 `1`。
  见 [结果对象](headless.md#结果对象)。

### rpc

- stdout 独占 RPC 协议字节；普通输出改走 stderr。
- `@file` 参数在 RPC 模式会被拒绝：`Error: @file arguments are not supported in RPC mode`，
  退出 `1`。
- 外部客户端可以使用 `kiana-rpc` 强制以 RPC 启动；本页不展开 RPC 协议帧。

### acp

`kiana --mode acp` 与 `kiana --acp` 使用 stdin/stdout 和外部编辑器的 Agent Client Protocol 客户端通信。由客户端建立会话、提供提示、处理权限请求。普通位置提示、`@file`、`--print`、打印输入输出选项和单独权限回调均不适用于 ACP。集成方式见[无头模式](headless.md#agent-client-protocolacp)。JetBrains IDE 可用 `kiana ide install jetbrains` 写入 `~/.jetbrains/acp.json` 的 `agent_servers.Kiana`，见 [JetBrains IDE 接入（ACP）](jetbrains.md)。

### export

`--export` 在创建会话之前处理，因此不要求模型可用：

```bash
kiana --export ~/.kiana/agent/sessions/--path--/session.jsonl
kiana --export session.jsonl output.html
```

成功时 stdout 打印 `Exported to: <路径>` 并退出 `0`；失败退出 `1`。

## daemon

| 参数 | 作用 |
| --- | --- |
| `--serve` | 启动会话事件服务，提供 SSE、WebSocket 和 HTTP 最新事件页 |
| `--serve-addr <host:port>` | 只接受数字 loopback 地址，默认 `127.0.0.1:0` |
| `--serve-token <token>` | 指定 bearer，省略或传空串时由系统随机源生成 |
| `--serve-control` | 启用配对控制和 WP21 v3 RPC |

```bash
kiana --serve --serve-addr 127.0.0.1:8787
```

从 stderr 读取实际监听地址和 bearer。 `GET /healthz` 可检查监听器。 `GET /events/latest` 使用 bearer 请求头，`GET /events` 也支持一次性票据。浏览器以 bearer 向 `POST /events/ticket` 申请票据，再用 `?ticket=` 连接事件流。使用 `?token=` 会被拒绝。

`--serve-control` 开启 `POST /pair` 和 `POST /rpc`。可以在无 TTY 或尚未配置模型时启动事件服务。模型请求需要可用模型和凭据。 [Daemon 端点与示例](daemon.md) · [安全边界](../../../SECURITY.md#daemon-与-host)

### `kiana-host`（外部集成宿主）

独立二进制 `kiana-host` 为外部 IDE、ACP 客户端与其他宿主集成提供本地服务。VS Code 的 Kiana 启动扩展直接打开 CLI。

```text
kiana-host [--protocol wp21] --session <path> [--token-env <VAR>]
                           [--cwd <path>] [--log <path>] [--offline] [--no-extensions]
kiana-host --protocol http [--listen 127.0.0.1:0] [--token-env <VAR>]
                           [--print-ready-json] [--cwd <path>] [--log <path>]
                           [--offline] [--no-extensions]
kiana-host --protocol acp [--cwd <path>] [--log <path>] [--offline] [--no-extensions]
kiana-host pm [--listen 127.0.0.1:8788]
kiana-host --print-schema
```

| 选项 | 说明 |
| --- | --- |
| `--protocol wp21` / `--session <path>` | 默认协议，使用 stdio 并打开指定的会话文件。HTTP 和 ACP 模式由各自的会话入口管理 |
| `--protocol http` | 启动本地回环 HTTP / SSE / WebSocket 宿主（IDE Daemon API `v1`），仅允许绑定回环地址 |
| `--listen <host:port>` | 回环监听地址，默认 `127.0.0.1:0`（仅 `--protocol http`） |
| `--token-env <VAR>` | 读取鉴权令牌的环境变量名，默认 `KIANA_HOST_TOKEN`。HTTP 必须预先配置，WP21 stdio 缺省时生成，ACP 由协议管理 |
| `--print-ready-json` | 监听就绪后向 stdout 打印单行 JSON 就绪握手信息，供宿主客户端读取监听地址等信息 |
| `--cwd <path>` | 指定工作区根目录，强制限制文件、LSP 与终端边界 |
| `--protocol acp` | 以 Agent Client Protocol（ACP）stdio 模式运行 |
| `pm [--listen <host:port>]` | 启动独立的本地 PM 服务，默认 `127.0.0.1:8788`。先用 `kiana login --device-code` 登录并保持在线。就绪后 stdout 输出含 `mode` 和 `origin` 的单行 JSON |
| `--print-schema` | 输出宿主控制面 JSON Schema 并退出 `0` |

所有 HTTP 请求均校验 Origin 与会话 Bearer Token，并结合工作区信任（Workspace Trust）隔离未受信仓库。VS Code 扩展的使用方式见 [VS Code 扩展与外部 IDE 集成](ide.md)。

## 诊断

| Flag | 说明 |
| --- | --- |
| `--verbose` | 强制 verbose 启动，覆盖 settings 的 `quietStartup` |
| `--offline` | 关闭启动期网络操作，等价于 `KIANA_OFFLINE=1` |

`kiana doctor` 完整用法：

```text
kiana doctor [--help]
kiana doctor --env
kiana doctor --cloud-capabilities
kiana doctor --json [--strict] [--offline]
kiana doctor --strict [--offline]
kiana doctor --bundle <path>
kiana doctor --bundle-preview [--bundle <path>]
```

- 默认运行只读环境体检：检查版本/平台、终端能力、`settings.json` / `models.json` / `models.d` / `auth.json`、会话目录、磁盘余量、沙箱后端、最近崩溃记录、滚动日志与配置审计日志。`models.json` 语法或字段错误会报告坏文件与行列。全部为 OK 或 WARN 时退出 `0`，出现 FAIL 时退出 `1`；加上 `--strict` 时任何 WARN 或 FAIL 均退出 `1`。
- `kiana doctor --env` 在 stdout 输出按变量名排序的 `NAME CLASS ORIGIN VALUE` 表，凭据值脱敏为 `***`，未设置且无常量默认值的项显示为 `-`，退出 `0`。
- `kiana doctor --cloud-capabilities` 输出当前配置的云服务能力 JSON。离线、未配置或旧版服务没有能力清单时，输出不可用提示，退出 `0`。
- `config.inactive` 按来源列出本次读取的配置层中已知没有作用的键和可用的替代键，不打印值，也不修改文件。命中时显示 `WARN`，`--strict` 退出码为 `1`。JSON 报告见 `config.inactive`。
- `kiana doctor --offline` 跳过网络检查。
- `kiana doctor --json` 输出紧凑 JSON（顶层 `ok`、`checks`、`config`），报告中主目录路径前缀替换为 `~`。
- **`kiana doctor --bundle-preview`**：全程离线采集并向 stdout 输出 JSON，列出拟写入 ZIP 的文件清单与脱敏统计，不写磁盘，退出 `0`。
- **`kiana doctor --bundle <path.zip>`**：全程离线采集并将脱敏后的诊断包写入指定新路径的 ZIP 归档（自动脱敏 API Key、Bearer Token、代理凭据和隐私路径，不导出 `auth.json` 原始凭据），成功退出 `0`。

`kiana -p "/doctor --json"` 和 `kiana --no-session -p "/doctor --json"` 都走同一只读诊断入口（导出 ZIP 请直接运行 `kiana doctor --bundle <path.zip>`）。详见 [无头模式的 Doctor JSON](headless.md#doctor-json)。

诊断约定：

- 参数错误、运行时错误和警告分别以 `Error:` / `Warning:` 前缀写 stderr。
- `--help`、`--version`、`--list-models`、`--export` 的元数据输出保留在 stdout。
- 非交互模式的普通文本会被改道 stderr，stdout 留给协议/最终回答。
- `--offline` 关闭启动期与后台网络操作（包括模型目录刷新）；显式命令如 `kiana update --models`
  仍可打开网络。web 工具等运行期网络访问仍取决于权限、沙箱与网络环境。

## 预算与循环保护

| Flag | 取值 | 效果和缺省行为 |
| --- | --- | --- |
| `--max-turns <n>` | 正整数 | 覆盖 `budget.maxTurns`，未配置则无轮数上限 |
| `--max-tokens <n>` | 正整数 | 覆盖 `budget.maxTokens`，未配置则无 token 上限 |
| `--max-cost-usd <usd>` | 正有限数 | 覆盖 `budget.maxCostUsd`，未配置则无成本上限 |
| `--max-wall-clock-ms <ms>` | 正整数，毫秒 | 覆盖 `budget.maxWallClockMs`，未配置则无墙钟时间上限 |
| `--no-loop-guard` | 无 | 将 `loopGuard.enabled` 设为 `false`，未配置时默认为 `true` |
| `--loop-guard-stop` | 无 | 将 `loopGuard.stopOnDetection` 设为 `true`，未配置时默认为 `false` |

预算和循环保护均按 **CLI > 会话（session）> settings > 内置默认值** 逐字段合并。
四项预算可同时设置。两个循环保护开关也可同时设置，此时 `enabled = false`，停止策略不会触发。
这六个选项本身不选择运行模式。见 [预算与循环保护](headless.md#预算与循环保护)。

## 子命令

### `kiana doctor`

`kiana doctor` 检查当前环境。环境变量、诊断包和机器可读输出见[诊断](#诊断)。

### `kiana work`

`kiana work` 先打开个人 Work 标签，`kiana work --web` 启动本机网页。`kiana work --help` 列出团队、项目和派工操作。该项目自己的 PM 会话用 `kiana --app work` 打开。见[使用 Agent 和 Work](agent-and-work.md)。

### `kiana daemon`

`kiana daemon --executor --allow-root <目录>... [--project <别名>]... [--project-description <别名=简介>]...` 在当前设备启动执行者。默认只读取已登记项目。`--allow-write`、`--allow-execute`、`--allow-network` 逐级扩大本次执行上限。`kiana daemon status [--json]` 查看状态，`pause` 暂停接新任务，`resume` 恢复，`stop` 停止并中断未完成的派工。详情见[设备上接单](daemon.md#在另一台电脑上接单)。

### `kiana backup`

`kiana backup status [--json] [--offline]` 查看加密备份设置、登录和云端分片。`now [--json]` 立即备份，`restore [目标] [--copy|--skip-existing] [--json]` 可按会话 ID、项目别名或备份 ID 恢复。`kiana backup key export <新文件>`、`key import <私密文件>` 和 `key rotate <旧密钥归档文件> --confirm-empty-cloud` 管理恢复密钥。轮换要求该账号云端没有备份。默认关闭，用户设置 `backup.enabled` 控制是否启用。见[加密备份与跨设备恢复](backup.md)。

### `kiana login` / `kiana devices`

`kiana login` 或 `kiana login --device-code [--name <设备名>]` 登记并登录设备。`kiana auth device-code` 和 `kiana login --device-code --ephemeral` 仅在本次进程做临时配对。离线模式不发起设备认证。用 `kiana auth login --provider <渠道>` 配置模型渠道。

`kiana devices list [--json]` 查看设备，`usage [--json]` 查看额度，`revoke <ID>` 吊销设备，`logout [--local]` 退出本机设备登录。`--local` 只移除本机凭据。见[账号服务](cloud.md)。

未配置账号服务时，`kiana login` 会提示三条路径：用别人提供的服务地址（设置 `KIANA_API_BASE_URL` 后 `kiana login --device-code`）、自己部署（`kiana cloud deploy`，需要 Node.js 24.2 或更高版本，先 `npx wrangler login`）、或只在本机使用（无需账号服务；如需登录模型供应商，运行 `kiana auth login --provider <名称>`）。

### `kiana cloud deploy`

`kiana cloud deploy [--name <Worker>] [--yes] [--push] [--force]` 下载与本机 kiana 同版本的账号服务发行包并部署到 Cloudflare，成功后保存服务地址并进入 `kiana login --device-code`。需要 Node.js 24.2 或更高版本，先运行 `npx wrangler login`。会把服务地址保存到本机，不能与 `--ephemeral` 或 `--no-config` 一起使用。见[账号服务](cloud.md)。

### `kiana terminal`

`kiana terminal [--name <名称>] [--work] [--offline] [--attach]` 在 Linux 或 macOS 启动或接回[常驻终端](daemon.md#常驻终端与-ssh-续接)。默认名称 `main`，`--work` 只影响首次启动，`--attach` 只接入既有终端。`Ctrl+]` 分离，`Ctrl+D` 退出（还有未完成的任务、工具审批卡或项目审批卡时会先问「在后台继续」「停止」「取消」）。`--list` 列出后台终端，`--stop --name <名称>` 停止它。普通 `kiana` 在 Linux 和 macOS 上默认自动进入常驻终端（按项目目录生成会话名，重开时提示按 Enter 接上）；设 `KIANA_KEEP_ALIVE=0` 可关掉常驻，恢复关窗就停。Windows 不支持常驻。

### `kiana worktree`

`kiana worktree create [name] [--carry-dirty] [--json]`、`list [--json]`、`remove <name> [--force] [--delete-branch] [--json]`、`sweep [--dry-run] [--force] [--json]` 管理项目工作树。主命令的 `--worktree[=<name>]` 会在启动前选择工作树。

`--carry-dirty` 把源仓库的已暂存、未暂存补丁和非忽略未跟踪文件带进新工作树，并保留干净的子模块索引指针变更（新工作树只写入 gitlink，不初始化子模块工作区，子模块内文件不会检出），但**不复制子模块内部的未提交改动**。复制前若发现任何已初始化子模块有未提交或未跟踪文件，创建会直接报错中止（错误信息列出子模块相对路径，并提示先在子模块内提交或 `git stash`，或不带 `--carry-dirty` 重试），同时回滚已创建的临时 worktree、分支和记录，源目录文件保持不变。仅变更已提交的 gitlink 指针、干净子模块、未初始化子模块和纯父仓库改动都可以正常创建；子模块预检流式读取索引清单，仓库里普通已跟踪文件很多、`git ls-files --stage -z` 超过 8 MiB 时也不会因单次输出上限被误判失败。`--json` 下成功返回 `"created": true` 与 `"carriedDirty": true|false`；创建失败返回非零退出码，stdout 输出 `{"carriedDirty":false,"created":false,"error":"..."}`，stderr 输出 `Error: ...`，不会把未完整携带误报成成功。

### `kiana flow`

```text
kiana flow list
kiana flow preview <name>
kiana flow run <name> [key=value ...]
kiana flow run --yes <name> [key=value ...]
kiana flow status [run]
kiana flow resume <run>
kiana flow approve <run>
kiana flow stop <run>
```

运行项目 `.kiana/workflows/<name>.yaml` 里的流程。`list` 列名字和最近状态，`preview <name>` 先看每一步和粗略花费量级，`run` 默认只打印步骤和花费、不开始，确认后加 `--yes` 才运行。输入写成 `key=value`，值里有空格或要当字符串时用引号（如 `notes="fix bug"`，引号内用 `\"` 和 `\\` 转义）。遇到人工确认会打印 run id 并退出，不会自动批准；用 `kiana flow approve <run>` 继续。失败后 `kiana flow resume <run>` 从失败那步接着跑，已完成的步骤不重跑。`status` 随时看进度。`stop` 停止后不能再 resume。项目未信任时 `run`/`resume`/`approve` 会被拒绝，先 `/trust`。退出码：命令本身成功 `0`（流程节点失败时文本写明失败节点，退出码仍是 `0`），被拒绝或命令出错 `1`，用法错误 `2`。见[使用 Agent 和 Work](agent-and-work.md)。

### `kiana telemetry`

`kiana telemetry show` 查看待发送的产品事件，`clear` 丢弃队列。用 `kiana config set telemetry.product true|false` 修改开关。

### `kiana rpc` / `kiana host`

`kiana rpc` 启动 RPC，等同于 `kiana-rpc` 或在参数前加入 `--mode rpc`。`kiana host` 启动 `kiana-host` 本地协议服务。它们占用自己的协议 stdout，诊断写 stderr。

### `kiana packages`

`kiana packages` 打开终端资源配置，默认编辑用户设置。用 `-l` 或 `--local` 从项目作用域开始，也可在面板按 `Tab` 切换。项目必须受信，启动时可用 `--approve` 或 `--no-approve` 明确决定。无子命令的 `kiana config` 仍是弃用别名。

stdout 不是终端时（例如管道、重定向或脚本里）不打开选择界面，改为向 stdout 输出一份文字清单：按 `Global resources:` / `Project resources:` 分组（项目作用域只列出项目自己的资源），列出 Extensions、Skills、Prompts、Themes 的条目、启用状态（`[x]` 已启用、`[ ]` 已停用）和路径；没有资源时输出 `No resources found.`。`kiana config`（无子命令）在同样情况下也输出这份清单，弃用提示仍写 stderr。

### `kiana sessions`

```text
kiana sessions list [--all] [--json]
kiana sessions doctor [<file-or-directory> | --all]
kiana sessions repair [<file-or-directory>] [--dry-run | --apply]
kiana sessions purge [--dry-run | --apply]
```

`list` 默认列当前项目，可用 `--all` 查看全部项目。`doctor` 只读诊断，遇到不可修复的损坏
时退出 `1`。`repair` 默认预览当前项目，可传一个文件或目录，`--apply` 在备份后写入。`purge` 使用
`sessionRetention` 策略，默认预览，实际清理默认移入 `.trash/<run-id>/`。
详见 [会话维护](sessions.md#会话维护与保留)。

### `kiana stats`

```text
kiana stats [--days <n>] [--since <date>] [--until <date>]
            [--model <model>] [--project <project>] [--no-cache] [--json] [--pretty]
```

统计本地会话数据，包括每日消息数、各模型 token、会话数和连续活跃天数。
`--days` 限定最近天数，`--since` / `--until` 限定日期范围，`--model` 和 `--project`
按模型和项目过滤。`--no-cache` 跳过缓存读写。`--json` 输出紧凑 JSON，`--pretty` 输出缩进 JSON。日期范围非法时
退出 `2`，错误码为 `invalid_range`。

### `kiana skill lint`

```text
kiana skill lint [路径…]
```

检查技能目录：混进来的 `.git`/缓存/编译产物、指向不存在文件的 Markdown 链接、未被引用的参考文件、重复的大素材、过长正文和重复目录（如 `reference/` 与 `references/`）。路径可以是技能目录、技能根目录或某个 `SKILL.md`；不指定路径时检查存在的 `<agentDir>/skills` 和 `<cwd>/.kiana/skills`。

没有问题时输出 `已检查 N 个技能，没有发现问题。` 并退出 `0`；发现问题时逐条列出类别、技能名、相对路径和说明并退出 `1`；未知子命令、未知选项或显式路径不存在时退出 `2`。安装和更新技能包时也会自动列出同样的问题。详见 [Skills 与扩展](skills-and-extensions.md#技能体检kiana-skill-lint)。

### `kiana protocol assistants`

查看 Codex CLI、Claude Code、Gemini CLI 的同名文件候选。命令只检查 `PATH` 中的绝对目录，跳过当前工作目录及其子目录。Codex 和 Claude 的 ACP 适配器单独列出。Unix 要求普通文件带执行位，Windows 检查 `.exe`、`.cmd` 和 `.bat`。未发现只表示在检查范围内没有找到匹配项。

清单只显示固定名称和检查结果。Kiana 不启动这些程序，不读取第三方配置或凭据，也不会授予权限。版本、登录状态和 ACP 兼容性均未核实，用量未知。当前还不能向这些候选派活。

### `kiana protocol migrate`

```text
kiana protocol migrate [--dir <agentDir>] [--rollback] [--dry-run]
```

预览或迁移控制面事件日志。`--dir` 指定 agent 数据目录，省略时使用当前 agent 目录。`--rollback` 撤销 v3 迁移，组合 `--dry-run` 可先查看涉及的文件。
详见 [迁移与回滚](../reference/control-protocol-v3.md#迁移与回滚)。

### `kiana install`

```text
kiana install <source> [-l] [--approve|--no-approve]
```

安装包并把 source 写入 settings。

| 选项 | 说明 |
| --- | --- |
| `-l`, `--local` | 写入项目 settings（`.kiana/settings.json`），而不是全局 settings |
| `--approve`, `-a` | 本次命令信任项目本地文件 |
| `--no-approve`, `-na` | 本次命令忽略项目本地文件 |

支持的 source 形式：

```text
npm:@foo/bar
git:github.com/user/repo
git:git@github.com:user/repo
https://github.com/user/repo
ssh://git@github.com/user/repo
./local/path
```

示例：

```bash
kiana install npm:@foo/bar
kiana install git:github.com/user/repo
kiana install ./local/path
kiana install npm:@foo/bar -l
```

缺少 source 时打印 `Missing install source.` 和用法，退出 `1`；安装失败退出 `1`。

### `kiana remove` / `kiana uninstall`

```text
kiana remove <source> [-l] [--approve|--no-approve]
kiana uninstall <source> [-l]
```

从 settings 移除包及其 source。`uninstall` 是 `remove` 的别名。

```bash
kiana remove npm:@foo/bar
kiana uninstall npm:@foo/bar
kiana remove npm:@foo/bar -l
```

### `kiana update`

```text
kiana update [source|self|kiana] [--self|--extensions|--models|--all]
             [--extension <source>] [--approve|--no-approve] [--force]
```

更新 kiana、已安装包或模型目录。

| 选项 / 位置参数 | 说明 |
| --- | --- |
| 无参数 / `self` / `kiana` | 只更新 kiana（默认） |
| `<source>` | 只更新指定包 |
| `--self` | 只更新 kiana |
| `--extensions` | 只更新已安装包 |
| `--models` | 只刷新模型目录 |
| `--all` | 更新 kiana 和已安装包（不包含模型目录） |
| `--extension <source>` | 只更新一个包 |
| `--check` | 只检查 Kiana 是否有新版本并说明怎么更新，不安装 |
| `--force` | 即使当前已是最新版本也重新安装 kiana |
| `--approve`, `-a` | 本次命令信任项目本地文件 |
| `--no-approve`, `-na` | 本次命令忽略项目本地文件 |

目标之间互斥；例如 `--all` 与具体 source、`--models` 与 source、`--extension` 与 `--self`
混用会报错并退出 `1`。

`kiana update --check` 不需要 `--self`，所有安装方式都能直接运行：查询最新版本后向 stdout 输出当前版本、最新版本和对应的更新方式（独立安装给出 `kiana update --self`，npm/bun/pnpm/vp/brew 给出对应包管理器升级命令，识别不出安装方式时给出发布页链接）。已是最新版本时只说明当前版本和最新版本。检查失败（例如离线或无法确定最新版本）写 stderr 并退出 `1`。`--check` 不能和 `--force`、`--yes`、`--dry-run` 或其他更新目标一起用。

```bash
kiana update                    # 只更新 kiana
kiana update --check            # 检查 Kiana 是否有新版本并给出更新命令
kiana update --all              # 更新 kiana 和所有已安装包
kiana update --models           # 只刷新模型目录
kiana update npm:@foo/bar       # 更新指定包
kiana update --extension npm:@foo/bar
kiana update --self --force     # 强制重装 kiana
```

原生独立二进制的自更新需要 Ed25519 签名。v0.1.0 采用 GitHub 构建证明，升级时请使用[安装脚本或手动下载](getting-started.md#1-安装)。下列选项适用于启用了签名更新的发行渠道。

```text
kiana update --self [--check] [--yes] [--dry-run] [--json]
                    [--install-root <path>] [--manifest <path-or-url>]
```

`--check` 只检查版本，`--dry-run` 预览计划，`--yes` 执行安装，`--json` 输出机器可读结果。
原生更新在读取版本或安装归档前，使用内置的发布公钥验证 `manifest.json` 和同目录下的 `manifest.json.sig`。
自托管镜像或本地测试可将 `KIANA_RELEASE_UPDATE_KEYS` 设为非空值，用逗号分隔的 `keyId=64位十六进制公钥` 替换内置信任配置。
[发布、版本与兼容性](../13-release-and-compatibility.md)

### `kiana list`

```text
kiana list [--approve|--no-approve]
```

列出用户与项目 settings 中安装的包：

```bash
kiana list
kiana list --approve
```

没有安装包时输出 `No packages installed.`。

### `kiana config`

`kiana config` 提供结构化设置管理子命令（`get|set|unset|explain|validate|schema|backups|rollback`），同时向下兼容已弃用的资源配置 TUI（建议改用 `kiana packages [-l]`）：

```text
kiana config get <key> [--json] [--scope <scope>]
kiana config set <key> (<value> [--string] | --json-value <json>) [--json] [--scope <scope>] [--approve] [--expected-fingerprint <sha256|none>]
kiana config unset <key> [--json] [--scope <scope>] [--approve] [--expected-fingerprint <sha256|none>]
kiana config explain <key> [--json] [--scope <scope>]
kiana config validate [--json] [--scope <scope>]
kiana config schema [--json] [--pretty] [--out <path>]
kiana config backups --scope user|project|local
kiana config rollback --scope user|project|local [--to <version>] [--force]
kiana config [-l] [--approve|--no-approve]   # 已弃用，请改用 kiana packages [-l]
```

| 子命令 | 说明 |
| --- | --- |
| `get <key>` | 读取点分配置键的有效值或指定作用域的值；支持 `--json` |
| `set <key> <val>` | 写入配置键；默认按 JSON 解析，加 `--string` 强制按字符串，或用 `--json-value` 传入 JSON；支持 `--expected-fingerprint` 乐观锁防覆盖 |
| `unset <key>` | 从目标作用域删除配置键（仅允许 `global`/`user`、`project`、`local` 三个可写作用域） |
| `explain <key>` | 展示该键在所有配置层中的定义来源、覆盖链与最终生效值 |
| `validate` | 对原始配置文件执行严格校验并输出错误/警告诊断 |
| `schema` | 导出确定性的 Settings JSON Schema（`--pretty` 格式化、`--out <path>` 写入文件） |
| `backups` | 按 JSONL 列出指定作用域（`user`/`project`/`local`）的历史备份版本与 SHA-256 |
| `rollback` | 将指定作用域回滚到最近或 `--to <version>` 备份；检测到并发编辑时需 `--force` |

`set` 成功后，如写入的键目前没有作用，标准错误会逐项提示，并在有替代键时指出替代键。`--json` 同时返回 `warnings` 数组，每项包含 `code`（`inactive-setting`）、`key` 和 `replacement`（没有替代键时为 `null`）。警告只列键名，不含设置值。

脚本使用 `set --json` 时，未触发这类提示的响应保持原样。触发提示时，`value` 仍返回布尔值、数字和设置表限定的枚举值（如 `statusLine.type` 的 `items`）。自由文本（包括命令、代理地址和标题模板）、数组以及整组对象改为返回 `null`，避免回显敏感内容。原值仍保存在指定作用域。

示例：

```bash
kiana config get output_language --json
kiana config set output_language zh-CN --scope user
kiana config explain tuiMode
kiana config validate --json
kiana config schema --pretty --out settings.schema.json
kiana config backups --scope user
kiana config rollback --scope user --to 1
```

无子命令运行 `kiana config` 或 `kiana config -l` 会打印弃用提示并打开包资源 TUI（与 `kiana packages [-l]` 相同）。

### `kiana connect`

首次使用可运行 `kiana login --device-code` 登记设备。已登录时默认使用登记时的中继和身份，详见[账号与设备](cloud.md)。

校验或建立出站 Worker Mesh 中继连接（显式 `ws://127.0.0.1` 与 `ws://localhost` 仅用于本地调试）：

```text
kiana connect [--relay <wss://...>] [--device-id <id>] [--allow-root <dir>]...
              [--ceiling-readonly] [--allow-write] [--allow-execute] [--allow-network]
              [--require-e2ee] [--ephemeral] [--dry-run] [--json] [--help]
              [--token-env <name>] [--max-reconnects <n>] [--auto-approve-readonly]
```

| 选项 | 说明 |
| --- | --- |
| `--relay <url>` | 中继端点 URL（或环境变量 `KIANA_MESH_RELAY`） |
| `--device-id <id>` | 已注册设备 ID（或环境变量 `KIANA_MESH_DEVICE_ID`） |
| `--allow-root <dir>` | 允许暴露的当前工作目录下已有目录（可重复；不传时默认拒绝全部工作区路径） |
| `--ceiling-readonly` | 强制只读权限上限（默认） |
| `--allow-write` / `--allow-execute` / `--allow-network` | 在连接计划中显式放开写、执行或网络上限 |
| `--require-e2ee` | 要求端到端加密 |
| `--ephemeral` | 禁止本地持久化设备身份 |
| `--dry-run` | 仅校验并打印连接计划 |
| `--json` | 将预演计划或实际连接结束后的摘要输出为单个 JSON 对象 |
| `--token-env <name>` | 从指定环境变量读取设备凭据，默认 `KIANA_MESH_TOKEN` |
| `--max-reconnects <n>` | 限制实际连接的重连次数，接受非负整数 |
| `--auto-approve-readonly` | 允许授权目录内符合条件的只读请求直接执行 |

当前实际连接提供只读工作区工具。写入、执行、联网与端到端加密选项描述连接计划，可用 `--dry-run` 查看。

### `kiana sync`

只读检查本地配置与四层记忆（Account / Project / Device / Ephemeral）同步隔离边界，不发起网络请求：

```text
kiana sync <status|plan|check-isolation> [--json] [--offline] [--ephemeral]
```

- `status`：显示本地配置元数据与同步边界；
- `plan`：显示出站同步资格及当前调用被阻断的原因；
- `check-isolation`：验证配置隔离状态并报告全部四层记忆策略。

### `kiana ide`

`kiana ide install jetbrains [--config <path>] [--command <path>] [--dry-run] [--yes]` 把 `Kiana` 条目写进 `~/.jetbrains/acp.json` 的 `agent_servers`，`kiana ide uninstall jetbrains [--config <path>] [--dry-run] [--yes]` 只删这个条目。见 [JetBrains IDE 接入（ACP）](jetbrains.md)。

### `kiana auth`

`kiana auth device-code` 命令用于[临时配对设备](#kiana-login--kiana-devices)，其余命令用于管理和检查模型渠道认证。

```text
kiana auth status [--provider <provider>] [--model <model>] [--json] [--text]
kiana auth login [--provider <provider>] [--api-key-stdin]
kiana auth logout [--provider <provider> | <provider>]
```

未提供目标时使用 settings 的 `defaultProvider`，缺省为 `anthropic`。

日常登录请用 `kiana auth login` 或终端内的 `/login`，两者共用当前配置的凭据存储。单独编译的开发工具 `kiana-ai login` 会在**当前工作目录**写入 `auth.json`，并在 `.kiana-accounts/` 下保存 ChatGPT 注册信息。请在个人专用目录运行这个开发工具，避免把凭据和账号信息加入项目、归档或版本库。

开发工具 `kiana-ai` 写入帮助、提供商列表、选单或凭据保存提示失败时，会向标准错误报告原因并以 `1` 退出。若只有保存提示写入失败，凭据已经写入，不会回滚。

| 子命令 | 输出和退出码 |
| --- | --- |
| `status` | 默认显示渠道、当前认证类型、凭据存储、登录方式，有账号和到期时间时一并显示。`--json` 输出单行 JSON。已就绪退出 `0`，未就绪或检查失败退出 `1`。`--offline` 跳过续期。 |
| `login` | 按渠道选择授权方式。`--api-key-stdin` 从 stdin 读取密钥并去除首尾空白。成功退出 `0`，无交互终端、空密钥或存储失败退出 `1`，未知渠道及已移除的 `--console`、`--claudeai` 选项退出 `2`。 |
| `switch-account` | 用 `--session-id` 和 `--account` 切换已绑定的 OpenRouter Agent 会话，下一次请求生效。 |
| `logout` | 删除所选 provider 的存储凭据。已登出时输出 `Not logged in`，退出 `0`。损坏或不可读的 `auth.json`、无法使用显式配置的 keyring 均退出 `1`。未知 provider 退出 `2` |

JSON 状态始终包含 `loggedIn`、`authMethod`、`apiProvider`、`loginMethod` 和 `credentialStore`。`authMethod`
取 `api_key`、`oauth` 或 `none`。可用时附带 `apiKeySource`、`email`、`orgId`、`orgName`、
`subscriptionType`、`expiresAt`（Unix 毫秒）和 `warnings`。检查失败时可通过 `error.code` 和 `error.message` 读取原因。

终端中，`kiana auth login --provider openai` 使用 ChatGPT 登录，`openrouter` 使用浏览器授权。Anthropic 需要开发者 API 密钥。云平台的凭据和 SSH 登录步骤见[渠道登录方式](models-and-providers.md#渠道登录方式)。
重复登录会替换该 provider 的存储凭据。环境变量和 `models.json` 中的认证信息由各自的来源管理。
[凭据与执行安全](security.md)

旧版检查和凭据输出命令继续可用。

```text
kiana auth print-api-key [--provider <provider>] [--model <model>]
kiana auth print-bearer-token [--provider <provider>] [--model <model>] [--min-expiry <duration>]
kiana auth check [--provider <provider>] [--model <model>] [--json] [--credentials] [--no-refresh]
```

这三个命令都要求提供 `--provider` 或 `--model`。裸 `kiana auth` 打印帮助并退出 `0`。

| 子命令 | 说明 |
| --- | --- |
| `print-api-key` | 打印匹配 provider 的 API key |
| `print-bearer-token` | 打印 OAuth bearer token；过期会刷新 |
| `check` | 检查 provider 是否就绪；默认刷新过期 OAuth，`--no-refresh` 禁止刷新 |

`print-bearer-token` 的 `--min-expiry` 取值形如 `<数字><ms|s|m|h>`（例如 `30m`、`1h`），默认
`30m`。`check` 支持 `--json`、`--credentials` 和 `--no-refresh`。

`check` 的状态与退出码：

| 输出 | 含义 | 退出码 |
| --- | --- | --- |
| `ready` | 找到可用凭据 | `0` |
| `not_ready` | provider 未注册或没有配置凭据 | `1` |
| `invalid` | 运行时/读取失败，无法判断 | `2` |

`check` 的输出默认只有状态词；`--credentials` 额外打印凭据，`--json` 输出对象。参数解析失败
（例如缺少 provider/model）也按 `invalid` 处理，退出 `2`。

```bash
kiana auth print-api-key --provider anthropic
kiana auth print-bearer-token --provider anthropic --min-expiry 1h
kiana auth check --provider anthropic --no-refresh
kiana auth check --provider anthropic --no-refresh --json
kiana auth check --provider anthropic --no-refresh --credentials
```

#### 稳定的认证和 TLS 错误码

| 错误码 | 含义 |
| --- | --- |
| `keyring_unavailable` | 系统钥匙串后端或会话不可用 |
| `keyring_locked` | 系统钥匙串处于锁定状态 |
| `keyring_timeout` | 钥匙串操作超时 |
| `keyring_verify_failed` | 写入后重新读取的凭据与待提交内容不一致 |
| `keyring_backend_error` | 钥匙串后端操作或记录解析失败 |
| `invalid_api_key` | API key 格式无效或凭据无法解析 |
| `unknown_provider` | 无法解析所选 provider |
| `empty_api_key` | 从 stdin 读取的 API key 去掉首尾空白后为空 |
| `auth_json_invalid` | `auth.json` 为空、JSON 无效或顶层值不是对象 |
| `auth_json_unreadable` | 无法读取凭据文件，例如权限不足或路径指向目录 |
| `tls_ca_read_failed` | 无法读取附加 CA 文件 |
| `tls_ca_parse_failed` | CA 文件中没有可用的证书 |
| `tls_client_cert_read_failed` | 客户端证书缺失、不可读或无效 |
| `tls_client_key_read_failed` | 客户端私钥缺失、不可读、无效或与证书不匹配 |
| `tls_client_key_encrypted` | 客户端私钥含密码短语或配置了密码短语 |

### `kiana memory`

```text
kiana memory status [--json]
kiana memory list [--scope user|project|all] [--json]
kiana memory show <id> [--scope user|project|all] [--json]
kiana memory overview --scope user|project [--json]
kiana memory source <id>@<revision> --scope user|project [--json]
kiana memory edit <id> [--scope user|project]
kiana memory withhold <id> --scope user|project [--days <n>] [--json]
kiana memory resume <id> --scope user|project [--json]
kiana memory revalidate <id> --scope user|project [--json]
kiana memory rebuild [--scope user|project|all] [--json] [--force]
kiana memory audit [--scope user|project|all] [--limit <n>] [--json]
```

| 子命令 | 操作 | 默认 scope |
| --- | --- | --- |
| `status` | 显示记忆配置与存储状态。裸 `kiana memory` 也运行此操作 | — |
| `list` | 列出已保存的记忆 | `all` |
| `show <id>` | 显示指定记忆。`all` 先在项目中查找，找不到时查用户记忆 | `project` |
| `overview` | 查看指定作用域的记忆概览与摘要附加状态 | 必填 |
| `source <id>@<revision>` | 查看概览引用的具体记忆版本 | 必填 |
| `edit <id>` | 用外部编辑器打开指定记忆 | `project` |
| `withhold <id>` | 暂停召回，可用正整数 `--days` 指定天数 | 必填 |
| `resume <id>` | 解除暂停，原有有效期与复核条件继续生效 | 必填 |
| `revalidate <id>` | 重新确认这条记忆，关联记忆需各自复核 | 必填 |
| `rebuild` | 重建记忆索引。遇到不受支持的索引版本时，可用 `--force` 重建 | `all` |
| `audit` | 检查记忆索引与存储内容。`--limit` 默认 `20` | `all` |

`--json` 让机器可读的操作输出 JSON。成功退出 `0`。用法错误、I/O 错误、记忆未初始化或
不受支持的索引版本会退出 `1`。会话记忆的开关、限额和写入审批见 [设置](settings.md#持久记忆)。

### `kiana mcp`

```text
kiana mcp add <server> [options] -- <command> [args...]
kiana mcp add <server> [options] --url <url>
kiana mcp remove <server> [--scope user|project|local]
kiana mcp list [--json]
kiana mcp get <server> [--json]
kiana mcp login <server> [--timeout <seconds>] [--oauth-scope <scope>]
                         [--oauth-callback-url <url>] [--oauth-auth-server-metadata-url <url>]
kiana mcp logout <server>
```

裸 `kiana mcp` 打印帮助并退出 `0`。

| 子命令 | 说明 |
| --- | --- |
| `add <server>` | 新增或替换 `mcp.json` 中的服务器 |
| `remove <server>` | 从 `mcp.json` 移除服务器 |
| `list` | 显示状态、工具与错误；有失败时退出 `1` |
| `get <server>` | 显示合并后的服务器配置，可用 `--json` 输出 |
| `login <server>` | 通过浏览器完成 OAuth 登录 |
| `logout <server>` | 删除已保存的 OAuth 凭证 |

`add` / `remove` 共用：

| 选项 | 说明 |
| --- | --- |
| `--scope <scope>` | `user`（默认）写 `<agentDir>/mcp.json`，`project` 写项目的 `.kiana/mcp.json`，`local` 将当前项目条目写入 `<agentDir>/mcp.local.json` |
| `-l`, `--local` | `--scope project` 的已弃用别名，仍接受并打印弃用提示 |

`add` 专用：

| 选项 | 说明 |
| --- | --- |
| `--transport <type>` | `stdio` 或 `http`，省略时从命令或 URL 推断 |
| `--url <url>` | Streamable HTTP 服务器 URL（代替命令） |
| `--env <KEY=VALUE>` | stdio 服务器的环境变量；可重复 |
| `--cwd <dir>` | stdio 服务器的工作目录 |
| `--header <KEY=VALUE>` | HTTP header；可重复 |
| `--bearer-token-env-var <NAME>` | 发送 `Authorization: Bearer ${NAME}` |
| `--oauth-client-id <id>` | 预注册的 OAuth client id |
| `--oauth-client-secret <secret>` | OAuth client secret（可以是 `${NAME}` 或 `!command`） |
| `--oauth-callback-port <port>` | 固定 OAuth 回调端口 |
| `--oauth-client-name <name>` | 向 OAuth 服务器注册时发送的客户端名 |
| `--exposure <mode>` | `codemode`（默认）/ `deferred` / `direct` / `hidden` |
| `--description <text>` | 写入 system prompt 的服务器说明 |

`add` 必须恰好提供一种传输：`--url <url>` 或 `-- <command> [args...]`。`--env` / `--cwd` 只适用于
stdio 服务器；`--header`、`--bearer-token-env-var` 和上表的 `--oauth-*` 只适用于 HTTP 服务器。
无效的作用域或传输选项退出 `2`。

`mcp list` 的 `--json` 顶层字段是 `servers` 和 `errors`；空配置时输出：

```json
{"servers":[],"errors":[]}
```

`mcp login` 的 `--timeout` 指定整次登录的时限，默认 `300` 秒。`--oauth-scope`、`--oauth-callback-url`、
`--oauth-auth-server-metadata-url` 可为本次登录分别覆盖申请的授权范围、回调地址和授权服务器元数据地址。

示例：

```bash
kiana mcp add myserver -- /path/to/mcp-server /tmp/data
kiana mcp add myhttp --url https://example.com/mcp
kiana mcp add myserver --scope project -- /path/to/mcp-server
kiana mcp list
kiana mcp list --json
kiana mcp get myserver --json
kiana mcp login myserver --timeout 120
kiana mcp logout myserver
kiana mcp remove myserver
```

先读取全局 `<agentDir>/mcp.json`（默认 `~/.kiana/agent/mcp.json`），再读取受信项目的
`<cwd>/.kiana/mcp.json`，最后读取 `<agentDir>/mcp.local.json` 中当前项目的条目。

### `kiana import`

从 Claude Code、Claude Desktop、Codex、Cursor 和 Gemini CLI 发现指令、技能、自定义命令、
MCP 连接、Claude 权限规则、hooks 和少量通用设置，先预览再按需应用或撤销。

```text
kiana import [--from <tool>] [--scope <scope>] [--project <dir>]
             [--select <id>] [--skip <id>] [--dry-run] [--apply] [--json]
             [--undo] [--undo-all] [--help]
```

默认只预览，不写任何文件；`--apply` 才写入。`--json` 输出机器可读的 manifest 或应用结果。

| 选项 | 说明 |
| --- | --- |
| `--from <tool>` | 要扫描的工具：`claude`、`claude-desktop`、`codex`、`cursor`、`gemini`、`all`（可重复，默认 `all`） |
| `--scope <scope>` | `all`（默认）、`global`、`project` |
| `--project <dir>` | 项目根目录（默认当前目录） |
| `--select <id>` | 额外勾选某个 manifest item（可重复） |
| `--skip <id>` | 跳过某个 manifest item（可重复） |
| `--dry-run` | 只预览（不传 `--apply` 时本来就是预览） |
| `--apply` | 应用当前勾选的 item |
| `--json` | 输出 JSON |
| `--undo` | 撤销最近一次导入批次 |
| `--undo-all` | 按相反顺序撤销所有导入批次 |
| `--help, -h` | 显示帮助 |

manifest 每个 item 含 `id`、`tool`、`kind`、`scope`、`source`、`target`、`status`、`reason`、
`selected`、`selectedByDefault`、`importable`、`alreadySupported`、`alreadyImported`、
`requiresReview`、`needsLogin`、`secretKeys`；`summary` 汇总 `usable`、`needsChanges`、
`cannotImport` 和 `selected`。默认只勾选 `usable` 项；`needsChanges` 项要 `--select` 明确选中
或按 `reason` 处理后重新预览；`cannotImport` 项不能选中。

项目范围的项要求 Kiana 已信任该项目（`trust.json`）才可导入。导入在
`<agentDir>/import/state.json` 记录批次与每项摘要：重复预览会标为 `alreadyImported` 且不再
重复写入，`--undo` 只撤销最近一批、`--undo-all` 逆序撤销全部；目标被外部修改的项会跳过并
以退出码 `1` 结束。

疑似密钥不会写入 manifest、状态文件、stdout/stderr 或目标配置：MCP 的 `env`/header 里的密钥
字段会被丢弃并列在 `secretKeys`，需要登录的服务器在结果的 `reauth` 里提示
`kiana mcp login <server>`。hooks 不会自动启用，只暂存到
`<agentDir>/import/pending-hooks.json` 等待审核。

`--no-config` 时不能 `--apply`、`--undo` 或 `--undo-all`（退出 `1`）；`--ephemeral` 下不可用
（退出 `1`）。参数错误（未知选项、非法 `--from`/`--scope`、`--select` 未知 id 等）退出 `2`。

## 退出码

| 退出码 | 典型场景 |
| --- | --- |
| `0` | 成功；`--help` / `--version` / `--list-models` 成功；`--export` 成功；`auth check` 为 `ready`；daemon 收到 SIGINT 正常退出 |
| `1` | 用法错误；缺少安装 source；非交互模式没有可用模型；`auth check` 为 `not_ready`；`auth print-*` 取不到凭据；文本模式的请求错误/中止/截断/预算耗尽；JSON 输出的最终结果报错；会话错误；包安装或更新失败；`mcp list` 有服务器失败；`--export` 失败 |
| `2` | `auth check` 为 `invalid`，新认证命令的用法错误，或 `--fallback-model` 缺值 |
| `129` | Print/JSON 模式收到 SIGHUP（Unix） |
| `130` | Print/JSON 模式收到 SIGINT（Unix，例如终端里按 Ctrl+C），先停止命令和子进程再退出 |
| `143` | Print/JSON 模式收到 SIGTERM（Unix） |
| `101` | 未预期的 Rust panic；不属于稳定契约 |

说明：

- Print/JSON 模式的信号处理覆盖 SIGINT/SIGHUP/SIGTERM，退出码固定为 `130`/`129`/`143`；正常完成与信号 shutdown 竞争时仍以信号退出码为准。信号路径先有界中断会话并落盘、停止命令及其子进程，再退出，不等待输出队列冲刷。中断后用 `-c` 打开会显示上次在这里中断。收到多个信号时使用首个记录的信号退出码。Closes #857
- `--mode json` / `--output-format stream-json` 在最后一条 `result.is_error` 为 `true` 时退出 `1`（或对应的标准化 CI 退出码），为 `false` 时退出 `0`。启动、输入行解析和输出文件写入错误也会退出 `1`。见 [无头退出码](headless.md#退出码)。
- `kiana mcp list` 在任一服务器连接失败时退出 `1`（即使部分服务器正常）。
- 包管理路径的 `kiana update`、`kiana install`、`kiana remove`、`kiana config` 成功为 `0`，失败为 `1`。
- `kiana update --check` 发现可用更新时退出 `10`（独立安装的原生 `kiana update --self --check` 同样如此）。已是最新版本退出 `0`；无法查询或检查失败退出 `1`。原生独立安装更新成功退出 `0`，失败退出 `1`。
- `kiana stats --json` 的日期范围非法时退出 `2`。

## 标准输入/输出约定

### stdin

- 使用文本输入且 stdin 不是 TTY 时，读尽并 `trim()`。空内容按没有输入处理。
  空管道尚未关闭时先往 stderr 写等待提示：给了位置问题时最多等 3 秒首字节（期间来数据则读到 EOF 再开始，
  超时无数据则提示后直接开始）；没给位置问题时一直等到 EOF。详见 [无头模式 stdin](headless.md#stdin)。
- 初始消息的顺序固定为：管道 stdin（包在 `<stdin>` 标签里放最前）→ `@file` 展开文本 → 第一条位置消息，
  各段用空行分隔，用户问题放在最后。超过 64 KiB 的管道内容落临时文件并在提示里给路径与首尾预览；
  没有能读/搜文件内容的工具（如 `--no-tools`，或只有 `find`/`ls`）时 stderr 报错并以退出码 `1` 退出；
  使用 `--remote` 时远端工具读不到本机临时文件，超大管道输入同样报错退出。详见 [无头模式 stdin](headless.md#stdin)。
- 管道 stdin 会把交互模式降级为 Print。
- 文本输入下 `@file` 展开为文件内容，图片文件作为图片附件。RPC 和流式输入均拒绝 `@file`。
- `--input-format stream-json` 逐行读取用户和控制消息，stdin 专供协议使用。
  见 [流式输入](headless.md#流式输入)。
- `--` 之后的所有 token 都按消息或 `@file` 处理，适合以 `-` 开头的 prompt。

### stdout

- Interactive 模式：TUI 直接写终端。
- Print/JSON/RPC 模式：stdout 只保留最终回答或协议字节；普通日志、诊断、警告改走 stderr。
- `--help`、`--version`、`--list-models`、`--export` 是元数据命令，保留真实 stdout。
- daemon 模式不接管 stdout；监听地址、token、端点列表都写 stderr。

### 常见组合

```bash
# 管道输入作为初始消息的一部分
cat README.md | kiana -p "Summarize this"

# 以短横线开头的 prompt
kiana -p -- "- Summarize these points"

# JSON 事件流
kiana --mode json -p "List top-level directories" > events.jsonl

# 文件与图片附件
kiana @prompt.md @image.png "What color is the sky?"

# 只读审查
kiana --permission-mode read-only -p "Review src/"
```

## 环境变量

`kiana --help=full` 的 Environment Variables 段列出以下 KIANA_* 变量：

| 变量 | 作用 | 默认 / 取值 |
| --- | --- | --- |
| `KIANA_CODING_AGENT_DIR` | 配置目录 | 默认 `~/.kiana/agent`；空串视为未设置 |
| `KIANA_CODING_AGENT_SESSION_DIR` | 会话存储目录 | 被 `--session-dir` 覆盖；空串视为未设置 |
| `KIANA_API_BASE_URL` | Kiana 自建服务根地址 | 无默认；未设置时相关网络功能不可用；末尾 `/` 会被去掉 |
| `KIANA_INSTALLER_API_BASE` | 托管更新 release API | 默认 `KIANA_API_BASE_URL + /api/installer/releases` |
| `KIANA_PACKAGE_DIR` | 覆盖 package 目录（Nix/Guix store 等） | 未设置时由可执行文件位置推断 |
| `KIANA_OFFLINE` | 关闭启动期网络操作 | `1` / `true` / `yes`（大小写不敏感）；其他值为 false |
| `KIANA_TELEMETRY` | 覆盖安装遥测 | 已定义时覆盖设置，`1`/`true`/`yes`/`on` 开启，其他值关闭 |

`KIANA_A11Y` 是 Class B 进程环境变量，覆盖 `accessibility.linearMode`。
`1`、`true`、`yes`（不区分大小写）开启该设置，其他显式值关闭，未设置时使用 JSON 配置。
当前线性布局待接入。见 [无障碍设置](settings.md#accessibility)。

运行日志、OTLP 和更新检查还读取以下进程环境变量。

| 变量 | 作用 |
| --- | --- |
| `KIANA_LOG` | 本地滚动日志级别，默认 `info`。可用 `off`、`error`、`warn`、`info`、`debug`、`trace` |
| `KIANA_SOURCE_BUILD` | `1`、`true`、`yes`、`on` 将当前版本标为源码构建，跳过自动版本检查 |
| `KIANA_EPHEMERAL` | `1`、`true` 或 `yes` 让 HTTP Host 使用内存会话，禁用依赖持久化的工作与执行凭据。CLI 使用 `--ephemeral` |
| `KIANA_ASCII` | `1` 启用纯 ASCII 符号，`0` 关闭。未指定时依据终端能力判断 |
| `KIANA_MOTION` | 指定终端动效级别，可选 `static`、`minimal`、`dynamic` 或 `cinematic`。读屏和减少动效设置仍然生效 |
| `KIANA_MOTION_ALLOW_MUX` | `1` 允许终端复用器环境自动选择最高 `dynamic` 动效级别 |
| `KIANA_OUTPUT_LANGUAGE` | 模型回答语言的环境缺省值（如 `auto`、`zh-CN`、`en`） |
| `OTEL_EXPORTER_OTLP_{ENDPOINT,PROTOCOL,HEADERS,TIMEOUT}` | 通用 OTLP 导出设置，可通过 `OTEL_EXPORTER_OTLP_{TRACES,METRICS,LOGS}_{ENDPOINT,PROTOCOL,HEADERS,TIMEOUT}` 按信号覆盖 |
| `OTEL_SDK_DISABLED` / `OTEL_{TRACES,METRICS,LOGS}_EXPORTER` | `true` 禁用全部 OTLP 信号，`none` 禁用所选信号 |
| `OTEL_SERVICE_NAME` | OTLP 资源的服务名称 |
| `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` | 显式覆盖消息内容采集开关，值为 `true` 时开启 |

OTLP 环境变量及配置文件的优先级见 [遥测设置](settings.md#telemetry)。

另有源码中读取、但不在上述 `--help` 段的权限变量：

| 变量 | 作用 | 取值 |
| --- | --- | --- |
| `KIANA_PERMISSIONS` | 权限模式 | `read-only` / `workspace` / `default` / `accept-edits` / `bypass` / `off`；空值按未设置；未知值按 `default` |
| `KIANA_PERMISSION_MODE` | `KIANA_PERMISSIONS` 的别名 | 同上；两者都设置时按数组顺序先命中者优先 |

完整的 provider 凭据变量（逐字来自 `kiana --help=full`）：

| Provider | 环境变量 |
| --- | --- |
| Anthropic | `ANTHROPIC_AUTH_TOKEN`、`ANTHROPIC_API_KEY` |
| Ant Ling | `ANT_LING_API_KEY` |
| OpenAI | `OPENAI_API_KEY` |
| Azure OpenAI | `AZURE_OPENAI_API_KEY`、`AZURE_OPENAI_BASE_URL`、`AZURE_OPENAI_RESOURCE_NAME`、`AZURE_OPENAI_API_VERSION`、`AZURE_OPENAI_DEPLOYMENT_NAME_MAP` |
| DeepSeek | `DEEPSEEK_API_KEY` |
| NVIDIA NIM | `NVIDIA_API_KEY` |
| Google Gemini | `GEMINI_API_KEY` |
| Groq | `GROQ_API_KEY` |
| Cerebras | `CEREBRAS_API_KEY` |
| xAI | `XAI_API_KEY` |
| Fireworks | `FIREWORKS_API_KEY` |
| Together AI | `TOGETHER_API_KEY` |
| Baseten | `BASETEN_API_KEY` |
| OpenRouter | `OPENROUTER_API_KEY` |
| Vercel AI Gateway | `AI_GATEWAY_API_KEY` |
| ZAI | `ZAI_API_KEY`、`ZAI_CODING_CN_API_KEY` |
| Mistral | `MISTRAL_API_KEY` |
| MiniMax | `MINIMAX_API_KEY` |
| Moonshot | `MOONSHOT_API_KEY` |
| Kimi | `KIMI_API_KEY` |
| Meta | `META_API_KEY` |
| Cloudflare | `CLOUDFLARE_API_KEY`、`CLOUDFLARE_ACCOUNT_ID`、`CLOUDFLARE_GATEWAY_ID` |
| Qwen Token Plan | `QWEN_TOKEN_PLAN_API_KEY`、`QWEN_TOKEN_PLAN_CN_API_KEY` |
| Xiaomi MiMo | `XIAOMI_API_KEY`、`XIAOMI_TOKEN_PLAN_CN_API_KEY`、`XIAOMI_TOKEN_PLAN_AMS_API_KEY`、`XIAOMI_TOKEN_PLAN_SGP_API_KEY` |
| Amazon Bedrock | `AWS_PROFILE`、`AWS_ACCESS_KEY_ID`、`AWS_SECRET_ACCESS_KEY`、`AWS_BEARER_TOKEN_BEDROCK`、`AWS_REGION` |

注意：

- 上述 provider 变量的作用只是提供凭据；模型是否可用还取决于模型目录。
- 未配置 `KIANA_API_BASE_URL` 时，远端模型目录刷新、版本检查、安装遥测、托管更新等 Kiana
  托管服务不可用；本地仍可使用内置与已缓存模型。
- 测试/构建专用的 `KIANA_TEST_*`、`KIANA_FAKE_*` 等变量不属于用户接口，本页不列出。

## 限制与排查

| 现象 | 原因 / 处理 |
| --- | --- |
| `--provider` 单独使用报错 | `--provider` 必须与 `--model` 一起用 |
| `--api-key` 报 `requires a model` | `--api-key` 必须配合 `--model` 或 `--models`，否则没有可设置密钥的模型 |
| 未知长选项没有立刻报错 | 未知长选项会先作为扩展 flag 暂存；如果没有扩展注册它，会话启动诊断会报 `Unknown option` 并退出 `1` |
| 未知短选项直接报错 | 未知短选项会立即报 `Unknown option` 并退出 `1` |
| `--app` / `--mode` / `--use-theme` / `--tui-mode` 缺值 | 直接报错，且不会把下一个 token 当作值 |
| `--name --foo` 把 `--foo` 当成名字 | `--name` 会消费下一个 token，即使它以 `-` 开头；名字为空时另行报错 |
| 以 `-` 开头的 prompt 被当成选项 | 用 `kiana -p -- "- ..."` |
| `--list-models -foo` 没有按搜索串处理 | 搜索串不能以 `-` 或 `@` 开头，否则退化为无搜索 |
| print 模式里写文件/执行命令被拒绝 | 非交互模式没有审批 UI，`Ask` 按拒绝处理；加 `--yes` 自动按 Allow once 批准，或改用 `--allow`、`accept-edits`、`bypass` |
| `--allow` / `--deny` / `--ask` 报 `Invalid ... rule` | 检查括号闭合、glob 动作和模式、域名格式。已有诊断 code 时，按 [规则诊断](permissions.md#规则诊断) 定位 |
| 没有配置权限却期望审批 | 默认 `workspace`：工作区内自动放行，区外/不可分析调用才询问；需要逐次询问请显式 `--permission-mode default` |
| `--fork` / `--session-id` 报冲突 | 按“会话”一节的互斥规则去掉冲突项 |
| `--serve` 启动失败 | 检查 `--serve-addr` 是否为可绑定的数字 loopback 地址 |
| daemon 的默认监听地址 | `127.0.0.1:0`，由系统分配端口。控制面与 `kiana-host --protocol http` 仅支持回环访问 |
| `--export` 默认文件名不确定 | 本页不固化默认命名；需要稳定文件名时显式传第二个位置参数 |
| `kiana doctor --bundle` 报目标已存在 | `--bundle` 只写入新路径，避免覆盖现有文件；请换用新文件名，或先用 `--bundle-preview` 预览 |

## 相关页面

- [快速开始](getting-started.md)：运行产物、首次认证与第一次交互
- [交互模式](interactive-mode.md)：TUI、斜杠命令和快捷键
- [无头模式](headless.md)：文本斜杠命令、JSON 输出和退出码
- [设置](settings.md)：settings 键、配置分层与项目信任
- [权限与审批](permissions.md)：审批作用域、规则语法与持久化
- [会话、分支与恢复](sessions.md)：会话保存、恢复、fork 与导出
- [MCP 服务器](mcp.md)：`kiana mcp` 的配置文件与传输细节
- [内置工具](tools.md)：每个工具的行为与工具选择
- [故障排查](troubleshooting.md)：按现象定位启动、权限、daemon 等问题
