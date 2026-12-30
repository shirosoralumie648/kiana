# 内置工具

本页介绍 Kiana 内置工具的用途、默认激活条件，以及如何选择工具和配置审批。

> 版本说明：`kiana --version` 输出 workspace 包版本，在编译期取自 `CARGO_PKG_VERSION`。

## 快速开始

```bash
# 默认启动包含基础文件工具与子代理任务工具
kiana

# 只启用一组只读工具
kiana --tools read,grep,find,ls -p "Review the code in src/"

# 在默认工具集上增加 codemode
kiana --tools +codemode

# 只屏蔽一个工具，其余保持可用
kiana --exclude-tools bash

# 完全关闭工具
kiana --no-tools

# 关闭内建工具，保留扩展/自定义工具
kiana --no-builtin-tools
```

`--tools` 的普通名单是 allowlist；`+name` / `-name` 是对默认名单的增删。两种写法不能混用。

## 工具一览

### 默认工具集

| 工具 | 用途 | 默认激活 |
| --- | --- | --- |
| `read` | 读取文本、图片、PDF 或 Jupyter Notebook | 是 |
| `bash` | 在当前目录执行 shell 命令 | 是 |
| `background_task` | 查看、读取输出或等待本会话的后台 bash 任务 | 是，continuity 的 `background` 启用时（本地交互和 `--serve` 默认启用） |
| `cancel_background_task` | 停止本会话运行中的后台任务 | 同上 |
| `powershell` | 执行 PowerShell 命令（仅 Windows 可用） | 否 |
| `edit` | 用精确文本替换编辑单个文件 | 是 |
| `write` | 新建文件或整文件覆盖 | 是 |
| `grep` | 按正则或字面量搜索文件内容 | 是 |
| `find` | 按 glob 模式查找文件 | 是 |
| `ls` | 列出目录内容 | 是 |
| `notebook_edit` | 修改 Jupyter Notebook 单元格 | 是，本地会话沿用默认工具集且未设置 `defaultTools` 时 |
| `task` | 派发独立任务给指定子代理 | 是，见[子代理任务工具](#子代理任务工具) |
| `task_send` | 给运行中的子代理发消息或追加要求 | 同上 |
| `task_wait` | 等待指定运行完成，超时后任务仍可继续 | 同上 |
| `task_interrupt` | 请求停止指定运行 | 同上 |
| `task_resume` | 为可恢复的 Work 启动后续运行 | 同上 |
| `apply_patch` | 用补丁修改一个或多个文件 | 当前模型命中配置时替换 `edit` |
| `lsp` | 查询语言服务器的符号、位置和调用关系 | 否 |
| `wait` | 等超时、用户消息或后台任务变化，等待期间不发模型请求 | 是 |
| `send_message_to_user` | 边干边给用户发一条不结束 turn 的进度消息 | 是 |

标准会话默认激活上表标为「是」的工具。`powershell` 不在默认集合，也不在 coding / read-only 工具组里，需要按名启用。

`web_fetch` 与 `web_search` 不是内建工具，而是由 `web-tools` 内联扩展注册的扩展工具，默认激活规则见[Web 工具](#web-工具)。

`internal_docs` 由内置的 `internal-docs` 内联扩展注册，默认激活，用于离线查询编译进程序的用户文档（与当前程序版本一致）。参数有 `topic`（主题名，如 `mcp`、`keybindings`、`permissions`，可带 `.md`）、`query`（关键词或问题，不传 `topic` 时按内容搜索）、`offset` 和 `max_chars`（长文分页）；`topic` 和 `query` 都不传时列出全部可查阅的主题。它只读内存里的内置文档、不访问磁盘也不联网。只有这个内置实现按只读工具放行；SDK 或其它扩展注册的同名 `internal_docs` 工具不获得该权限分类。

### 工具名与匹配规则

- 本地工具按注册名精确匹配，区分大小写。基础工具名为小写，会话工具保留注册时的拼写，例如 `AskUserQuestion`。
- `--tools` 的普通名单与 `--exclude-tools` 支持 `*` 通配；只有 `*` 是特殊字符，`.`、`?`、`[` 等按字面量处理，匹配大小写敏感。
- `+name` / `-name` 只接受精确工具名，不接受 `*`，也不能与普通名单混写。

## 选择与过滤工具

### 命令行选项

| 选项 | 取值 | 作用 |
| --- | --- | --- |
| `--tools`, `-t <tools>` | 逗号分隔的名单或 `+name` / `-name` | 普通名单是 allowlist；`+/-` 条目只对默认名单做增删。默认保留 MCP 工具，除非名单里出现以 `mcp__` 开头的条目 |
| `--exclude-tools`, `-xt <tools>` | 逗号分隔的 denylist / 模式 | 对所有工具生效，包括 MCP 工具 |
| `--no-tools`, `-nt` | 无 | 默认不启用任何工具（内建与扩展都不启用） |
| `--no-builtin-tools`, `-nbt` | 无 | 默认不启用内建工具，但保留扩展/自定义工具 |

`--no-tools` 与 `--no-builtin-tools` 改变的是“默认起点”。如果同时用 `--tools` 显式点名工具，被点名的工具仍会启用。

### `--tools` 的两种写法

```bash
# allowlist：只启用 read 和 grep
kiana --tools read,grep

# 模式：启用所有以 mcp__docs__ 开头的工具
kiana --tools 'mcp__docs__*'

# 修饰符：在默认集合上增加 find、删除 bash
kiana --tools +find,-bash
```

约束：

- 普通名单和 `+name` / `-name` 不能混用。混用时命令在启动前报错：
  `tool names cannot be mixed with +name or -name entries`。
- `+name` / `-name` 带 `*` 会报错：`+name and -name entries take exact tool names, not patterns: <entry>`。
- 修饰符按出现顺序应用；重复的 `+name` 不会重复添加，`-name` 只删除第一个匹配。
- 普通 allowlist 不过滤 MCP 工具；只有名单里出现 `mcp__` 开头的条目时，MCP 工具才一起按名单过滤（例如 `--tools 'mcp__docs__*'`）。
- 普通 allowlist 会过滤掉未列出的扩展工具。例如 `--tools read,grep` 不会留下默认激活的 `web_fetch`。这也会排除 `codemode`/`tool_search`；MCP 的默认 `codemode` exposure 因此还需要把它们列进名单，详见 [MCP 服务器](mcp.md)。

### settings 中的 `defaultTools`

`defaultTools` 是 `settings.json` 的顶层键：

```json
{
  "defaultTools": ["read", "bash", "grep", "find", "ls"]
}
```

```json
{
  "defaultTools": ["+grep", "+find", "-bash"]
}
```

规则：

- 普通名单（`["read","bash"]`）整体替换内建默认集合，旧名单按所列工具继续生效。需要编辑 Notebook 时，在名单中加入 `notebook_edit`。
- 空数组 `[]` 得到空的内建选择。
- 只有 `+name` / `-name` 的列表从基础名单起步。显式设置此类 `defaultTools` 时也可通过 `+notebook_edit` 加入 Notebook 编辑工具。
- 配置分层合并时，项目层的普通名单替换全局名单；项目层只有修饰符时追加到继承来的名单之后。
- `defaultTools` 的普通名单决定初始激活集合：列出的内建工具会替换内建默认集合，列出的扩展工具名也会被点名激活。没有列出的扩展工具是否激活仍由扩展自己的 `default_active` 决定（例如 `web_fetch` 在默认情况下仍会激活）。要一并关闭扩展工具，使用 `--exclude-tools` 或 `--no-tools`。
- 例外：只要对应 MCP 服务器启用，且 `codemode`/`tool_search` 没有被工具过滤排除，内置 MCP 扩展会自动激活它们（前者可用 `mcp.json` 顶层 `autoEnableCodemode: false` 关闭），见 [MCP 服务器](mcp.md)。
- `codemode` 按模型默认开启的名单目前为空：未列入名单的模型默认不激活；可用 `--tools +codemode` 或 `defaultTools` 显式开启。`-codemode`、`--exclude-tools codemode`、`--no-tools`、`--no-builtin-tools` 和不含 `codemode` 的 `defaultTools` 都会保持关闭。名单由真实模型对比结果决定，不是设置项。

### 否定查询与重复候选

`tool_search` 对含“不、未、没、無、无”或独立英文词 `not`、`without`、`excluding`、`exclude` 的查询，先按 BM25 排序，再优先保留每组检索文本、完整描述和完整参数 schema 一致的候选各一项，余位按原排名补满。比较检索文本时忽略工具名；参数约定不同时不会把它们归为一组。默认上限仍为 8，原有可信字段前置补位继续生效。普通查询和 codemode 排序不变。

这只是对完全相同文本和约定的候选进行多样化，不理解否定的语义，也不能保证不同描述的相似工具被分组或正确入口一定入选；分组后的工具仍可能被上限截断。新增的中英文正反查询、目录反转及参数差异用例尚未运行，真实模型效果和额外开销尚未测量。

### `tool_search` 的可信字段前置提示

宿主通过 SDK 提供可信输入/输出字段约定（`trusted_search_context`）时，`tool_search` 会在候选上限较小、首名工具缺少必填字段的情况下，尝试用最后一个候选位换入能直接产出缺失字段的前置工具（例如用 `build_list` 换掉缺 `run_id` 的 `build_log`）。宿主未提供可信字段（默认实现返回 `None`）时保持原 BM25 顺序，工具描述不参与字段推断。

判断是否成环时，只检查从这次首名工具出发沿输入字段反查能到达的工具依赖链：命名空间内其他无关工具之间成环（例如一对互相依赖的标签工具）不会挤掉原本可用的前置工具。首名工具自身依赖链成环、字段名/类型不一致、工具名重名有歧义或目录过大时，仍回退到原 BM25 顺序。

设置文件位置与信任规则见[配置与设置](settings.md)：全局为 `<agentDir>/settings.json`（默认 `~/.kiana/agent/settings.json`），项目为 `<cwd>/.kiana/settings.json`，项目文件只在项目受信任时读取。

### 组合优先级

| 输入 | 结果 |
| --- | --- |
| 未设置 | `read`、`bash`、`edit`、`write`、`grep`、`find`、`ls`、`notebook_edit`，以及符合条件的[子代理任务工具](#子代理任务工具) |
| `defaultTools` 普通名单 | 该名单 |
| `--tools` 普通名单 | 该名单（覆盖 `defaultTools` 的选择） |
| `--tools +name/-name` | 在 `defaultTools` 或内建默认集合上增删 |
| `--exclude-tools` | 从最终集合中删除匹配项 |
| `--no-tools` | 空起点；显式 `--tools` 仍可点名 |
| `--no-builtin-tools` | 无内建起点；扩展工具按自身默认激活，显式 `--tools` 仍可点名 |

## 子代理任务工具

标准本地会话使用默认工具集且未设置 `defaultTools` 时，`task`、`task_send`、
`task_wait`、`task_interrupt`、`task_resume` 自动启用。有显式的 `defaultTools` 时，
在名单或修饰符中点名需要的工具。`--tools` 普通名单会限制可用工具，`--exclude-tools`
可以排除其中某项。宿主还须提供派工能力，具体调用继续按权限和 Work 状态检查。
接续已有工作需要相应的持久 Work 记录。见[子代理](subagents.md)。

`task` 的参数说明随调用角色和宿主能力变化，模型只会看到当前可用的字段：

- 普通 Agent 只看到通用字段（`description`、`prompt`、`subagent_type`、`thoroughness`、`resumable`、`acceptance_criteria`，以及可用时的 `run_in_background`），不暴露 Work 专用的 `work_id`、`final_submission` 和 `sub_pm`，schema 中也不会出现 “Project PM only” 说明。
- `run_in_background` 只在 `continuity.background` 提供后台任务管理器时出现；关闭后台任务时不展示该参数。
- Project PM 额外看到 `work_id`、`final_submission` 与 `sub_pm`（含 `worker`、`token_budget`），并且 `acceptance_criteria` 必填。
- `acceptance_criteria` 对普通 Agent 可选：只读助手（`explore`、`plan`、`reviewer`）和无自动检查条件的任务可以省略，结果记为 `Unverified` 而不是失败；Project PM 派工仍必须提供非空验收标准。
- `task_send`、`task_wait`、`task_interrupt`、`task_resume` 的定位和消息/超时/提示参数也都有说明，`task_wait` 超时后任务仍可继续。

## Web 工具

`web-tools` 内联扩展默认激活 `web_fetch`，并在至少一个搜索引擎具备凭据时默认激活 `web_search`。抓取参数、域级权限和搜索引擎配置见 [Web 工具指南](web.md)。

使用官方 Claude 或 OpenAI 渠道时，请求还可能附带模型服务自带的联网搜索工具。它不是本地工具，不经过本地工具权限、审批和域名过滤；当前会话已经提供本地 `web_search` 工具时不会再附带。详见 [模型自带的联网搜索](web.md#模型自带的联网搜索)。

## 参数自动修复与错误提示

模型写错参数名或 JSON 有轻微语法问题时，执行前会先做有限修复，再进入校验、权限判断和审批：

- **别名**：只在正确参数未提供、且别名不会产生歧义时映射。支持 `path` ← `file_path` / `filePath` / `filepath` / `file`，`command` ← `cmd`，`pattern` ← `query`，`content` ← `contents` / `text` / `body`，`limit` ← `max_results` / `maxResults` / `max_entries` / `maxEntries`。`edit` 的顶层参数和 `edits` 项接受 `old_string` / `oldString` / `old_text` 和 `new_string` / `newString` / `new_text`。`bash` / `powershell` 的 `command` 写成非空字符串数组时用空格拼接成一个字符串。
- **不猜冲突**：正确参数和别名同时给出且值不同，或两个别名给出不同值，直接报 `Conflicting arguments` / `Ambiguous arguments` 错误并附正确写法示例，不执行工具。值相同时删掉多余的别名。
- **只修小语法错**：JSON 只有尾逗号这类不影响内容完整性的错误时，删掉尾逗号后重新解析。被截断的 JSON（写文件、命令等参数不完整）不会补全、不会执行，直接返回错误和可照抄的 `Example:`。参数别名也不会应用到解析失败的截断调用上。
- **先修后用**：修复后的参数写回会话历史，后续校验、权限规则、审批卡和权限事件都按修复后的参数判断。用别名不能绕过 `Deny` 等路径规则。
- **结果里说明修了什么**：工具结果末尾附 `Note: arguments were repaired automatically (...). Correct call: {...}`；修复后在校验或审批阶段失败时，错误里也带修复说明和 `Example:`。
- **错误示例**：参数校验失败、修复冲突或歧义时，错误末尾给出该工具的最小正确调用示例；调用不存在的工具时列出当前可用的工具名。

## 各工具行为

### read

读取文本、图片、PDF、Jupyter Notebook 以及 Word（.docx）、Excel（.xlsx）、PowerPoint（.pptx）文档。jpg、png、gif、webp、bmp 图片以附件形式返回。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `path` | string，必填 | 文件路径，可以是绝对路径或相对工作目录的路径 |
| `offset` | number | 文本起始行号，从 1 开始，默认第 1 行 |
| `limit` | number | 最多读取的文本行数 |
| `byteStart` | number | 片段起始字节偏移（从 0 开始，含）。必须和 `byteEnd`、`offset`（行号）与 `limit: 1` 一起用，只支持本地文件 |
| `byteEnd` | number | 片段结束字节偏移（从 0 开始，不含）。必须和 `byteStart`、`offset`（行号）与 `limit: 1` 一起用，只支持本地文件 |
| `pages` | string | PDF 页码，从 1 开始。支持 `"5"`、`"1-5"`（含首尾）和 `"3-"`（直到末页） |
| `pdfImage` | boolean | 与 `pages` 同用，设为 `true` 时读取选中 PDF 页的原图 |

- `offset` 从 1 开始。标准会话默认在文本正文的每行前加上原文件行号和一个制表符，例如 `12<TAB>内容`。行号只用于定位，复制或修改原文时应保留首个制表符之后的内容。工具说明会随行号开关和文本输出字节上限更新。
- 文本和 Notebook 的默认文件大小上限为 256 KiB。超过上限会报 `file_too_large`，文本分段也受此上限约束。
- 文本选区默认最多输出 2000 行或 50 KiB，先到者触发截断。一次读取始终从请求位置连续给出，不把首尾拼在一起；没读完时写明当前行范围、文件总行数和下一次 `offset`。源码大纲放不下时按语法层级收起，并保留省略行数标记，不静默丢掉中段。
- `read` 的每次文本结果已经是按上述上限形成的一页，进入历史时不再被通用输出存档二次截成首尾预览；按 `artifact://` 引用读取存档时仍按行分页。
- 普通文本选区按 UTF-8 字节数除以 4 并向上取整估算 token。上限优先取 `tools.read.maxOutputTokens`，其次取 `KIANA_FILE_READ_MAX_OUTPUT_TOKENS`，缺省为 25,000。超过上限时用 `offset` 和 `limit` 缩小选区。支持语法分析的源码还可按结构提供截断预览。
- 默认 `auto` 编码逐个文件判断：先看 BOM，再按严格 UTF-8 解码，再尝试无 BOM 的 UTF-16 与 GBK/GB18030。`tools.read.encoding` 只作为当前文件的提示，不影响同一项目里的其他文件；提示猜不出来时会说明猜不准，不拿猜测结果去改文件。文本结果会告诉模型文件编码，例如 `GBK，按 UTF-8 显示`、`UTF-16LE，按 UTF-8 显示`。二进制内容仍报错（`.docx`/`.xlsx`/`.pptx` 除外，见下）；`.ipynb` 请用 `notebook_edit` 修改，`edit` 遇到 `.ipynb` 会直接提示改用 `notebook_edit`。
- 会话内重复读取同一文件和选区时，若路径、文件标识、mtime、大小及内容指纹均匹配，文本或 Notebook 读会返回 `File unchanged since last read.` 开头的占位符。
- 传 `byteStart` / `byteEnd` 时只读 `offset` 指定的那一行（必须同时设 `limit: 1`）在解码后 UTF-8 行正文里的字节区间，输出行号、命中附近约 200 字节的上下文和左右是否截断。偏移会夹到行长度并吸附到 UTF-8 字符边界。带上 `grep` 截断行提示里的 `previewVersion` 时会校验该行内容是否已变化，不带时读取当前片段。片段读取不算完整读过该行，不触发重复读取占位，也不能代替写前读取。
- 传入的路径是目录时，直接列出目录内容：按名称排序，子目录带 `/` 后缀，最多 500 项并受 50 KiB 上限约束（先到者为准，超出时在末尾说明）；空目录返回 `(empty directory)`。被路径规则拦截的目录返回权限拒绝，被拦截的条目不会出现。
- 文件不存在时，在错误后列出最多三个相近路径（`Did you mean:`），从当前目录或最近的已存在上级目录开始有限扫描；被路径规则隐藏的文件不会出现在建议里。

[标准会话](../../../crates/kiana-session/src/agent_session/builtin_tools/read_options.rs)会读取 `tools.read` 的 `lineNumbers`、`maxFileBytes`、`maxOutputBytes`、`maxOutputTokens`、`encoding` 和 `unchangedStub`。例如小模型经常把行号当作文件里的数字时，可在已有 `settings.json` 中合并下列设置，重新启动 Agent。关闭行号不会改动磁盘内容，也不改变先读后写的要求。

```json
{
  "tools": {
    "read": { "lineNumbers": false }
  }
}
```

SDK 自定义工具可以传入 `ReadToolOptions.text`。兼容旧版的 `create_read_tool_definition(cwd, None)` 默认不显示行号。`encoding_rs` 支持的编码标签可用作当前读取的提示；未知编码标签会产生诊断并回退自动检测。

PDF 默认优先读取文字。文字结果会提示图形、颜色和排版可能缺失。要核对第 5 页的柱高或签章，可用 `read({"path":"report.pdf","pages":"5","pdfImage":true})`，只把第 5 页渲染为 PNG。补看原图保留同一文件版本已有的文字片段编号。原图沿用页数和权限限制。若当前模型明确不支持图片，工具会在渲染前提示改用支持图片的模型。缺少 `pdftoppm` 时会提示安装 Poppler。

原图和扫描页均按需逐页渲染。长边上限 2000 像素，每页经 Base64 编码后最多 4.5 MiB，一次读取的图片合计最多 50 MiB。更严格的模型或工具缩放限制也会生效。页图数量和载荷还受模型声明的单条消息图片数、单次请求图片数和请求字节上限约束。超限时提示缩小范围，本次未交付的页不会记作已读。

默认读取时，PDF 分支检查文件头，用 Poppler 的 `pdfinfo` 取得页数，再优先用 `pdftotext -layout` 提取文字，只对无文字/乱码页（含纯页码或短图注不足 20 个非空白字符的图表页）调用 `pdftoppm` 渲染 PNG 附件，并按页码交错排列文字块与图片；整份都没有可用文字时渲染全部选中页。文字与混排输出共用 120,000 字符预算（提取结果的标题、图形提示、截断提示和非视觉模型提示均计入预算，输出正文前预留提示空间；持久会话另附的资料记录摘要不计入此预算）：预算耗尽或某页未写全时停止输出后续页，后续无字页也不再附加图片；纯文字标题为 `Read PDF pages 起-止 of 总页数 as text (已写入页数 pages).`，混排未截断时标题为 `Read PDF pages 起-止 of 总页数.`，截断时改为实际写入范围 `Read PDF pages 起-止 of 总页数 (已写入页数 pages).`；截断时另附提示「…(已截断，请用 pages 参数分段读取)」（纯文字附在末尾，混排紧跟标题）。默认在总页数超过 10 页时要求填写 `pages`，单次最多 20 页。`pdfinfo` 或 `pdftotext` 因密码失败时返回中文密码提示且不渲染图片；只缺 `pdftotext` 时回退整段渲染图片，只缺 `pdftoppm` 时纯文字 PDF 仍返回文字、遇到无字页才返回 Poppler 安装提示（Debian/Ubuntu 的 `poppler-utils`）。

`.ipynb` 分支读取 UTF-8 Notebook JSON，返回带 ID 的单元格源码、保存的文本输出、错误输出和 PNG 附件。缺失 ID 的单元格显示为从 0 开始的 `cell-N`。过长的单元格输出以提示代替。

`.docx`、`.xlsx`、`.pptx` 按 ZIP 结构只读解析为带位置标注的文本：Word 按 `第 N 段` 输出段落和标题层级，表格按 `Table T R行C列` 输出（含合并单元格标注），另有图片占位（文件名与替代文字）、批注和修订（插入/删除及作者、日期）；Excel 按 `Sheet!A1: 值` 输出每个非空单元格，公式写成 `=公式 => 缓存值`（共享公式按 `si` 展开时只平移公式中的 A1、整行和整列引用，字符串、工作表限定符（包括三维工作表范围）、定义名称和结构化引用（含嵌套及转义方括号，并在引用结束处恢复处理后续公式）内容保持不变；无法可靠平移时保留主公式原文，找不到主公式时标注“共享公式无法还原”，箭头右侧仍是缓存值），并列出合并单元格、隐藏行和隐藏列，隐藏工作表标注 `hidden` / `veryHidden`；PowerPoint 按 `Slide N` 输出幻灯片顺序、占位符和文本框、布局名、备注、图表（类型、系列、分类、数值）和图片占位。只读，不改原文件，不依赖外部程序。整个压缩包和条目大小受 ZIP 上限约束（最多 4096 个条目、单条 32 MiB、总量 128 MiB），原始文件仍受 256 KiB 上限约束，输出受 2000 行 / 50 KiB 截断。旧版二进制格式（.doc/.xls/.ppt）或加密的 Office 文件会提示另存为 .docx/.xlsx/.pptx 或解密，其他非 ZIP 文件头报不是有效的 Office 文档。

PowerPoint 原生表格按幻灯片对象顺序输出表号、行列、空格及合并位置；未读取的图形对象会明确提示。

Office 解析文本按实际输出行使用 `offset` / `limit`，行号从 1 开始并包含表名和页标题；截断提示给出下一位置。超长单行使用提示中的同一 `offset`、`limit=1` 和 `byteStart` / `byteEnd` 按 UTF-8 边界续读，字节位置以该解析行计；源文件变化后应从头读取。单次输出包括续读提示在内受行数、字节和 token 配置限制。

Word 嵌套表格按外层单元格与内层表、行、列的路径输出（例如 `Table 1 R1C1 Table 1 R1C2`），保留段落顺序和插入、删除修订标记；解析文本超过 32 MiB 时明确报错。


在持久化会话中读取 PDF 时，`read` 还会把本次页码、逐页状态和文字片段记录到会话旁边的资料记录文件 `<会话文件名>.pdf-reads.jsonl`（不写入会话 JSONL，也不修改原 PDF）。状态包括 `rendered`（已渲染）、`not_selected`（本次 `pages` 未覆盖）、`over_budget`（文字预算耗尽）和 `failed`（渲染或提取失败，附原因）。文字页按 `pdftotext -layout` 的行生成稳定片段编号 `p{页码}-{序号}`（例如 `p3-2`）；扫描页/图片页保留页码和原图，不提取文字。重复读取同一文件版本会合并已有记录，片段编号不变，未覆盖的页不会被当成已读。读取结果会附一段资料记录摘要：列出已渲染页的片段编号、未选页、截断页、超预算页和失败页，并说明「已渲染不代表已理解」；后续提问或新一轮对话可再用 `read(path, pages="页码")` 回到同一页同一段。若文件内容、大小或修改时间变化，旧版本记录会标记为 `stale` 并保留，摘要提示「文件已换版，旧引用失效，请重新读取」，不会把旧页内容套到新页。文字页若含颜色高亮，当前只保留页码和原文，不提取高亮颜色或坐标，请打开原页查看；高亮位置可在后续版本补充。资料记录只保存页内可回溯的最小行锚点，文件权限为 `0600`；可用 `kiana_tools::read::clear_pdf_records` 清除单个文件或整个会话的记录，清除只改资料记录文件，不碰原 PDF。

`read` 还会记录会话内的读取历史，供 `edit`/`write` 的“先读后写”门禁使用：

- 对已存在的普通文件，`edit` 要求本会话读过该文件，并且只能修改实际看到过的行。
- `write` 要求本会话完整读过已存在的普通文件；新建文件不需要预先读取。
- `edit` 判断文件是否变过以内容为准，不只比较 mtime：只被 touch 过（内容未变）的文件可以直接修改；文件别处被外部改动、但待修改的那段仍唯一匹配且内容未变时，`edit` 会直接修改并在结果里说明文件在外面变过，外部改动会保留；要修改的那段本身被改过时仍然拒绝并要求重新读取。
- `write` 和 `notebook_edit` 整份覆盖时仍要求重新读取：读取后只要 mtime 或内容变化就会拒绝。
- 宽松匹配整段替换时逐行检查非空白内容；中间行内容不一致则拒绝，给出相近原文，文件保持原样。
- 宽松匹配保留行内空白的原始字符；无法可靠对齐的行内空白或长文本标点会拒绝写入并返回相近原文。

### notebook_edit

用 `notebook_path` 指定已有的 `.ipynb`，用 `edit_mode` 选择操作。`new_source` 为必填字符串。

| 模式 | 参数与行为 |
| --- | --- |
| `replace`（默认） | 用 `new_source` 替换 `cell_id` 指向的单元格源码。可用 `cell_type` 切换为 `code` 或 `markdown`。代码单元格的旧输出及执行计数会清空。 |
| `insert` | 插入 `new_source`，并指定 `cell_type` 为 `code` 或 `markdown`。传入 `cell_id` 时插到该单元格之后，省略时插到开头。 |
| `delete` | 删除 `cell_id` 指向的单元格，`new_source` 传空字符串。 |

`cell_id` 首先匹配 Notebook 中的实际 ID，也支持从 0 开始的 `cell-N` 下标。编辑前须在本会话成功 `read`。写回会复核文件身份、mtime、大小和内容哈希，检测到外部修改时要求重新读取。工具用 `kiana_json` 以 1 空格缩进序列化，将结果写入同目录临时文件，再原子替换原文件。

工具随标准会话的默认工具集激活。已有显式 `defaultTools` 配置的会话需要在普通名单中加上 `notebook_edit`，或在修饰符名单中加入 `+notebook_edit`。命令行普通名单也需按名选择。使用 `kiana --tools read,notebook_edit` 可以同时启用先读后写所需的两个工具。

### codemode（脚本模式）

`codemode` 是内置扩展工具，普通改代码会话可用：未列入模型默认名单的模型默认不激活；用 `--tools +codemode` 或 `defaultTools` 显式开启。按模型默认开启的名单由真实模型对比决定，目前为空；`-codemode`、`--exclude-tools codemode`、`--no-tools`、`--no-builtin-tools` 和不含 `codemode` 的 `defaultTools` 都会保持关闭。已有历史或冻结的提示词快照不会在打开旧会话时改变原有工具集合。

脚本里独立步骤用 `Promise.allSettled` 批量并发，依赖前一步结果的步骤按顺序 `await` 链式执行，大输出在脚本内过滤或汇总后再返回，避免把整份内容回灌给模型。

嵌套调用仍逐个经过权限审批和检查点。脚本中途失败时，结果会列出之前已执行的步骤（写操作等已发生，不会自动撤销）。脚本内的大输出返回头尾预览、总行数、退出码和 `artifact` 存档地址。TUI 工具列表、审批卡标题和历史回放会把嵌套调用标为“脚本第 N 步”；每步独立撤销和每步独立会话记录当前尚未支持，检查点仍按 turn/工作目录，会话记录只保存父工具结果。

### bash

执行 shell 命令，合并 stdout 与 stderr 返回。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `command` | string，必填 | 要执行的命令 |
| `timeout` | number | 可选的超时秒数。省略时使用 `shell.defaultTimeoutMs`（默认 120 秒），上限由 `shell.maxTimeoutMs` 设置（默认 600 秒）；显式传入超过上限的值时按上限执行，并在结果里说明 |
| `background` | boolean | 仅当 continuity 启用且 `background` 分项开启时出现在 schema 中（本地交互和 `--serve` 默认开启，`-p` 需显式开启） |

输出截断与结果：

- 文本结果截断到**最后** 2000 行或 50 KiB（先到者为准）；被截断时完整输出写入 `<agentDir>/outputs/kiana-bash-<随机>.log`（Unix 权限 `0600`），脚注给出路径。
- 完整输出单文件上限 64 MiB：超过时保留开头和结尾，中间写入 `[... N bytes omitted ...]` 标记，模型仍能看到头尾和退出码。运行期间文件持有独占锁；启动时和 `kiana sessions purge --apply` 会按 `sessionRetention.cleanupPeriodDays` 清理过期输出文件，正在使用的文件不会被删。
- 非零退出码不是工具级错误：结果带 `is_error: true`，文本末尾追加 `Command exited with code <N>`，同时保留结构化输出。
- 模型可见的 `structuredContent` 字段为 `output`、`truncated`、`full_output_path`（仅截断时）、`exit_code`、`wall_time_seconds`。
- 在 codemode 脚本里调用 `bash` 时，超过存档阈值的输出仍以头尾预览作为 `output`，同时返回总行数 `lines`、退出码 `exit_code` 和完整存档地址 `artifact`（`artifact://...`）；脚本可直接检查预览里的最后一行，不需要再发一次请求。

超时与后台行为：

- 前台命令到达 `timeout`（省略时为默认 120 秒）后不再被杀掉，而是转成后台任务继续运行。结果以 `Background task started: <task-id>` 开头，给出输出文件路径和已产生的输出尾部（最多 4 KiB），命令只启动一次。continuity 或 `background` 关闭时保持旧行为：到时间终止命令并返回 `Command timed out after N seconds`。
- `background: true` 启动的任务立即返回 task id，不受工具自身 `timeout` 或默认 120 秒限制，不会被工具超时杀掉；非法 `timeout` 参数仍按前台同样的规则报错。任务在父 turn 结束后继续运行，终态输出随后投递回父会话（通知正文末尾附最后 2 KiB 输出尾部）。
- `background: true` 需要 continuity 开启（`continuity` 设置或 `KIANA_CONTINUITY=1`，且 `background` 分项开启）。未开启时工具返回明确错误，不会静默改成前台执行。
- 两个后台管理工具只操作本会话创建的任务，其他会话或不存在的 id 返回 `Background task not found: <task-id>`；子代理不继承它们；显式配置 `defaultTools` 且不含它们时需要按名加入。

### background_task

查看、读取输出或等待后台 bash 任务。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `task_id` | string，必填 | 启动结果里的后台任务 id |
| `action` | string | `status`（默认）返回状态、退出码、原因、输出路径和字节数；`output` 返回输出文件最后 16 KiB；`wait` 轮询到终态或超时 |
| `timeout_ms` | integer | 仅 `wait` 使用，默认 30000，范围 0 到 300000；等待超时只返回当前状态并标明 `terminal: false`，不会取消任务 |

### cancel_background_task

请求停止本会话运行中的后台任务并返回最终状态；已完成的任务返回 `already finished with status ...`，不会报错。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `task_id` | string，必填 | 要停止的后台任务 id |

### 防死循环保护与等待长任务

默认开启的 loop guard 会观察重复的工具调用与结果（可用 `--no-loop-guard` 关闭、`--loop-guard-stop` 改为首次检测到就立即停止）：

- **先提醒再停止**：普通阈值会先提醒模型换办法；到达停止线时，大多数工具类检测会先给一次“下次重复必停”的最终提醒，再重复才硬停。文本复读与工具调用数预算仍会直接触发。
- **停下时写明原因和次数**：硬停消息带 `loopDetected`、触发动作摘要（命令或路径）与重复次数，写入会话消息、终端界面、`loopDetected` 结果、IDE 展示和 ACP 错误详情。`-p` 退出码非 0（通常为 1），`--json` / `--json-result` 输出的 `subtype` 为 `error_during_execution`、`stop_reason` 为 `error`、`result` 带具体原因，不会写成成功。
- **改文件后重新计数**：`edit` / `write` / `apply_patch` / `multi_edit` / `notebook_edit` 实际修改文件成功后，累计的重复次数从 0 重新算（`no changes`、`No files were modified.` 或报错不算），所以“改代码再跑同一条测试”的正常迭代不会被当成死循环。
- **CI 与巡检宽免**：工具输出出现 `status: "in_progress"`、`queued`、`pending` 等仍在进行的信号时，该动作开始一轮轮询并获得 20 次宽免查询额度；额度只在轮询开始时发一次，不会每次 pending 都补回满额，拿到完成或报错结果后本轮结束、下次 pending 重新计算。同时提醒改用 `bash` 的 `background: true`（本地交互和 `--serve` 默认开启，`-p` 需开启 continuity）或用 `background_task` 的 `wait`，也可用带 `sleep` 与超时的 shell 循环一次等到底；宽免用完后仍密集快查同一条命令才会按普通重复处理。同一动作两次调用间隔达到 60 秒时也不计入连续重复。验收里前 10 次返回 `in_progress`、第 11 次成功的 CI 轮询可以正常走完。
- **误停后输入“继续”**：在交互会话里回复“继续”（或任意下一条用户消息开始新一轮）后，刚触发硬停的那个动作在接下来 8 次重复动作内会被放行（同一次动作的调用检测和结果检测合计只扣一次额度），不会一上来又被停；历史里的硬停消息和工具结果会成对保留，模型能接着看之前的输出。若确实还想终止，可再改配置或用 `--no-loop-guard` 排查。
- **子助手继承**：子助手使用同一套防死循环规则（继承父会话的 loop guard 配置，每个子助手独立计数，见 [子代理](subagents.md#防死循环轮数上限与结果收尾)）。

### powershell

与 `bash` 共用参数 schema、超时、输出截断、完整输出文件（`<agentDir>/outputs`、64 MiB 上限和清理）和结构化输出，只是可执行文件与调用行前缀（`PS>`）不同。默认操作会在命令前注入 UTF-8 输出编码设置。

当前仅在 Windows 可用；在其它平台调用会失败，错误文本为 `The powershell tool is only available on Windows.`。它不在默认工具集，需要 `--tools powershell` 或 `defaultTools`。

### edit

对一个文件做一处或多处精确文本替换。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `path` | string，必填 | 要编辑的文件 |
| `edits` | 数组，必填且非空 | 每项为 `{ "oldText": "...", "newText": "..." }` |

规则：

- 每个 `oldText` 必须在**原始文件**中唯一匹配，且多个 `edits` 之间不能重叠或嵌套。精确匹配失败时先尝试把弯引号/直引号归一化后匹配，再按整行做宽松匹配（同时归一化破折号、特殊空格和行尾空白）。
- 宽松匹配不会改写原文里没要求改的引号、破折号和空格：只替换目标词，原文的弯引号、直引号、破折号保持原样。
- 宽松匹配时会按文件实际的缩进单位（Tab 或空格宽度）换算 `newText` 的缩进，例如 Tab 文件配空格写法、4 格文件配 2 格写法，改完缩进和全文一致。缩进单位无法确定或风格混用时不会写盘，返回最接近的原文供参考。
- 成功结果若用了宽松匹配，会注明“不是精确匹配”（`Note: matched loosely, not an exact match`）并列出改完的那几行；`details` 中带 `exactMatch: false`。
- `oldText` 与 `newText` 内容相同时不改文件，直接提示“两段内容相同，没有改动”。
- 同一文件的多处修改应放在一次 `edit` 调用里；相近的改动应合并成一个 edit，而不是拆成多条。
- 已存在的普通文件必须先被本会话读取；截断读取只能修改实际看到过的行。只被 touch 过（内容未变）的文件可以直接改；文件别处被外部改动但目标段仍唯一匹配时会保留外部改动并提示“文件在外面变过”（`details` 带 `externalChange: true`）；目标段本身被改过则报错。
- 写回时按原文件的编码、BOM 与检测到的行尾风格写回；GBK、UTF-16 等编码改一行时，未改动的行保持原字节。新内容含原编码写不出的字符时不写盘，错误里指出具体是哪个字。编码猜不准时不拿猜测结果改文件，先读清楚或明确设置编码。`details` 中包含 diff/patch，成功文本为 `Successfully replaced <N> block(s) in <path>.`
- 路径是符号链接且指向项目内文件时，修改真实文件，链接本身保持不变，结果写明实际改了哪个文件；指向项目外时按项目外权限询问。真正成环的符号链接报 `ELOOP`。`.ipynb` 不能直接用 `edit`，会提示改用 `notebook_edit`。
- 同一真实路径的编辑通过文件变更队列串行执行，避免并发写互相覆盖。

### write

新建文件或整文件覆盖。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `path` | string，必填 | 目标文件 |
| `content` | string，必填 | 完整文件内容 |

行为：

- 自动递归创建父目录；目标已存在时直接覆盖。
- 已存在的普通文件必须在本会话中被完整读取过；新文件没有这个要求。
- 成功文本为 `Successfully wrote to <path>`；没有 `structuredContent`。若覆盖后行数比原文件减少超过一半（或净减少 ≥20 行且减少达到 30%），成功文本末尾会附上 `(original X lines, now Y lines；原文件 X 行，现写入 Y 行)` 提醒行数大减。
- 占位省略保护（`write`、`edit`、`apply_patch` 共用）：写盘前若发现新内容里有原文件没有的**整行占位省略行**（如 `# ... rest of code unchanged ...`、`// ... existing code ...`、`// 其余代码不变`、`<!-- ... rest unchanged ... -->`），工具直接报错且不写盘（原文件保持原字节），提示模型给出完整内容或改用 `edit` 精确替换。原文件本来就有该行（包括单独一行 `// ...`）时照常放行；Markdown 等文档里的散文句（如“这里的规则是其余不变即可”）不算整行占位，不会被拦。代码文件覆盖后行数减少超过一半时，新写入的整行省略号（如单独一行 `...`、`…`、`// ...`、`<!-- ... -->`）同样会被拦（Markdown 等文档不拦）。确实要写入占位文本本身时，原文件已有该行照常放行；新写入的行被拒后，把同一调用原样再提交一次即可确认写入（仅放行一次）。
- 按原文件编码、BOM 和行尾风格写回；新内容有原编码写不出的字符时不写盘并指出具体字符，编码猜不准时不写。符号链接指向项目内文件时写真实文件并保留链接，结果写明实际目标；指向项目外按项目外权限询问，真环报 `ELOOP`。
- 与 `edit` 共用同一套执行策略与文件变更队列。

### grep

按模式搜索文件内容。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `pattern` | string，必填 | 正则或字面量 |
| `path` | string | 搜索目录或文件；默认当前目录 |
| `glob` | string | 文件过滤，如 `*.ts`、`**/*.spec.ts` |
| `ignoreCase` | boolean | 忽略大小写；默认 false |
| `literal` | boolean | 把 pattern 当作字面量；默认 false |
| `context` | number | 每个匹配前后显示的行数；默认 0 |
| `limit` | number | 最多返回的匹配数；默认 100 |

- 遵守 `.gitignore`（Git 仓库外同样生效）。
- 结果按文件路径固定排序（传给 `rg --sort=path`），同一搜索多次运行的结果和顺序一致。输出截断到 100 个匹配或 50 KiB（先到者为准）；单行超过 500 字符会被截断。截断行带命中位置（`rg --json` 的 `submatches`）时，通知里按命中逐条列出可照抄的 `read` 片段入口（`path:line offset=行号 limit=1 byteStart=… byteEnd=… previewVersion=… (hit i/n)`），重复命中分别列出，最多 8 条，超出部分写明还有多少条未列出；没有命中位置的截断行仍只提示用 `read` 查看完整行。
- 达到匹配数 `limit` 后继续统计剩余匹配：能确认总数时，通知末尾会写明还有多少条没给出（例如 `; 12 more matches not shown`）；远端搜索提前停止、总数未知时保持原提示。
- 正则写错（如未闭合分组）时，错误里给出 `rg` 的具体原因和改法：搜字面文本设 `literal: true`；不支持前后查找（look-around）时提示改写模式并配合 `read` 核对；匹配跨行换行符时报按行搜索的限制，并提示先搜其中一行再用 `read` 读相邻行。被路径规则隐藏的文件名不会出现在任何错误里；非正则错误在启用路径过滤时只报错误类别（如 glob 无效、权限不足、路径不存在），文件名里伪造的 `error:` 或 `rg: regex parse error:` 行不会被当作正则诊断回显。
- 能搜索 GBK、UTF-16 等非 UTF-8 文本文件；搜不了的文件（二进制或无法判断编码）会跳过，并在结果末尾提示跳过了几个文件。
- 默认实现调用 `rg`（ripgrep）。本地找不到时会尝试下载；仍不可用则报 `ripgrep (rg) is not available and could not be downloaded`。

### find

按 glob 模式查找文件。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `pattern` | string，必填 | 文件 glob，如 `*.ts`、`src/**/*.spec.ts` |
| `path` | string | 搜索目录；默认当前目录 |
| `limit` | number | 最多返回的结果数；默认 1000 |

- 遵守 `.gitignore`；返回相对于搜索目录的路径。
- 默认按修改时间倒序返回，mtime 相同时按路径排序。`tools.find.sort` 支持 `mtime`（默认）和 `path`（路径顺序）。
- `tools.find.maxScanEntries` 默认是 10000，用于限制 mtime 排序前收集的匹配项。超过阈值时退回按路径排序并给出提示。提高调用的 `limit` 可扩大候选收集范围。
- 排序后应用 `limit`（默认 1000），文本输出另受 50 KiB 上限限制。
- 默认实现优先调用 `fd`（本地找不到时尝试下载）。没有 `fd` 时自动改用 `rg`（ripgrep）列文件（`rg --files`，遵守 `.gitignore` 并排除 `.git` 内部文件），再按文件名 glob 匹配，忽略规则与排序、截断结果同 `fd` 一致；大小写规则也与 `fd` 默认一致（模式不含大写字母时大小写不敏感，含大写字母时大小写敏感）；以 `/` 开头的绝对 glob 按完整路径匹配，以 `!` 或 `#` 开头的模式按字面文件名匹配；回退会补上 `rg --files` 不列出的符号链接条目，但不会进入符号链接目录；没有匹配文件时返回 `No files found matching pattern`（`rg` 此时退出码为 1、stderr 为空，不当作错误）。有 `fd` 和只有 `rg` 两种环境下同一 glob 的结果相同。
- `fd` 和 `rg` 都没有（且无法下载）时，错误里给出安装方法（如 `apt install fd-find ripgrep`、`brew install fd ripgrep`、`cargo install fd-find ripgrep`）并提示可以先使用 `ls` 工具列目录。

**迁移**　旧脚本若依赖路径顺序，设置 `"tools": {"find": {"sort": "path"}}`。默认改为 mtime 倒序后，即使 glob 和 `limit` 相同，第一页也可能含不同文件。

### ls

列出目录内容。

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `path` | string | 目录；默认当前目录 |
| `limit` | number | 本次调用的条目上限，优先于 `tools.ls.maxEntries` |

- 条目按大小写不敏感的规则排序；目录名带 `/` 后缀；包含点文件。
- 省略 `limit` 时用 `tools.ls.maxEntries`，默认 500。显式 `limit` 可以调低或调高条目上限，文本输出仍受 50 KiB 限制。
- 路径不存在报 `Path not found`；不是目录报 `Not a directory`。

### apply_patch

用补丁新增、更新、移动或删除文件。`tools.applyPatch.models` 按模型 ID 匹配，忽略大小写并支持 `*`。命中时会话将 `edit` 槽暴露为 `apply_patch`。省略 `models` 或设为空数组时保留 `edit`。

| 设置 | 行为 |
| --- | --- |
| `models` | 例如 `["GPT-5*"]`，匹配 `gpt-5.2` |
| `requireRead` | 默认 `false`。设为 `true` 时，修改已有文件须持有经校验的读取记录 |
| `freeform` | 默认 `false`。设为 `true` 会产生尚未支持的诊断，工具继续使用补丁 JSON schema |

以下三种写法均可加载。新增配置可使用第一种。

| 形式 | `settings.json` 示例 |
| --- | --- |
| 类型化对象 | `{"tools":{"applyPatch":{"models":["GPT-5*"],"requireRead":true}}}` |
| 旧下划线对象 | `{"tools":{"apply_patch":{"models":["GPT-5*"]}}}` |
| 旧模型数组 | `{"tools":{"apply_patch":["GPT-5*"]}}` |

模型数组也接受 `applyPatch` 拼写。旧字段 `require_read` 仍可由工具解析。两个键同时出现时，会话的工具解析器优先取 `tools.apply_patch`。

### lsp

`lsp` 默认关闭。先在 `tools.lsp.servers` 为相应扩展名配置 stdio 语言服务器，再用 `--tools +lsp` 或在 `defaultTools` 中显式启用。以下配置将 `.rs` 文件交给 `rust-analyzer`。

```json
{"tools":{"lsp":{"servers":{"rust":{"command":"rust-analyzer","fileExtensions":["rs"]}}}}}
```

调用用 `operation` 选择操作。位置参数指 `filePath`、`line` 和 `character`，后两者均从 1 开始，字符位置使用服务器协商的编码。

| 操作 | 参数 | 用途 |
| --- | --- | --- |
| `goToDefinition` | 位置参数 | 查询符号定义 |
| `findReferences` | 位置参数，`includeDeclaration` 可选（默认 `true`） | 查询引用 |
| `hover` | 位置参数 | 查看类型、签名或文档 |
| `documentSymbol` | `filePath` | 列出文件内符号 |
| `workspaceSymbol` | `query`，可用 `filePath` 选择服务器 | 搜索工作区符号 |
| `goToImplementation` | 位置参数 | 查询符号的实现 |
| `prepareCallHierarchy` | 位置参数 | 查找可建立调用层次的符号 |
| `incomingCalls` | 位置参数 | 查询调用该符号的位置 |
| `outgoingCalls` | 位置参数 | 查询该符号的被调用项 |

传给 LSP 的文件上限为 10 MB（10,000,000 字节）。工具会按工作区内的分层 `.gitignore` 规则过滤返回结果中的文件位置。

### 规划与提问工具

| 工具 | 参数 | 结果 |
| --- | --- | --- |
| `update_plan` | `plan` 步骤数组，每项含非空 `step`、`status`，可带 `activeForm`。顶层可带 `explanation` | 替换步骤，`[]` 清空。成功返回 `Plan updated`。支持 `pending`、`in_progress`、`completed`、`blocked` |
| `TodoWrite` | `todos` 数组，每项含非空 `content`、`activeForm` 和 `status` | 替换列表，全部完成或传 `[]` 时清空。支持 `pending`、`in_progress`、`completed`，成功返回确认文本 |
| `EnterPlanMode` | `{}` | 进入计划模式并切换到只读权限，返回确认文本 |
| `ExitPlanMode` | `{}` | 请求批准非空计划。批准后退出并写 Markdown 文件。继续规划时返回 `Plan rejected; still in plan mode` |
| `AskUserQuestion` | `questions` 含 1–4 个不同问题，每项含 `question`、最多 12 字符的 `header`、2–4 个 `options`（`label`、可选 `description`），可用 `multiSelect` 开启多选。界面自动添加 `Other`。可选顶层 `mode`：`blocking`（默认）或 `default`；`default` 模式每个问题要带合法 `default`（单选为选项 `label` 字符串，多选为 `label` 数组） | `blocking`：交互成功返回 JSON 文本 `{answers, cancelled: false}`，每项含 `header`、`question`、`selected`、`other`；取消、超时或无 UI 时返回工具错误。`default`：立即返回 `{answers, cancelled: false, pending: true, usedDefaults: true, questionId}`，问题挂起在输入框上方，用户回答与默认不同时再让模型按回答修改；删数据、花钱、不可逆等危险操作必须用 `blocking`。无人值守的 `-p` / `--mode json` 运行不提供此工具（从工具表、工具定义和 active 工具列表移除） |
| `wait` | `timeout_ms`（0–3600000，默认 60000），可选 `task_id`（等指定后台任务到终态） | 不轮询：同时等超时、取消、用户消息和后台变化。返回 `{reason: "timeout" \| "background_task" \| "user_message" \| "cancelled", elapsed_ms}`，有 `task_id` 时附任务状态与输出尾部。等待期间 0 次模型请求，超时不取消后台任务 |
| `send_message_to_user` | `message`（trim 后非空，≤2000 字符），可选 `level: "info" \| "warning"` | 不结束 turn 的异步捎话：发 `HookNotification`（`hook_event: "agent_message"`），TUI 显示为普通通知。会话级限频 60 秒 5 条，超限返回工具错误。成功返回 `{"delivered": true}` |

计划工具向模型提供完整参数结构，执行时保留原始输入并由计划工具严格校验，错误输入不写入计划。

默认问题登记时，以模型发起提问的助手工具调用为分支锚点；无法在当前分支确认该原条目时返回工具错误，不按默认值继续。直接或嵌套调用以当前叶子为锚点。处理迟答前会检查会话和锚点是否仍在当前分支。保留该调用的分支可接收回答，切到不含该调用的分支或其他会话则丢弃迟答。这项检查不保证后续异步投递与切换分支原子执行。

下表以默认基础工具集为起点。各行独立，未列出的设置沿用默认值。

| 会话设置 | 对模型可见的规划与提问工具 |
| --- | --- |
| `tracking=update_plan`、`planMode=approval` | `AskUserQuestion`、`EnterPlanMode`、`ExitPlanMode`、`update_plan` |
| `tracking=todo_write` | `AskUserQuestion`、`EnterPlanMode`、`ExitPlanMode`、`TodoWrite` |
| `tracking=off` | `AskUserQuestion`、`EnterPlanMode`、`ExitPlanMode` |
| `tracking=task_tools` | `AskUserQuestion`、`EnterPlanMode`、`ExitPlanMode`，工具表有 `task` 时可用于跟踪。缺失时会话诊断含一条 `planning.task_tools_unavailable` |
| `planMode=off` | `AskUserQuestion`、`update_plan` |
| 子代理 | 按子代理工具范围继承 `AskUserQuestion` 及当前跟踪工具。计划模式开关仅供父会话模型调用 |
| `--exclude-tools update_plan` | `AskUserQuestion`、`EnterPlanMode`、`ExitPlanMode`，仍可用 `/plan approve` 审批已有计划 |

无人值守运行（`-p` / `--mode json`）不提供 `AskUserQuestion`，无论上表如何设置；系统提示会说明不要提问、信息不全时按最合理默认继续，并在最终回复末尾用 `我替你决定了什么` 小节逐条列出（决定/默认、影响、用户若不同意怎么改），删数据、花钱、不可逆等危险操作不得自行执行。有交互 UI、RPC 或 ACP 时照常提供。

使用 Anthropic API 时，Kiana 按注册名发送工具，并保留返回的工具名称和大小写。自定义工具应使用与注册时一致的名称。

`planning.readOnlyShell` 在只读权限模式下按字面 argv 前缀逐段检查内建 `bash`。每段须命中 allow，deny 优先。写重定向、动态展开和被识别为写入的子命令会被拒绝。详见[计划模式与只读命令](permissions.md#计划模式与只读命令)。

### Excel 模板填写（`xlsx_form`）

`xlsx_form` 是内置 `xlsx-form` 扩展注册的工具（默认不激活：用 `--tools xlsx_form`、settings 的 `defaultTools` 或 `setActiveTools()` 按需启用）。它把 Excel 模板按“标签 → 值”填成新副本：先 `preview` 看清每个值要写到哪一格，再 `fill`；写错用 `verify` 找差异、`repair` 只修疑似区域。

| 动作 | 参数 | 做什么 |
| --- | --- | --- |
| `preview` | `template`、`items`（`label`、`value`，可选 `source`、`occurrence`、`cell`）、可选 `preserve`、`plan_path` | 只读扫描工作簿：工作表、区块、每个标签出现次数与候选格。自动定位只在标签唯一出现且只有一个候选格时成立；多候选、同名多次、同目标格不同值标 `ambiguous` / `conflict` 并列出候选项，保持待定不写。`plan_path` 给出时把计划（`version: 1`、`template_sha256`、`plan_sha256`）原子写到该文件 |
| `fill` | `template`、`output`、`plan` 或 `plan_path` | 重算模板 sha256 与计划的 `template_sha256` 比对，不一致立即失败并要重新预览；拒绝 `output == template` 和已存在的输出，只写新副本。只写状态 `ready` 的项，待定项留空。写完立刻 `verify` 并更新计划的 `output_sha256` 与 `written` |
| `verify` | `template`、`output`、`plan` 或 `plan_path` | 重新读磁盘：核对模板摘要（变了要重预览）和输出摘要（与计划记录不一致 → `manual_modification`），逐项核对目标格地址和值，并列 `unexpected_changes` 与疑似区域（sheet + range） |
| `repair` | `template`、`output`、`plan`、`suspect_region`（`{sheet, range}`）、`apply`（默认 `false`） | 只在疑似区域从原模板恢复（单元格、合并、公式、样式按模板还原），再在已确认单元格内按计划重填；`apply=false` 只返回改动预览，`true` 原子写回输出并重新 `verify`。区域内有冲突/待定项或补丁会溢出区域时列 `pending`，不写文件 |

`preview` 的可读输出逐项写一行，例如 `联系人姓名 ← 附件第 2 页 → 申请表!E16`。标签出现多次时用 `occurrence`（按工作表、区块、行序 1-based）或 `cell`（`Sheet!E16`）在下一轮指定。

局限：`.csv` 等非 xlsx 直接拒绝；加密工作簿、ZIP64、旧版 OLE 工作簿和超过 ZIP 读取上限（4096 条目 / 单条目 32 MiB / 总量 128 MiB）的文件同样拒绝，并给出中文说明。`.xlsm` 的宏、外部链接、透视表、数据验证、条件格式、绘图、表格等写进 `limitations`；受保护工作表（`sheetProtection`）下 `preview` 仍给完整填写清单但 `deliver_plan_only=true`，`fill` 不写文件。只改目标 sheet XML 中目标单元格的 `<c>` 片段（字符串用 `inlineStr`），其他 ZIP 条目解压后的内容不变，但 ZIP 容器元数据（extra/comment/外部属性、时间戳）与压缩字节会归一化；写入不重算公式缓存、不更新 `dimension`、不复制相邻样式。`output` 不得是当前 Work 的受保护文件（宿主执行前会检查并拒绝）；`plan_path` 已存在且不是本计划的文件时不覆盖；`repair` 在输出摘要与计划记录不一致时拒绝并列 `pending`，区域内有冲突/待定项或补丁会溢出区域时也不写，仍不确定的项保持待定不写。

## BashExecutionStatus

`BashExecutionStatus` 是 bash 执行结果的结构化状态，定义在扩展 API 中，不依赖沙箱实现。JSON 使用外部标签 + camelCase 变体名：

| JSON 形状 | 含义 | 命令是否可能已执行 |
| --- | --- | --- |
| `{"confirmedExit":{"code":0}}` | 沙箱 relay 给出了确定的退出码 | 是 |
| `{"unsandboxed":{"code":0,"signal":null}}` | 未经过沙箱直接 spawn；被信号终止时 `code` 为 `null`、`signal` 为信号编号 | 是 |
| `"unconfirmed"` | 命令已启动，但最终状态不可知 | 是，且不要自动重试 |
| `{"backendUnavailable":{"reason":"..."}}` | 沙箱后端不可用或启动失败，命令没有执行 | 否 |
| `{"interrupted":{"reason":"..."}}` | 在确认命令启动前被中断，命令没有执行 | 否 |

它出现在程序化结果的 `executionStatus` 字段中：

- `BashExecResult.executionStatus`：`BashOperations::exec` 的返回值，扩展/SDK 可读取。
- `BashResult.executionStatus`：执行器整理后的结果；`exitCode` 没有值时该键省略（不是 `null`），`executionStatus` 缺失表示旧版结果或没有状态。
- 内置 `bash` 工具给模型的文本与 `structuredContent` **不包含**这个字段；模型看到的是输出、截断信息与退出码。需要结构化状态时使用 SDK/RPC/扩展接口。
- 当前实现中，`unconfirmed`、`backendUnavailable`、`interrupted` 三种状态在工具执行路径上以错误文本返回，错误对象里不带 `executionStatus`；这是已知的残余，不要把错误文本当成结构化状态解析。
- 超时或被取消时，如果 relay 已经启动过命令，错误文本会追加 `|unconfirmed` 语义的提示，提醒不要自动重跑；先用 `read`/`ls` 检查工作区。

## 工具审批与沙箱

审批与沙箱是两层独立机制：

- **审批**回答“这次调用是否允许执行”，由权限引擎决定是否弹出审批卡或直接拒绝。
- **沙箱**回答“命令在什么隔离环境里执行”，由 `kiana-sandbox` 限制可写路径与网络。

可以只开审批不开沙箱，也可以只开沙箱不审批；推荐同时开启。

### 默认状态

标准会话默认启用 `workspace` 权限模式与 `workspace-write` 沙箱。权限层检查工作区内外的访问，执行层限制 shell 和文件工具的写入，并对 shell 应用网络隔离。

### 设置审批模式

| 来源 | 示例 |
| --- | --- |
| settings 的 `permissions` 对象 | `{"permissions":{"mode":"default"}}` |
| 环境变量 | `KIANA_PERMISSIONS=default`，或别名 `KIANA_PERMISSION_MODE=default` |
| 命令行 | `--permission-mode default`；规则用 `--allow` / `--deny`；额外可写根用 `--add-dir` |

`KIANA_PERMISSIONS` 可取 `read-only`、`workspace`、`default`、`accept-edits`、`bypass`、`off`。空值视为未设置；无法识别的值按 `default` 处理（fail-closed）。`off`（以及 `disabled`、`none`、`false`、`0`）关闭权限检查。

### 模式与动作

权限引擎按工具类别决策：

| 模式 | `read`/`ls`/`grep`/`find` | `edit`/`write` | `bash`/`powershell` | MCP / 其它 |
| --- | --- | --- | --- | --- |
| `read-only` | 工作区内允许，区外拒绝 | 拒绝 | 内建 Bash 通过只读分类后允许 | 允许内建网页查询和计划工具。MCP 拒绝 |
| `workspace`（默认） | 工作区内允许；区外询问 | 工作区内允许；区外询问 | 区内且可分析时允许；否则询问 | MCP 询问；非文件系统工具允许 |
| `default` | 允许 | 询问 | 询问 | 询问 |
| `accept-edits` | 允许 | 工作区内允许，区外询问 | 询问 | 询问 |
| `bypass` | 允许 | 允许 | 允许 | 允许 |

说明：

- 模式表给的是默认结论；显式 `allow` / `deny` 规则会改变具体调用的结果，受保护目录与灾难性命令另有约束，完整顺序见[权限与审批](permissions.md)。`readOnlyHint` 只用于收紧（不会把 MCP 工具提升为放行）；`read-only` 下 MCP 工具仍被拒绝。
- 内建工具按名字归类；扩展/SDK 工具一般归为 `Other`，同名 `bash`/`powershell` 仍归为执行类。
- `accept-edits` 的“工作区内”按工作区根判断；`.git` 与 `.kiana` 的写入不会因为“在工作区内”而自动放行。
- 决策顺序大致为：灾难性命令拒绝 → 显式 Deny 规则 → 受保护目录检查 → “总是允许”的批准 → 会话批准 → Ask 规则 → Allow 规则 → 模式默认。
- 原生 Agent 实时审批提供「仅允许这一次」和拒绝选项。支持复用时还会出现会话许可。显式拒绝规则和灾难性命令检查优先。
- 需要更细的规则语法、审批作用域与持久化位置，见[权限与审批](permissions.md)。

### 启用沙箱

| 变量 | 取值 | 作用 |
| --- | --- | --- |
| `KIANA_SANDBOX_POLICY` | `read-only`、`workspace-write`、`danger-full-access` | 无类型化配置时覆盖默认策略。空串视为未设置，无法识别的值会拒绝执行 |
| `KIANA_SANDBOX` | `bwrap`（别名 `bubblewrap`）/ `landlock` / `none`（及 `off`、`disabled`、`false`） | 选择后端；`none` 及同义值显式关闭沙箱 |

Linux 自动选择优先使用 bubblewrap，不可用时选择 `Backend::Landlock`。`SandboxDegradation` 会在 stderr 发出降级警告，列出失去只读保护的子路径，例如 `.git` 和 `.kiana`。两种后端都不可用时拒绝执行。

权限模式与默认沙箱的对应关系：

| 权限模式 | 默认执行策略 |
| --- | --- |
| `read-only` | `read-only` 沙箱 |
| `workspace` / `default` / `accept-edits` | `workspace-write`，可用显式沙箱配置覆盖 |
| `bypass` | `danger-full-access`，不使用沙箱 |

文件工具（`write`/`edit`）与 shell 共用同一份执行策略：在 `workspace-write` 下，工作区外的写入和 `.git`/`.kiana` 内的写入会被执行策略直接拒绝，不会因为审批通过而放行；可写根由当前工作区、`--add-dir` 与权限层的 `permissions.addDirs`/`workspaceRoots` 决定。

`read-only` 先检查写入与命令执行门控，通过门控的内建 Bash 命令才进入后续规则判定。`KIANA_SANDBOX=none` 关闭操作系统级后端时，文件写入门禁继续使用只读执行策略。

`bash`/`powershell` 的沙箱状态会通过 `BashExecutionStatus` 暴露给程序化调用方；沙箱拒绝与后端不可用是 fail-closed，详见[沙箱](sandbox.md)。

## 限制与排查

| 现象 | 可能原因与处理 |
| --- | --- |
| 只看到 `read`、`bash`、`edit`、`write` | 显式设置了只含这四个工具的 `defaultTools`/`--tools`（普通名单整体替换默认集合），或用了旧版配置；去掉该设置或把 `grep`/`find`/`ls` 加回名单 |
| `--tools` 报 `tool names cannot be mixed with +name or -name entries` | 普通名单与 `+/-` 不能混用，拆成一种写法 |
| `--tools +foo*` 报 `+name and -name entries take exact tool names, not patterns` | 修饰符只接受精确名字；模式请用普通名单或 `--exclude-tools` |
| 工具明明写了却不可用 | 检查是否被 `--exclude-tools` 删除；检查 `--no-tools`、`--no-builtin-tools` 的默认起点；检查普通 allowlist 是否漏掉该工具 |
| `grep` 报 `ripgrep (rg) is not available...`，或 `find` 报 `Neither fd nor ripgrep (rg) is available...` | `grep` 需要 `rg`；`find` 优先用 `fd`，没有 `fd` 时回退用 `rg`。安装 `rg`（以及可选的 `fd`）或允许启动期下载；都没有时 `find` 报错并建议先用 `ls` |
| `bash` 报 `BackendUnavailable` 或沙箱启动失败 | 沙箱策略要求隔离但后端不可用；安装 bubblewrap，或显式设置 `KIANA_SANDBOX=none` 接受无沙箱 |
| `read-only` 模式下 `edit`/`write`/`bash` 被拒 | 只读模式拒绝写入。内建 Bash 还须通过路径检查和只读分类，显式 `allow` 不会覆盖这道门禁 |
| `workspace-write` 下写 `.git`/`.kiana` 被拒 | 执行策略默认保护这些目录；这不是审批问题，改写到工作区其它位置 |
| 编辑被要求先读文件 | `edit`/`write` 有先读后写门禁；先用 `read` 完整读取（`edit` 至少读到要改的行） |
| 编辑报内容已变化 | 读取后文件被外部修改；重新 `read` 再编辑 |
| `web_search` 默认不出现 | 当前会话缺少可用搜索引擎凭据，见 [Web 工具指南](web.md#web_search) |
| `web_search` 调用报 `no web search engine configured` | 工具被强制启用但没有可用 key |
| 命令超时或取消后提示可能已执行 | 结果处于 unconfirmed；不要自动重试，先检查工作区 |
| `powershell` 在 Linux/macOS 失败 | 当前只在 Windows 可用 |

当前实现边界：

- 本节工具行为在 Linux x86_64 核对。`powershell` 的 Windows 路径未在本机验证。跨平台产物见[版本与发布](../13-release-and-compatibility.md)。
- `BashExecutionStatus` 的三种错误状态（`unconfirmed`、`backendUnavailable`、`interrupted`）仍以错误文本返回，没有结构化结果字段。
- 标准会话默认启用权限引擎。是否询问取决于权限档位、规则、目标路径和动作类别。
- 工具输出还有会话级的输出预算处理，超长输出可能被截断并落盘；本页列出的上限是各工具自身的上限。

## 相关页面

- [Web 工具指南](web.md)介绍抓取、搜索和域级权限。
- [权限与审批](permissions.md)：规则语法、审批作用域与持久化。
- [沙箱](sandbox.md)：bubblewrap / Landlock 后端与策略细节。
- [MCP 服务器](mcp.md)：MCP 工具、exposure 与 MCP 服务器的沙箱/环境变量规则。
- [配置与设置](settings.md)：`settings.json` 位置、分层与 `defaultTools`。
- [CLI 参考](cli.md)：`--tools` 等命令行选项的完整列表。


本地命令优先比较最近读过的文件，未改变时不附加提示。大文件以大小和修改时间保守比较，大小和修改时间均未变化的内容改写可能漏报；真正无法比较的可披露路径每会话至多提醒一次，仍遵守原有读取策略和符号链接保护。
