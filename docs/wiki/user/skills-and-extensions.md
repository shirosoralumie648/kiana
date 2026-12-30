# Skills 与扩展

本页讲什么：如何用 Markdown 技能（skills）、prompt 模板、主题（themes），以及如何安装、启用、禁用和排查扩展（extensions）与包（packages）。包是扩展、技能、prompt 模板和主题的分发单位；`kiana install` 把包写进 settings。

版本说明：`kiana --version` 输出 workspace 包版本，该值在编译期取自 `CARGO_PKG_VERSION`。

## Work 的内置管理技能

在原生个人工作台输入 `/pmp skills`，或运行 `kiana work team skills` 查看九项管理技能：团队章程、工作包拆分、进度与阻塞、变更与验收、任务形状、风险登记、干系人沟通、估算与预算、收尾复盘。`kiana work team skills pmp-flow-control` 可读对应的 `SKILL.md` 原文。[内置技能](../../../crates/kiana-resources/src/system_prompt/pmp)随二进制发布，按 PM 的职责和当次请求选取。项目里的日常 PM 对话每份只保留一条操作规则，具体的组队、分工和交接回合才使用对应的详细说明。无工具的规划角色不会为此读取项目或用户的技能目录。一般成员单聊、普通 Agent 和独立验收者不会自动加载这组管理技能。

