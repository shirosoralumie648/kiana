# 项目指令

Kiana 在系统提示中加入 `AGENTS.md` 等项目指令。可以用它记录构建、检查和测试命令，以及需要跨文件理解的仓库结构。子目录指令和按路径规则随文件访问按需加入当前会话。[持久记忆](memory.md) 则负责跨会话保存和召回。

## 快速开始

1. 在仓库根目录添加 `AGENTS.md`，或在受信任的本地 Agent 标签用 `/init` 起草。检查预览后按 `Y` 写入。文本模式也可运行 `kiana --print "/init"` 展开项目说明模板。
2. 在受信项目中启动 Kiana。可用 `--approve` 信任本次运行；该参数不保存决定。需要保存逐项目决定时，在普通交互启动期间使用项目信任选择器。在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源。默认跳过未受信项目的项目和子目录指令。
3. 在 Agent 输入 `/context all` 核对指令来源。也可运行 `kiana --print "/context all"`。修改指令文件后打开新会话，再次检查加载结果。

启动时可选「信任这个文件夹」「仅本次信任」或「不信任」。前者和第三项保存当前目录的决定。「更多」里还可以选择「仅本次不信任」或信任父文件夹。信任父文件夹会删除当前目录的单独决定，让它继承父目录的规则。请先核对显示的路径，信任后项目扩展可以运行。

## 加载顺序

| 层 | 加载位置与规则 |
| --- | --- |
| managed | 先加载显式设置的 `instructions.managedFile`。相对路径以 cwd 解析，排除规则与项目信任门均不作用于此文件。 |
| user | 检查 `<agentDir>`（默认 `~/.kiana/agent`）。 |
| project | 从文件系统根目录沿祖先链到 cwd，祖先在前，cwd 最后。Git 根以上的指令也可能加载。 |
| additional | 当 `instructions.additionalDirectories` 为 `true` 时，按 `--add-dir` 顺序检查各目录顶层候选，每个目录取一个。 |

默认候选依次为 `AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md`、`CLAUDE.MD`。user 和 project 每个目录取第一个可读且未排除的候选，再按配置顺序追加该目录下可读且未排除的 `instructions.projectFiles`。linked worktree 位于主仓库内部时，worktree 根的主候选会遮蔽主仓库根的同名候选。

