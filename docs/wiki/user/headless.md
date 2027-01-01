# 无头模式与三语言 SDK

脚本和 CI 可用文本、JSONL 或 RPC 非交互地运行 Kiana。支持 Agent Client Protocol 的编辑器也可通过 ACP 连接。完整参数见 [CLI 参考](cli.md)。

## 快速开始

```bash
# 一次性文本运行，回答写到 stdout
kiana -p "总结这个仓库的目录结构"

# 管道输入作为初始消息
cat error.log | kiana -p "分析这个错误"

# 管道输入 + 提示词（管道内容包在 <stdin> 标签里放在最前，问题原样放在最后，段落间用空行分隔）
{ git diff; printf '\n请审查上面的 diff\n'; } | kiana -p

# 附带文件
kiana -p @src/main.rs @Cargo.toml "这两个文件如何协作？"

# 以短横线开头的提示词：用 -- 结束选项解析
kiana -p -- "- 总结以下三点：性能、可维护性、风险"

# CI：不写会话文件，并关闭启动期网络操作
kiana --no-session --offline -p "运行 cargo check 并总结错误"
```

`--offline` 只关闭启动期网络操作（版本检查、模型目录刷新、IDE 连接等），不会阻止真正执行任务时的模型请求；模型凭证仍然必需。

## 模式是怎么选的

显式 `--output-format text|json|stream-json` 优先于旧的 `--mode json`，后者映射为
`stream-json`。两者均省略时，无头输出默认为 `text`。

| 有效输出 | stdout |
| --- | --- |
| `text` | 最后一条 assistant 消息的文本块 |
| `json` | 每条已处理的提示一行 `result`，省略会话头和事件。可本地执行的面板命令（如 `/permissions`）把文本放进成功结果 |
| `stream-json` | 可用的会话头、会话事件、控制消息，以及每条已处理提示对应的一行 `result` |
| `--mode rpc` | 独立的 RPC 命令响应和会话事件 |
| `--mode acp` / `--acp` | ACP 客户端与 Kiana 交换的逐行 JSON-RPC 消息 |

- `--output-format`、`--input-format`、`--json-schema`、`--permission-prompt-tool` 和
  `-o/--output-last-message` 都隐含非交互，并与 `--mode rpc` 互斥。
- 指定 `-p/--print`，或 stdin、stdout 任一不是 TTY 时，也进入无头模式。仅指定 `--mode text` 且两者
  均为 TTY 时，仍可进入 TUI。
- 两种 JSON 输出都以 LF 分隔紧凑的 JSON 对象，每条记录结尾恰好一个 LF。日志和诊断写入 stderr。
- `--serve` 使用独立的入口。见 [Daemon 事件服务](daemon.md)。

## Agent Client Protocol（ACP）

把 `kiana --mode acp` 或 `kiana --acp` 配为编辑器 ACP 客户端启动的进程。ACP 通过 stdin/stdout 交换逐行 JSON-RPC，普通诊断写到 stderr。客户端先发送 `initialize`，再通过 `session/new` 为已有的绝对路径工作目录打开内存会话。提示和工具授权由 ACP 客户端传入。

ACP 启动命令中省略位置提示词和 `@文件`，并省略 `--input-format`、`--output-format`、`--output-last-message`、`--json-schema`、`--permission-prompt-tool` 和 `--serve`。宿主二进制也可通过 `kiana host --protocol acp` 启动。参见 [CLI 参考](cli.md)和[会话适配器](../../../crates/kiana-server/src/acp/mod.rs)。

### ACP 计划更新

ACP `session/update` 的 `plan` 通知表示会话中已经校验并保存的完整计划列表。计划工具执行中只报告工具为处理中；真正的内置计划工具结束后，只有会话中持久化的计划状态实际变化时才发送替换后的计划。同名 SDK 或扩展工具不会触发计划投影；校验失败时保留客户端看到的上一份计划。`afterToolCall` 把最终工具状态改成失败时，只要计划 mutation 已经持久化，仍会先发送工具终态再发送计划更新。成功执行 `update_plan {"plan":[]}` 时发送空列表以清除旧步骤；v1 不支持的 `blocked` 状态按协议现有映射显示为待处理。

## Continuity 与交互命令