[组队、补充分工和查看简报](work-teams.md#按交付物组队) · [各角色的输入与边界](../16-work-teams.md#管理技能与分工)

## 快速开始

| 我想… | 做法 |
| --- | --- |
| 创建一个技能 | 新建 `.kiana/skills/<name>/SKILL.md`，写 frontmatter 与正文；启动新会话让资源重新加载 |
| 让技能可被模型按需加载 | 在技能描述里写清适用任务；模型会看到 `skill` 工具与系统提示里的技能索引 |
| 用户主动调用技能 | 在 Agent 输入 `/skills` 搜索，选中后填写要求，也可直接输入 `/skill:<name> 参数` |
| 检查技能包 | `kiana skill lint [路径…]`；检查多余文件、失效链接、未引用文件、重复素材、过长正文和重复目录 |
| 创建一个 prompt 模板 | 新建 `~/.kiana/agent/prompts/<name>.md`，打开新会话，用 `Ctrl+P` 搜索 `/<name>` |
| 换主题 | 启动时用 `--use-theme light` 或 `--use-theme dark` 选择明暗，`NO_COLOR=1` 可关闭颜色 |
| 安装一个包 | `kiana install ./local/path`（用户级）或 `kiana install ./local/path -l`（项目级） |
| 查看已安装包 | `kiana list` |
| 启用/禁用某个资源 | `kiana packages [-l]`；`kiana config [-l]` 仍打开已弃用的独立包资源配置界面，按 `Tab` 切换 global/project 作用域。 |
| 临时加载一个扩展 | `kiana -e ./ext.ts` 或 `kiana --extension builtin:codemode` |

## Skills（技能）

技能是按需加载的 Markdown 指令包。模型可通过 `skill` 工具加载正文。也可以从当前会话的 `/skills` 列表中选择，补充要求后再提交。

### 会话内管理

输入 `/skills` 看到技能来源、启用状态、路径、加载诊断和未生效的 frontmatter 项（行尾显示“未生效 N 项”，详情列出每项原因）。用关键词筛选，↑↓ 选择。从列表选中技能会先把 `skill:<name> ` 放进命令框，补充要求后再按 Enter 发送；直接输入完整的 `/skill:<name>` 或完整扩展命令且不需要参数时，按一次 Enter 直接执行。需要参数的命令（如 `/agent`、`/rename`）仍先补参数。Ctrl+O 在本机打开技能目录，远程终端可直接查看路径。

Ctrl+T 切换当前技能。Kiana 在原作用域保存筛选规则，只刷新技能和命令索引。会话中的 MCP 连接保持原状。临时注入的技能只能查看，项目技能受项目信任限制。

选「从来源安装」后可输入本地路径、npm 或 Git 包来源。检查来源后确认安装。安装复用 `kiana install` 的用户级包管理器，包中可能包含可执行脚本。当前会话只刷新技能，其他扩展在新会话中加载。

### 激活前检查工具字段

在受信任的本地项目里，等 Agent 空闲后输入 `/skills check monthly`。检查只读取已经发现的技能文件和这次会话可见的工具定义。它不激活技能、不调用工具，也不会修改权限或发送模型请求。

维护者可以在具体步骤旁单独写一行声明。例如，下面两行分别声明导出时会传入的参数和下一步要读取的返回值。

```markdown
导出报表。
<!-- kiana-tool {"tool":"export_report","inputs":{"redact":"boolean"}} -->
读取导出的文件。
<!-- kiana-tool {"tool":"export_report","reads":["result.file"]} -->
```

写了 `inputs` 就要列全这一步提供的顶层参数。只检查返回值时可省略它。结果含路径、行号和原声明。变成必填、类型变化、封闭对象中已消失的字段会标明具体问题。开放对象、复杂分支、没有输出定义和当前不可见的工具会显示「无法核实」。说明文字和 `allowed-tools` 清单不会被当作调用。每次重新读取，最多检查 100 条声明。

### 比较项目版和包里的副本

1. 用 `/skills copies monthly` 查看已经发现的同名副本，也可以省略名称。记录两边的编号、来源和完整路径。
2. 用 `/skills compare 甲编号 乙编号` 查看当前内容的逐行差异，编号替换为上一步的值。两份文件刚好相同也不能证明它们的复制关系。
3. 只有两份独立文件内容相同时，才可显式执行 `/skills baseline 甲编号 乙编号` 确认共同内容基线。此后按同样顺序比较，会分别列出甲、乙相对基线的变化。会话只保留最近确认的一对，退出后失效。

检查沿用本地读取权限。比较限每份 64 KiB、1,500 行以内的 UTF-8 文件。指向同一文件的链接不能建立两份副本的基线。来源记录发现位置，不能证明作者、版本继承关系或覆盖是否安全。比较不会安装、更新、拉取、合并或覆盖文件。

### 技能放在哪里

| 位置 | 文件/目录 | 说明 |
| --- | --- | --- |
| 用户全局 | `<agentDir>/skills`，默认 `~/.kiana/agent/skills` | 总是加载 |
| 用户 `.agents` | `~/.agents/skills` | 与 `.kiana` 并行的通用约定目录 |
| 项目 | `<cwd>/.kiana/skills` | 仅项目受信时加载 |
| 项目祖先目录 | 从 `<cwd>` 向上直到 git 仓库根（含）的每个 `<dir>/.agents/skills` | 仅项目受信时加载；近处优先 |
| CLI | `--skill <path>`（可多次） | 文件必须是 `.md`；目录会递归扫描；相对路径按当前工作目录解析 |
| settings | `skills` 数组 | 项目条目相对 `<cwd>/.kiana`，用户条目相对 `<agentDir>`；项目条目需项目受信 |
| 包/扩展 | 安装包 `package.json` 的 `kiana.skills`，或包内约定 `skills/` 目录 | 由包解析器发现 |

`--no-skills`（`-ns`）只关闭自动发现与 settings 合并；显式 `--skill` 路径仍会加载，通过 `-e` 载入的包所附带的技能也仍会加载（当前实现）。

### 文件格式与识别规则

最小示例 `.kiana/skills/review/SKILL.md`：

```markdown
---
name: review
description: Review a diff for correctness bugs and missing tests.
allowed-tools: Read Grep Bash(git diff)
---

# Review

1. Read the requested files.
2. Report concrete defects with file and line.
```

识别规则：

- 目录根有 `SKILL.md`：整个目录算一个技能，加载后不再继续深入子目录。
- 没有 `SKILL.md` 时，目录根的直接 `.md` 文件也可以作为技能（必须有非空 `description`）；子目录只认 `SKILL.md`。
- 兼容 `.agents/skills` 约定：该目录下的散装 `.md` 在非根层级也可被识别（根层除外）。
- 每层目录的 `.gitignore`、`.ignore`、`.fdignore` 规则都会生效；以 `.` 开头的条目与 `node_modules` 被跳过；符号链接跟随目标。
- 技能名取 frontmatter 的 `name`，缺省取父目录名；必须匹配 `^[a-z0-9-]+$`、不超过 64 个 UTF-16 单元、首尾不能是连字符、不能有连续连字符。名字非法只产生警告，技能仍会加载。
- `description` 必填且不能为空白，最长 1024 个 UTF-16 单元；缺失时该文件不会成为技能。
- 同名技能只保留先加载的定义，后来的产生 `collision` 诊断。

### frontmatter 参考

| 字段 | 类型 | 当前行为 |
| --- | --- | --- |
| `name` | string | 技能名；缺省用父目录名；规则见上 |
| `description` | string | 必填；进入系统提示索引；超过 250 字符的展示会截断（内置技能不截断） |
| `allowed-tools` | string[] | 激活期间授予 Allow 权限规则；`Deny` 永远优先；无法解析的条目被忽略 |
| `disable-model-invocation` | bool | 为 `true` 时模型不能通过 `skill` 工具加载；用户 `/skill:` 仍可调用 |
| `user-invocable` | bool | 默认 `true`；为 `false` 时 `/skill:` 调用被拒绝 |
| `arguments` | 数组/映射 | 声明命名参数；`/skill:` 参数会按声明校验 |
| `argument-hint` | string | 当前不会显示在命令列表或补全里；执行 `/skill:` 和 `/skills` 面板会提示该项未生效 |
| `paths` | string/string[] | glob 条件可见性：本会话触达过匹配路径后，技能才进入模型索引 |
| `version` | string | 可选；技能版本，用于会话中途文件变化提醒；缺省时按“未写版本”处理 |
| `requires` | object | 可选；声明需要的 MCP 服务、命令行工具和 Kiana 工具；缺项会在索引标出且模型不能选择 |
| `model` / `effort` | string | 激活期间生效：`model` 切换当前会话模型，`effort` 切换思考强度（`off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max`）。inline 技能在撤销、TTL 到期或会话结束时恢复原值；`context: fork` 交给子代理。找不到模型、未知 effort 会报错并列出可用值 |
| `context` / `agent` | `inline`/`fork` + string | `context: fork` 交给子代理单独执行，主对话只收到结果；`agent` 指定助手，缺省用 `general-purpose`；找不到助手会报错并列出可用名。inline 写 `agent` 会提示不会生效 |
| `hooks` | object | 技能激活期间安装；第一次运行前需在 `/hooks` 面板看到脚本内容并按 Enter 同意（写入 `hookTrust`），未同意不运行；停用、TTL 到期或会话结束后不再运行；`context: fork` 不运行技能 hooks |
| `report-basis` | object | 声明报表金额的统计口径；激活期间对匹配工具结果做可选离线复验，见下 |
| 其它字段 | 任意 | 原样保留，不报错；执行 `/skill:` 和 `/skills` 面板会提示未知字段不会生效 |

表中 `user-invocable`、`arguments`、`argument-hint` 和 `enableSkillCommands` 描述 Kiana 命令解析器的行为。交互会话从当前运行时的命令目录读取候选项，执行结果以运行时校验为准。

`allowed-tools` 的常用写法：

| 写法 | 含义 |
| --- | --- |
| `Read` / `mcp__docs__search` / `*` | 工具名 Allow 规则 |
| `Bash(git status)` | 精确命令 Allow（整串逐字匹配） |
| `Bash(git status:*)` | 命令前缀 Allow |
| `Bash(git status*)` | 命令通配 Allow |
| `Bash(*)` | `bash` 工具的 tool-wide Allow |
| `Read(src/**)` / `Edit(src/**)` | 路径 glob Allow（读/写动作） |
| `WebFetch(domain:example.com)` | 域名 Allow |

无法识别的括号语法会进入 `invalid` 列表，不会退化成宽泛的工具名规则。

### 报表口径离线复验

明确写了统计口径的项目技能可以在 frontmatter 里声明 `report-basis`：

```yaml
report-basis:
  tool: mcp__reports__monthly_report
  excludes: shipping
  unit: cents
```

- `tool`：要复验的工具注册名；也接受省略 `mcp__<server>__` 前缀的裸工具名。
- `excludes`：目前只支持 `shipping`（按不含运费统计）。
- `unit`：目前只支持 `cents`（金额以分为单位）。

技能激活期间，工具返回结构化报表后，只用本轮已有数据离线比较 `amount` 和“商品明细合计 - 商品折扣”。只有明细完整、同币种、无其他调整且运费非零时才下结论：

- 一致：不追加模型可见提示，只在工具结果的 `details.reportBasisCheck` 里记录 `equation_consistent`。
- 冲突：在工具结果内容后追加“这一步按不含运费统计，当前返回与明细差 N 元，请核对口径”，把 `details.reportBasisCheck` 标成 `pending_review`（`pendingReview: true`），不把工具结果改成错误。
- 证据不足（免邮、分页缺明细、含税规则不清、缺字段、币种不一致等）：记录 `insufficient_evidence`，不提示、不判服务有错。

复验不会默默扣除运费、改写技能或额外拉取订单；其他技能照常使用工具。`amount` 与商品明细合计同时变成 120 元时算式仍相等，这种情况会记录 `equation_consistent`，因此不能用一条相等关系为整份报表背书。

### 调用与激活

- 模型路径：系统提示出现 `skill` 工具。只有在存在技能定义且 `skill` 工具被允许时才注册；扩展/SDK 注册了同名工具时扩展优先。工具返回 `<skill name location>…<skill_files>…<skill_content>…` 的转义内容，正文中的 `$ARGUMENTS`（全部参数按声明顺序空格连接）与 `$1`…`$N` 会被替换，并登记一次激活。
- 用户路径：`/skill:<name> [参数]`。校验 `user-invocable`，按声明校验参数；注入的 skill 块是**未替换占位符的正文**，原始参数文本追加在块末尾（当前实现）。
- 参数格式（`/skill:` 用户路径）：技能声明了 `arguments` 时，支持 `参数名=值`、`--参数名=值`、`--参数名 值`，或按声明顺序的位置参数；未知参数与缺失的必填参数会报错。没有声明 `arguments` 时原始参数文本原样追加。
- 停用：`/skill:deactivate <name>` 或 `/skill:off <name>`；会话结束也会清空全部激活。
- 激活 TTL：settings 顶层 `skillActivationTtlSeconds`（秒；旧的对象形式 `skills.activationTtlSeconds` / `skills.activationTtl` 会在加载时迁移到顶层）。值为 `0`、负数或非数字表示不自动过期；默认不过期。
- `enableSkillCommands`（默认 `true`）：控制 `/skill:` 是否出现在斜杠命令列表与自动补全里。会话对用户手输 `/skill:<name>` 的展开不依赖该开关（当前实现）。

`allowed-tools` 的授权只存在于内存激活台账，不会写入 settings，也不能覆盖 deny、只读模式或灾难性命令检查。

### 单独执行、模型与强度、附带 hooks

- `context: fork`：技能不注入主对话，而是交给助手在单独的子代理里执行，主对话只收到子代理的最终结果。助手由 `agent` 指定，缺省用 `general-purpose`；找不到助手、模型或 `context: fork` 不支持的 `effort`（`off`、`minimal`）时，主对话收到明确失败文本并留下技能警告。进度沿用现有工具/子代理进度显示，不单独新造界面。
- `model` / `effort`：inline 技能激活后立即生效（当前会话模型和思考强度），撤销、TTL 到期、会话结束时恢复原值，恢复也会在出错或取消路径执行；fork 技能把 `model` / `effort` 交给子代理，主会话模型不变。模型名按 id、`provider/id` 或显示名匹配；找不到模型会报错并列出可用模型，不会静默回退。
- `hooks`：技能激活期间安装到 hooks 列表，只在技能执行期间有效。第一次使用前必须在 `/hooks` 面板（行首标 `技能 <name>`）看到脚本内容和 `pendingApproval`，按 Enter 同意后才写入 `hookTrust` 并运行；未同意不会运行。技能停用、TTL 到期或会话结束后 hooks 随之移除。`context: fork` 不运行技能附带的 hooks，并在执行前提示。
- 不支持的写法不会静默忽略：执行 `/skill:<name>` 前会提示一次（对话流警告），`/skills` 面板逐行标明未生效项，`kiana skill lint` 以“未支持写法”报告；未知 frontmatter 字段仍不报错，但会提示会被忽略。`argument-hint` 目前不会显示在命令列表或补全里。

### 版本与依赖

frontmatter 可以写 `version` 和 `requires`：

```markdown
---
name: report
description: Export a report.
version: 1.2.0
requires:
  mcp: github
  commands: jq
  tools: Read
---
```

| 键 | 别名 | 说明 |
| --- | --- | --- |
| `requires.mcp` | `mcp_servers` / `mcp-servers` / `mcpServers` | 需要的 MCP 服务名（不含 `mcp__` 前缀）；连接后出现 `mcp__<server>__*` 工具才算满足；比较时忽略大小写并把 `-` 当 `_` |
| `requires.commands` | `command` / `bins` / `cli` | 需要在当前 `PATH` 中找到的可执行命令；带路径分隔符时按直接路径检查 |
| `requires.tools` | `kiana_tools` / `kiana-tools` / `kianaTools` | 需要的 Kiana 工具名 |

每个字段可写成字符串（逗号或换行分隔）或字符串数组，重复项会合并；形状不对的字段按没有声明处理。`version` 和 `requires` 都是可选的，没写的旧技能照常加载和调用。

会话每轮构建技能索引时按当前可见工具、已连接的 MCP 服务和 `PATH` 计算依赖。缺依赖的技能仍出现在索引里，但技能块多一行 `<missing>MCP server github, command jq</missing>`，索引开头同时提示模型不要选择这些技能。模型通过 `skill` 工具激活缺依赖技能会返回 `Unknown skill: <name>`；按名补查（`query`）也会跳过它们。用户主动 `/skill:<name>` 不受依赖限制。会话内依赖变化（例如 MCP 重连）后，下一轮索引会重新计算。

### 会话中途修改技能文件

会话开始时按技能名和位置记录已加载定义的 `version` 与正文哈希（哈希不包含描述、权限等其它 frontmatter）。每轮构建提示词前重新读取磁盘文件；版本或正文变了时，下一轮在技能索引后追加一次 `<skill_change_reminders>` 提醒，列出会话版本、磁盘版本和两边哈希前 8 位，并说明当前会话仍按开始时加载的内容执行。即使技能索引也在同一轮变化，提醒仍会随索引变化说明送给模型。技能索引未改变时只发送文件变化提醒，不误报索引变化。同一磁盘内容只提醒一次；文件再次变化会再次提醒。

当前会话不会自动替换已加载的正文，需要新内容时开新会话，或在空闲时 `/reload`。`/reload` 更新定义后会同步基线，不产生变更提醒。内置技能，以及读不到或没有读取权限的文件，不参与检查。

### 技能体检（`kiana skill lint`）

```text
kiana skill lint [路径…]
```

检查技能目录并逐条列出问题；路径可以是技能目录、技能根目录或某个 `SKILL.md`。不指定路径时检查存在的 `<agentDir>/skills` 和 `<cwd>/.kiana/skills`，目录不存在不算错误。

| 问题类别 | 检查内容 |
| --- | --- |
| 多余文件 | 混进技能目录的 `.git`、`node_modules`、`target`、`__pycache__`、`.venv`、`dist`、`build` 等目录，`.DS_Store`/`Thumbs.db`，以及 `*.pyc`/`*.pyo`/`*.class`/`*.o`/`*.obj`/`*.swp`/`*.swo` |
| 失效链接 | Markdown 行内链接和引用式链接指向不存在的相对文件；忽略 `#` 锚点、绝对路径、`http(s)://`、`mailto:`/`tel:`/`data:` |
| 未引用文件 | `reference/`、`references/`、`ref/`、`refs/`、`docs/`、`doc/`、`guide/`、`guides/` 下或扩展名为 `.md`/`.txt`/`.rst` 的文件，既没有被链接直接命中，也没有被任何 Markdown 文本提到相对路径或文件名 |
| 重复素材 | 非 `SKILL.md` 且不小于 32 KiB 的文件中，内容完全相同的第二份及之后各报一条 |
| 正文过长 | 去掉 frontmatter 后的正文超过 8000 字符，提示拆成按需读取的参考文件 |
| 重复目录 | 同一父目录下同时存在归一后同类的目录（如 `reference/` 与 `references/`、`doc/` 与 `docs/`、`example/` 与 `examples/`、`script/` 与 `scripts/`、`asset/` 与 `assets/`） |

没有问题时输出 `已检查 N 个技能，没有发现问题。` 并退出 `0`；有问题时列出类别、技能名、相对路径和说明并退出 `1`；用法错误或显式路径不存在时退出 `2`。检查只读文件系统，不修改技能；内置管理技能没有链接和参考文件，不会误报。

`kiana install` 和 `kiana update` 会自动检查已安装的技能包：覆盖安装和更新前先检查已有安装，首次安装完成后检查新内容；发现问题时在命令输出里列出，但不阻止安装或更新。

### 系统提示里的技能索引

在技能面板启用第一个技能后，当前会话就能激活它。停用最后一个技能后，刷新会移除内置 `skill` 工具，宿主也无法激活已停用的技能。项目技能仍需先信任项目。撤销信任后刷新时，会话撤销已移除来源的技能激活，保留其他来源的激活。

会话按当前模型上下文窗口计算索引预算：`tokens × 4 × 1%`，未知窗口时用默认 8000 字符。非内置技能的单条描述先截到 250 字符；预算不足时按比例分配，低于 20 字符时只保留名字与位置；仍然超出则从尾部丢弃非内置条目。内置（bundled）技能不截断，且允许超出预算。

`paths` 相对会话工作目录匹配。触达匹配路径后，新可见的技能通过请求中的索引变化说明告知模型，原系统提示词保持不变。`disable-model-invocation` 的技能永远不进入模型索引，但这不影响用户调用。

### 当相关技能没有放进索引时

当模型在索引里找不到合适技能时，能通过已有 `skill` 工具单独提交 `query`。每个用户回合最多一次，最多返回三个匹配的名称和简短说明。查询限 512 个字符，使用名称和中英文说明做本地匹配。查询只会查找构造该索引时已可见、仅因预算不足被省略的项。它不替换现有前缀，不返回文件位置或正文，也不会产生激活或工具授权。

补查和后续按名激活会分别检查当前定义、适用路径和读取权限。隐藏项、主动禁用模型调用的项、已撤销读取权限的项和缺依赖的项不会通过补查重新出现。需要明确使用某项技能时，仍可输入 `/skill:<name>`。若只想使用原索引，可在启动时设置 `KIANA_SKILL_LOOKUP=off`。

检索命中、打开文件、成功激活与交付合格有不同含义。[技能查找和共同安装试验](../reference/skill-trials.md)分别记录这些结果。

## Prompt 模板

prompt 模板是“斜杠命令 + Markdown 正文 + 参数替换”的轻量机制。

### 放在哪里

| 位置 | 说明 |
| --- | --- |
| `<agentDir>/prompts` | 用户全局目录；只扫描直接子项，不递归 |
| `<cwd>/.kiana/prompts` | 项目目录；需项目受信；只扫描直接子项 |
| `--prompt-template <path>` | 可多次；文件或目录；相对路径按当前工作目录解析 |
| settings `prompts` 数组 | 项目条目相对 `<cwd>/.kiana`，用户条目相对 `<agentDir>` |
| 包/扩展 | 包的 `kiana.prompts` 或约定 `prompts/` 目录 |

`--no-prompt-templates`（`-np`）关闭自动发现与 settings 合并；显式 `--prompt-template` 仍会加载。

### 文件格式

模板名是文件名去掉末尾 `.md`（大小写敏感）。frontmatter 可选：

```markdown
---
description: Review a pull request diff.
argument-hint: <branch>
---

Review the diff against $1. Focus on $2.
```

| 字段 | 说明 |
| --- | --- |
| `description` | 缺省时取正文第一条非空行并截断到 60 个 UTF-16 单元 |
| `argument-hint` | 自动补全/命令列表里的参数提示；空串视为未提供 |

### 调用与参数替换

Kiana `AgentSession::prompt()` 和 CLI 的 prompt 提交路径可将 `/<模板名> 参数` 在提交阶段展开：

| 占位符 | 替换结果 |
| --- | --- |
| `$ARGUMENTS` / `$@` | 全部参数以单个空格连接 |
| `$1` … `$N` | 第 N 个参数（1 起）；越界或 `$0` 为空串 |
| `${N:-默认值}` / `${@:-默认值}` / `${ARGUMENTS:-默认值}` | 目标缺失或为空串时使用默认值 |
| `${@:N}` / `${@:N:L}` | 从第 N 个参数起取 L 个；省略 L 取到末尾；N=0 等同 N=1 |

- 参数按 bash 风格引号分组：`"..."` / `'...'` 保留为单个参数，空引号产生空参数；**不支持反斜杠转义**。
- 模板名精确、大小写敏感。同名模板以第一个为准。Agent 命令面板保留内置命令，未知斜杠命令会留在本地并提示检查。
- 替换只做一遍，代入的参数值不会被再次展开。
- Agent 空闲时用 `/reload` 刷新模板和技能。CLI 新会话也会重新加载模板；嵌入宿主或 SDK 可调用 `AgentSession::reload()` 刷新会话资源。

## 主题（Themes）

### 内置与自定义

内置主题：`system`、`dark`、`light`。`system` 用当前终端颜色现生成，并跟随终端明暗变化；未设置 `theme` 时使用 `system`。

自定义主题是 `.json` 文件，加载位置：

| 位置 | 说明 |
| --- | --- |
| `<agentDir>/themes/*.json` | 用户主题目录；只扫描直接子项 |
| `<cwd>/.kiana/themes/*.json` | 项目主题目录；需项目受信；只扫描直接子项 |
| `--theme <path>` | 可多次；`.json` 文件或目录；相对路径按当前工作目录解析 |
| settings `themes` 数组 | 项目条目相对 `<cwd>/.kiana`，用户条目相对 `<agentDir>` |
| 包/扩展 | 包的 `kiana.themes` 或约定 `themes/` 目录 |

`--no-themes` 关闭主题文件发现与 settings 合并；显式 `--theme` 仍会加载；内置 `system`/`dark`/`light` 不受影响。

### 主题文件

顶层是 JSON 对象。生产构建会安装严格校验器，非法主题在加载时被拒绝：

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `name` | 是 | 主题显示名；不能包含 `/`（`/` 预留给 `light/dark` 自动形式） |
| `appearance` | 否 | `dark` / `light`；省略时由颜色推导 |
| `colors` | 是 | token → 颜色。颜色可以是 `#RGB`/`#RRGGBB`、`oklch(...)`/`okhsl(...)`、变量引用、`""`（终端默认色）或 0–255 的 256 色索引 |
| `vars` | 否 | 可复用颜色变量 |
| `export` | 否 | HTML 导出用的颜色 |

主题名取文件内容里的 `name`；文件名只用于筛 `.json`。生产校验器要求 `name` 与 `colors` 必填，缺失或非法的主题会被拒绝。同名主题按加载顺序保留先出现的一个。

### 选择主题

- settings `"theme"`：单个主题名，或 `light/dark` 自动形式（恰好一个 `/`，两侧非空；按终端当前明暗选择）。
- `--use-theme <name[/name]>`：只对本次交互运行生效，覆盖 `theme` 设置但不写回 settings；非交互模式不生效。
- 原生界面使用 Kiana 的明暗配色。启动时读取主题外观和终端色深，当前会话没有独立的主题编辑菜单。
- 主题无法加载时回退到 `system`（设置里显式指定的非法主题会给出错误提示；启动期初始化失败则静默回退）。

```bash
kiana --theme ~/.kiana/agent/themes/my-theme.json --use-theme my-theme
kiana --use-theme "light/dark"
```

## 扩展与包（Extensions / Packages）

用户扩展用 TypeScript/JavaScript 编写（`.ts` / `.js`），在嵌入的 JS 运行时中加载；内置扩展是编译进二进制的 Rust 实现。包是扩展与资源的集合，可来自 npm、git、本地目录或内置。

### 命令

| 命令 | 作用 | 关键点 |
| --- | --- | --- |
| `kiana install <source> [-l]` | 安装包并把源写入 settings | 默认写用户 settings；`-l` 写项目 `.kiana/settings.json`，需要项目受信或 `--approve` |
| `kiana remove <source> [-l]` | 从 settings 删除包源（同时删除磁盘安装） | 无匹配时打印 `No matching package found for …` 并以失败退出 |
| `kiana uninstall <source> [-l]` | `remove` 的别名 | 同上 |
| `kiana list` | 列出用户与项目 settings 里的包 | 分组显示 `User packages:` / `Project packages:`；带过滤规则的条目标注 `(filtered)`，并尽量显示安装路径 |
| `kiana update [source/self/kiana]` | 更新 kiana、扩展或模型目录 | 无目标默认只更新自身；`--all` 同时更新自身与扩展；`--models` 只刷新模型目录；`--extension <source>` 只更新一个包；`--check` 只检查 Kiana 版本并给出更新命令（不需要 `--self`）；`--force` 强制重装自身 |
| `kiana skill lint [路径…]` | 检查技能目录的问题 | 默认检查用户与项目技能目录；有问题退出 `1`，用法错误退出 `2` |
| `kiana config [-l]` | 打开资源启用/禁用 TUI | 默认从 global 开始，`Tab` 切换 global/project；`-l` 进入时使用项目作用域；项目作用域需要受信。stdout 不是终端时改为输出文字资源清单 |

`kiana install` 支持的源写法（来自 `kiana install --help`）：

```bash
kiana install npm:@foo/bar
kiana install git:github.com/user/repo
kiana install git:git@github.com:user/repo
kiana install https://github.com/user/repo
kiana install ssh://git@github.com/user/repo
kiana install ./local/path
```

安装成功后分别打印 `Installed <source>` / `Removed <source>`。settings 写入是异步队列，CLI 在返回前会 flush。安装和更新会自动检查已安装的技能包，有问题时先列出（见[技能体检](#技能体检kiana-skill-lint)），但不阻止安装或更新。

### settings：`packages`

`kiana install` 写入的是 `packages` 数组，元素可以是字符串或对象：

```json
{
  "packages": [
    "npm:@foo/bar",
    {
      "source": "./vendor/my-package",
      "autoload": true,
      "skills": ["!experimental/**"]
    }
  ]
}
```

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `source` | string | 必填；npm/git/本地路径等源字符串 |
| `autoload` | bool | 仅项目作用域的对象条目有意义：设为 `false` 时该条目是“增量覆盖”，解析与安装改用同 identity 的用户包作为基底，只追加显式列出的过滤模式；设为 `true` 或省略时按普通包处理 |
| `extensions` / `skills` / `prompts` / `themes` | string[] | 资源过滤规则：`!` 按 glob 排除，`+` 按精确路径重新启用，`-` 按精确路径最后关闭；无前缀条目按 glob 匹配 |

旧版把 `skills` 写成 `{ "enableSkillCommands": …, "customDirectories": [...] }` 的配置会在加载时迁移：`enableSkillCommands` 复制到顶层，`customDirectories` 替换为 `skills` 数组。新配置请直接使用数组。

### settings：`extensions`

`extensions` 是扩展路径与启用/禁用规则的数组：

```json
{
  "extensions": [
    "./tools/my-extension.ts",
    "-builtin:mcp"
  ]
}
```

| 写法 | 含义 |
| --- | --- |
| 普通路径 | 扩展文件或目录；目录按扩展发现规则解析 |
| `!path` / `-path` | 禁用（`!` 按模式匹配，`-` 按精确路径）；用于排除自动发现或内置扩展 |
| `+path` | 重新启用（精确路径）；内置扩展默认启用，用 `+builtin:<name>` 可覆盖项目级的 `-` |
| `+builtin:<name>` / `-builtin:<name>` | 指向内置扩展的精确覆盖；名字见下表。单独写不带前缀的 `builtin:<name>` 不会额外启用内置扩展（内置默认已启用） |

内置扩展（顺序固定）：

| 名称 | 说明 |
| --- | --- |
| `llama.cpp` | 本地 llama.cpp provider 与 `/llama` 命令；不可被同名扩展替换（`--no-extensions` 或 `-builtin:llama.cpp` 仍可关闭） |
| `mcp` | MCP 支持与 `/mcp` 命令；可被同名扩展替换 |
| `codemode` | codemode 工具；可被同名扩展替换 |
| `tool-search` | 工具搜索；可被同名扩展替换 |
| `xlsx-form` | Excel 模板填写（`xlsx_form`）；默认不激活，按需启用（`--tools xlsx_form`、`defaultTools`、`setActiveTools()`），不进入每个 Agent 会话；可被同名扩展替换 |

`--no-mcp` 等价于按名禁用内置 `mcp`（不连接服务器、不暴露 MCP 工具），并不影响其它内置扩展。

`xlsx-form` 默认不激活、不进入每个 Agent 会话：它的 `xlsx_form` 工具按需通过 `--tools xlsx_form`、settings 的 `defaultTools` 或 `setActiveTools()` 启用。详见[工具](tools.md#excel-模板填写xlsx_form)。

### 扩展发现

扩展目录的自动发现位置：

1. `<cwd>/.kiana/extensions`（项目，需受信）
2. `<agentDir>/extensions`（用户全局）

显式配置路径（settings `extensions`、`--extension`、包内 `kiana.extensions`）会另行加入；命令行 `-e` 的临时来源优先于自动发现结果。

发现规则：

- 只下探一层：目录自身可以是扩展包（`package.json` 的 `kiana.extensions` → `index.ts` → `index.js`）；否则扫描直接子项中的 `.ts`/`.js` 文件，以及子目录里的 `package.json`/`index.ts`/`index.js` 入口。
- `.mjs`、`.cjs`、`.tsx` 不被识别；扩展入口名大小写敏感。
- 同一入口按解析后的绝对路径去重，保留首次出现的顺序；扩展加载失败只影响自身，其它扩展继续加载。

### CLI flag

| Flag | 作用 |
| --- | --- |
| `--extension, -e <path>` | 追加扩展文件、目录或 `builtin:<name>`；可多次。`--help` 只写了“扩展文件或 `builtin:<name>`”；传入 `npm:`/`git:` 等非本地源时会被原样交给包解析器（未在 `--help` 中列出） |
| `--no-extensions, -ne` | 关闭扩展发现与内置扩展；显式 `-e` 仍生效 |
| `--no-mcp` | 关闭内置 MCP 支持 |
| `--skill <path>` | 追加技能文件/目录；可多次 |
| `--no-skills, -ns` | 关闭技能发现与 settings 合并；显式 `--skill` 仍生效 |
| `--prompt-template <path>` | 追加 prompt 模板文件/目录；可多次 |
| `--no-prompt-templates, -np` | 关闭 prompt 模板发现与 settings 合并；显式路径仍生效 |
| `--theme <path>` | 追加主题文件/目录；可多次 |
| `--use-theme <name[/name]>` | 本次交互运行的初始主题 |
| `--no-themes` | 关闭主题发现与 settings 合并；显式 `--theme` 与内置主题仍生效 |

### 包与扩展的资源

包可以在 `package.json` 的 `kiana` 字段声明资源目录：

```json
{
  "name": "my-kiana-package",
  "kiana": {
    "extensions": ["./extensions"],
    "skills": ["./skills"],
    "prompts": ["./prompts"],
    "themes": ["./themes"]
  }
}
```

各字段是字符串数组；字段缺失或不是字符串数组时按“没有声明”处理，继续尝试约定的目录布局。扩展还可以处理 `resources_discover` 事件并返回技能、prompt 模板和主题路径，会话会把这些路径并入资源加载。SDK 宿主调用 `AgentSession::reload()` 时会重新加载资源并触发该事件；Agent 的 `/reload` 使用同一套资源重载路径。

### 网络与离线

| 变量/Flag | 作用 |
| --- | --- |
| `KIANA_OFFLINE=1` / `--offline` | 关闭启动期网络操作。离线时包解析不会自动安装缺失包；更新检查与更新直接跳过；已安装包的资源照常加载 |
| `KIANA_API_BASE_URL` | Kiana 自建服务根地址；模型目录、版本检查等派生端点都基于它 |
| `KIANA_INSTALLER_API_BASE` | 托管更新的 release API；默认 `KIANA_API_BASE_URL + /api/installer/releases` |
| `KIANA_PACKAGE_DIR` | 覆盖 package 目录（Nix/Guix store 等场景）；未设置时由可执行文件位置推断 |

## 限制与排查

### Skills

- `context: fork` 的进度沿用现有工具/子代理显示；`context: fork` 不运行技能 `hooks`，`effort: off` / `minimal` 不被 fork 助手支持，会在执行前报错。inline 的 `model` / `effort` 只在激活期间生效，停用、TTL 到期或会话结束恢复。
- 技能 `hooks` 必须逐条在 `/hooks` 面板同意后才会运行；未同意或技能停用后都不执行。
- `allowed-tools` 只产生 Allow 规则，且只在激活存活期间有效；`Deny`、只读模式和灾难性命令检查始终优先。
- `allowed-tools` 只按工具名授权，不表达“某技能的数据可以交给哪个接收方”；跨技能交接的数据来源边界见[安全与协议边界](../07-safety-and-protocol.md#跨技能交接与数据来源边界)。
- 激活是内存状态，不会持久化；会话结束、显式停用或 TTL 到期后重新回到正常权限判断。
- 同名技能冲突只保留先加载者；资源加载器的逐文件诊断当前没有专门的 TUI 面板，排查时请直接检查文件与 frontmatter。
- `requires` 只做静态检查：MCP 服务从当前会话可见的 `mcp__<server>__*` 工具推断，命令从 `PATH` 检查，工具从当前可见工具名检查；不会为满足依赖而自动安装或连接任何东西。
- 会话中途的技能变更提醒只针对版本或正文；改描述、权限等其它 frontmatter 不会触发提醒。提醒不会热替换当前会话已加载的正文，需 `/reload` 或新会话。
- `kiana skill lint` 只做静态文件检查，不执行技能、不验证链接目标内容；会以“未支持写法”报告当前不会生效的 frontmatter 项（例如找不到的模型/助手、未知 `effort`、`context: fork` 搭配 hooks 等），未知字段不报错；默认阈值是正文 8000 字符、重复素材 32 KiB。
- `--no-skills` 不影响显式 `--skill`；如果技能“消失”，先确认它是否只存在于被关闭的自动发现目录或 settings 数组里。

### Prompt 模板

- 模板名精确、大小写敏感，不支持命名空间或子目录名；交互界面和 print 入口会先检查命令是否已注册，未命中时保留在本地并提示纠错。SDK 直接调用 `AgentSession::prompt` 仍可发送字面文本。
- 参数没有反斜杠转义；引号未闭合时剩余内容仍作为当前参数。
- 目录不递归扫描；嵌套目录里的模板需要单独加入 `--prompt-template` 或 `prompts` 数组。
- 修改资源后，可在 Agent 空闲时执行 `/reload` 刷新。SDK 宿主可等待回合空闲后调用 `AgentSession::reload()`。

### Themes

- 主题名不能包含 `/`；`light/dark` 形式只用于自动选择。
- 只加载 `.json` 文件；目录不递归；非 `.json` 路径会产生 `theme path is not a json file` 诊断。
- 非法主题在启动期静默回退到 `system`；显式在设置里指定的非法主题会报错并同样回退。
- `--use-theme` 只影响交互模式，不会写入 settings。

### 扩展与包

- 扩展发现只下探一层，且只认 `.ts`/`.js`；`.mjs`/`.cjs`/`.tsx` 需要改名或提供 `index.ts`/`index.js`。
- 用户扩展是 TS/JS 文件，不是可加载的原生二进制；加载失败只影响该扩展，错误会出现在启动诊断里。
- `kiana install` 的 npm/git 源需要网络；本地路径必须存在。`-l` 写项目 settings 前会检查项目信任，未受信时提示 `Project is not trusted. Use --approve to modify local package config.`
- `kiana update` 会跳过固定版本的 npm 包；固定 ref 的 git 包仍参与更新以对齐 checkout。
- 离线模式下不会自动安装缺失包，也不会检查/执行更新。
- `kiana config` 是终端 TUI；需要在可交互终端中运行。
- 当前只在 Linux x86_64 上验证；其它平台的路径、终端主题与安装布局未实测。

## 相关页面

- [Hooks（钩子）](hooks.md)：在技能/扩展生命周期之外挂接工具、会话与压缩事件。
- [权限与审批](permissions.md)：`allowed-tools`、项目信任与审批规则。
- [CLI 参考](cli.md#kiana-import)：`kiana import` 可导入其他工具的技能与自定义命令。