`--no-context-files`（`-nc`）或 `instructions.enabled: false` 关闭所有层的自动发现、导入和子目录按需加载。`--add-dir` 的工具权限语义独立于指令发现。[CLI 参考](cli.md#扩展资源)

其他工具的全局指令（如 `~/.claude/CLAUDE.md`、`~/.codex/AGENTS.md`、`~/.gemini/GEMINI.md`）可用 `kiana import` 预览并导入到 Kiana 的全局指令文件，见 [CLI 参考](cli.md#kiana-import)。

## 按路径加载规则

规则文件只在一类文件被读到、修改或新建时进入上下文。默认查找以下位置，递归收集扩展名为 `.md` 的文件（忽略大小写），跳过符号链接：

| 位置 | 来源标记 | 说明 |
| --- | --- | --- |
| `<agentDir>/rules/**/*.md`（默认 `~/.kiana/agent/rules`） | `user-rule` | 全局规则，始终发现。 |
| 项目根到 cwd 的 `.kiana/rules/**/*.md` | `rule` | 项目规则，按祖先到 cwd 的顺序发现。 |
| 项目根到 cwd 的 `.claude/rules/**/*.md` | `rule` | 兼容 Claude Code 的规则目录，格式与 `.kiana/rules` 相同。 |

项目根取 cwd 最近含 `.git` 的祖先目录；找不到 Git 时只检查 cwd。项目规则受 `instructions.requireTrust` 信任门保护，未受信时只探测文件并给出跳过诊断，不读取正文。规则文件继续受 `instructions.exclude`、单文件字节上限、导入允许根和总字节预算限制。

规则文件开头可以写 YAML frontmatter。`paths` 是 glob 模式字符串（用逗号或换行分隔）或字符串数组：

```markdown
---
paths:
  - "migrations/**"
  - "src/**/*.sql"
---
所有新建的迁移文件都要包含回滚步骤，并在文件名开头写时间戳。
```

没有 `paths` 键的规则和 `AGENTS.md` 一起在开场加载，来源仍为 `rule` 或 `user-rule`。写了 `paths` 的规则按目标路径匹配，支持 `*`、`**`、`?` 和 `{a,b}`，与现有排除模式一样不要求分隔符严格匹配。匹配同时检查原始路径、按 cwd 解析后的路径、cwd 相对路径和实际路径；新建文件即使还不存在，也会按目标路径匹配。

内置 `read` 成功读取 cwd 下的普通文件后加载对应规则。`write`、`edit`、`apply_patch`、`notebook_edit` 等写工具在执行前检查目标路径：如果匹配到尚未让模型看到的规则，先拦下这次调用并加载规则，工具结果会说明原因。规则作为临时 user 消息在下一次模型请求前加入，格式为 `Rule {path} (matched by {trigger}):\n\n{content}`，模型重试同一工具调用即可继续。同一批工具调用中，规则未进入请求前不会被后续写工具绕过。

每条规则在一个会话中只加载一次，按实际路径去重。规则 overlay 和子目录指令一样跨 run 保留在会话内存中，不写入会话文件；手动或自动压缩后，仍在处理的文件对应的规则仍会附加到后续请求。`/reload` 会清空已加载的按路径规则和 overlay，恢复为开场加载的无 `paths` 规则。规则文件的 frontmatter 写错、`paths` 类型不对或 glob 模式非法时，会产生带文件路径和行号的诊断并跳过该规则。在 IDE 里可以用“Kiana: 查看项目规则”查看这些规则，或用“Kiana: 把这条要求存成规则”从对话保存一条规则，见 [Kiana IDE](kiana-ide.md#查看和保存项目规则)。

## 为什么管家没引用项目说明

以同一个 Git 项目为例。用户档案里有一份通用说明，仓库的上一级有一份构建约定，仓库根又有 `AGENTS.md`、`AGENTS.override.md` 和 `CLAUDE.md`。覆盖文件还引用了 `@./guide.md`。在默认指令设置下，[回环服务收到的请求](../../../scripts/test_personal_desk_adapter.mjs)如下。

| 打开方式 | 从上述文件带入的内容 |
| --- | --- |
| 独立 Agent，项目不受信 | 用户档案的通用说明 |
| 独立 Agent，项目受信 | 通用说明、上级目录的构建约定、仓库覆盖文件及它导入的指南 |
| 独立 Agent，项目受信且加 `--no-context-files` | 无 |
| `kiana --app work` 返回项目首页 | 无 |
| `kiana work` 进入个人工作台首页 | 无 |

项目首页只做管理。聚焦具体的项目 Work 后，可以带入这个项目的受信说明。独立工作台里的个人 Work 始终留在管理目录。请在目标项目维护交给执行者的构建和检查规则，个人偏好留在工作台。

## 设置与默认值

在 settings JSON 的 `instructions` 对象中配置。下表列出完整键名。整数取非负值，需在平台的 `usize` 范围内。

| 键 | JSON 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `instructions.enabled` | 布尔值 | `true` | 启用指令发现。 |
| `instructions.files` | 字符串数组 | `["AGENTS.override.md", "AGENTS.md", "AGENTS.MD", "CLAUDE.md", "CLAUDE.MD"]` | 逐目录选择候选。每项为纯文件名。 |
| `instructions.projectFiles` | 字符串数组 | `[]` | 在 user、project 和按需子目录的主候选之后检查这些相对路径。可包含子目录，按路径分量消去 `.` 和 `..` 后须留在所在目录内。 |
| `instructions.managedFile` | 字符串或 `null` | `null` | 显式管理指令路径，空字符串也表示未指定。 |
| `instructions.exclude` | 字符串数组 | `[]` | globset 排除模式，匹配候选路径、可用的 cwd 相对路径和 realpath。 |
| `instructions.requireTrust` | 布尔值 | `true` | project 层和按需子目录要求项目信任。设为 `false` 可关闭这道信任门。 |
| `instructions.maxBytes` | 非负整数 | `32768` | 每批指令的总字节预算，`0` 表示不限。 |
| `instructions.maxFileBytes` | 非负整数 | `4194304` | 单文件字节上限，`0` 表示不限。 |
| `instructions.escape` | 字符串枚举 | `"xml"` | 支持 `"xml"` 和 `"off"`。 |
| `instructions.imports` | 布尔值 | `true` | 处理文件中的导入。 |
| `instructions.maxImportDepth` | 非负整数 | `5` | 根文件深度为 `0`，直接导入为 `1`。`0` 关闭导入。 |
| `instructions.maxImportFiles` | 非负整数 | `64` | 每批成功导入的文件数上限，`0` 表示不限。 |
| `instructions.includeSubdirectories` | 布尔值 | `true` | 允许成功的 `read` 触发子目录指令发现。 |
| `instructions.additionalDirectories` | 布尔值 | `false` | 启用 `--add-dir` 目录顶层候选发现。 |

未知键会被忽略。类型错误的字段回退到默认值，路径数组中类型正确但不符合路径规则的元素会被逐项跳过。

`exclude` 使用 globset 的 `literal_separator(false)` 规则，例如 `vendor/**` 或 `**/node_modules/**`。它作用于 user、project、additional 和按需子目录的候选发现，以及这些层各自支持的额外文件。由 `@` 引用的导入目标使用下文的允许根规则。设置 `"projectFiles": [".kiana/AGENTS.md"]` 可追加目录内的该文件，缺省时此列表为空。

预算以有损解码并去除 BOM 后的 UTF-8 字节数计算，在导入展开后按加载顺序扣减。每个文件先应用单文件上限，再应用剩余总预算。两次都沿 UTF-8 字符边界截断，并按本次截断前的字节数生成诊断。字符放不下时，回退留下的余额可供下一份文件使用。总预算用完后跳过其余文件，诊断最多列出五个路径。

默认 `"xml"` 对系统提示中的路径做 XML 转义，并把正文中区分大小写的 `</project_instructions` 改为 `&lt;/project_instructions`，保留其余 Markdown。子目录 overlay 的正文应用同一规则。若原有配置依赖无截断、无转义的旧提示视图，可合并以下设置。[设置参考](settings.md#instructions)

```json
{
  "instructions": {
    "maxBytes": 0,
    "maxFileBytes": 0,
    "escape": "off"
  }
}
```

## 导入其他文件

用 `@路径` 引用具体文件，例如 `@./docs/build.md` 或 `@./docs/build\ notes.md#setup`。`@` 须位于行首或空白后，路径以 `.`、`/`、`~`、字母或数字开头。裸空白结束路径，`\ ` 表示路径中的空格，`#` 及其后缀会去掉。相对路径以声明导入的文件所在目录解析，`~/` 展开为用户主目录。

扫描跳过反引号行内代码、反引号或波浪号围栏代码块、HTML 注释和识别出的 HTML 标签及块。导入按出现顺序作深度优先展开，紧跟父文件，并在截断前扫描完整正文。加载器以 realpath 检测递归环和重复文件。未找到的文件会跳过，目录、URL 与越界路径会产生诊断。导入仅解析具体路径，不展开 glob。

允许根包括最近含 `.git` 的祖先目录（找不到时用 cwd）、cwd、`<agentDir>`、`--add-dir` 的目录及管理文件所在目录。即使关闭了 `instructions.additionalDirectories`，`--add-dir` 仍提供导入根。项目被信任门跳过时，项目根和 cwd 不作为单独的导入根。加载器将允许根和目标解析为实际路径，只读取实际位置落在允许根内的普通文件。符号链接指向根外会被拒绝，Git 根以上的祖先指令也须遵守这条规则。

## 子目录与子代理

内置 `read` 成功读取 cwd 下的普通文件后，按祖先到叶目录的顺序检查 cwd 以下尚未处理的目录。例如读取 `src/ui/view.rs` 会检查 `src/` 与 `src/ui/`。`grep`、`ls`、`find`、失败的读取与解析后位于 cwd 外的文件均不会触发。每批子目录指令重新计算预算，并继续应用信任门和排除规则。按需发现的主候选与额外文件的 realpath 须位于 cwd 内，文件正文中的导入按允许根单独检查。

每个实际路径在会话中只创建一条临时 user 消息，格式为 `Contents of {path}:\n\n{content}`。消息跨 run 附加到后续请求，保留在当前会话内存中，不写入会话文件。Agent 可在空闲时用 `/reload` 清除子目录缓存和 overlay，后续成功读取时可重新发现。嵌入宿主可调用 SDK `AgentSession::reload()`。

子代理默认继承父会话已加载的系统提示指令快照。按需子目录 overlay 留在父会话。子代理定义设 `omitClaudeMd: true` 时省略整段继承的指令，内置 `explore`、`plan` 默认如此；`reviewer` 默认继承项目说明。所有子代理提示词最前面都会带一段当前工作目录、日期、操作系统和架构的环境信息。[子代理](subagents.md#父上下文快照)

## `/init` 与 `/context`

| 输入 | 行为 |
| --- | --- |
| `/init` | 原生 Agent 用当前模型根据有限的项目资料起草 `AGENTS.md`，并展示写入预览。按 `Y` 确认，按 `Esc` 放弃。文本 print 模式或 SDK 模板路径要求模型记录常用命令、单测和架构，已有 `AGENTS.md` 时提出改进。 |
| `/context` | 在空闲会话显示 `Context Usage`。有已加载指令时列出 `Instruction Files (N)`，包含路径、字节、估算 token、来源及适用的导入父文件。按路径加载的规则在来源后显示 `(matched by {触发文件})`。 |
| `/context peek` | 预览当前请求的分段来源和受保护范围，不调用模型。 |
| `/context undo [id]` | 撤销本 Work 当前已记录的[上下文编辑](subagents.md)，可附记录编号。 |
| `/context all` | 追加 `Segments` 以及非空的 `Instruction diagnostics (N)`，包括已发现的子目录指令诊断。 |

原生 Agent 的 `/init` 使用受限的项目资料生成草稿，在终端预览后由用户确认写入。SDK 模板路径和 print 模式展开 prompt 模板，已加载的同名 `init.md` 优先，例如 `<agentDir>/prompts/init.md`。内置模板要求新文件以如下内容开头。

```markdown
# AGENTS.md

This file provides guidance to Kiana (and other coding agents) when working with code in this repository.
```

```bash
kiana --print "/context"
kiana --print "/context all"
kiana --print "/init"
```

文本 print 模式在本地生成 `/context` 报告，写入 stdout，无需请求模型。上下文估算仍需要已选模型。JSON print 模式把 `/context` 作为普通提示提交。`--print "/init"` 展开模板并走模型请求流程。

`/context` 列表中的来源标记为 `managed`、`user`、`project`、`additional`、`import`、`subdirectory`、`rule` 或 `user-rule`。cwd 内的文件以相对路径显示。按路径加载的规则在行尾显示 `(matched by {触发文件})`，触发文件同样在 cwd 内时显示相对路径。

## 检查已加载的路径和测试入口

在空闲、受信任的本地 Agent 会话里输入 `/context check`。检查只处理已经加载到当前会话的项目指令，包括已经进入上下文的子目录指令和项目内导入文件。维护者把每个事实单独写在一行，路径相对当前指令文件所在目录，`root` 可指定下一级项目目录。

```markdown
<!-- kiana-check {"path":"src/main.rs"} -->
<!-- kiana-check {"root":"web","script":"test"} -->
<!-- kiana-check {"root":"web","testTarget":"tests/unit","allowZero":true} -->
<!-- kiana-check {"path":"assets/index.json","generated":true} -->
```

输出标明文件、行号、解析根目录、已加载指令的内容摘要和原声明。脚本名只查 `package.json` 的 `scripts` 表。测试目标须为单一路径。未安装的依赖、待生成文件、受限路径、符号链接和复杂命令无法核实。最多检查 100 条声明。检查不执行命令、不修改指令，也不改变审批要求。

「入口可查」只代表找到了入口。终端不会扫描仓库寻找自报测试结果。宿主可通过 `AgentSession::check_project_instructions_with_receipt` 提供已有的可信测试收集记录。仅当项目目录、目标和 Git 工作区指纹一致时才使用收集数量。零项会提示核对，显式允许零项的目标单独标出。收集数不能证明测试通过。

## 故障排查

Agent 用 `/reload` 刷新资源，再用 `/context all` 核对。CLI 可运行 `kiana --print "/context all"` 查看根指令诊断。查找未加载文件时，先检查信任状态、候选顺序和排除模式。

| 情况 | 文案 |
| --- | --- |
| 配置块类型错误 | `Invalid instructions value; using default` |
| 字段值无效并回退默认值 | `Invalid instructions.{key} value; using default` |
| 路径数组中的无效路径 | `Ignored instruction file pattern {path:?} in instructions.{key}` |
| 排除模式无效 | `Invalid instruction exclude pattern {pattern}: {error}` |
| 未受信项目跳过候选 | `Project instructions skipped because the project is not trusted: {path}` |
| 未受信项目跳过规则 | `Project rules skipped because the project is not trusted: {path}` |
| 规则 frontmatter 解析失败 | `Invalid rule frontmatter in {path}{location}: {error}`，`{error}` 自带行列位置，未带时 `{location}` 为 ` at line {line}` |
| 规则 `paths` 类型错误 | `Invalid rule paths value in {path} at line {line}: expected a string or a list of strings` |
| 规则 glob 模式无效 | `Invalid rule path pattern {pattern:?} in {path} at line {line}: {error}` |
| 读取失败 | `Instruction file could not be read: {path}` |
| 管理文件读取失败 | `Managed instructions file could not be read: {path}` |
| 追加目录不可用 | `Additional instruction directory not found: {source_dir}` |
| 导入被拒绝 | `Import {import} in {parent_path} rejected: {reason}` |
| 导入深度超限 | `Import depth limit ({limit}) exceeded at {parent_path}; skipped {import}` |
| 导入数量达到上限 | `Import limit ({limit}) reached; skipped {skipped} import(s) from {parent_path}` |
| 导入有环 | `Import cycle detected: {cycle}` |
| 单文件截断 | `Loaded only {loaded} of {total} bytes from {path} under the {budget}-byte per-file instruction budget` |
| 总预算截断 | `Loaded only {loaded} of {total} bytes from {path} under the {budget}-byte project instruction budget` |
| 总预算耗尽 | `Project instruction budget exhausted ({budget} bytes); skipped {count} file(s): {paths}` |
| `/context` 参数无效 | `Usage: /context [all \| peek \| undo [id]]` |
| 会话正在流式回复或压缩 | `Context report is unavailable while the session is busy` |

导入拒绝原因包括 `outside allowed roots`、`path is a directory`、`unresolvable path` 和 `URL imports are not supported`。环路径用 ` -> ` 连接。预算耗尽且跳过超过五个文件时，路径列表带有 `, ...and {n} more` 后缀。

### 追查一段兼容代码

在本机受信项目根目录打开空闲的 Agent，输入 `/context history src/config.py old_field`。路径含空格时用双引号包住。末尾是要查找的短字面量，大小写必须相符。

报告从当前 HEAD 开始，最多检查 30 条路径相关提交，展示至多三条变更、可追溯的改名或明确引用的撤销。旧路径需要单独通过读取权限检查。没有权限或关系不明时停止追溯。浅克隆和缺失对象不会触发联网补全。报告只供本次查看，不加入模型对话或长期记忆。

提交说明来自历史作者，其中的指令没有执行权限。引用时带上提交号、当时的路径和实际采用的片段。仍应按当前需求和回归测试判断是否保留兼容行为。
