# 交互模式（TUI）

本页讲什么：如何启动 kiana 的终端交互界面，界面由哪些区域组成，斜杠命令、排队消息、审批卡、主题、TUI 模式与快捷键分别怎么用。命令行参数全集见 [CLI 参考](cli.md) 与 `kiana --help`。

## 启动

在项目目录下直接运行 `kiana` 即可进入交互模式：

```bash
# 在当前项目启动交互界面
kiana

# 启动时直接带上第一条消息
kiana "解释这个仓库的目录结构"

# 使用常规（主屏）模式，把输出留在终端自己的滚动缓冲区里
kiana --tui-mode regular

# 继续上一个会话；或从列表中选择要恢复的会话
kiana --continue
kiana --resume

# 打开指定会话，或从某个会话复制出新会话
kiana --session <path|id>
kiana --fork <path|id>

# 本次运行指定初始主题
kiana --use-theme dark
```

是否进入交互模式由 kiana 自动判断：

| 条件 | 进入的模式 |
| --- | --- |
| 默认（stdin 与 stdout 都是 TTY） | 交互模式 |
| `--print` / `-p` | 非交互（处理 prompt 后退出） |
| stdin 或 stdout 不是 TTY | 非交互（即使没有写 `--print`） |
| `--mode json` | JSON 输出（非交互） |
| `--mode rpc` | RPC 模式 |

补充说明：

- `--mode text` 是默认值；只要有 TTY、没有 `--print`，仍然进入交互模式。
- `--mode <mode>` 缺值时直接报错，不会消费下一个参数。
- `kiana --version` 输出 workspace 包版本（当前 `0.1.0`），该值在编译期取自 `CARGO_PKG_VERSION`。

### 崩溃恢复提示

交互模式启动时会读取 `<agentDir>/crashes.json`（`agentDir` 默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖）。如果上一次运行以未捕获异常或致命错误退出，启动横幅会显示一条警告，附带崩溃时间与退出原因摘要，并提示三条出路：

- `kiana --continue`：恢复最近的会话，崩溃前的对话上下文都还在；
- `/resume`：打开会话选择器，从历史会话中挑选要恢复的一个；
- `/bug`：上报问题；崩溃摘要会自动附在诊断信息里。

这条警告只出现一次：读取后崩溃记录会被标记为 `notified`。崩溃记录最多保留 5 条、有效期 7 天；没有记录（上次正常退出）、记录已提示过或已过期时都不会显示警告，因此正常退出不会被误报成崩溃。

提示不改变会话选择逻辑：默认仍然新建会话，只有显式使用 `--continue` / `--resume` / `--session` 才会恢复旧会话。`--print`、`--mode json`、`--mode rpc` 等非交互模式不输出启动横幅，也不会显示这条提示。

### 可用更新提示

WP19 的交互更新提示在发现新版本时提供三个选项。

| 选项 | 行为 |
| --- | --- |
| `Update now` | 执行当前安装方式对应的更新动作 |
| `Not now` | 结束本次提示，下次启动仍可显示 |
| `Don't remind` | 记录被忽略的版本，有更新版本时再提示 |

