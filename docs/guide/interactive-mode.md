# 交互模式（TUI）

本页讲什么：如何使用 Kiana v1.0 的终端交互驾驶舱（Glass-Box Cockpit），包括默认主屏（`regular`）与全屏叠加层切换、`Alt+B` / `Alt+W` / `Alt+K` / `Alt+O` / `Alt+S` 驾驶舱快捷键、`/model` 统一模型管理（发现与预检）、`/hotkeys` 真实键位表、`output_language` 输出语言、斜杠命令、排队消息、审批卡与主题。命令行参数全集见 [CLI 参考](cli.md) 与 `kiana --help`。

## 启动

在项目目录下直接运行 `kiana` 即可进入交互模式：

```bash
# 在当前项目启动交互驾驶舱（默认 regular 主屏模式，保留终端滚动历史）
kiana

# 启动时直接带上第一条消息
kiana "解释这个仓库的目录结构"

# 显式使用全屏备用屏模式
kiana --tui-mode fullscreen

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
| 默认（stdin 与 stdout 都是 TTY） | 交互模式（TUI 透明驾驶舱） |
| `--print` / `-p` | 非交互（处理 prompt 后退出） |
| stdin 或 stdout 不是 TTY | 非交互（即使没有写 `--print`） |
| `--mode json` | JSON 事件流输出（非交互） |
| `--mode rpc` | RPC 模式 |
| `--mode acp` | ACP（Agent Client Protocol）模式 |

补充说明：

- `--mode text` 是默认值；只要有 TTY、没有 `--print`，仍然进入交互模式。
- `--mode <mode>` 缺值时直接报错，不会消费下一个参数。
- 首次在干净环境下交互启动时，会进入统一首次启动向导（`Esc` 可随时跳过，设 `KIANA_FIRST_RUN=off` 可关闭；详见 [快速开始](getting-started.md#22-tui-统一首次启动向导)）。

### 崩溃恢复提示

交互模式启动时会读取 `<agentDir>/crashes.json`（`agentDir` 默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖）。如果上一次运行以未捕获异常或致命错误退出，启动横幅会显示一条警告，附带崩溃时间与退出原因摘要，并提示三条出路：

- `kiana --continue`：恢复最近的会话，崩溃前的对话上下文都还在；
- `/resume`：打开会话选择器，从历史会话中挑选要恢复的一个；
- `/bug`：上报问题；崩溃摘要会自动附在诊断信息里。

这条警告只出现一次：读取后崩溃记录会被标记为 `notified`。崩溃记录最多保留 5 条、有效期 7 天；没有记录（上次正常退出）、记录已提示过或已过期时都不会显示警告，因此正常退出不会被误报成崩溃。

提示不改变会话选择逻辑：默认仍然新建会话，只有显式使用 `--continue` / `--resume` / `--session` 才会恢复旧会话。`--print`、`--mode json`、`--mode rpc` 等非交互模式不输出启动横幅，也不会显示这条提示。

### 可用更新提示

交互更新提示在发现新版本时提供三个选项。

| 选项 | 行为 |
| --- | --- |
| `Update now` | 执行当前安装方式对应的更新动作 |
| `Not now` | 结束本次提示，下次启动仍可显示 |
| `Don't remind` | 记录被忽略的版本，有更新版本时再提示 |