除 `--serve` 的本地主机默认值外，无头模式和三语言 SDK 默认关闭 continuity。可在配置中显式启用所需分项。
`--continue` 选择上一次会话。在 `-p` 或 JSON 输出模式（未指定 `--recover`），Kiana 只执行本次显式提供的输入（`--continue -p "新指令"` 只为新指令运行，不重放中断尾部，也不启动 cron），历史中断会在 stderr 写一条 `Previous task was interrupted. No automatic replay. Open the interactive session to review it.`。要交互选择继续、取回草稿或忽略，在原项目进入 [Agent 终端的恢复界面](interactive-mode.md#恢复中断的任务)。

不带 `--recover` 时，stdin 不是 TTY 会读尽整个流（读到 EOF）并拼进初始输入（规则见下文 [stdin](#stdin)）；若管道写端一直不关闭，进程会等 stdin EOF 才开始运行。传了 `--recover` 则完全不读 stdin、不等 EOF。

### `--recover` 脚本恢复

脚本或自动化任务可以用 `kiana --continue --recover continue` 或 `kiana --continue --recover discard` 显式处理中断任务。

- 取值只接受 `continue` 和 `discard`（`restart` 只改编辑框草稿、不启动模型，仅交互终端与 RPC 支持），且必须同时传 `--continue` 或 `-c`。`--recover` 隐含非交互模式，不要求再写 `-p`。
- `--recover` 从不读取 stdin（管道打开但不关闭也不会阻塞），并忽略管道里的文字，不把它拼进提示词。与 `--help` 一起给出合法的 `--recover`（如 `kiana --recover continue --help`）正常打印帮助并退出 `0`；`--version` 同理退出 `0`。但 `--recover` 自身参数错误（如 `--recover bogus --help` 或重复指定）仍退出 `2`。
- 以下参数错误在读取 stdin、打开会话或调用模型之前失败：退出码为 `2`（不是 `1` 或 `5`），stdout 为 0 字节，stderr 含 `Error` 与 `--recover`，模型请求为 0，磁盘零写入：非法值或重复 `--recover`、缺少 `--continue`、与 `--resume`/`-r`、`--session`/`--session-id`、`--fork`、`--worktree`、`--ephemeral`、`--serve`/`--serve-control`、`@文件`、位置消息、`--input-format stream-json`、`--mode rpc`/`--mode acp`/`--acp`、`--settings -`、`--api-key-stdin` 同时使用。
- 无事可做的 `--recover discard`（当前没有待恢复中断，或已经 discard 过）和无事可做的 `--recover continue`（没有待恢复中断）：退出 `0`，stderr 为空（不写中断警告，也不启动 cron），`.jsonl` 字节不变，模型调用为 0。stdout 按输出格式输出：默认 `text` 为 0 字节；`--output-format json` 和 `--output-format stream-json` 都输出恰好一行紧凑 ResultObject JSON 并带一个 `\n`（不写 session 头或事件行），含 `"type":"result"`、`"result":""`、`"num_turns":0` 以及当前会话 `session_id`。
- `--recover discard` 遇到待恢复中断时：幂等追加一条 `DISMISSED` 记录（数据为上次消息 id 字符串），不调用模型、不发请求，按上面无事可做的 stdout 规则输出并以 `0` 退出。
- `--recover continue` 遇到待恢复中断时：先核对步骤状态并装载续跑守卫、按正常上下文继续上次任务（提示词与交互模式「继续」一致），随后完全走常规无头输出、权限与退出码路径。需要 Ask 审批的操作若未加 `--yes` 会按普通无头权限拒绝处理（不会因为没有交互界面而崩溃，也不会自动放行）；已完成与结果未知的写入/命令同样受「先核对、不盲目重做」守卫约束，工具参数被扩展或审批改写后按最终参数重新核对，未改写的调用不重复计入结果未知的预算。若准备续跑时会话持久化失败，退出 `1`，stderr 以 `Error` 开头说明原因，模型请求为 0。

`/restore` 是启用 checkpoints 后可用的文本模式恢复入口。

Agent 终端使用 `/rewind` 和 `/undo`。自动化场景可用 `/restore`，或在 JSON Lines RPC 中先调用
`list_checkpoints` 选择回合，再通过 `preview_checkpoint` 和 `restore_checkpoint` 预览及恢复。详见[会话回退说明](sessions.md#在-agent-项目中回退)。

## 无头斜杠命令

在 `--print` / `-p` 的文本输出模式中，Kiana 根据命令元数据分发。完整命令表见
[交互模式](interactive-mode.md#斜杠命令)。

| 策略 | 行为和退出码 | 示例 |
| --- | --- | --- |
| `Text` | 本地命令成功时写 stdout 并退出 `0`，参数或执行错误写 stderr 并退出 `1`。只读快照不会调用模型 | `/help`、`/status`、`/cost`、`/usage`、`/context`、`/autocompact`、`/agents` |
| `Host` | 调用宿主 hook，透传报告和退出码。宿主未提供 hook 时写 stderr，退出 `2` | `/doctor` |
| `Unsupported` | stderr 指出该命令在非交互模式不可用，退出 `2`。不调用模型 | `/rewind`（别名 `/checkpoint`）、`/undo`、`/skills`、`/hooks`、`/theme`、`/queue`，以及下述受限的 Work 子命令 |
| `Prompt` | 集成命令（`/ide`、`/review`、`/commit`、`/pr`、`/worktree`、`/security-review`）继续走集成处理；`/init [instructions]` 在文本模式展开提示模板并调用模型，工具仍受当前权限限制；其余 Prompt 命令写 stderr `/<命令> is not available in non-interactive mode`，退出 `2`，不展开模板也不调用模型 | `/init [instructions]`、`/compact`、`/model`、`/plan` |
| 未注册命令 | 本地提示最多三个相近的命令，退出 `2`。不会提交到模型 | `/comapct`、未安装扩展的命令 |

`/mcp` 由已注册的 MCP 扩展优先处理。扩展缺席时按未注册命令处理。
要讨论拼错的命令，请写成“解释 /comapct 的意思”。以 `/tmp/project/main.rs` 等多段路径开头的消息仍会作为提示处理。
配置回退面板属于 [交互模式](interactive-mode.md#资源面板扩展与模板)。

`/goal` 三种输出模式都在本地处理，不发给模型：`/goal` 与 `/goal status` 本地读取状态并退出
`0`（没有目标时写 `还没有长期目标。用 /goal <目标> 设定。`）；`/goal <目标>`、`/goal resume`、
`/goal edit <新目标>` 在本次调用里一轮轮跑到完成（退出 `0`）或停下（退出 `1`）。`/goal <目标>`
先让模型把目标拆成逐条要求并提议自动检查命令；`-p` 下没有交互确认，`/goal <目标>` 视为确认，
自动检查命令直接执行。每轮结束按自动检查重跑验收，没有自动检查的要求交给辅助模型对照真实
记录判断。`/goal pause` 暂停，`/goal cancel` 取消并输出逐条清单。轮数、墙钟时间、花费到上限、
连续几轮没有进展或环境做不下去（缺 API 密钥、密钥无效或没有权限、模型不可用）时停下，原因
和逐条要求-证据清单写进 stdout。参数或状态错误写 stderr 并
退出 `2`；已有进行中的目标时 `/goal <新目标>` 也报错退出 `2`，要先用 `/goal edit <新目标>`
修改或 `/goal cancel` 取消。重启后普通 `-p` 不会自动续跑旧目标，要用
`kiana -p "/goal resume"` 显式确认；`/goal resume` 也接受仍为 Active 的旧目标。
`--mode json` / `--output-format json` 同样本地执行 `/goal`，输出写进一行 `result` 的
`result` 字段。

文本模式下，`/init` 会展开提示模板并调用模型；其他 `Prompt` 命令（集成命令按上表继续走集成处理）在无头模式不可用时写 stderr 并退出 `2`，不展开模板也不调用模型。其余能本地执行的命令直接执行。
`--mode json`（`stream-json`）与 `--output-format json`（内部 `json-result`）对
`/help`、`/status`、`/doctor --json` 等跳过上述文本策略分发，继续走提示处理（`/goal` 例外，见上一段）。
`json-result` 保留旧会话面板的本地分发（例如 `/permissions` 与 `/context`），输出封装在
`result` 中，并保留下面的 Work 写入拒绝。结构化斜杠命令输出应将 `--json` 写在提示字符串内，
例如 `kiana -p "/status --json"`。

### 帮助与会话快照

`kiana -p "/help [query]"` 中的 `[query]` 为可选搜索词。无参时列出按名称排序的
49 个内建命令和 13 个会话面板命令。搜索按名称、别名或描述匹配，忽略大小写。
`/agent`、`/queue` 和扩展命令不在这份列表中。无匹配时打印 `No commands match "foo"`（以
`foo` 为例），退出 `0`，整个过程不调用模型。

`/status`、`/cost`、`/usage` 和 `/context` 在文本模式就地读取现有会话数据，模型调用次数为
零。命令带 `--json` 时，stdout 写一行紧凑 JSON，键顺序如下：

| 命令 | JSON 键顺序 |
| --- | --- |
| `/status --json` | `version`、`model`、`provider`、`sessionId`、`cwd`、`permissionMode`、`configFiles` |
| `/cost --json` | `totalCostUsd`、`breakdown`。每条 `breakdown` 项依次为 `key`、`cost`、`tokens` |
| `/usage --json` | `input`、`output`、`cacheRead`、`cacheWrite`、`total`、`cacheHitRate`、`contextPercent` |
| `/context --json` | `tokens`、`contextWindow`、`percent`、`remaining`、`messageCount`、`toolResultCount` |

`configFiles` 依次包含 `global`、`project`，有会话文件时追加 `sessionFile`。无选定模型时
`model` 和 `provider` 为 `null`。空会话成本为 `0`，明细为空，缓存命中率为 `n/a`。
上下文用量未知时，文本显示 `unknown`，对应的 JSON 字段可为 `null`。上下文窗口为 `0` 时
`percent` 为 `null`。有 token 和窗口值时，`remaining` 至少为 `0`。

文本模式 `/status` 还会显示 `Kiana time: first ... ms, latest ... ms, max ... ms` 和
`Idle CPU: ...` 两行；没有自身耗时样本或平台不支持空闲 CPU 采样时显示 `n/a`。`/status --json`
的键和顺序保持不变，仍为上表 7 个键，不包含这两项运行时指标。

文本模式的 `/status`、`/cost` 和 `/usage` 还会显示最近一次缓存未命中的原因：空闲过期（附
空闲时长和阈值；阈值优先取当时写入的快照，没有快照时按当前设置估算并标注）、模型或前缀改变、压缩后重新计费，或服务商没命中，并给出未命中 token、
预计多花的费用和时间。没有未命中时不显示；`--json` 的键和顺序不变，不包含这一行。

`/autocompact [on|off]` 无参时报告当前 `auto-compact: on` 或 `auto-compact: off`。
`on`、`off` 将 `compaction.enabled` 持久化到用户设置文件，并报告保存后的有效值。
旧配置缺省为 `on`。非法参数或写入失败退出 `1`，整个命令不调用模型。

### Doctor JSON

`kiana doctor --json`、`kiana -p "/doctor --json"` 和
`kiana --no-session -p "/doctor --json"` 使用同一个诊断入口。在检查值相同的环境下，
stdout 逐字节一致。第 14 项为 `work_protocol_fixture`，用于校验 Work 协议的 golden fixture。
检查含 `fail` 时退出 `1`，其余正常报告退出 `0`。非法参数写 stderr 并退出 `1`。
见 [CLI 诊断](cli.md#诊断)。

### Work 读取与写入

个人工作台的本机查询可以直接使用 `kiana work portfolio gallery --json`，也可以在工作台首页用 `/work portfolio gallery` 读取文字摘要。可将 `gallery` 换成完整派工编号。选择器必须精确匹配，项目会话不能借此读取个人工作台的回执。见[查看项目交付](agent-and-work.md#按项目查回执)。

从接单项目的原目录运行 `kiana work result <派工编号>`，stdout 返回这一次的[执行者答复](agent-and-work.md#查看执行者答复)。若 `accepted` 是 `false`，答复尚未通过验收。已验收时保持原格式，不含此字段。先核对返回的 `id` 与 `runId`，再读取 `text` 和 `truncated`。命令失败时请处理非零退出状态，不要用项目的最近一条回复补全。答复可能含私有数据，不要直接写入共享构建日志。

启用 `workbench.enabled: true` 后，文本模式的 `/work` 使用只读快照分发。成功时将
JSON 作为文本写入 stdout，退出 `0`。无参默认等同 `status`。读子命令为
`list`、`status`、`runs`、`receipts`、`evidence`、`facts`、`budget`、`compile`、
`subpm`、`handoff`、`inbox`、`return`、`focus`、`approvals`、`decisions`。
例如，`/work list` 列出 Work，`/work status <work_uid>` 查看指定 Work。`/work bench` 查看当前工作台，需已有选中的工作。无效参数或查询
失败时写 stderr 并退出 `1`。

工作台模式拒绝 `home`、`new`、`pick`、`create`、`use`、`submit`、`verify`、`rework`、`acceptance`、`close`、
`fork`、`plan`、`contract`、`pause`、`resume`、`run-now`、`accept`、`abandon`、
`approve`、`deny`、`board`、`memory`、`pin`、`unpin`、`link`、`schedule`、
`profile`、`workspace`、`grants`、`recovery`、`connector`、`audit`、
`model`、`integration`，以及旧子命令 `archive`、`clear`、`legacy`、`reject`。
拒绝发生在写入前，退出 `2` 并提示改用交互式 Agent 或 Work 会话。模型调用次数为零，Work、活动焦点和
设置均无变更。

默认 `workbench.enabled: false` 时保留旧版文本和兼容操作（例如 `list`、`status`、
`create`、`use`）。`/work rework <id> [reason]` 把修改请求写入评审状态和会话历史，不自动启动新 Run。
在文本和 `json-result` 中，`/work approve`、`/work deny` 与
已移除的裸 `/work accept`、`/work reject` 一律退出 `2`，不受工作台开关影响。
见 [G7 迁移说明](interactive-mode.md#g7-破坏性变更与迁移)。

### 无人值守跑一组 Work（kiana work auto）

用输出中的运行编号和原状态目录执行 `kiana work export <runId> --state-dir <状态目录>`，可取回[脱敏回执](../reference/work-run-receipt.md#自动派工)。

`kiana work auto --goal <目标> --project <目录> --max-cost <美元> --max-time <时长> --unattended` 用一条命令把一句目标跑成一组已验收的 Work：管家拆单（带依赖）→ 按依赖派工 → 独立验收 → 不合格退回（附原因，每单最多 `--max-rework` 次，默认 2）→ 全部通过或到上限停下 → 写最终汇报。

- 只在明确加 `--unattended` 时才派工。不加时只拆单并打印确认步骤，退出 `1`，不派任何单。
- 参数：`--goal`、`--project`（默认当前目录）、`--max-cost`、`--max-time`（如 `30s`、`20m`、`2h`）必填；`--max-rework` 默认 2，`--max-parallel` 默认 4（当前同一项目按 1 张串行跑，只作上限记录）；`--state-dir` 默认 `<project>/.kiana/work-auto`（相对路径按 `--project` 解析，不能含 `..`）；`--json` 打印 JSON 汇报；`--offline`、`--no-config` 原样传给子会话。
- 权限在派工前声明：`--allow-cmd <规则>`、`--write-scope <目录>`、`--network <主机>` 可重复，或用 `--permissions <file>` 读同一份 JSON 声明。执行者要运行没声明的命令时不执行，记进汇报的「没做」，其他单继续。
- 用状态目录下的一份空白个人档案运行，不读用户自己的记忆和已登记项目；用户个人档案不变。
- 状态写在状态目录（`state.json`）。杀掉进程后重跑同一条命令，跳过已通过的单，从没做完的单继续。
- 状态目录里放一份 `auth.json` 副本（权限 `0600`），供子会话使用；目录里的 `.gitignore` 会忽略它，不要把状态目录提交进版本库。
- 退出码：`0` 全部通过，`1` 部分完成（或只拆单等确认），`2` 用法错误，`3` 到上限。

## 文本输入

### stdin

- `--input-format text` 是默认值。流式输入和 RPC 各自使用 stdin 作为协议通道。
- stdin 是 TTY 时不读取；不是 TTY 时读尽整个流并做 JS 语义的 `trim()`。
- stdin 是还没关闭、也暂时没有数据的非 TTY 管道时，先在 stderr 写一句提示（`Reading additional input from stdin. Close stdin to start the turn (or redirect with < /dev/null).`），只走 stderr，不混进 stdout 的文本、JSON 或流式 JSON 结果。
  - 已经给了命令行问题（如 `kiana -p "hi"`）：等第一个字节最多 3 秒；3 秒内来了数据或收到 EOF，就照原样读尽整个流再开始（后续慢慢写入也不会中途截断）；3 秒内一个字节都没有，stderr 再写一句提示并直接开始，不再等。
  - 没给命令行问题、只靠 stdin 提供输入：一直等到 EOF 再开始，但同样会写等待提示。
  - 管道已经有关闭或已有数据（含 `< file` 重定向）：照常立即读取，不额外写提示。`--input-format stream-json` 不在此列。
- 空内容按“没有 stdin 输入”处理。
- 初始消息的顺序固定为：**管道 stdin → `@file` 展开文本 → 第一条位置消息（用户问题）**，各段用空行（`\n\n`）分隔，用户问题放在最后并原样保留，不会被日志淹没或截断。
  - 不超过 64 KiB 的管道内容包在 `<stdin>...</stdin>` 标签里放在最前；内容里伪造的 `<stdin>` / `</stdin>` 边界标签会转义成 `&lt;stdin>` / `&lt;/stdin>`，因此即使问题以 `/` 开头或日志里带同名标签也不会弄乱边界或误判斜杠命令。把问题单独写进标签外，还能让压缩保留这条原话。
  - 超过 64 KiB 的管道内容写入系统临时文件（Unix 权限 `0600`，交操作系统临时目录回收），提示里改放 `<stdin-file path="..." bytes="..." lines="...">`：给出文件路径、字节数、行数以及开头和结尾各 2 KiB 预览，模型用 `bash`/`grep`/`read` 等能读/搜文件内容的工具检索全文。即使沙箱使用私有 `/tmp`，命令也能只读访问这个临时文件，不会因此开放整个宿主临时目录。此时 stderr 会写一行 `Note:` 说明提示词只内联了首尾片段、完整内容保存在哪个路径。
  - 超过 64 KiB 且当前没有能读/搜文件内容的工具（例如加了 `--no-tools`，或只启用了 `find`/`ls` 这类只列目录与路径、不读文件内容的工具）时，在调用模型之前直接往 stderr 报错（说明输入字节数、64 KiB 上限和解决办法）并以退出码 `1` 退出，不返回成功也不静默丢弃内容。
  - 使用 `--remote` 远端工作区时，文件与 shell 工具操作 SSH 主机，读不到本机临时文件；因此超过 64 KiB 的管道输入同样在调用模型之前往 stderr 报错并以退出码 `1` 退出，不会把本机临时文件路径写进提示。请提供更小的输入，或把文件放到远端工作区后在提示里引用其路径。
  - 压缩保留原话的保证：无论 `keepRecentTokens` 配多小、走哪个入口（无头、交互或 RPC），最近一次压缩之前的**最新一条用户消息**始终原样保留在上下文里，不进摘要。
- 第一条位置消息会被并入初始 prompt；其余位置消息在初始 prompt 之后**逐条**串行执行。
- 在文本模式下，无论中间执行了多少轮工具或消息，stdout 只输出**最后一条** assistant 消息的 text 块；需要中间过程请用 `--mode json`。

### `@file`

```bash
kiana -p @README.md "用三句话概括"
kiana @prompt.md @image.png "这张图和文档有什么关系？"
```

| 行为 | 说明 |
| --- | --- |
| 文本文件 | 展开为 `<file name="绝对路径">\n内容\n</file>\n` 后拼进初始消息 |
| 图片 | 作为图片附件随第一条消息发送；CLI 的 `@file` 路径不做自动缩放 |
| 空文件 | 静默跳过，不产生文本或附件 |
| 文件不存在 | stderr 输出 `Error: File not found: <绝对路径>`，退出 `1` |
| RPC 模式 | 直接拒绝，stderr 输出 `Error: @file arguments are not supported in RPC mode`，退出 `1` |
| `--` 之后 | `--` 后的 `@...` 仍按文件参数处理，其余 token 按消息处理 |

句子中间的 `@路径` 也展开（只展开第一条位置消息）：行首或空白后的 `@path` / `@"带空格 path"`（有没有扩展名都认）若指向存在的普通文件，就附上内容：文本小文件附全文，大文件只附前 2,000 行（最多 256 KiB）并写明总行数、总字节数和「文件共 N 行，这里只附前 M 行，用 read 工具按行继续读。」（第一行就超过 256 KiB 时改为「文件共 N 行，这里只附了第 1 行的前 M 字节，用 read 工具按行继续读。」）；图片作为图片附件，和 `@file` 一样不做自动缩放。内容块用 `@file` 的 `<file name="…">` 格式并入初始消息。找不到的 token 不报错退出，原文保留，并向 stderr 打印 `Note: 没找到 @types/node，已按原文发送。`；找到但没附上的打印 `Note: 没附上 @x（原因），已按原文发送。`（如不是文本文件、图片超过 32 MiB）；空文件静默跳过。和 `@file` 位置参数一样，句内引用按当前目录解析路径（也认绝对路径和 `..`），不查项目信任、忽略规则或符号链接，也不限制在项目目录内；`--remote` 时同样在本地展开。独立 `@file` 位置参数的行为不变。只有规范化后落在项目目录内的附件才算作已读（如 `@dir/../file` 规范化后落在项目内）；项目外或 `--remote` 的附件不算。

## 流式输入

`--input-format stream-json` 要求有效输出为 `stream-json`，可通过
`--output-format stream-json` 或 `--mode json` 选择。stdin 按 UTF-8 JSONL 逐行读取，
位置提示和 `@file` 参数均与这种输入方式冲突。

```bash
printf '%s\n' '{"type":"user","message":{"role":"user","content":"用一句话介绍 Kiana"}}' \
  | kiana --input-format stream-json --output-format stream-json
```

| 输入 `type` | 内容与行为 |
| --- | --- |
| `user` | `message.role` 必须是 `user`。`message.content` 可以是字符串或 `{"type":"text","text":"..."}` 块的数组 |
| `control_request` | 带字符串 `request_id` 和 `request.subtype`，宿主可发送 `interrupt` 或 `end_session` |
| `control_response` | 用响应信封中的 `request_id` 匹配未决的 stdio 权限请求 |
| `keep_alive` | 保活记录 `{"type":"keep_alive"}`，无需响应 |

空白行和未知消息类型会跳过。解析使用 `kiana-json` 的严格 JSON 语义。控制消息信封接受
`requestId` 作为 `request_id` 的别名。缺少尾随 LF 的最后一行在 EOF 时也会读取。

用户消息按 FIFO 执行。在途提示执行期间收到的用户消息只入队，每条处理完成后各写一行
`result`。控制消息可以在本轮执行期间处理。以下是宿主发出的两种请求和对应的成功确认。

```jsonl
{"type":"control_request","request_id":"ctl_1","request":{"subtype":"interrupt"}}
{"type":"control_response","response":{"subtype":"success","request_id":"ctl_1"}}
{"type":"control_request","request_id":"ctl_2","request":{"subtype":"end_session"}}
{"type":"control_response","response":{"subtype":"success","request_id":"ctl_2"}}
```

- `interrupt` 中止在途提示，先写 `error_during_execution`（`stop_reason: "aborted"`），再回
  `success`，随后继续接收输入。空闲时直接确认。
- `end_session` 中止在途提示，写出本轮结果后确认并退出。空闲时确认并退出。
- EOF 结束输入。已收到的用户消息按 FIFO 收尾，未决 stdio 审批按取消拒绝。已完成的最后一条
  `result` 决定正常退出码，空输入退出 `0`。如果宿主需要继续审批，应保持 stdin 开启。

输入错误写 stderr 并退出 `1`，此前已写出的记录仍可读取。

| 错误 | stderr |
| --- | --- |
| 无法解析 JSON | `Error parsing streaming input line: {line}: {error}` |
| 角色不是 `user` | `Error: Expected message role 'user', got '{role}'` |
| 控制请求缺少 `request` | `Error: Missing request on control_request` |
| 图片或其他非文本内容 | `Error: stream-json input only supports text content.` |
| 同时传了位置提示或 `@file` | `Error: --input-format=stream-json cannot be combined with positional prompt arguments.` |

## 结果对象

`--output-format json` 和 `stream-json` 共用 `kiana-protocol` 的 `ResultObject`。
下面是成功与成本预算耗尽的两条完整记录，键序与线上输出一致。

```jsonl
{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"019...","num_turns":2,"total_cost_usd":0.12,"usage":{"input":10,"output":20,"cacheRead":0,"cacheWrite":0,"totalTokens":30,"cost":0.12},"stop_reason":"stop","permission_denials":[],"structured_output":null}
{"type":"result","subtype":"error_budget","is_error":true,"result":"...","session_id":"019...","num_turns":3,"total_cost_usd":2.03,"usage":{"input":10,"output":20,"cacheRead":0,"cacheWrite":0,"totalTokens":30,"cost":2.03},"stop_reason":"costCapped","permission_denials":[],"structured_output":null,"budget":{"kind":"cost","limit":2,"used":2.03}}
```

| 字段（固定顺序） | 含义 |
| --- | --- |
| `type` | 固定为 `result` |
| `subtype` | `success`、`error_during_execution`、`error_budget` 或 `error_max_structured_output_retries` |
| `is_error` | 当且仅当 `subtype` 不是 `success` 时为 `true` |
| `result` | 最后一条 assistant 的文本去除首尾空白，无文本为 `""` |
| `session_id` | 当前会话 ID |
| `num_turns` | 本次调用新增的 assistant 消息数 |
| `total_cost_usd` | 本次调用的成本增量，单位为美元 |
| `usage` | 本次调用的用量增量，键序为 `input`、`output`、`cacheRead`、`cacheWrite`、`totalTokens`、`cost`，其中 `cost` 等于 `total_cost_usd` |
| `stop_reason` | 最后一条 assistant 的停止原因，没有 assistant 时为 `null`。取值为 `pending`、`stop`、`length`、`toolUse`、`error`、`aborted`、`deferred`、`turnCapped`、`tokenCapped`、`costCapped`、`timeCapped`。若终态仍为 `pending`，保留该值并报告执行错误 |
| `permission_denials` | 本次调用中被规则、hook、审批或取消拒绝的调用，按发生顺序去重。每项键序为 `tool_name`、`reason`、`target`，无目标时 `target` 为 `""` |
| `structured_output` | 成功提交的结构化参数对象，其他情况为 `null` |
| `budget` | 仅预算耗尽时在末尾追加。键序为 `kind`、`limit`、`used`，`kind` 为 `turn`、`token`、`cost` 或 `wallClock` |

续接会话时，用量统计仍只覆盖本次调用。流式输入的每条用户消息各自计算增量。
数字由 `kiana-json` 按 JS 格式输出，整数省去 `.0`，非有限的成本或预算数值输出为 `0`。
在 `stream-json` 中可通过相关事件读取模型错误详情。
字段边界见 [ADR-018](../decisions/ADR-018-HEADLESS-CONTRACT.md)。

## 退出码

**WP13 兼容性变更**。旧版 `--mode json` 在模型报错而 prompt 正常返回时仍会退出 `0`。
WP13 的 `--mode json`、`--output-format stream-json` 和 `--output-format json` 正常结束时
统一按最后一条已写出的 `result.is_error` 决定退出码。多轮调用中，每轮成败仍应逐条读取。

| 场景 | 退出码 | JSON 结果 |
| --- | --- | --- |
| 最后一条结果是 `success` | `0` | `is_error: false` |
| 最后一条结果是 `error_during_execution`，包括执行异常、模型错误、中止或截断 | `1` | `is_error: true` |
| 最后一条结果是 `error_budget` | `1` | `is_error: true`，附 `budget` |
| 最后一条结果是 `error_max_structured_output_retries` | `1` | `is_error: true` |
| 流式输入未收到用户消息并正常结束 | `0` | 无 |
| 启动、参数或输入行校验失败 | `1` | 本次错误无结果行，保留此前输出 |
| 末条消息文件写入失败 | `1` | 已写出的结果保留 |
| Unix `SIGINT` / `SIGTERM` / `SIGHUP` | `130` / `143` / `129` | 先有界中止当前任务、停止命令并落盘，再清理子进程树退出，无新增结果，也不等待输出队列冲刷 |

### 运维命令的 JSON 输出

以下 WP19 CLI 契约在 Wave C-1 之后接线。

| 命令 | 退出码 |
| --- | --- |
| `kiana doctor --json` | 检查均为 `ok` 或 `warn` 时退出 `0`，含 `fail` 时退出 `1` |
| `kiana stats --json` | 成功为 `0`。非法日期范围，例如 `--since` 晚于 `--until`，退出 `2` 并返回 `error.code="invalid_range"` |
| `kiana update --self --json` | 原生更新检查无更新或安装成功为 `0`，使用 `--check` 发现更新为 `10`，下载、校验或替换失败为 `1` |

[CLI 子命令](cli.md#子命令) · [发布、版本与兼容性](../13-release-and-compatibility.md)

### 文本输出与诊断

`-p` 文本模式下，assistant 的 `errorMessage` 先匹配 Kiana Cloud 额度指引（单行提示窗口与 `kiana devices usage`，不附 `/login`/`/model`），再匹配已分类原因（401/403 密钥权限、429 限流、图片能力、图片输入拒绝、附件类型、网络超时/拒绝连接、HTTP 4xx/5xx 等），命中任一分类时 stderr 只写一行中文原因与下一步并以退出码 `1` 结束，不打印原始错误体也不附 `/login`/`/model`；未命中分类时保持原有行为：有 `hint` 先写 `hint`（401/403 含 `/login`、404 含 `/model` 等），再写原始 `errorMessage`（为空时 `Request error`）。分类与兜底文案均剥离控制字符、JSON 体和常见密钥形态（`sk-`、`api_key=`、`Bearer`、`ghp_`/`gho_`、`AIzaSy` 等），兜底最长保留前 120 字符。纯文字模型读到工具图片或扫描 PDF 图片时，发给模型的请求自动把图片投影为占位文字，后续纯文字提问不再失败，原图保留在会话文件中供切到视觉模型后使用。IDE 中工具图片显示缩略图（无法预览时显示原因；缩略图缓存上限 64 项，淘汰最旧项后该图显示「图片预览已超出缓存上限，暂不显示，原图仍保留在会话中。」而不是一直停在加载中，重新进入会话后按需再取）与「当前模型看不到这张图」提示，并提供「换一个能看图的模型」和「切回原模型」按钮；即使没有配置任何视觉模型也会显示切换入口，点击后提示先配置支持图片的模型；切换仅对当前会话生效，顶栏模型名随会话模型同步更新。

文本模式只检查会话中的**最后一条**消息：

| 场景 | stdout | stderr | 退出码 |
| --- | --- | --- | --- |
| assistant 正常结束（`stop` / `toolUse` 等） | 每个 text 块后跟一个换行 | — | `0` |
| 没有消息，或最后一条不是 assistant | 不输出 | — | `0` |
| assistant `stopReason` 为 `error` | 不输出文本 | 命中 Kiana 额度或分类原因时为单行中文说明（不附 `/login`/`/model`）；否则为 `hint`（如有）加 `errorMessage`（为空时 `Request error`） | `1` |
| assistant `stopReason` 为 `aborted` | 不输出文本 | `errorMessage`，为空时 `Request aborted` | `1` |
| assistant `stopReason` 为 `length` | 已生成的 text 块照常输出 | `Response was truncated: the model reached its output token limit.` | `1` |
| 本地预算耗尽（turn / token / cost / wall-clock） | 已生成的 text 块照常输出 | `Request stopped: the <kind> budget was exhausted.` | `1` |
| 执行 prompt 时抛错 | 可能已有部分输出 | 错误文本 | `1` |

### 预算与循环保护

| Flag | 取值 | 覆盖的配置字段 |
| --- | --- | --- |
| `--max-turns <n>` | 正整数 | `budget.maxTurns` |
| `--max-tokens <n>` | 正整数 | `budget.maxTokens` |
| `--max-cost-usd <n>` | 正有限数 | `budget.maxCostUsd` |
| `--max-wall-clock-ms <n>` | 正整数，毫秒 | `budget.maxWallClockMs` |
| `--no-loop-guard` | 无值 | `loopGuard.enabled = false` |
| `--loop-guard-stop` | 无值 | `loopGuard.stopOnDetection = true` |

两个配置对象都按 **CLI > 会话（session）> settings > 内置默认值** 逐字段合并。
例如 settings 同时设置 `maxTokens` 和 `maxCostUsd` 时，`--max-turns 5` 只设置轮数上限。
所有来源均未提供上限时预算关闭。循环保护默认启用，`stopOnDetection` 默认为 `false`，
可按检测器阈值停止。`--loop-guard-stop` 让已启用的保护在检测到循环时立即停止。
同时指定两个开关时，`enabled = false`，因此不会执行循环检测。

轮数、令牌、美元成本、墙钟时间四类上限触发时，分别以 `turnCapped`、`tokenCapped`、
`costCapped`、`timeCapped` 报告预算耗尽。`budget.limit` 和 `budget.used` 使用相应上限的单位。

## 外部权限回调

权限引擎或 hook 直接拒绝的调用不会进入审批。对 `Ask` 的处理顺序为 **外部回调 > 审批 UI >
`--yes` > 无 UI 时拒绝**。外部回调拒绝、出错或取消时，当前请求按拒绝处理。

### stdio

`--permission-prompt-tool stdio` 要求 `--input-format stream-json`。Kiana 把
`can_use_tool` 请求和事件写入同一个 stdout 流，宿主在 stdin 上用相同的 `request_id` 返回
`control_response`。请求体必须包含 `subtype`、`tool_name` 和 `input`，还可以包含
`tool_use_id`、`permission_suggestions`、`blocked_path`、`decision_reason`、`title`、
`display_name` 和 `description`。

```jsonl
{"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"write","input":{"path":"note.txt","content":"hello"}}}
{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"behavior":"allow","updatedInput":{},"updatedPermissions":[],"toolUseID":null}}}
```

`allow` 必须提供对象 `updatedInput`。空对象沿用原参数，非空对象提供更新后的参数。
`updatedPermissions` 可以随响应传入，运行时当前忽略该字段。拒绝和回调失败有两种响应格式。

```jsonl
{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"behavior":"deny","message":"宿主拒绝此次写入","interrupt":true}}}
{"type":"control_response","response":{"subtype":"error","request_id":"req_1","error":"审批服务不可用"}}
```

`deny` 的 `interrupt: true` 会中止本轮，省略时默认 `false`。回调失败的拒绝原因为
`Tool permission request failed: {error}`。审批被中止时，Kiana 可发出
`{"type":"control_cancel_request","request_id":"req_1"}`，以
`Permission check was cancelled before a decision was made (approval dialog dismissed or operation aborted). The user did not reject this action.`
拒绝该请求，说明用户并没有拒绝，并忽略迟到的响应。

### MCP

`-p`（文本与 JSON 输出）在第一次模型请求前等待已启用的 MCP 服务器连上，默认最多等 10 秒。等待时间内连上的服务器，其工具名、用途和服务器 instructions 会出现在第一次请求里；超时仍未连上的服务器会在提示中告诉模型尚未连上，任务继续执行，不会一直卡住。

`--permission-prompt-tool mcp__<server>__<tool>` 选择一个已配置的 MCP 工具（例如
`mcp__approvals__decide`）。Kiana 把它设为仅宿主可调用的工具，从模型可见工具中隐藏，并通过
`execute_tool_for_host` 调用。MCP 工具接收 `{tool_name, input, tool_use_id?}`，返回恰好一个文本块，
块中的字符串是与 stdio 相同的 `allow` 或 `deny` 决策对象。

- 找不到工具时退出 `1`，stderr 为
  `Error: MCP tool {name} (passed via --permission-prompt-tool) not found. Available MCP tools: {list or none}`。
- 工具类型有误时退出 `1`，stderr 为
  `Error: tool {name} (passed via --permission-prompt-tool) must be an MCP tool`。
- 返回块类型或数量有误时拒绝，原因为
  `Permission prompt tool returned an invalid result. Expected a single text block param with type="text" and a string text value.`。
  JSON 或决策字段无效时，以 `Tool permission request failed: {error}` 拒绝。

## 自动批准（`--yes`）

print/json 模式不绑定交互式 UI。默认情况下，权限层返回 `Ask` 的工具调用会被 fail-closed 拒绝。
被拒时给模型的说明以 `Permission required for this action:` 开头，列出操作摘要和 `Reason:`，
说明本次是非交互运行、没人能批准，要求不要重试同一条命令或工具调用，改用不需要批准的办法，
或跳过并把未做事项和原因写进最终回复；同时给出可照抄的 `--allow` 参数。
若该规则本身放行不了这次调用（例如 `curl` 这类网络命令、显式 Ask 规则，或不是单条简单命令），
说明会写 `Suggested --allow rule:` 并指出单独使用该规则不够，需要 `--yes` 或交互审批。
`permission_denied` 事件的 `reason` 仍以 `No interactive UI is available to approve this action.` 结尾。

print/json 无人值守运行也不会向模型提供 `AskUserQuestion`：它从工具表、工具定义和 active 工具列表中移除，
系统提示会加入 `<unattended_mode>` 段，说明本次非交互、信息不全时按最合理默认继续并在最终回复末尾用
`我替你决定了什么` 小节逐条列出（决定/默认、影响、用户若不同意怎么改）、删数据/花钱/不可逆等危险操作
不得自行执行、权限被拒时不要重试同一条调用、换不需要批准的办法或跳过并列出未做事项和可照抄的 `--allow` 参数。
RPC、ACP 和带交互 UI 的会话不受影响。

`--yes`（别名 `-y`）在文本和 JSON 无头模式中把没有外部回调或 UI 处理的 `Ask` 当作本次允许
（Allow once）。交互模式和 RPC 使用各自的审批通道。

```bash
kiana --no-session -p --yes "运行 cargo check 并修复明显的编译错误"
kiana --mode json -y "改完代码后运行 cargo test" \
  | jq -c 'select(.type=="permission_decided" and .decision=="allow-once")'
```

边界（很重要）：

- **`--yes` 不是 `bypass`**。`Deny` 决策永远优先：显式 `--deny` / settings 里的 deny 规则、
  灾难性命令检查（递归强删文件系统根、fork bomb、格式化磁盘等）、`read-only` 模式的拒绝都照常
  生效。`--yes` 只接管 `Ask` 的“没有 UI”回退，不改变权限引擎的任何判定。
- **`--yes` 只接管 `Ask`，不改变各权限模式的自身判定**。`read-only` 对写/执行直接返回
  `Deny`（不是 `Ask`），`--yes` 帮不上忙；反过来，凡是引擎判为 `Ask` 的操作都会被自动批准
  一次——包括工作区外写入与 `.git` / `.kiana` 写入（`KIANA_SANDBOX_POLICY` 等沙箱策略另有
  限制时仍可能失败）。需要更窄的授权请显式传 `--permission-mode` 并用规则收窄。
- **网络工具仍受规则约束**。`web_fetch` 没有独立的“网络开关”；用 `--allow 'tool:web_fetch'`、
  `--deny 'tool:web_fetch'` 或 `--permission-mode` 控制。同一工具的 Deny/Ask 规则还会通过
  virtual operations 约束 shell 里的 `curl` / `wget`（Allow 规则不参与 shell 等价操作）。
- **每次自动批准都有审计事件**。事件流里先出现 `permission_requested`，随后是
  `permission_decided`，`decision` 为 `"allow-once"`，`reason` 为
  `Auto-approved by --yes (no interactive UI).`；被拒绝的调用仍然是 `permission_denied`。

与 `--permission-mode bypass` 的区别：

| 项 | `--yes` | `--permission-mode bypass` |
| --- | --- | --- |
| 作用范围 | 只把无 UI 的 `Ask` 当作 Allow once | 跳过权限模式判定，不再询问 |
| `Deny` 规则（`--deny` / settings） | 仍然拒绝 | 仍然拒绝（显式规则优先） |
| 灾难性命令检查 | 仍然拒绝 | 不执行该检查 |
| `.git` / `.kiana` 写保护确认 | 作为普通 `Ask` 自动批准一次 | 不执行该确认 |
| 审计 | 每次都有 `permission_decided`（`allow-once`） | 没有对应审批事件 |

需要更窄的授权时优先用规则或模式，而不是 `--yes`：

```bash
kiana --no-session -p --permission-mode accept-edits \
  --allow 'command:cargo test' --allow 'command:cargo check' "修复失败测试"
```

### 持久记忆写入

记忆启用后，如果写入需要确认而会话未绑定审批 UI，`memory` 工具默认 fail-closed 拒绝写入。
默认策略会自动放行 `extraction` 来源的后台抽取。可在 `<agentDir>/settings.json` 的 `memory.writes` 中选用以下任一设置来放行需要确认的工具写入。

- `"autoApproveSources": ["extraction", "tool"]` 同时自动批准抽取和工具来源。
- `"requireApproval": false` 取消记忆写入层的确认要求。

权限引擎的 `Deny` 仍优先。`--yes` 处理外层工具审批，记忆写入审批读取 `memory.writes`。[持久记忆](memory.md)

### 查看沙箱状态

```bash
kiana --print "/sandbox status"
```

这条面板命令打印本次运行的请求模式、实际模式和后端，以及平台与可用性。[沙箱](sandbox.md)

## 结构化输出

`--json-schema` 接受内联 JSON、`@path` 或文件路径，并要求有效输出为 `json` 或 `stream-json`。
启动时检查顶层对象、schema 关键字、正则和本地 `$ref`，拒绝远程引用。读取或校验失败时退出
`1`，诊断写入 stderr。

```bash
kiana --output-format json \
  --json-schema '{"type":"object","properties":{"answer":{"type":"string"}},"required":["answer"]}' \
  '用一句话介绍 Kiana' | jq '.structured_output'
```

Kiana 为本次运行注册保留的合成工具 `StructuredOutput`。模型通过它提交对象，参数由运行时按
schema 校验。有效调用结束本轮，并把参数写入成功结果的 `structured_output`。

- 参数不合 schema 时，工具返回 `Output does not match required schema: {path}: {message}, ...`。
  每轮最多接受 5 次无效调用，第 5 次触发终止。
- 模型在未提交结果时停止，Kiana 最多追加 5 轮提醒。达到任一上限仍没有有效输出时，
  返回 `error_max_structured_output_retries`，退出 `1`，并报告
  `Error: Failed to provide valid structured output after 5 attempts`。
- schema 只在本次运行的会话配置中生效。会话文件不保存 schema，恢复会话时需重新传入
  `--json-schema` 才会注册工具。

## 写出最后一条消息

`-o <FILE>` 或 `--output-last-message <FILE>` 在启动时绑定目标文件。已有文件在打开时保留
原内容。在 Unix 上，打开使用 `O_NOFOLLOW`，新建文件的请求权限为 `0600`。目标必须是普通文件，
符号链接、多个硬链接、目录、FIFO 和设备会被拒绝。写入前后核对路径指向的设备号和 inode，
并检查硬链接，已替换的路径会报错。

仅成功轮覆盖文件。使用去除首尾空白的最后一条 assistant 文本。无文本时取
`structured_output` 的紧凑 JSON。写入不追加换行。两者都没有时截断为 0 字节，并在 stderr 写
`Warning: no last agent message; wrote empty content to {path}`。失败、中止和预算耗尽的轮次
保留已有内容。

打开或写入失败均退出 `1`，stderr 分别报告 `Error: Failed to open --output-last-message file {path}: {detail}`
或 `Error: Failed to write --output-last-message file {path}: {detail}`。

```bash
kiana -p -o answer.txt '用一句话介绍 Kiana'
```

## JSON 事件流（`--mode json`）

```bash
kiana --mode json --no-session -p "列出顶层目录" > events.jsonl
```

- stdout 是 **JSON Lines**：每行一个完整 JSON 对象，以 LF 分隔，不是 JSON 数组。
- 有会话头时，第一行是原始会话头对象，例如：
  `{"type":"session","version":3,"id":"...","timestamp":"2026-11-08T10:50:03.993Z","cwd":"/repo"}`
- 之后是 `AgentSessionEvent` 和启用时的外部审批控制消息。每条处理完成的提示追加一条
  `result`。所有记录均包含 `type` 字段。
- `message_update` 是投影后的记录：没有 `message` 键，也没有内层 `partial` 键；标准消息通常带 `usage`，并一定带 `assistantMessageEvent`。内层 `assistantMessageEvent.type` 可能为：
  `start`、`text_start`、`text_delta`、`text_end`、`thinking_start`、`thinking_delta`、`thinking_end`、`toolcall_start`、`toolcall_delta`、`toolcall_end`、`done`、`error`。
- stdout 被协议占用后，普通日志和诊断走 stderr；不要把它们混进 JSON 解析。

常用事件分组：

| 类别 | `type` |
| --- | --- |
| 运行生命周期 | `agent_start`、`agent_end`、`agent_settled`、`turn_start`、`turn_end` |
| 消息 | `message_start`、`message_update`、`message_end` |
| 工具与 bash | `tool_execution_start`、`tool_execution_update`、`tool_execution_end`、`bash_execution_update` |
| 队列与会话 | `queue_update`、`entry_appended`、`session_info_changed`、`thinking_level_changed` |
| 压缩与重试 | `compaction_start`、`compaction_end`、`condensation`、`auto_retry_start`、`auto_retry_end`、`fallback_model_switched`、`summarization_retry_scheduled`、`summarization_retry_attempt_start`、`summarization_retry_finished` |
| 权限与钩子 | `permission_requested`、`permission_decided`、`permission_denied`、`hook_notification` |

用 `jq` 读取结果：

```bash
# 只取最终的 assistant 文本
kiana --mode json --no-session -p "回答问题" \
  | jq -r 'select(.type=="result" and .is_error==false) | .result'

# 查看是否发生错误
kiana --mode json --no-session -p "回答问题" \
  | jq -c 'select(.type=="result" and .is_error)'

# 只看工具调用
kiana --mode json --no-session -p "列出文件" \
  | jq -c 'select(.type=="tool_execution_start") | {toolName, args}'
```

注意：`message_start` 里会出现完整的 system prompt，体积可能很大；做日志采集时建议先按 `type` 过滤。

## 三语言 SDK

Rust、Python 和 TypeScript SDK 都启动本地 `kiana` 子进程，并通过 headless `stream-json`
JSONL 协议交换初始化、输入、事件、权限请求和结果。它们不内嵌模型运行时，也不替代 CLI 的
认证、策略或沙箱。使用前请安装兼容版本的 Kiana CLI、配置可用的模型渠道和凭据，并确保 SDK
能找到 `kiana`。默认从 `PATH` 查找；各语言也支持在选项中指定可执行文件。

v0.1.0 的三个 SDK 随[版本源码](https://github.com/shirosoralumie648/kiana/tree/v0.1.0)提供。本次发布没有向 crates.io、PyPI 或 npm 上传包。使用以下示例前，在 Kiana 源码根目录运行 `kiana --version`，确认命令行程序也报告 `0.1.0`。

三种 SDK 的常用能力包括一次性提示、可复用会话、流式文本与事件、结构化输出、图像输入、宿主自定义
工具回调、权限提示处理、取消与语义化错误。聚合回合结果可以携带文本、思考、命令输出、工具调用、
权限事件、Work 事件和协议结果。具体类型名依语言而异，以下各节给出对应入口。

权限基线默认为 `read-only`。申请工作区能力时应显式选择相应 capabilities；写入需要工作区写权限，
命令执行能力会选择可写沙箱。禁用网络的 capabilities 预设会为 `web_fetch` 与 `web_search` 添加拒绝规则，
但这不会隔离进程的网络访问。额外工具、策略和沙箱限制仍然生效。恢复或分叉会话必须提供非空目标，
无效或不完整的会话模式会在启动 CLI 前被拒绝。

### Rust SDK

Rust SDK 使用 Tokio 运行时，要求 Rust 1.97 或更新版本。保留完整的 Kiana 源码目录。若应用与 `kiana` 是同级目录，在应用的 `Cargo.toml` 中加入以下依赖。已有 `[dependencies]` 时只添加其中的两行。

```toml
[dependencies]
kiana-sdk = { path = "../kiana/crates/kiana-sdk" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use kiana_sdk::{KianaClient, KianaOptions, ResultObjectExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let answer = KianaClient::prompt(KianaOptions::new(), "总结这个仓库").await?;
    let result = answer.result.into_ok()?;
    println!("session={} text={}", result.session_id, answer.text);
    Ok(())
}
```

`KianaClient::connect` 可创建多轮会话。`Query::next_event` 读取协议事件，`Query::result` 获取本轮结果，
`KianaSession::interrupt` 中止当前查询，`close` 请求结束会话。通过 `CapabilitiesConfig` 请求工作区权限，
用 `PermissionHandler` 处理审批，用 `ToolHandler` 响应 `call_host_tool`。`InputBlock` 支持文本、图像和附件，
`prompt_structured` 可将结果解析为指定 Rust 类型。`testing` 模块提供 `MockTransport` 和
`ReplayTransport`，用于不启动子进程的确定性测试。

### Python SDK

Python 包名为 `kiana-sdk`，要求 Python 3.10 或更新版本，运行时只使用标准库。构建时由 pip 安装 `setuptools>=77.0.3`。先激活应用的虚拟环境，再在 Kiana 源码根目录运行下面两条命令。第二条只读已安装的版本，无需模型凭据。

```bash
python -m pip install ./sdks/python
python -c "from importlib.metadata import version; print(version('kiana-sdk'))"
```

```python
from kiana_sdk import KianaClient, KianaOptions, assert_result_ok

answer = KianaClient.prompt(KianaOptions(), "总结这个仓库")
result = assert_result_ok(answer.result)
print(result.session_id, answer.text)
```

`KianaClient.connect` 返回可用作上下文管理器的会话。`query.iter_text_deltas()` 可流式读取文本，
`query.result()` 收集结果。`CapabilitiesConfig`、`PermissionOutcome` 和 `ToolDefinition` 分别用于声明权限、
处理审批和注册宿主工具。`TextBlock` 与 `ImageBlock` 支持多模态输入，`prompt_structured` 和 `run_turn`
分别提供结构化结果与聚合回合摘要。`KianaSdkError` 子类带有 `ci_exit_code`，供脚本映射配置、认证、权限、
预算、超时和取消结果。

### TypeScript SDK

`@kiana/sdk` 要求 Node.js 22 或更新版本，没有第三方运行时依赖。从 Kiana 源码根目录开始，先按锁文件安装构建工具，再打包。`npm pack` 会自动运行 `prepack`，生成 JavaScript 和类型声明。

```bash
cd sdks/typescript
npm ci
npm pack
```

切换到调用方项目目录，把下面的路径换成上一步生成的文件。第二条命令应输出 `function`，无需模型凭据。如果直接安装未经构建的源码目录，Node.js 导入时可能找不到 `dist/index.js`。

```bash
npm install /path/to/kiana/sdks/typescript/kiana-sdk-0.1.0.tgz
node --input-type=module -e 'import { KianaClient } from "@kiana/sdk"; console.log(typeof KianaClient.prompt)'
```

下面的示例使用 ES 模块。TypeScript 项目需要匹配 Node.js 版本的 `@types/node` 开发依赖。如果 `tsconfig.json` 限制了 `types`，请在列表中加入 `node`。本例已用 TypeScript 6、Node.js 22 类型声明和 `NodeNext` 模块模式检查。

```ts
import { assertResultOk, KianaClient } from "@kiana/sdk";

const answer = await KianaClient.prompt({}, "总结这个仓库");
const result = assertResultOk(answer.result);
console.log(result.session_id, answer.text);
```

`KianaClient.connect` 可创建可复用会话，`query.textDeltas()` 异步迭代器提供流式文本。权限回调、
`allowPermission` / `denyPermission` 和 `toolHandlers` 用于处理审批及宿主工具。`InputBlock` 支持文本与图像，
`promptStructured<T>` 处理 JSON Schema 约束的结果，`runTurn` 返回聚合回合摘要。`KianaSdkError` 的类型化
子类带有 `ciExitCode`，便于把运行结果接入 CI。

三语言 SDK 均以协议版本协商和类型化结果为接口边界。其 Python、TypeScript 和 Rust 源码测试覆盖模拟 CLI，
仓库 CI 还会构建 Kiana 二进制并运行真实进程端到端测试。三份包级 README 仅提供包身份、运行要求和本页入口，
API 用法与能力说明以本节为准。

SDK 使用指南按语言定位：[Rust SDK 源码](../../../crates/kiana-sdk/src/lib.rs) ·
[Python SDK](../../../sdks/python/README.md) · [TypeScript SDK](../../../sdks/typescript/README.md)

## RPC 模式（`--mode rpc`）

RPC 供编辑器插件和长生命周期脚本使用。进程保持运行，stdin 接收 JSONL 命令，stdout 写 JSONL 记录。以下为既有 RPC 接口，v3 控制面见 [协议参考](../reference/control-protocol-v3.md)。

### `kiana-rpc` 与 `kiana --mode rpc` 的区别

| 项 | `kiana --mode rpc` | `kiana-rpc` |
| --- | --- | --- |
| 入口 | 主二进制 | 可执行入口 `kiana-rpc` 或子命令 `kiana rpc` |
| 参数处理 | 按你给的参数 | 在用户参数前自动追加 `--mode rpc` |
| 进程标题 | `kiana` | `kiana-rpc`（Linux 写在 `/proc/self/comm`） |
| `--help` / `--version` | 正常 | 与 `kiana` 相同 |
| `--mode` 覆盖 | 按最后一次 `--mode` | 用户另传 `--mode text`、`--mode json` 或 `--mode acp` 会覆盖先插入的 `rpc` |
| stdout | 协议字节 | 协议字节 |
| stderr | 日志、诊断、扩展错误 | 日志、诊断、扩展错误 |

启动为 RPC 时，普通输出改道 stderr，stdout 只留给协议记录。三个入口均拒绝 `@file`。

### 协议帧

命令（客户端 → kiana，每行一个 JSON 对象）：

```json
{"type":"get_state","id":"1"}
{"type":"prompt","id":"2","message":"列出顶层目录"}
{"type":"abort","id":"3"}
```

响应（kiana → 客户端）：

```json
{"id":"1","type":"response","command":"get_state","success":true,"data":{"model":{"id":"<model-id>","provider":"<provider>","api":"<api>"},"thinkingLevel":"high","isStreaming":false,"isCompacting":false,"steeringMode":"one-at-a-time","followUpMode":"one-at-a-time","sessionId":"...","autoCompactionEnabled":true,"messageCount":0,"pendingMessageCount":0}}
{"id":"2","type":"response","command":"prompt","success":false,"error":"..."}
```

响应字段：

| 字段 | 说明 |
| --- | --- |
| `id` | 原样回带客户端发送的 `id`（任意 JSON 值）；解析错误记录没有 `id` |
| `type` | 固定为 `response` |
| `command` | 对应的命令名；解析失败时为 `parse` |
| `success` | 布尔值 |
| `data` | 成功时的数据；没有数据时省略该键；显式 `null` 会保留为 `"data":null` |
| `error` | 失败时的错误文本 |

`prompt` 的响应只表示“已受理/已排队”，`data.disposition` 为 `handled`、`queued` 或 `started`；如果触发了模型运行，输出通过随后的事件流返回，收到 `agent_settled` 表示该次运行结束。`prompt`、`steer`、`follow_up` 的 `message` 必须是字符串；`images` 原样透传。

最小示例：

```bash
printf '%s\n' '{"type":"get_state","id":"1"}' \
  | kiana --offline --no-session --mode rpc
```

用一个 Python 客户端持续交互：

```python
import json, subprocess

proc = subprocess.Popen(
    ["kiana", "--offline", "--no-session", "--mode", "rpc"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
)
proc.stdin.write(json.dumps({"type": "get_state", "id": "1"}) + "\n")
proc.stdin.flush()
print(json.loads(proc.stdout.readline()))
proc.stdin.close()          # EOF：立即关停，不等待在途命令
print("exit", proc.wait())
```

关闭 stdin 会立即触发关停，并中止在途命令；要等一次 `prompt` 完成，请先读到 `agent_settled`，再关闭 stdin。

### 命令表（36 个会话 `type`）

| 分组 | 命令 | 主要字段 |
| --- | --- | --- |
| 提示词 | `prompt` | `message`、`images?`、`streamingBehavior?` |
| 提示词 | `steer` | `message`、`images?` |
| 提示词 | `follow_up` | `message`、`images?` |
| 提示词 | `abort` | — |
| 提示词 | `clear_queue` | — |
| 会话 | `get_state` | — |
| 会话 | `get_messages` | — |
| 会话 | `get_entries` | `since?`（起始条目 id） |
| 会话 | `get_tree` | — |
| 会话 | `get_fork_messages` | — |
| 会话 | `get_last_assistant_text` | — |
| 会话 | `get_commands` | — |
| 会话 | `get_session_stats` | — |
| 会话 | `new_session` | `parentSession?` |
| 会话 | `switch_session` | `sessionPath` |
| 会话 | `fork` | `entryId` |
| 会话 | `clone` | — |
| 会话 | `set_session_name` | `name` |
| 检查点 | `list_checkpoints` | `sessionId?`、`expectedLeafId?`。列出当前分支的回退点 |
| 检查点 | `preview_checkpoint` | `entryId`、`checkpoint?`、`sessionId?`、`expectedLeafId?`。预览代码回退 |
| 检查点 | `restore_checkpoint` | `entryId`、`mode`（`code`、`conversation` 或 `both`）、`checkpoint?`、`sessionId?`、`expectedLeafId?` |
| 模型 | `set_model` | `provider`、`modelId` |
| 模型 | `cycle_model` | — |
| 模型 | `get_available_models` | — |
| 模型 | `set_thinking_level` | `level` |
| 模型 | `cycle_thinking_level` | — |
| 模型 | `get_available_thinking_levels` | — |
| 队列与设置 | `set_steering_mode` | `mode`：`all` / `one-at-a-time` |
| 队列与设置 | `set_follow_up_mode` | `mode`：`all` / `one-at-a-time` |
| 队列与设置 | `set_auto_compaction` | `enabled` |
| 队列与设置 | `set_auto_retry` | `enabled` |
| 队列与设置 | `compact` | `customInstructions?` |
| 执行与导出 | `bash` | `command`、`excludeFromContext?` |
| 执行与导出 | `abort_bash` | — |
| 执行与导出 | `abort_retry` | — |
| 执行与导出 | `export_html` | `outputPath?` |

所有命令都可以带 `id`。并发发送多条命令时按响应中的 `id` 匹配。代码回退应把列表响应中的会话、分支和快照值带回，详见[检查点使用顺序](sessions.md#json-lines-rpc)。

原生 Work 宿主专用的派工审批命令单独处理。

### 事件与扩展 UI

- RPC 的 stdout 同时包含 `response` 与会话事件；会话事件与 `--mode json` 的 `AgentSessionEvent` 相同，客户端必须按 `type` 区分。
- RPC 模式下扩展拥有 UI：kiana 会写出 `extension_ui_request`（`method` 为 `select`、`confirm`、`input`、`editor`、`notify`、`setStatus`、`setWidget`、`setTitle`、`set_editor_text`），客户端用 `{"type":"extension_ui_response","id":"..."}` 回传，并按请求携带 `value`、`confirmed` 或 `cancelled` 字段。print/json 模式没有 UI，扩展的交互请求会失败或退化为空。
- 无法解析的行会得到 `command:"parse"` 的错误响应；未知命令返回 `success:false` 与 `Unknown command: <name>`，进程继续运行。

### 关停与退出码

| 触发 | 退出码 | 说明 |
| --- | --- | --- |
| stdin EOF | `0` | 立即关停，中止在途命令 |
| 扩展 `shutdownHandler` | `0` | 延迟到 `agent_settled` 或当前命令处理完之后 |
| `SIGTERM` | `143` | 不等待输出队列冲刷 |
| `SIGHUP` | `129` | 会冲刷输出队列 |
| 启动/参数错误 | `1` | 在进入 RPC 循环之前退出 |

## 限制与排查

- 工具需要审批时，使用外部回调或 `--yes` 处理 `Ask`。无回调、UI 或自动批准时，print/json 模式会把操作摘要、原因、不要重试的说明和可照抄的 `--allow` 参数（规则本身不够时指向 `--yes`）交给模型；`permission_denied` 事件的 `reason` 仍以 `No interactive UI is available to approve this action.` 结尾。无人值守时 `AskUserQuestion` 不提供给模型，系统提示会说明按最合理默认继续并在最终回复末尾列 `我替你决定了什么`。[外部权限回调](#外部权限回调)
- **非交互模式需要可用模型**。解析不到模型时会在执行 prompt 前以 `1` 退出。若 `models.json` 写坏，stderr 先给出坏文件路径与行列（`Failed to parse models.json:` 或 `Invalid models.json schema:`），再提示 `No models available. Fix models.json and retry.`，不会引导登录。
- **`--mode text` 不等于 `--print`**。脚本里请显式使用 `-p`，或保证 stdin/stdout 不是 TTY。
- **`--help` / `--list-models` 与 `--print` 或 `--mode` 同用时**，stdout 已被协议占用，帮助文本会写到 stderr，stdout 为空。需要干净帮助请单独运行 `kiana --help`。
- **文本模式只输出最后一条 assistant 消息**。中间的工具调用、思考块、前几轮消息都不会出现在 stdout。
- **RPC 模式不接受 `@file`**，且 stdin 是命令通道，管道内容不会作为提示词。
- 信号退出码覆盖 Unix 的 `SIGINT` / `SIGTERM` / `SIGHUP`。信号到来或交互界面关闭窗口时，前台命令及其子进程会先被停止；Linux 上 Kiana 被 `kill -9` 时命令也随父进程退出一起结束，macOS 通过 shell 轮询父进程后结束整个命令进程组（约 0.1 秒）。MCP 服务器和语言服务器在 Linux 上同样随 Kiana 退出一起结束；macOS/Windows 依赖正常关闭时清理，Windows 没有父进程退出信号。后台任务和常驻终端里的命令不受影响：Linux 和 macOS 上普通 `kiana` 默认在常驻终端里运行，关掉窗口或 SSH 断线后任务继续，重开同一目录的 `kiana` 按 Enter 接上；设 `KIANA_KEEP_ALIVE=0` 时按上面的信号行为停止命令并记中断。Windows 没有常驻终端，关掉窗口会停止任务。当前验证平台是 Linux x86_64。
- `--mode` 非法时输出 `Error: Invalid mode "<value>". Valid values: text, json, rpc, acp`。缺值时输出 `Error: --mode requires text, json, rpc, or acp`。两者都退出 `1`。

### 项目信任

- **无头模式没有交互 UI**。需要信任的项目在没有命令行覆盖、扩展决定或已保存决定时，`defaultProjectTrust` 的默认值 `ask` 会按不受信处理。
- 未受信项目的下列**告警只写一次 stderr**，包括 `--mode json` 和 `--mode rpc`。stdout 与退出码均不受影响，正常完成时仍退出 `0`。

  ```text
  Warning: This project is not trusted. Project resources (including .kiana settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to trust it for this run, or /trust in interactive mode to save a decision.
  ```

  这是 CLI 当前输出的原始告警文本。在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源。无头模式可以用 `--approve` 信任本次运行。普通交互启动可用项目信任选择器保存决定。

- `--approve` **信任项目**，`--no-approve` **强制忽略项目资源**。两者只影响本次运行，都不写 `trust.json`。
- **未受信时忽略项目资源**，包括项目 `.kiana` 设置（含 `settings.local.json`）、agents、hooks、MCP、扩展、技能（含项目级 `.agents/skills`）、提示词、主题、`SYSTEM.md`、`APPEND_SYSTEM.md`，以及项目目录和祖先目录的指令文件。
- 项目没有[需要信任的资源](settings.md#什么会让项目需要信任)时**跳过告警**。`--help` 和 `--list-models` 也不会输出这条告警。

## 相关页面

- [CLI 参考](cli.md)：全部 flag、子命令、环境变量和通用退出码。
- [快速开始](getting-started.md)：安装、首次认证与第一次运行。
- [权限与审批](permissions.md)：`--allow` / `--deny` / `--permission-mode` 的规则语法。
- [交互模式（TUI）](interactive-mode.md)：交互界面、斜杠命令与快捷键。
- [Daemon 事件服务](daemon.md)：把会话事件暴露给其它进程。