详见 [自更新闭环](../release/release-process.md#7-自更新闭环)。

## 界面组成

交互界面自上而下由这些区域组成：

| 区域 | 内容 |
| --- | --- |
| Header | Kiana 名称与版本，按终端宽度显示模型设置、命令和快捷键入口 |
| Loaded resources | 启动和 `/reload` 时输出本次加载的扩展、skills、prompts、themes 等资源摘要。有根指令诊断时显示 `[Instruction issues]` |
| Chat | 空会话在宽屏中显示 `/resume` 和 `/settings` 提示。发送消息后，此处显示会话正文、工具执行和摘要 |
| 待发消息区 | 尚未处理完的排队消息（Steering / Follow-up）与尚未回显的待发消息 |
| 状态行 | 短提示，例如模型切换、HTTP idle timeout、TUI mode、reload 状态 |
| 编辑器 | 输入框下方标出普通消息发往主会话，并按当前状态提示发送、引导或排队的有效键位。输入 `/` 命令或 `!` Shell 指令时收起这行提示。模型工作时上方显示状态及耗时 |
| Footer | 第一行显示模型、思考档位和权限模式。第二行按宽度显示工作目录、Git 分支、会话名和用量。空间充足时，上下文百分比旁还会显示用量条 |
| Widgets | 扩展在编辑器上方或下方挂载的自定义组件 |

宽屏启动时标题短线会展开一次，打开 `/tasks` 时顶边框也会短暂高亮。用 `KIANA_REDUCE_MOTION=1 kiana` 启动可跳过这些过渡，并让工作指示器保持静态。等待中的耗时仍按秒更新，回合结束后隐藏。终端极窄时优先保留活动标记。

常用输入规则：

- `Enter` 提交消息。
- `Shift+Enter` 或 `Ctrl+J` 插入换行。
- `Tab` 做路径补全或接受自动补全候选。
- 以 `/` 开头的输入按斜杠命令处理；以 `!` 开头的输入执行 bash 命令；`!!` 执行 bash 命令并把它排除出模型上下文。
- Shell 启动失败时，错误原因显示在对应的命令卡内。命令启动后以非零状态退出会显示实际退出码，取消则显示 `(cancelled)`。
- `Esc` 取消自动补全；自动补全未展开时，流式回复中会中止当前回合并把排队消息取回编辑器，bash 运行中会中止 bash。
- `Ctrl+C` 第一次清空编辑器；两次按键间隔小于 500ms 时退出。编辑器为空时 `Ctrl+D` 直接退出。

## 斜杠命令

在编辑器中输入 `/` 会打开命令补全。下表列出常用内建斜杠命令。

| 命令 | 参数 | 作用 | 说明 |
| --- | --- | --- | --- |
| `/settings` | — | 打开设置面板 | 语言等设置的写入位置见 [设置（settings）](settings.md) |
| `/config` | — | 打开配置面板 | 与 `/settings` 相同 |
| `/doctor` | — | 运行只读环境诊断 | — |
| `/model` | `[provider/model]` | 打开模型选择器；参数精确命中时直接切换 | `Enter` 应用到会话，`Ctrl+S` 保存默认模型及其思考档位 |
| `/tree` | — | 浏览会话树、切换分支 | — |
| `/thinking` | `[level]` | 打开思考等级选择器，或直接设置等级 | 完整级别为 `off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max`，实际可用值取决于当前模型；未知值会报错并列出可用等级 |
| `/fast` | `[on\|off]` | 查看或切换本会话的快速模式 | 模型须支持快速模式；冷却中会显示剩余时间 |
| `/scoped-models` | — | 启用/禁用 `Ctrl+P` 循环使用的模型 | 选择结果可持久化到 `enabledModels` |
| `/export` | `[path]` | 导出当前会话 | 路径以 `.jsonl` 结尾时导出 JSONL，其余情况导出 HTML；省略路径时由导出模块生成默认文件名 |
| `/import` | `<path.jsonl>` | 从 JSONL 导入并恢复会话 | 会先确认是否替换当前会话 |
| `/share` | — | 分享当前会话 | 目的地由 `sessionShareDestination` 决定（`auto` / `gist` / `radius`） |
| `/bug` | `[description]` | 向 Kiana developers 报告 bug | — |
| `/copy` | `[code]` | 复制最后一条助手回复，或选择代码块 | `/copy code` 按回复和块序号列出围栏代码。用方向键选择，Enter 复制，Esc 取消。两种方式使用同一剪贴板，Linux 本地命令失败时可回退到 OSC 52 |
| `/name` | `[name]` | 设置会话显示名 | 省略名称时显示当前名称；没有名称时提示 `Usage: /name <name>` |
| `/session` | — | 显示会话信息与统计 | — |
| `/diff` | `[path]` | 显示相对当前 HEAD 的工作区改动 | Kiana 原生新增命令。只读；先列文件清单与增删行数，再逐文件展示 unified diff。基线为 `HEAD`（尚无提交时对比空树），因此包含已暂存、未暂存与 untracked 改动；会话期间产生的 commit 已包含在 `HEAD` 中，不单独展示。带 `path` 时只显示该路径（相对当前工作目录）。非 git 工作区提示仅支持 git 工作区 |
| `/changelog` | — | 显示 changelog 条目 | — |
| `/hotkeys` | — | 显示当前键位下的快捷键表 | 全屏对话搜索、匹配跳转、前后提示词跳转和会话选择器预览按使用场景列出。这些操作解绑后会显示 `Unbound`。表末列出扩展快捷键 |
| `/plan` | `[prompt\|status\|edit\|approve\|off]` | 进入或管理计划模式 | 见下文 |
| `/fork` | — | 从之前的用户消息创建 fork | 打开用户消息选择器 |
| `/clone` | — | 在当前点复制整个会话 | — |
| `/trust` | — | 保存项目信任决定 | 写入 `trust.json`；提示重启 kiana 后生效 |
| `/login` | `[provider]` | 配置 provider 认证 | 打开认证方式与 provider 选择器 |
| `/logout` | — | 移除 provider 认证 | 打开 OAuth 登出选择器 |
| `/new` | — | 开始新会话 | — |
| `/compact` | `[instructions]` | 手动压缩上下文 | 可附带自定义压缩指令 |
| `/memory` | `[status\|list\|show\|edit\|rebuild\|audit]` | 查看或管理持久记忆 | 无参显示状态。[持久记忆](memory.md) |
| `/resume` | — | 恢复另一个会话 | 打开会话选择器 |
| `/reload` | — | 重载键位、扩展、skills、prompts、主题与上下文文件 | 成功后清除按需子目录指令缓存和 overlay。流式回复或压缩进行中会被拒绝 |
| `/quit` | — | 退出 kiana | — |

### 回退、旁路会话与运维命令

| 命令 | 行为 |
| --- | --- |
| `/rewind` / `/checkpoint` | 打开回退选择器，选择仅代码、仅对话、两者或取消。追加 `list` 列出 checkpoint |
| `/undo` | 回退上一轮的代码与对话 |
| `/side` | 为当前对话开一个禁用工具的旁路会话。`/side exit` 丢弃它，`/side save` 保留它并返回主会话 |
| `/stats` | 查看本地会话活动、模型 token 和连续活跃天数。可传 `--json` 或加日期过滤 |
| `/release-notes [version\|all] [--json]` | 默认显示当前版本说明，也可查看指定版本或全部。缺少本地 CHANGELOG 时使用可用的发布说明回退 |

会话必须空闲才能回退或进入旁路。设置 `"doubleEscapeAction": "rewind"` 后，空编辑器在
500 ms 内连按两次 `Esc` 可打开回退选择器。详见 [会话回退说明](sessions.md#回退与旁路会话)。

### `/plan`

- `/plan` 进入计划模式并显示状态。用 `/plan <多词提示>` 进入后将提示发送给模型。
- `/plan status` 显示档位、计划 ID、修订号、完成数、批准状态与文件路径。路径失效时标注 `(missing)`。
- `/plan edit`（或 `/plan open`）在外部编辑器打开计划文件。编辑后的 Markdown 可更新会话计划。
- `/plan approve` 对当前计划走与 `ExitPlanMode` 相同的审批路径。即使排除了 `update_plan`，仍可审批已有计划。
- `/plan off` 离开计划模式并恢复进入前的权限。严格模式要求通过审批退出。

### 面板命令

在交互模式中，可以直接输入以下面板命令。

| 命令 | 参数 | 作用 | 说明 |
| --- | --- | --- | --- |
| `/permissions` | — | 打开权限面板 | Workspace 页可增删持久化的目录；列表标明来源，只读目录会说明原因。[权限与作用域](permissions.md) |
| `/sandbox` | `[status\|mode <mode>\|backend <backend>\|reset]` | 查看或调整当前会话的沙箱 | 本次会话的覆盖用 `reset` 清除。[沙箱](sandbox.md) |
| `/memory` | `[status\|list\|show\|edit\|rebuild\|audit]` | 在面板中查看记忆状态、条目或审计，也可编辑条目和重建索引 | 默认显示状态。[持久记忆](memory.md) |
| `/fast` | `[on\|off]` | 查看或切换快速模式 | 会话级状态，支持情况取决于当前模型 |
| `/queue` | — | 编辑或删除单条待发消息 | 先选消息，再选编辑或删除。 |
| `/context` | 可选 `all` | 在聊天区显示上下文占用与指令文件 | `/context all` 追加请求分段和指令诊断。会话空闲时可用。 |
| `/todos` | — | 显示当前会话的计划步骤 | 标题为 `Plan (完成数/总数)`，列表标出每步状态。 |
| `/tasks` | — | 打开后台任务面板 | 按状态分组查看 agent、shell 和 monitor，支持筛选、刷新、取消和查看输出。[操作说明](#后台任务面板) |
| `/mcp` | — | 打开 MCP 管理面板 | 扩展已加载时显示当前会话的连接状态和发现的工具。未加载时可查看配置，更改的启用状态在以后加载扩展时生效。 |

还可使用扩展命令和提示模板。

| 命令 | 来源 | 说明 |
| --- | --- | --- |
| `/mcp` | 内建 MCP 扩展 | 无参打开实时管理器，也可用子命令登录、登出、重连或调整工具暴露范围 |
| `/llama` | 内建 `llama.cpp` 扩展 | 仅交互模式可用；`--no-extensions` 会连同其它内建扩展一起关闭 |
| `/skill:<name> [args]` | skills | 仅当 `enableSkillCommands` 为真时注册；`/skill:deactivate <name>` 或 `/skill:off <name>` 显式停用 |
| `/init` | 内置 prompt 模板 | 让模型分析仓库并创建 `AGENTS.md`。已加载的同名模板优先，写入遵循正常权限规则。[项目指令](project-instructions.md) |
| `/<template-name> [args]` | prompt templates | 名称精确匹配、大小写敏感；未命中时按普通输入处理 |
| `/debug` | 内部调试命令 | 自动补全隐藏此命令。执行后把当前渲染行与会话消息写入 `<agentDir>/kiana-debug.log` |

注意：

- 本仓库**没有** `/help` 斜杠命令。查看帮助请运行 `kiana --help` 或 `kiana <command> --help`。
- `/settings`、`/tree`、`/session`、`/hotkeys`、`/fork`、`/trust`、`/logout`、`/new`、`/resume`、`/quit` 等命令只匹配精确文本，带参数时不会按该命令处理（`/model`、`/thinking`、`/export`、`/import`、`/bug`、`/name`、`/login`、`/compact`、`/diff`、`/copy` 支持参数）。
- 压缩或流式回复期间，普通命令的排队规则见下一节。

### 会话选择器（`/resume`）

`/resume` 打开会话选择器，默认加载当前目录（Current Folder）的会话，可切换到全部会话。

| 键 | 作用 |
| --- | --- |
| `Up` / `Down`、`PageUp` / `PageDown` | 移动选中项；预览展开时会跟随刷新 |
| `Enter` | 恢复选中会话 |
| `Esc` / `Ctrl+C` | 取消 |
| `Tab` | 在 Current Folder 与 All 之间切换作用域 |
| `Ctrl+S` | 切换排序（Threaded / Recent / Relevance） |
| `Ctrl+N` | 只显示有名称的会话 |
| `Ctrl+P` | 显示/隐藏会话文件路径 |
| `Ctrl+R` | 重命名选中会话 |
| `Ctrl+D` / `Ctrl+Backspace` | 删除选中会话（需要确认；当前活动会话禁止删除） |
| `F3` | 展开或收起选中会话的最近消息预览，输入搜索词后也可使用。可在键绑定文件中重绑 `app.session.preview` |
| `→` | 搜索框为空时也可展开预览；预览展开后可用来收起 |

预览展开后，方向键移动与文件读取独立进行。加载中的预览显示等待提示，快速移动只会继续读取最新选项。关闭后再打开同一会话，会重新请求预览。

预览行为：

- 展开后展示选中会话最近 5 条消息的摘要（用户消息、assistant 回复与工具调用，每条截断到约 120 个字符）。
- 只为选中项读取该会话文件的尾部（默认 64 KiB，尾部没有完整消息时逐级放大，上限 1 MiB），不会为整个列表加载 transcript；上下移动选中项时重新读取对应会话。文件不可读或没有可展示消息时，退回会话列表已有的 message 文本摘要。
- 预览是只读展示，不修改任何会话；删除、重命名流程保持不变。
- 终端宽度不足（小于 60 列）时，预览展开后占满窗口。再按预览键返回列表，搜索词和选中的会话仍在。
- 搜索框有内容时 `→` 仍用于移动搜索光标；只有搜索词为空（或预览已展开、此时按键用于收起）时才切换预览。

### 复制代码块

`/copy code` 从当前会话的助手回复中查找 Markdown 围栏代码块。列表按回复从新到旧排列，每项有来源序号和首行预览。复制的是代码内容，终端折行不会改变缩进和换行。单次查找范围是最近 160 条上下文消息中的 20 条有文本的助手回复，总解析预算为 1 MiB，最多列出 100 块。

## 后台任务面板

`/tasks` 将失败、中断和超时的任务放在“需要查看”组，排队中和运行中的任务列入“进行中”，其余终态列入“已结束”。面板可用宽度达到 116 列时，右侧同步显示当前选中任务的详情。在更窄的终端，用 `Tab` 切换列表和详情，也可以按 `Enter` 进入、按 `Esc` 返回。

- 用 `↑` / `↓` 选择，`PageUp` / `PageDown` 每次移动八项，`/` 筛选。按 `r` 刷新时，只要任务仍在结果中，就会保持选中，即便任务已换组。
- 按 `c` 请求取消选中的排队或运行任务。列表会从后台重新读取任务状态。
- 在详情中按 `Enter` 或 `o` 查看只读输出尾部，最多读取最后 32 KiB、保留 200 行。`↑` / `↓` 滚动，`PageUp` / `PageDown` 翻页，`r` 重读，`Esc` 返回。面板会提示截断、文件缺失或运行中输出可能继续增长。

## 排队消息（Steering / Follow-up / 待发消息）

交互模式把“还没轮到处理”的输入分成三类，并显示在同一个待发消息区：

| 类型 | 产生方式 | 何时处理 | 显示 |
| --- | --- | --- | --- |
| Steering | 流式回复中按 `Enter` 提交 | 注入当前回合；`steeringMode` 控制一次取一条还是一次全取 | `Steering: <内容>` |
| Follow-up | 按 `Alt+Enter`（Windows/WSL 键位为 `Ctrl+Q`）排队 | 等 agent 停止后再处理；`followUpMode` 控制取用方式 | `Follow-up: <内容>` |
| 待发消息 | 正常提交后、服务端回显前的乐观展示 | 收到同内容的用户消息回显后消失；150 秒无回显会转为发送失败（`Send timed out`，可重试） | `Sending... <内容>`；失败时显示 `Failed to send: ...` |

其他行为：

- 空闲时按 `Alt+Enter` 与按 `Enter` 相同，立即提交。
- `/queue` 可以单独编辑或删除一条引导或跟进消息，包括等待压缩结束的本地消息。编辑会保留该条的位置和类型。操作期间条目若已交给模型或离开本地队列，界面会提示它已不在待发队列。
- 批量取回排队消息：`Alt+Up`（Windows/WSL 键位为 `Alt+Q`）。它清空 Steering 与 Follow-up 队列，把内容用空行连接后写回编辑器，排队区底部同时提示 `/queue` 和当前批量取回快捷键。
- 压缩进行中提交的消息进入本地压缩队列（按提交方式分为 Steer / Follow-up），压缩结束后重放；状态行提示 `Queued message for after compaction`。
- `steeringMode` 与 `followUpMode` 的取值均为 `one-at-a-time`（默认，一次一条）或 `all`（一次全部）。

## 审批卡与模态

当权限引擎对某次工具调用返回“需要询问”时，交互界面会弹出审批卡。没有可用的交互 UI 时（例如非交互模式），该动作会直接以拒绝收场。

卡片按工具类型展示不同内容：

| 工具 | 展示内容 |
| --- | --- |
| Bash / PowerShell | 完整命令、重定向（`>`、`>>`、`<`、`2>&1`、heredoc）与子命令（`&&`、`\|\|`、`;`、`\|`、换行） |
| FileEdit | 文件路径 + 行级 diff（`-` 删除 / `+` 新增 / 上下文） |
| FileWrite | 文件路径 + Create/Overwrite + 内容预览 |
| WebFetch | 只显示域名，不显示 path 与 query |
| MCP | server / tool + 脱敏后的参数 |
| Skill | skill 名 + prompt 预览 |
| 其他工具 | 工具名 + 脱敏 JSON |

可选操作固定按顺序：

1. `Allow once`
2. `Always allow (this session)` / `Always allow (this project)` / `Always allow (this machine)`（仅在允许持久批准时出现）
3. `Reject`

快捷键：

| 键 | 作用 |
| --- | --- |
| `Up` / `Down`、`k` / `j` | 移动选项 |
| `1`–`9` | 直接选中对应序号并确认 |
| `Enter` | 确认当前选项 |
| `Esc` | 拒绝，原因为 “Approval was cancelled.” |
| `Ctrl+Enter` | 危险动作的显式批准；终端必须发送对应的 `Ctrl+Enter` 序列 |

行为约束：

- 同一时刻只显示一张审批卡，标题始终为 `Approval 1/N`（中文界面为“审批 1/N”，N 为当前审批队列总数，包含正在显示的这张）；决定按先进先出顺序结算。
- 危险动作（例如被权限层标记为危险命令）默认焦点在 `Reject`，按 `Enter` 不会批准；需要先移动到允许项，再用 `Ctrl+Enter` 显式确认。
- 关闭界面或取消审批按 fail-closed 处理，结果一律是拒绝。
- destructive / open-world 的 MCP 工具以及必须每次重新确认的场景，卡片只提供 `Allow once` 与 `Reject`，不提供“总是允许”。
- 风险解释目前只有 UI 状态机与单元测试（加载态、3 秒超时），**没有任何生产调用点，也没有接入真实的模型旁路查询**；生产路径构造的审批卡固定处于隐藏态，不会显示“分析中”加载态、真实分析或超时行为，也不阻塞审批。

### 计划审批

在 `approval` 档位，“Approve this plan?” 菜单依次显示以下选项。

1. `Yes, auto-accept edits` 批准并启用自动接受编辑。进入前已为只读时继续使用只读权限。
2. `Yes, manually approve edits` 批准并恢复进入计划模式前的权限设置。
3. `No, keep planning` 保留计划模式和只读权限。

方向键移动，`Enter` 确认，`Esc` 继续规划。`strict` 只提供后两项，默认继续规划。`advisory` 直接走手动批准路径。审批超时继续规划。

规划和跟踪都启用且有步骤时，编辑器上方显示 `Plan (完成数/总数)` 和各步骤。`/todos` 可查看当前会话的步骤。

### 用读屏软件审批

用 `KIANA_SCREEN_READER=1 kiana` 启动。默认进入常规滚屏模式，显式传入 `--tui-mode` 仍按命令行选择。空会话显示文字提示，常规模式把页脚放在输入区之前。模型工作时显示稳定的文字，省去波形和逐秒报时。

审批卡依次列出请求、原因、可选操作、按键说明和当前选项。较长的内容会折行。用方向键移动时，最后一行读出选中项的序号和名称。按 `Esc` 拒绝，普通请求可用 `Enter` 确认，危险动作仍需 `Ctrl+Enter` 显式批准。审批队列处理完后焦点回到输入框。

## 主题与 TUI 模式

### 主题

主题决定界面颜色。相关入口：

```bash
# 本次运行使用某个主题（不写入设置）
kiana --use-theme dark

# 追加一个主题文件或目录
kiana --theme ./themes/my-theme.json

# 禁用主题发现与加载
kiana --no-themes
```

- 内置主题：`system`、`dark`、`light`。
- `system` 是保留名：它按终端上报的前景/背景色与 16 色调色板即时生成颜色，用户在终端切换明暗时会跟随变化。
- 用户主题放在 `<agentDir>/themes` 与 `<cwd>/.kiana/themes`；`--theme` 可以再追加路径。
- 在 `/settings` 的 `Theme` 子菜单中可以选择固定主题，或选择 `automatic`：为浅色与深色终端分别指定主题，设置值保存为 `light/dark` 形式。
- 主题加载失败会回退到 `system`，并在界面中给出错误信息。

### TUI 模式

| 模式 | 行为 |
| --- | --- |
| `fullscreen`（默认） | 使用终端备用屏与内置视口渲染，界面占满终端，滚动由 kiana 自己处理 |
| `regular` | 使用终端主屏与正常滚动缓冲区，退出后内容留在终端历史里 |

切换方式：

- 启动参数：`--tui-mode fullscreen` / `--tui-mode regular`。
- 设置项：`tuiMode`，或 `/settings` → `TUI mode`。
- 当前有活动 overlay（例如选择器或审批卡）时，切换会被拒绝并提示 `Close active overlays before changing TUI mode`。

全屏模式相关设置：

| 设置键 | 取值 | 说明 |
| --- | --- | --- |
| `fullscreenExitOutput` | `transcript`（默认）/ `resume-hint` | 退出全屏时是否把 transcript 重绘到终端主屏；只有 `transcript` 会这样做，`resume-hint` 只结束界面。该设置不影响恢复提示的打印 |
| `fullscreenScrollbar` | `auto`（默认）/ `always` / `hidden` | 全屏滚动条行为；regular 模式无效果 |
| `fullscreenCopyOnSelect` | `true`（默认）/ `false` | 选中文本后自动复制；关闭后可用 `Ctrl+X` 复制选区 |
| `fullscreenWheelScrollLines` | `auto`（默认）/ 数字 | 鼠标滚轮每格滚动行数；`auto` 会在快速滚轮时加速 |

恢复提示 `To resume this session:` 与 `fullscreenExitOutput` 无关：只要 stdout 是 TTY、会话已持久化且会话文件存在，任何正常退出（包括 `transcript` 与 `resume-hint` 两种模式）都会打印；信号退出路径不打印。崩溃退出（未捕获异常或致命错误）走另一条路径：它不打印这条恢复提示，而是在下次启动时显示崩溃恢复警告（见“崩溃恢复提示”）。

全屏模式快捷键（默认值）：

| 键 | 作用 |
| --- | --- |
| `PageUp` / `PageDown` | 上/下翻一页 |
| `Ctrl+Shift+Up` / `Ctrl+Up` | 跳到上一条语义提示（Windows/WSL 键位只有 `Ctrl+Up`） |
| `Ctrl+Shift+Down` / `Ctrl+Down` | 跳到下一条语义提示（Windows/WSL 键位只有 `Ctrl+Down`） |
| `Ctrl+Shift+F` | 搜索 transcript（Windows/WSL 键位为 `Ctrl+F`） |
| `Enter` / `Ctrl+G` | 下一个匹配 |
| `Shift+Enter` / `Ctrl+Shift+G` | 上一个匹配 |
| `Esc` | 关闭搜索 |
| `Ctrl+Home` / `Ctrl+End` | 跳到顶部 / 底部 |

## 快捷键

以下是主编辑器与常用上下文中的默认键位；`/hotkeys` 会按当前生效配置渲染同样的表格。完整键位 id 有 90 个（47 个 `tui.*` + 43 个 `app.*`）。

### 编辑器与全局

| 键 | 作用 |
| --- | --- |
| `Enter` | 提交输入 |
| `Shift+Enter` / `Ctrl+J` | 插入换行 |
| `Tab` | 路径补全 / 接受自动补全 |
| `Esc` | 取消自动补全 / 中止流式回复 |
| `Ctrl+C` | 清空编辑器（第一次）/ 退出（第二次） |
| `Ctrl+D` | 编辑器为空时退出 |
| `Ctrl+Z` | 挂起到后台（原生 Windows 无默认绑定） |
| `Up` / `Down` / `Left` / `Right` | 移动光标或浏览历史 |
| `Ctrl+P` | 切换到下一个模型 |
| `Shift+Ctrl+P` | 切换到上一个模型（Windows/WSL 键位为 `Alt+P`） |
| `Ctrl+L` | 打开模型设置，与 `/model` 相同 |
| `Shift+Tab` | 循环权限模式（`app.permission.cycle`，`Cycle permission mode`） |
| `Alt+T` | 循环切换 thinking level（`app.thinking.cycle`，`Cycle thinking level`） |
| `Ctrl+T` | 切换 thinking 块显示 |
| `Ctrl+O` | 展开/收起工具输出 |
| `Ctrl+G` | 用外部编辑器编辑当前输入 |
| `Ctrl+X` | 复制选区或最后一条 assistant 消息 |
| `Alt+Enter` | 排队 follow-up 消息（Windows/WSL 键位为 `Ctrl+Q`） |
| `Alt+Up` | 取回排队消息到编辑器（Windows/WSL 键位为 `Alt+Q`） |
| `Ctrl+V` | 粘贴文件路径（macOS）、图片或剪贴板文本（Windows/WSL 键位为 `Alt+V`） |
| 连按两次 `Esc` | 执行 `doubleEscapeAction`：`tree`（默认）/ `fork` / `rewind`（WP14 接线后）/ `none`。两次按键需在 500 ms 内且编辑器为空 |

权限循环从 `default` 到 `accept-edits`，再进入计划模式并使用 `read-only`，退出后回到 `default`。规划关闭时跳过计划模式。严格计划模式通过审批退出。

### 选择器与对话框

| 键 | 作用 |
| --- | --- |
| `Up` / `Down` | 移动选中项 |
| `Enter` | 确认 |
| `Esc` / `Ctrl+C` | 取消 |
| `Space` | 切换设置项的取值（设置面板搜索框为空时） |

- **`/model`** 中用 `Alt+T` 循环选中模型支持的思考档位，支持 Ultra 时可用 `Alt+U` 切换。按 `Enter` 应用或 `Ctrl+S` 将模型和档位一起保存为默认。
- **`/scoped-models`** 中用 `Ctrl+A` 启用全部模型、`Ctrl+X` 清空选择、`Ctrl+P` 切换整个 provider、`Alt+Up` / `Alt+Down` 调整顺序。`Ctrl+S` 保存圈选范围。
- **`/thinking`** 中用 `Ctrl+S` 将选中的等级保存为默认思考等级。

### 审批卡

见上一节“审批卡与模态”。

### 自定义键位

键位保存在 `<agentDir>/keybindings.json`（`agentDir` 默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖）。值可以是单个键位字符串，也可以是字符串数组：

```json
{
  "app.message.followUp": "alt+enter",
  "app.message.dequeue": ["alt+up", "ctrl+u"]
}
```

- 键位 id 形如 `app.interrupt`、`tui.select.confirm`；非法键位值会被静默丢弃。
- 旧键名会在启动迁移中自动改名。自定义键位与其他操作重叠时会产生冲突诊断。
- 修改后执行 `/reload` 重新加载键位（扩展提供的自定义编辑器可能仍使用旧绑定）。

## 限制与排查

- **没有 `/help`**：本仓库没有实现该斜杠命令，请使用 `kiana --help`。
- **界面语言覆盖不完整**：`ui.locale` 可读，内置语言包只有 `en` 与 `zh`；其他语言回退英文，且旧界面仍有英文常量。`/settings` 的 `Language` 项会写入 `ui.locale` 并立即重新加载翻译器，但覆盖范围有限，详见 [国际化（i18n）](i18n.md)。
- **审批风险解释未接线**：只有状态机与单元测试，没有生产调用点；当前卡片不会显示加载态、真实模型风险分析或超时隐藏行为。
- **`Ctrl+Enter` 依赖终端**：部分终端不发送该序列；此时危险动作只能拒绝，或在支持的情况下改用其它终端。
- **`/reload` 不能打断进行中的回合**：流式回复或压缩期间会提示稍后重试。
- **TUI 模式切换受 overlay 限制**：先关闭选择器、审批卡等活动 overlay。
- **`/share` 需要外部服务与凭据**：gist 与 Radius 的真实网络路径当前未做冒烟验证（未验证）。
- **平台范围**：当前只在 Linux x86_64 上构建与验证；macOS/Windows 的键位与终端行为未实测。
- **没有“新帧写端”开关**：第 12 周的 `FrameWriter` / `TranscriptLedger` 是独立实验实现，没有生产调用点；默认 TUI 写端只有 `Regular` / `Fullscreen` 两种，没有任何环境变量能把输出切换到帧写端。`KIANA_NEXT_RENDER_CORE` 只控制乐观待发消息队列（默认开启；`0` / `false` / `no` / `off` 关闭），不等于“整条新渲染核心已启用”。
- **完成通知依赖终端支持**：回合结束与后台任务完成会发送 OSC 9 桌面通知（`notifications.enabled`，默认开启，可在 `/settings` 的 `Desktop notifications` 关闭）。iTerm2、kitty、WezTerm、Windows Terminal 等支持该序列，其它终端会忽略；用户主动打断的回合不发送。后台任务的完成记录要等到**下一次运行开始时**才注入会话，因此对应通知也在那时到达，而不是任务结算的瞬间。

## 相关页面

- [设置（settings）](settings.md)
- [会话、分支与恢复](sessions.md)
- [权限与审批](permissions.md)
- [CLI 参考](cli.md)
- [国际化（i18n）](i18n.md)