详见 [自更新闭环](../release/release-process.md#7-自更新闭环)。

## TUI 透明驾驶舱（Glass-Box Cockpit）

Kiana v1.0 的 TUI 与 Desktop IDE 共享同一套 Glass-Box Cockpit 交互模型：

- **默认主屏（`regular`），按需无缝切全屏**：未显式配置 `tuiMode` 时默认在终端主屏启动，保留原生滚动与复制体验；按下 `Alt+B` 打开侧栏抽屉或按下 `Alt+K` 打开命令面板时，TUI 自动切入备用屏渲染，关闭后恢复主屏、保留未发送草稿与编辑器焦点。
- **ExecCell 折叠与按需展开（`Alt+O`）**：连续工具调用以紧凑 ExecCell 呈现，按 `Alt+O` 可随时展开或收起详细命令、输出与耗时，不再用长日志淹没对话。
- **右侧 Inspector Drawer（`Alt+B`）与无劫持聚焦（`Alt+W`）**：在宽度 `>= 110` 列的终端下，`Alt+B` 打开右侧透视抽屉，提供四个视图：
  - **Plan**：当前会话计划步骤与 Work/Workflow DAG 状态；
  - **Changes**：当前工作区变更文件与增删行数统计；
  - **Acceptance**：四层独立验收事实（Run terminal / `ReceiptStatus` / `Verdict + GateOutcome` / `WorkLifecycle`）；
  - **Context（Context X-Ray）**：以 `en`/`zh-CN` 展示层 i18n 分段呈现 7 层 `DYNAMIC_BOUNDARY` 系统提示词、Token 占比与 4 类 Cache Miss 归因，聚焦时按 `Enter` 可切换查看发往模型的原始英文 Prompt。
    在聚焦的 Context 视图中，用 `↑`/`↓` 选中项目，按 `p` 固定或取消固定已读取的文件，按 `x` 排除或恢复记忆，按 `r` 清除固定和排除设置。变更在下一次模型请求生效。
  - **焦点隔离保证**：抽屉打开后默认**不劫持输入框打字**，按键继续输入到 Composer；按 `Alt+W` 将焦点切入抽屉后，`←`/`→` 切换视图、`↑`/`↓`/`PageUp`/`PageDown` 滚动内容，按 `Esc` 或再次按 `Alt+W` 立即把焦点还给输入框。
- **Command Palette（`Alt+K`）**：模糊搜索并直达命令、模型管理、主题预览、权限面板、后台任务、设置、差异视图与发布说明。
- **实时纠偏（`Alt+S`）**：在执行流或决策卡期间快速发起纠偏（Steer）指令。
- **统一模型管理器（`/model` / `Ctrl+L`）**：在面板内直接用 `Tab` 切换请求思考档位（`off` 到 `max` / True Ultra，并提示保守收窄后的生效档位），按 `Ctrl+D` 调用 `/v1/models` 动态发现本机或自定义网关模型，按 `Ctrl+P` 执行实时 Preflight 预检，按 `Enter` 应用到本会话或 `Ctrl+S` 存为默认。
- **真实快捷键表（`/hotkeys`）**：直接读取运行期键位解析表，如实显示 Glass-Box Cockpit 快捷键、用户自定义重绑、冲突提示与 `Unbound` 状态。
- **输出语言（`output_language`）**：系统提示词正文保持英文单一真源，回答语言由 `output_language`（默认 `auto`，自动跟随用户输入语言，亦可在 `/settings`、`settings.json` 或环境变量 `KIANA_OUTPUT_LANGUAGE` 中指定如 `zh-CN` / `en`）注入到 `DYNAMIC_BOUNDARY` 之下，既保证跨轮/切语言零前缀缓存失效，又自动透传给 Work Master PM / Sub-PM 与 Fleet 子代理。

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

在编辑器中输入 `/` 会打开命令补全。命令元数据登记了 49 个内建命令、8 个会话面板命令和
`/queue`，共 58 个。下表按登记顺序列出这 58 个命令。具体的文本模式分发见 [无头斜杠命令](headless.md#无头斜杠命令)。

| 命令 | 参数 | 作用 |
| --- | --- | --- |
| `/settings` | — | 打开设置面板。语言等设置的写入位置见 [设置](settings.md) |
| `/config` | — | 打开与 `/settings` 相同的面板 |
| `/doctor` | `[--json]`（无头文本） | TUI 显示宿主提供的只读诊断。见 [CLI 诊断](cli.md#诊断) |
| `/model` | `[provider/model]` | 打开统一模型管理器，或按精确匹配的参数直接切换。支持 `Tab` 切换思考档位、`Ctrl+D` 发现 `/v1/models`、`Ctrl+P` 预检、`Enter` 应用、`Ctrl+S` 保存默认 |
| `/tree` | — | 浏览会话树，切换分支 |
| `/thinking` | `[level]` | 选择或设置思考档位，支持的值取决于模型。完整档位为 `off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max` |
| `/scoped-models` | — | 配置 `Ctrl+P` 循环使用的模型，可保存到 `enabledModels` |
| `/export` | `[path]` | 导出会话。指定 `.jsonl` 路径时导出 JSONL，其余情况导出 HTML。省略路径时自动生成文件名 |
| `/import` | `<path.jsonl>` | 从 JSONL 导入并恢复会话，替换当前会话前会询问确认 |
| `/share` | — | 分享会话，目的地由 `sessionShareDestination` 决定 |
| `/bug` | `[description]` | 向 Kiana 开发者报告问题 |
| `/copy` | `[code]` | 复制最后一条助手回复。用 `/copy code` 选择代码块。Linux 本地剪贴板命令失败时可回退到 OSC 52 |
| `/name` | `[name]` | 设置或显示当前会话名称。无名称时显示 `Usage: /name <name>` |
| `/session` | — | 显示会话信息与统计 |
| `/rewind` | `[list\|show]` | 打开回退选择器，可选择回退代码、对话或两者。别名为 `/checkpoint` |
| `/undo` | — | 回退上一轮的代码与对话 |
| `/diff` | `[path]` | 在 Git 工作区查看文件清单、增删行数和 unified diff。基线为当前 `HEAD`，包含暂存、未暂存和未跟踪文件。无提交时对比空树。可按相对路径筛选 |
| `/stats` | `[--days N] [--since DATE] [--until DATE] [--model MODEL] [--project PROJECT] [--no-cache] [--json]` | 查看本地会话活动、模型 token 用量与连续活跃天数 |
| `/release-notes` | `[version\|all] [--json]` | 默认查看当前版本，也可查看指定版本或全部版本。缺少本地 CHANGELOG 时使用可用的发布说明 |
| `/ide` | `status [--json] \| connect \| disconnect \| reconnect` | 查看或管理 IDE 连接 |
| `/review` | `[--scope uncommitted\|base:<ref>\|commit:<sha>\|path:<spec>] [--effort low\|medium\|high] [--fix] [--gate]` | 在 TUI 中调用代码审查。PR 编号的提示模板用法见下文 |
| `/commit` | — | 准备 Git 提交 |
| `/pr` | `[--dry-run]` | 准备或更新 GitHub pull request |
| `/worktree` | `create [name] \| list \| remove <name> [--force]` | 创建、列出或删除受管理的 Git worktree |
| `/security-review` | `[--scope ...] [--effort ...] [--fix] [--gate]` | 审查高置信度的安全问题 |
| `/changelog` | — | 显示 changelog 条目 |
| `/hotkeys` | — | 显示当前生效的快捷键，包括全屏对话搜索与跳转、会话选择器预览和扩展快捷键。已解绑的操作显示 `Unbound` |
| `/plan` | `[prompt\|status\|edit\|approve\|off]` | 进入或管理计划模式 |
| `/fork` | — | 从选中的历史用户消息创建 fork |
| `/clone` | — | 在当前点复制整个会话 |
| `/trust` | — | 保存项目信任决定到 `trust.json`，重启后生效 |
| `/login` | `[provider]` | 配置 provider 认证 |
| `/logout` | — | 打开 OAuth 登出选择器 |
| `/new` | — | 开始新会话 |
| `/compact` | `[instructions]` | 手动压缩上下文，可附带自定义指令 |
| `/memory` | `[status\|list\|show\|edit\|rebuild\|audit]` | 查看或管理 [持久记忆](memory.md)，无参显示状态 |
| `/fast` | `[on\|off]` | 查看或切换本会话的快速模式，取决于模型是否支持 |
| `/resume` | — | 打开会话选择器 |
| `/reload` | — | 重载键位、扩展、skills、prompts、主题和上下文文件。会话须空闲。成功后清除按需子目录指令缓存和 overlay |
| `/quit` | — | 退出 Kiana |
| `/help` | `[query]` | 打开交互帮助对话框（General / Commands 两页）；无头文本模式列出斜杠命令 |
| `/status` | `[--json]` | 查看版本、模型、会话、工作目录、权限模式与配置路径 |
| `/cost` | `[--json]` | 查看会话成本；`--json` 输出结构化快照 |
| `/usage` | `[--json]` | 查看会话 token 分桶、缓存命中率和上下文占用 |
| `/autocompact` | `[on\|off]` | 查询或持久化 `compaction.enabled` |
| `/init` | `[instructions]` | 生成或改进项目指令的提示模板 |
| `/skills` | — | 打开只读 skills 面板，查看已加载 skill 的来源、启用状态与诊断 |
| `/hooks` | — | 打开只读 hooks 面板，查看事件、匹配器、命令与策略状态 |
| `/theme` | `[name]` | 打开主题实时预览选择器，或按名称应用主题 |
| `/permissions` | — | 打开权限面板。Workspace 页显示目录来源，可编辑有写权限的目录 |
| `/sandbox` | `[status\|mode <mode>\|backend <backend>\|reset]` | 查看或调整当前会话的沙箱，用 `reset` 清除会话覆盖。见 [沙箱](sandbox.md) |
| `/tasks` | — | 打开 [后台任务面板](#后台任务面板)，筛选、刷新、取消任务或查看输出 |
| `/work` | `[list\|status ...\|runs ...\|...]` | 查看 Work 或执行 Work 操作。见 [Work 工作台](#work-工作台) |
| `/fleet` | `[list\|status [id]\|dispatch <role> <task>]` | 查看 Fleet 拓扑、运行状态与花费，或派发代理 |
| `/workflow` | `[list\|status <id>\|start <definition>\|resume <id>\|cancel <id>]` | 查看工作流定义与持久化运行记录，启动、继续或取消运行 |
| `/charter` | `[show\|list\|set <role>]` | 查看当前提示模式、角色与授权书，或选择派发用授权书 |
| `/restore` | `[list\|[<sha>] [confirm]]` | 列出、预览或恢复 checkpoint。恢复须显式传入 `confirm` |
| `/todos` | — | 显示当前会话的计划步骤与完成数 |
| `/agents` | — | 打开只读 agents 面板，查看 subagent 定义、来源、模型、工具与信任状态 |
| `/context` | `[all\|--json]` | 查看上下文用量与指令文件。用 `all` 查看请求分段和指令诊断，用 `--json` 获取只读快照 |
| `/queue` | — | 编辑或删除一条待发消息 |

### 交互帮助

`/help` 对话框默认打开 **General** 页，列出版本、模型、工作目录、文档路径以及
工作台快捷键和对应斜杠命令。按 `Tab` 切换到 **Commands** 页，按名称浏览命令和说明，
按 `Esc` 关闭。在 40 列终端中，说明按字符边界截断，命令名完整保留。无头文本模式见
[无头文本帮助](headless.md#帮助与会话快照)。启动选项用 `kiana --help` 查看。

### 会话快照和提示模板

- 可在 TUI 和无头文本模式中使用 `/status`、`/cost`、`/usage`、`/context [all|--json]`
  和 `/autocompact [on|off]`。TUI 中也可在 `/settings` 切换 `Auto-compact`。
- `/init [instructions]` 将补充要求传入提示模板，引导模型起草或改进 `AGENTS.md`，
  并说明 `AGENTS.override.md` 的优先级。模板展开只生成提示，后续工具写入遵循会话权限。
  已加载的同名模板优先。见 [项目指令](project-instructions.md)。
- 内置 `/review [pr]` 提示模板为数字 PR 编号生成 `gh pr view <pr>` 和
  `gh pr diff <pr>` 的只读审查指令。无参时提示用 `gh pr list` 选择 PR，
  缺少 `gh` 时可根据本地 `git diff` 审查。当前 TUI 和无头文本模式优先进入集成审查，
  使用表中的 `--scope` 等选项。模板可通过常规提示路径展开，例如 `--mode json`。

### 回退与旁路会话

`/side` 为当前对话开一个禁用工具的旁路会话。`/side exit` 丢弃旁路，
`/side save` 保留旁路并返回主会话。

会话必须空闲才能回退或进入旁路。设置 `"doubleEscapeAction": "rewind"` 后，空编辑器在
500 ms 内连按两次 `Esc` 可打开回退选择器。详见 [会话回退说明](sessions.md#回退与旁路会话)。

### `/plan`

- `/plan` 进入计划模式并显示状态。用 `/plan <多词提示>` 进入后将提示发送给模型。
- `/plan status` 显示档位、计划 ID、修订号、完成数、批准状态与文件路径。路径失效时标注 `(missing)`。
- `/plan edit`（或 `/plan open`）在外部编辑器打开计划文件。编辑后的 Markdown 可更新会话计划。
- `/plan approve` 对当前计划走与 `ExitPlanMode` 相同的审批路径。即使排除了 `update_plan`，仍可审批已有计划。
- `/plan off` 离开计划模式并恢复进入前的权限。严格模式要求通过审批退出。

### 资源面板、扩展与模板

`/agents`、`/skills` 和 `/hooks` 在 TUI 中均为只读资源面板，分别列出 subagent 定义、
skill 来源与诊断以及 hooks 配置和策略状态。

`/mcp` 由 MCP 扩展优先处理，支持查看实时连接和工具，以及登录、登出、重连或调整工具暴露范围。
扩展未加载时，无参 `/mcp` 打开只读配置面板，带参数会提示操作需要扩展。

| 命令 | 来源 | 说明 |
| --- | --- | --- |
| `/llama` | 内建 `llama.cpp` 扩展 | 交互模式入口，可用 `--no-extensions` 关闭内建扩展 |
| `/skill:<name> [args]` | skills | `enableSkillCommands` 为真时注册。用 `/skill:deactivate <name>` 或 `/skill:off <name>` 停用 |
| `/<template-name> [args]` | prompt templates | 名称精确匹配，区分大小写。未命中时按普通输入处理 |
| `/debug` | 内部调试命令 | 自动补全隐藏此命令。执行后把当前渲染行与会话消息写入 `<agentDir>/kiana-debug.log` |

### Work 工作台

`workbench.enabled: true` 同时启用 [无头 Work 快照](headless.md#work-读取与写入) 与交互式 TUI 内联四层完成条（挂载在编辑器上方，仅在会话存在 Work 时显示；设置 `workbench.readonly: true` 时保持只读并阻止焦点切换等写操作）。`F2` / `F4–F10` / `Alt+1..9` 快捷键以及 `/work board`、`/work inbox`、`/work receipts`、`/work evidence`、`/work budget`、`/work decisions`、`/work memory`（`workbench.enabled: true` 时含 `/work approvals`）直接打开全视口响应式工作台叠加层（`>=120` 列三栏、`80–119` 列双栏、`<80` 列单栏；叠加层内支持 `Tab`/`Shift+Tab` 切栏、`↑`/`↓`/`j`/`k` 滚动、`r` 刷新、`Esc`/`q` 关闭）。其余 `/work` 子命令（如 `list`/`create`/`use`/`status`/`submit`/`rework`）继续在聊天区返回文本并同步刷新工作台投影。

交互工作台开启后，内联完成条与工作台时间线会分别显示四层事实：

| 层 | 显示内容 |
| --- | --- |
| Run terminal | 本次运行的终态 |
| `ReceiptStatus` | 回执的完整性与可用状态 |
| `Verdict` + `GateOutcome` | 验收裁决及 AcceptanceGate 处理结果 |
| `WorkLifecycle` | Work 自身的生命周期状态 |

缺少数据的层显示 `Unknown`。四层各有状态，界面禁止合并成单一的 `Done`。
`F2` 打开备用屏三栏工作台，可浏览 Work 列表、选中 Work 的详情和相关行动入口。

| 动作 ID | 默认键位 | 斜杠等价命令 |
| --- | --- | --- |
| `app.work.board` | `f2` | `/work board` |
| `app.work.inbox` | `f4` | `/work inbox` |
| `app.work.approvals` | `f5` | `/work approvals` |
| `app.work.receipts` | `f6` | `/work receipts` |
| `app.work.evidence` | `f7` | `/work evidence` |
| `app.work.budget` | `f8` | `/work budget` |
| `app.work.decisions` | `f9` | `/work decisions` |
| `app.work.memory` | `f10` | `/work memory` |
| `app.work.focus.1` | `alt+1` | `/work use <id>` |
| `app.work.focus.2` | `alt+2` | `/work use <id>` |
| `app.work.focus.3` | `alt+3` | `/work use <id>` |
| `app.work.focus.4` | `alt+4` | `/work use <id>` |
| `app.work.focus.5` | `alt+5` | `/work use <id>` |
| `app.work.focus.6` | `alt+6` | `/work use <id>` |
| `app.work.focus.7` | `alt+7` | `/work use <id>` |
| `app.work.focus.8` | `alt+8` | `/work use <id>` |
| `app.work.focus.9` | `alt+9` | `/work use <id>` |

键位解析会保留已有动作占用的键，报告工作台键位冲突并提示对应的斜杠命令。
`/work focus <id>` 与 `/work use <id>` 将会话切换到该 Work 的 Master PM 提示模式。`/work clear` 清除焦点并恢复先前的聊天模式。
终端拦截功能键或 Alt 组合键时也可用表中的等价入口，具体可用范围取决于当前版本的接入状态。
`Esc` 的优先顺序为 `ApprovalOrOverlay > Selector > AppInterrupt`，即审批卡或覆盖层先处理，
其次是选择器，最后才是中断当前操作。`Ctrl+T` 继续切换 thinking 块的显示。

#### G7 破坏性变更与迁移

裸 `/work accept` 和 `/work reject` 已移除。验收裁决统一由 AcceptanceGate 作出，
v3 客户端可通过 `work.command` 的 `acceptance.*` 动作提交验收操作。要求修改时，在当前的
兼容 TUI 路径（`workbench.enabled: false`）用 `/work rework <id> [reason]`。该命令记录
`review.request_change` 请求，保留当前生命周期状态。
在无头文本模式调用已移除的命令会退出 `2`。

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
- 批量取回排队消息：`Alt+Up`（Windows/WSL 键位为 `Alt+Q`）。它清空 Steering、Follow-up 和本地压缩队列，把压缩队列中的条目并入对应的 Steering 或 Follow-up 分组。取回的文本以空行连接并放在编辑器原有文字之前，同时恢复排队消息附带的图片与折叠粘贴标记及原始内容。排队区底部同时提示 `/queue` 和当前批量取回快捷键。
- 压缩进行中提交的消息进入本地压缩队列（按提交方式分为 Steer / Follow-up），压缩结束后重放；状态行提示 `Queued message for after compaction`。
- `steeringMode` 与 `followUpMode` 的取值均为 `one-at-a-time`（默认，一次一条）或 `all`（一次全部）。

## 粘贴与图片附件

剪贴板粘贴使用 `Ctrl+V`，Windows/WSL 使用 `Alt+V`。长文本默认在超过 10 行或 1000 字符时
折叠成 `[paste #N ...]`，提交时展开。编辑器已接入 `ui.paste` 开关/阈值与持久化 `PasteStore`：
按内容哈希复用文件，以原子写入保存原文字节，恢复草稿时可用保存的内容键重新关联折叠标记；
原文缺失或损坏时保留标记并记录警告，目录不可写时回退到内存。见 [粘贴设置](settings.md#ui)。

图片附件用 `[Image #N]` 标记关联内存中的图片，按插入顺序随消息提交，删除标记即可
移除附件，整条路径无需临时文件。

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

`/theme` 选择器用方向键实时预览 diff、Markdown 与工具输出的配色。
`Enter` 应用并保存 `theme`，`Esc` 恢复打开选择器时的主题。`/theme <name>` 可按名称直接应用，
无效名称会报错并保留当前主题。也可以在 `/settings` → `Theme` 选择主题。

### 状态行与终端标题

`statusLine` 定义附加页脚的显示方式，可按顺序显示内置条目，也可在受信项目运行命令。
命令配置包含超时和刷新间隔（开启 `includeOps` 时在 stdin 附加 `ops` 数据）。`terminalTitle`
定义标题开关和模板，可使用 `{app}`、`{model}`、`{cwd}` 占位符。见 [状态栏和标题设置](settings.md#statusline)。

### TUI 模式

| 模式 | 行为 |
| --- | --- |
| `regular`（默认） | 使用终端主屏与正常滚动缓冲区，保留终端原生历史；打开 `Alt+B` 抽屉或 `Alt+K` 命令面板时按需瞬时切入备用屏，关闭后无损恢复主屏与草稿 |
| `fullscreen` | 始终使用终端备用屏与内置视口渲染，适合常驻侧栏与全屏滚动搜索 |

切换方式：

- 启动参数：`--tui-mode regular` / `--tui-mode fullscreen`。
- 设置项为 `tuiMode`，也可在 `/settings` → `TUI mode` 切换。启动时依次采用显式命令行参数、读屏模式（`KIANA_SCREEN_READER=1`）的 `regular`、合并设置中的 `tuiMode`，缺省为 `regular`。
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

以下是主编辑器与常用上下文中的默认键位；`/hotkeys` 会按当前生效配置渲染同样的表格。工作台注册的键位见上面的 [Work 工作台](#work-工作台)。

### Glass-Box Cockpit 快捷键

| 键 | 动作 ID | 作用 |
| --- | --- | --- |
| `Alt+B` | `app.cockpit.inspector` | 打开 / 收起右侧 Inspector Drawer（Plan / Changes / Acceptance / Context X-Ray） |
| `Alt+W` | `app.cockpit.focusInspector` | 在抽屉与 Composer 之间切换焦点（打开抽屉默认不劫持打字；聚焦后用方向键导航、`Esc` 返还焦点） |
| `Alt+K` | `app.cockpit.palette` | 打开 Command Palette 命令面板 |
| `Alt+O` | `app.cockpit.expand` | 展开 / 折叠 ExecCell 工具输出详情 |
| `Alt+S` | `app.cockpit.steer` | 对当前执行步骤或决策卡发起实时纠偏（Steer） |

编辑器中用 `Alt+Left` 或 `Ctrl+Left` 向左移动一个词。在备用屏中用 `Alt+G` 向下滚动一行，用 `Ctrl+\\` 切换鼠标捕获。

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
| 连按两次 `Esc` | 执行 `doubleEscapeAction`：`tree`（默认）/ `fork` / `rewind` / `none`。两次按键需在 500 ms 内且编辑器为空 |

权限循环从 `default` 到 `accept-edits`，再进入计划模式并使用 `read-only`，退出后回到 `default`。规划关闭时跳过计划模式。严格计划模式通过审批退出。

### 选择器与对话框

| 键 | 作用 |
| --- | --- |
| `Up` / `Down` | 移动选中项 |
| `Enter` | 确认 |
| `Esc` / `Ctrl+C` | 取消 |
| `Space` | 切换设置项的取值（设置面板搜索框为空时） |

- **`/model`** 中用 `Tab`（或 `Alt+T`）循环选中模型支持的思考档位，最高档支持 Ultra 时可用 `Alt+U` 切换；按 `Ctrl+D` 触发 `/v1/models` 动态模型发现，按 `Ctrl+P` 执行实时 Preflight 预检；按 `Enter` 应用到本会话或 `Ctrl+S` 将模型和档位一起保存为默认。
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

- **界面语言与模型回答语言分离**：`ui.locale` 控制 TUI 固定界面与 Context X-Ray 展示层文案（内置 `en` 与 `zh-CN`），`output_language`（默认 `auto`）控制模型回答语言并注入 `DYNAMIC_BOUNDARY` 之下，详情见 [国际化（i18n）](i18n.md)。
- **审批风险解释未接线**：只有状态机与单元测试，没有生产调用点；当前卡片不会显示加载态、真实模型风险分析或超时隐藏行为。
- **`Ctrl+Enter` 依赖终端**：部分终端不发送该序列；此时危险动作只能拒绝，或在支持的情况下改用其它终端。
- **`/reload` 不能打断进行中的回合**：流式回复或压缩期间会提示稍后重试。
- **TUI 模式切换受 overlay 限制**：先关闭选择器、审批卡等活动 overlay。
- **Inspector Drawer 宽度阈值**：终端列宽低于 110 列时自动隐藏侧栏抽屉以保障主对话可读性。
- **完成通知依赖终端支持**：回合结束与后台任务完成会发送 OSC 9 桌面通知（由 `notifications.enabled` 控制，默认开启，可在 `/settings` 关闭）。iTerm2、kitty、WezTerm、Windows Terminal 等支持该序列，其它终端会忽略；用户主动打断的回合不发送。后台任务的完成记录在下一次运行开始时注入会话。

## 相关页面

- [设置（settings）](settings.md)
- [会话、分支与恢复](sessions.md)
- [权限与审批](permissions.md)
- [CLI 参考](cli.md)
- [国际化（i18n）](i18n.md)
