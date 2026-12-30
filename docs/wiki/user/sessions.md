# 会话、分支与恢复

这里介绍会话保存、分支、恢复和上下文压缩。下表列出了当前 Agent 终端的操作入口。

> 版本说明：`kiana --version` 输出 workspace 包版本，该值在编译期取自
> `CARGO_PKG_VERSION`。当前只在 Linux x86_64 上验证；macOS/Windows 行为未实测。

用 `kiana sessions list` 查看当前项目会话。标题保留中文和表情符号，换行、制表符等控制字符在表格里会转义。需要原文时用 `kiana sessions list --json`。

## 快速开始

```bash
kiana                          # 新建会话
kiana -c "上次改到哪了？"       # 继续当前目录最近的会话
kiana -r                       # 打开会话选择器
kiana --session-id refactor    # 用固定 ID 新建/打开项目会话
kiana --session ~/.kiana/agent/sessions/--home-me-proj--/2026-11-08T10-00-00-000Z_0194f0e2-....jsonl
kiana --fork 0194f0e2 --name "另一条思路"   # 复制会话后再改
kiana --no-session -p "临时问一句"          # 不保存到磁盘
```

在 [Agent 终端](interactive-mode.md)里，按 `Ctrl+G` 或输入 `/resume`，可以按名称、首条消息或会话编号筛选当前项目的会话。选中后按 `Enter` 恢复。用 `Ctrl+N` 或 `/new` 新建，新会话沿用当前权限档位（「跳过权限检查」除外）并在第一行说明。需要从某次提问重新开始时，输入 `/fork` 选出问题，在新分支里编辑原文，再按 `Enter` 发送。分支保留该提问之前的对话，磁盘文件保持当前状态。

会话列表用会话名或首条消息生成短标题（无名称时取首条消息前 28 个字符，超出加 `…`），副行显示最近修改的相对时间和模型，不再显示短编号；筛选仍匹配名称、首条消息和会话编号。宽屏时选中项右侧显示最近最多 3 句用户或助手消息（每句最多 36 个字符），窄屏只显示列表。读取不到信息时会显示「未命名会话」「模型未知」或「无最近消息」。先用方向键选中会话，再按 `r` 重命名；也可按 `Ctrl+R`。列表有筛选文字时，`r` 仍可作为搜索输入。

退出原生终端后，已保存会话通常会显示 `继续这次会话：kiana -c`；同目录有多个会话时会给出带会话编号的 `kiana --session` 命令。临时会话不会保存。默认不把对话写入终端滚动历史；可在设置中启用 [`ui.exit_transcript`](settings.md#ui)，退出时输出本次对话的文字。

Kiana IDE 的对话面板也提供新对话、历史列表、标签切换、分支和压缩入口，见 [Kiana IDE](kiana-ide.md#多个对话历史和标签)。

这些操作用于持久会话。任务运行中可以浏览列表，切换前请等当前任务或审批结束。切回原会话时可以取回在本终端保留的草稿、待发送图片和已暂停的队列。退出后这些未发送的内容会丢失。个人管家工作台用 `Ctrl+G` 打开对话列表，用 `F9` 或 `/next` 定位待处理交付。

### Agent 终端常用操作

| 命令 | 用途 |
| --- | --- |
| `/fork` | 选择之前的提问并在新分支中编辑 |
| `/resume`、`/new` | 恢复已有会话，或新建会话。被另一个窗口使用的会话以只读跟随打开 |
| `/takeover` | 接手当前只读跟随的会话；等待原窗口活动结束后原窗口转为只读 |
| `/diff [path]` | 查看 Git 工作区改动 |
| `/compact [指令]` | 停止当前回合后压缩上下文。可以指定优先保留的内容 |
| `/undo` | 逐轮撤销对话和当前项目内可恢复的代码。只有对话可退时，先确认 |
| `/redo` | 撤回上一次仍可恢复的撤销 |
| `/checkpoint` 或 `/rewind` | 选择回合、预览受影响文件并选择恢复范围。空输入框下连按两次 `Esc` 也可打开 |
| `/rename 名称`、`/status` | 修改标题、查看会话信息和统计（含 Kiana 自身耗时和空闲 CPU） |

`/name` 是 `/rename` 的别名，`/session` 和 `/status` 显示同一份会话概览。`/tree` 在当前会话内切换分支，独立复制用命令行 `--fork`。`/export` 在本地新建 HTML 或 JSONL 文件。更多操作见[交互模式](interactive-mode.md)。

## 会话存放在哪里

`<agentDir>` 默认是 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖。

默认目录结构：

```text
<agentDir>/sessions/--<cwd 去掉开头 / 或 \，再把 / \ : 换成 -->/
    <ISO 时间戳，: 和 . 换成 -->_<session-id>.jsonl
```

例如 cwd 为 `/home/me/proj`：

```text
~/.kiana/agent/sessions/--home-me-proj--/2026-11-08T10-00-00-000Z_0194f0e2-....jsonl
```

会话目录优先级（从高到低）：

```text
--session-dir > KIANA_CODING_AGENT_SESSION_DIR > settings.sessionDir > 默认 <agentDir>/sessions
```

| 项 | 说明 |
| --- | --- |
| `--session-dir <dir>` | 本次运行覆盖会话存储目录，同时影响查找 |
| `KIANA_CODING_AGENT_SESSION_DIR` | 环境变量覆盖；空串按未设置处理 |
| `settings.sessionDir` | 用户/项目 settings 中的目录 |
| 默认目录 | 按 cwd 编码目录名。目录名可能碰撞，列出或继续当前项目的会话时还会核对 header 里的 cwd |

补充：

- 持久化会话通常在首条 user/assistant 消息落盘时创建 `.jsonl`。先创建 Work 时，Kiana 会先持久化所属会话，便于下次继续。仅打开界面不会留下会话文件。
- 会话文件是 append-only 的 JSONL。第一行是 header，其余每行一个条目。
- Windows 选择分支时仅替换单硬链接、与临时文件的所有者、组、DACL、完整性标签、资源属性及中心策略范围一致的普通会话文件；无法核实或权限不一致时保留原文件并报错。审计 SACL 不在该检查范围内，替换后可能随目录继承而变化。
- header 形如 `{"type":"session","version":3,"id":"...","timestamp":"...","cwd":"..."}`。新建的同名会话可通过额外的 `workStorageId` 区分 Work 存储，旧会话沿用原有目录。
  fork 出来的会话额外带 `parentSession`。
- 恢复未带 `workStorageId` 的旧版自定义会话时，CLI 会核对默认会话目录、本次配置的会话目录和显式所选文件的同级目录。自动生成的 UUIDv7 或 UUIDv4 格式 ID 跳过此检查。
- 如果不同项目的旧会话共用一个自定义 ID，旧 Work 账本无法区分归属。CLI 会显示 `Ambiguous legacy Work owner`，允许继续聊天，停用该会话的 Work 和验收记录。可新建会话继续使用 Work。`kiana work` 即使指定会话文件也会拒绝读取冲突账本并返回退出码 6，`work list --all --json` 会将它列入 `skipped`，原因为 `ambiguous_legacy_owner`。原账本保持不变。
- 条目用 `id` 与 `parentId` 组成树；`message`、`model_change`、`thinking_level_change`、`compaction`、
  `branch_summary`、`custom`、`custom_message`、`label`、`session_info`、`usage`、`context_edit` 等类型
  都可能出现。`session_info` 的最新一条决定会话显示名。
- 打开 v1/v2 旧会话时会在加载阶段自动迁移到 v3，并重写原文件。重写**之前**会把原文件复制为
  同目录的 `<会话文件名>.bak-<UTC 时间戳>`（时间戳里的 `:`/`.` 换成 `-`，例如
  `2026-11-08T10-00-00-000Z_0194f0e2-....jsonl.bak-2026-11-13T08-30-00-123Z`）；同名备份已存在
  时追加 `-1`、`-2` 序号。每个会话只保留最近 5 个由本机制生成的 `.bak-*` 备份，更旧的会自动
  删除（不会碰其它文件）。备份失败会**中止迁移并报错**，原文件保持未迁移状态。
- 会话文件损坏时不要手工编辑；先用体检/修复 API 确认问题与修复方案，见
  [troubleshooting](troubleshooting.md#会话文件损坏)。
- 会话列表通过扫描目录下的 `.jsonl` 并读取 header 得到；没有合法 header 的文件不会被当成会话。

## PDF 资料记录

在持久化会话里读取 PDF 时，会在会话文件同目录生成 `<会话文件名>.pdf-reads.jsonl`（例如 `2026-11-08T10-00-00-000Z_0194f0e2-....pdf-reads.jsonl`），和会话 JSONL 分开存放，不修改会话内容或原 PDF。

- 每行一条由 `kiana-json` 写出的 JSON 记录，包含会话 ID、PDF 路径、文件版本指纹（`hash`/`size`/`mtimeMs`/`pages`）、当次页数设置、逐页状态（`rendered`/`not_selected`/`over_budget`/`failed`）、失败原因、截断标记和文字片段（`id` 形如 `p3-2`、`page`、`kind`、`text`，`loc` 暂留空）。片段只保存页内可回溯的行锚点，不保存整本 PDF；扫描页/图片页只记页码和图片摘要，不提取文字。
- 文件版本按内容指纹、大小和修改时间判断。文件换版后，旧版本记录会标记 `stale` 并保留，不会套用到新版本页面上；模型侧摘要会提示旧引用失效、需要重新读取。重新读取同一版本会合并已有页和片段，片段编号保持稳定。
- 资料记录是会话的附属文件，建议随会话一起保留或清理。需要清除时可用 `kiana_tools::read::clear_pdf_records(session_file, Some(pdf_path))` 清除单个 PDF，或传 `None` 清空整个会话的资料记录；清除只重写资料记录文件，不删除或修改原 PDF。
- 文件权限为 `0600`（仅当前用户可读写），内容只包含 PDF 路径、页码、状态和页内文字片段，不含整份文件。当前版本不会自动随会话删除联动清理，删除会话时请一并处理同名的 `.pdf-reads.jsonl` 及 `.lock` 文件。

## 用 CLI 选择会话

| Flag | 取值 | 行为 |
| --- | --- | --- |
| `--continue`, `-c` | 无 | 打开会话目录中属于当前 cwd 且 mtime 最新的会话。没有匹配项则新建。最近的会话正被另一个窗口使用时先说明，再让用户选择打开它（只看）还是上一个对话 |
| `--resume`, `-r` | 无 | 打开会话选择器；取消时打印 `No session selected` 并以 `0` 退出。stdout 不是终端时改为输出当前项目的会话文字清单（`ID`、`TITLE`、`UPDATED`、`MESSAGES`），并提示用 `kiana --session <id>` 打开 |
| `--session <path 或 id>` | 会话文件路径或部分 UUID | 按下面“解析顺序”打开；被另一个窗口占用时进入接手选择器 |
| `--session-id <id>` | 精确的项目会话 ID | 已存在则打开（被占用时进入接手选择器）；不存在则警告后按该 ID 新建 |
| `--fork <path 或 id>` | 会话文件路径或部分 UUID | 复制源会话为新会话 |
| `--session-dir <dir>` | 目录 | 覆盖本次运行的会话目录 |
| `--no-session` | 无 | 会话只存在内存中，不写盘 |
| `--name`, `-n <name>` | 名称 | 设置会话显示名；空白值报错 |
| `--export <file> [output]` | 输入会话文件；可选输出 | 导出 HTML 后退出，详见“导出、导入与分享” |

互斥与冲突（启动前报错，退出码 `1`）：

- `--fork` 不能与 `--session`、`--continue`、`--resume`、`--no-session` 同时使用。
- `--session-id` 不能与 `--session`、`--continue`、`--resume` 同时使用。
- `--fork` 与 `--session-id` 可以同时使用；但当前项目已存在同 ID 会话时，报
  `Session already exists with id '<id>'`。

### `--session` 的解析顺序

1. 参数含 `/` 或 `\`，或以 `.jsonl` 结尾：按文件路径处理，相对路径相对当前 cwd 解析。
   文件不存在时按该路径新建会话，首条对话消息或首次创建持久化 Work 时才落盘。已有文件格式非法时会报错。
2. 当前项目会话中精确命中 ID。
3. 当前项目会话中第一个 ID 前缀匹配。
4. 全部会话中先精确、再前缀匹配。
5. 都不命中：报 `No session found matching '<参数>'`，退出码 `1`。

第 4 步命中另一个项目的会话时，会打印：

```text
Session found in different project: <会话记录的 cwd>
Fork this session into current directory? [y/N]
```

回答 `y`/`yes` 会把它 fork 到当前项目；回答否打印 `Aborted.` 并以 `0` 退出；stdin 提前结束（EOF）
时不打印 `Aborted.`，直接以 `0` 退出。

### `--session-id`

合法 ID 等价于正则 `^[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?$`：首尾必须是 ASCII 字母或数字，
中间只允许字母、数字、`-`、`_`、`.`。非 ASCII 字符会被拒绝。

- 当前项目已有同 ID 会话：直接打开（`--fork` 除外，见上）。
- 没有：打印 `Warning: No project session found with id '<id>'; creating a new session with that id.`，
  然后按该 ID 新建。

### `--fork`

从源会话复制出新会话：

- 新 header 的 `cwd` 是当前 cwd，`parentSession` 指向解析后的源文件路径。
- 源文件中除 header 外的**全部条目**原样复制（保留 id/parentId 与未知字段）；不是只复制当前分支。
- 新会话 ID 由 UUIDv7 生成；给了 `--session-id` 时用指定值。
- 源文件必须存在且至少有一个合法 header；否则报错退出 `1`。

### `--no-session` 与 `--name`

- `--no-session` 的会话 `File:` 显示为 `In-memory`；`/session` 能看到 ID 与统计，但退出即丢失。
  内存会话调用 `/export` 会失败（没有会话文件）。
- `--name` 先做 JS `trim`；只有空白时输出 `Error: --name requires a non-empty value` 并退出 `1`。
  名称以 `session_info` 条目写入会话，最新一条生效。`--name` 会把下一个 token 当作值消费，即使它以
  `-` 开头。

## 同一个会话在多个窗口打开

同一个会话文件同一时刻只有一个窗口能发送消息和提交审批。在第二个窗口打开正在使用的会话时，不会报错退出，而是以**只读跟随**方式打开：

- 输入框上方显示「正在另一个窗口使用 · 只读跟随 · 输入 /takeover 接手」。将提示移到窗口顶部仍在**计划中**（#260，最后核对 2026-12-31）。
- 终端每 250 毫秒核对一次。只读窗口空闲时，另一个窗口新写入的消息和工具结果会在 1 秒内出现。运行、压缩或切换分支期间，窗口会等当前操作结束后再刷新。
- 只读窗口可以浏览、滚动、切换分支查看和导出，但不能发送消息、审批、改名、压缩、撤销、执行 `!` 命令或编辑计划；这些操作会提示先接手。切换分支只改变本窗口选择，不写入会话文件。
- 输入 `/takeover`（或从命令菜单选择「接手当前只读跟随的会话」）请求接手。原窗口有活动运行时保留写权；活动结束且选择仍匹配后释放租约并转为只读。租约等待最多 5 秒，认证检查时间另计；如果交接结果不确定，先检查两个窗口的状态再继续。
- 原窗口退出或被强制结束后，占用自动解除，不需要手工删除锁文件；另一个窗口在 5 秒内即可接手。

`/resume`、`Ctrl+G` 或会话列表切换到正被另一个窗口使用的会话时，同样进入只读跟随并显示中文说明。**在做**（#1126，最后核对 2026-12-29）：旧格式首次打开先独占写权，再备份升级；真实占用仍显示选择或非交互错误。

CLI 的 `--session`、`--session-id`、`--continue` 遇到占用时：

- 交互终端会先说明「这个会话正在另一个窗口使用」，再提供「在这里接手」「从这里另开一份」「继续只看」「取消」；`--continue` 则先说明最近的对话被占用，让用户选择「打开这个对话（只看）」「打开上一个对话」或「取消」。
- 非交互终端（例如管道或脚本）不猜测，直接输出中文说明和下一步，退出码为 `1`，不再出现英文 `Session file is busy` 或会话文件路径。

旧版 RPC 的 `switch_session` 成功进入只读跟随时返回 `success: true` 和 `data: {"cancelled": false, "readOnly": true}`。成功切到可写会话时仍返回 `data: {"cancelled": false}`，扩展取消时仍返回 `data: {"cancelled": true}`。旧服务端也可能省略 `readOnly`，客户端可把 `true` 用作只读提示，省略时无法从该字段确认写权。Rust 的旧版 RPC 客户端可用 `RpcClient::switch_session_with_access` 读取该字段。

只读打开 v1/v2 旧会话时不会重写原文件，迁移只在内存中进行；真正接手并写入时才按上文备份原文件并迁移到 v3。CLI 普通打开旧会话时先独占写租约，再迁移；已被其他写者占用时不会迁移。终端和编辑器打开的是同一个会话文件时使用同一套写租约和只读跟随规则。

## 会话树、分支与摘要

JSONL 里的条目本身就是一棵树：每次追加都以当前 leaf 为 `parentId`，然后把 leaf 移到新条目。交互界面
可以在这棵树上切换。

### `/tree` 与分支选择

在持久化的 Agent 会话里输入 `/tree`，按最近提问的顺序浏览当前和其他分支。输入关键词过滤，按 `Enter` 切回所选问题之前，并把原问题放回编辑器。切换前请先处理待发送的内容和审批。分支只改变模型看到的对话，项目文件保持原状。

| 操作 | 结果 |
| --- | --- |
| `/tree` | 在同一个会话文件内切换分支 |
| `/fork` | 从选中的问题之前创建独立会话，原问题可以重新编辑 |
| `/resume` | 恢复当前目录的其他已保存会话 |
| `/new` | 新建空会话 |
| `kiana --fork 编号` | 从命令行复制指定会话 |

`/tree` 切换分支或 `/undo`、`/rewind` 回退对话成功后，所选位置立即保存。即使退出前没有再发消息，`kiana -c`、`kiana -r` 和 `/resume` 也会接着所选分支，下一次发给模型的上下文只包含该分支的内容。旧会话仍可打开，其他分支可通过 `/tree` 找回。

Unix 上，原子保存分支选择需要私有会话文件。共享权限、多个硬链接或替换会改变属主与属组时会拒绝保存。Windows 上，分支保存适用于 Kiana 创建、采用会话目录继承权限且只有一个硬链接的会话文件。

### `/diff [path]`

`/diff` 以当前 `HEAD` 为基线，列出整个 Git 工作区的文件改动、增删行数和逐文件差异。
它也会列出会话开始前已有的未提交改动。会话期间已提交的内容已计入新的 `HEAD`。
仓库尚无首次提交时，Kiana 使用仓库对象格式对应的空树，SHA-1 和 SHA-256 仓库均可查看
首次提交前的改动。要只看某个路径，例如当前目录下的 `src/`，可输入 `/diff src/`。

## 上下文压缩

对话接近模型窗口时，自动压缩会把较早的内容整理成摘要，并保留近期对话。内置压缩会从最新一条开始单独保留最多三条可见的用户原话：最新一条用户消息无论多长、预算多小都无条件原样保留，第 2、3 条在 `keepRecentTokens` 预算内保留；更早或超出预算的用户消息进入摘要。已经压缩过的会话如果只有少量新内容，系统会跳过无法有效节省空间的重复压缩。摘要通常由模型生成，会消耗 token。压缩记录会写入会话，无法通过命令撤销。

每次发送请求前，Kiana 还会估算输入占用的 token 并预留输出空间。剩余回答空间低于最低值（窗口的八分之一，最高 4096 token；模型输出上限更小时以模型为准）时，会先自动压缩再发送，避免先发一个只能输出几个 token 的请求再重试。如果压缩后仍放不下，或自动压缩已关闭，请求不会发出，界面会说明窗口大小、输入里系统提示词、工具说明和历史消息各占多少、还剩多少回答空间，以及最低需要多少。系统提示词和工具说明占掉小窗口一半以上时，提示会建议减少启用的工具（例如精简模式）；否则可换更大窗口的模型、新开会话，或在开启自动压缩后重试。

[压缩后的撤销指令回放](../reference/compaction-replay.md)列出了近期原话的可见范围、Work 排队与追加的区别，以及摘要和后续行动的独立检查方式。

压缩后，Kiana 会先检查加上可选恢复资料能否留足最低回答空间。如果空间不足，本次请求省去这份附件，保留已有消息。发送前仍会检查完整请求。

### 要求清单与更正

每个 Agent 会话另存一份只追加的要求清单，记录时间、来源和原文。来源分为用户（交互或 RPC 输入）、定时任务和系统（扩展、后台通知、结构化提醒等）；定时任务和系统轮次单独标记，不算当前生效的用户要求。更正要求时追加一条带 `corrects` 的新记录，指向被更正的旧条目，旧条目不会被删除，后续核对以新条目为准。

用户整条粘贴的清单格式原文保留在历史和模型请求中。每次请求从会话投影的新副本构造内部快照，不按文本判断用户消息是否为快照。

排队的 steering 和 follow-up 用户消息各自在正文写入会话后立即记录要求，保留原来源。投递前编辑过的消息记录编辑后的原文。单条取回或全部取回的待发消息从队列移除。新版只把实际投递的排队消息纳入清单和压缩快照。历史会话已保存的要求继续保留。

收到挂起问题的迟答时，如果当前回合正在启动或收尾，会等到能投递时再核对会话分支。与默认答案不同的答复可补充到可接收的回合，也可开启新回合。只追加的自定义消息会在仍可冲刷的回合内保存，或在回合收尾后直接写入会话。

上下文压缩不会把清单摘要掉。每次压缩后在摘要后附上截至压缩时的清单快照；压缩之后有更正时，在更正前一条消息之后附上截至该次更正的清单。快照只进入请求，不写回会话消息。完成前按当前生效的用户要求逐条核对。

```text
/requirements
/requirements --json
/requirements correct <id> <新要求原文>
```

`/requirements` 列出当前生效的用户要求和历史/系统记录，`--json` 输出带 `schemaVersion`、`entries` 和 `activeUserRequirementIds` 的结果。查看在流式回答或压缩进行中也可用，更正需要会话空闲。命令在本地处理，不进入模型请求。Work 和 PM 会话不记录要求清单。实现见 [`requirements.rs`](../../../crates/kiana-session/src/requirements.rs)。

### 找回已归档内容

压缩历史或裁剪工具输出时，Kiana 会尽量把移出的原文保存在本机会话归档里。占位符中的 `artifact://…` 是归档编号，`source` 表示来源。可以直接要求管家用编号核对某个细节。

- PM 用 `peek_artifact` 取回片段，`receipt_id` 填完整编号。`offset` 从 0 开始，`limit` 最多 4096，单位都是 UTF-8 字节。中文片段要从字符边界开始。
- Agent 和有 `read` 权限的执行者可以把编号作为 `path` 读取。`offset` 从第 1 行开始，`limit` 是行数。
- `/context` 显示当前范围的归档数量和估计 token 总量。`/context all` 列出每份的来源、编号和估计值。原文放在请求之外，取回片段按普通工具结果计入预算，之后也可能再次被压缩。

编号只在所属会话、Work 或执行者范围内有效。保存前会过滤可能的密钥。临时会话、未成功保存的内容或已丢失的文件可能无法取回。换机前请核对[备份范围](backup.md#选择会话内容)。

### 查看和调整自动压缩

默认开启自动压缩，轮末触发线按当前模型窗口的 80% 计算。也可以在终端中查看状态、开关或设置触发线。

```text
/autocompact
/autocompact off
/autocompact on
/autocompact 80%
/autocompact 24000
/autocompact 500k
```

`/autocompact` 和 `/autocompact status` 显示当前状态和模型的有效阈值。百分比可填写 1% 到 90%，数字表示 token 数，也支持 `k` 后缀。实际阈值最高为模型窗口的 90%。设置数字或百分比会同时开启自动压缩。也可在 `/settings` 中切换「上下文 · 自动压缩」。这些操作保存到用户设置，较高优先级的配置可能覆盖它们。

未设置近期保留量时，按当前模型窗口的四分之一计算，最多保留 20,000 token。模型窗口未知时使用配置回退值。

显式 `compaction.trigger` 优先确定触发线。没有设置触发线时，显式 `reserveTokens` 设定预留空间，触发线仍受 90% 上限保护。`keepRecentTokens` 的模型专属设置优先于普通设置，未显式设置时才使用窗口比例。模型专属 `reserveTokens` 同样优先于普通值，配置键使用精确的 `provider/model-id`。设置层的完整顺序见[配置与设置](settings.md#设置文件与优先级)。

### 手动压缩和查看摘要

```text
/compact
/compact 重点保留 API 变更和未完成的测试
```

关闭自动压缩后仍可手动执行 `/compact`。如果当前回合正在运行，手动压缩会先停止该回合并暂停排队消息。附加文字会作为摘要要求。压缩进行中可按 `Esc` 取消。

对话中会显示「正在压缩上下文」和「已压缩」。完成行可点击展开摘要，也可用 `Ctrl+↑` 或 `Ctrl+↓` 选中后按 `Enter`。多次压缩后界面会建议新开会话，以免遗漏细节。

若提示可压缩内容太少，可继续对话后再试。如果上下文已经快满，先缩短输入或换更大窗口的模型。如果摘要请求超出窗口，可新建会话，并手动提供需要延续的目标和关键信息。

### 压缩设置

| 键 | 类型 | 作用 |
| --- | --- | --- |
| `compaction.enabled` | bool | 自动压缩开关，默认开启 |
| `compaction.trigger` | string | 触发线，可用百分比或 token 数 |
| `compaction.reserveTokens` | number | 显式指定时影响无触发线配置的压缩时机 |
| `compaction.keepRecentTokens` | number | 显式指定近期保留量 |
| `compaction.modelOverrides` | record | 按模型覆盖 `reserveTokens` 和 `keepRecentTokens` |


## 工具输出存档

有磁盘会话存储的 Agent 会在工具结果进入会话时检查文本大小。默认上限是 `tools.outputTokenLimit` 的 8,000 个估算 token。超过上限时，历史保留开头和结尾的预览、总行数以及 `artifact://` 引用，每次截取发生在结果进入历史之前。后续上下文压缩仍会单独处理历史。预览最多取开头和结尾各 40 行，实际内容还受 token 预算约束。没有超限的输出仍可能受该工具自己的输出限制影响。

例如可在用户设置中调整上限。更改后重新启动会话，让工具按新设置装配。

```json
{
  "tools": { "outputTokenLimit": 16000 }
}
```

这些存档属于产生它们的会话和当前对话范围，包括工作目录及 Work 焦点。切换到其他会话或工作范围后不能用同一个引用读取。临时或内存会话没有这项持久存档。Work 中 PM 的输出预算另有处理，不应假定与 Agent 完全相同。

### 查看和按行取回

终端工具行会显示「完整输出已存档」和行数。点击工具行可展开内容，也可用 `Ctrl+↑` 或 `Ctrl+↓` 选中工具行后按 `Enter`。展开后用 `[` 和 `]` 翻页。查看页面只影响本机显示，不会把整份存档重新放进模型上下文。

模型需要查看某段时，可要求它用内置 `read` 工具取回。下面是工具调用参数示例，引用编号应替换为实际显示的完整编号。

```json
{"path":"artifact://o实际范围-实际编号","offset":2000,"limit":100}
```

`offset` 从第 1 行开始，`limit` 默认 200 行，最多 2,000 行。两者都须为正整数。单次工具读取最多返回 50 KiB。结果会提示后续行号，下一次读取作为新的工具结果追加，不会修改之前的历史。

存档前会对已识别的密钥格式做脱敏，界面会标出「已脱敏」。取回的是脱敏后的文本，不能从存档恢复被隐藏的值。脱敏依赖已知模式，不能保证识别所有敏感信息，分享前仍需核对。

单行超过读取字节上限时，只返回该行可容纳的前半部分。按行翻页会跳到下一行，不能用行号取回该长行剩余部分。终端查看每页最多读取 5,000 行和 512 KiB，同样有这个限制。可让工具重新输出较小范围或先把长行拆开。shell 输出单行超过 16 MiB 时流式存档可能失败，界面会保留已有的截断提示，请缩小输出范围重试。

## 自动重试

模型请求遇到可重试错误时，kiana 会自动退避重试；状态指示器显示中文进度（如
`上游限流，正在第 2 次重试，约 4 秒后再请求`、`连接断开，正在重试第 2 次，约 4 秒后再请求`），默认按 `Esc` 可取消。断线重试只保留一份半截回答，新内容在原处继续更新；余额不足、额度用完、模型下线等不会重试，而是直接建议充值或换模型。连续 20 秒没有新内容时界面提示「已经 20 秒没有新内容」，可继续等、停止后重试或换模型，不会自动中断请求。

| 键 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `retry.enabled` | bool | `true` | 总开关 |
| `retry.maxRetries` | number | `3` | 最多自动重试次数 |
| `retry.baseDelayMs` | number | `2000` | 指数退避基数 |
| `retry.maxAgentDelayMs` | number | `60000` | 单次退避上限 |
| `retry.provider.timeoutMs` | number | — | provider 请求超时 |
| `retry.provider.maxRetries` | number | — | provider 适配器内部重试次数 |
| `retry.provider.maxRetryDelayMs` | number | `60000` | provider 内部重试延迟上限 |

第 n 次重试的等待时间约为 `baseDelayMs * 2^(n-1)`，再被 `maxAgentDelayMs` 截断。上下文溢出不走这条
路径，而是先走上面的一次压缩重试；被取消的重试会显示 `Aborted after <n> retry attempt(s)`。

## 连续性（continuity）：执行所有权、checkpoint 与后台任务

本地交互模式和 `--serve` 默认启用检查点、后台任务、Work 和验收。执行所有权需要显式启用。
临时会话、远程工作区、帮助与列出模型时不应用这组默认值。其他无头模式和 SDK（包括 `-p`）
默认关闭 continuity，后台任务仍需显式开启。显式配置优先于这些默认值，例如 `continuity: false`
或 `continuity.background: false` 仍会关闭对应能力。

- 执行所有权：同一会话同一时间只允许一个存活进程执行。
- 私有 git checkpoint：在写文件的工具执行前备份工作区。
- 后台任务：`bash` 工具可以 `background=true`，前台命令到达超时后也会转后台继续跑；
  模型可用 `background_task` / `cancel_background_task` 查看、等待和停止本会话的任务。
- 验收记录（acceptance）：记录工具执行回执，供验收 criteria 使用。

启用方式（任选一种）：

```json
{ "continuity": true }
```

```json
{
  "continuity": {
    "enabled": true,
    "dir": "/custom/state",
    "execution": true,
    "checkpoints": true,
    "background": true,
    "work": true,
    "acceptance": true
  }
}
```

```json
{ "continuity": { "enabled": false, "checkpoints": true } }
```

总开关只决定**未显式设置的分项**的默认值：总开关开启时五个分项默认全开（`continuity: true`
与上面的完整对象等价）。显式关闭总开关时各分项默认全关，整个设置缺省时使用启动模式的默认值。
对象里显式写出的分项值优先于默认值，
所以 `{ "enabled": false, "checkpoints": true }` 只开启 checkpoint，其余分项保持关闭。
向后兼容：对象缺省 `enabled` 仍视为整体启用，`{ "continuity": { "checkpoints": false } }`
只关闭 checkpoint，其它分项保持开启。

环境变量同理：`KIANA_CONTINUITY` 只提供默认值（`1`/`0`）；`KIANA_CONTINUITY_EXECUTION`、
`KIANA_CONTINUITY_CHECKPOINTS`、`KIANA_CONTINUITY_BACKGROUND`、`KIANA_CONTINUITY_WORK`、
`KIANA_CONTINUITY_ACCEPTANCE` 是显式分项开关，真值语义与其它开关一致
（`1`/`true`/`yes`/`on` 为真，其余为假）。

- `KIANA_CONTINUITY=1` 加 `KIANA_CONTINUITY_CHECKPOINTS=0`：只关闭 checkpoint；
- 总开关未设置或为 `0`，`KIANA_CONTINUITY_CHECKPOINTS=1`：单独开启 checkpoint，其余分项仍关；
- 显式设置 `KIANA_CONTINUITY=0` 且没有任何显式 `true` 分项时整体关闭。

`KIANA_CONTINUITY_DIR` 覆盖状态目录。设置文件中的 `continuity` 由运行时从有效配置的原始 JSON 读取。

settings 里出现 `continuity` 键时，环境变量只作为部署侧 kill-switch（只能关闭，不能重新打开
settings 未启用的分项）；settings 显式 `continuity: false` 是整体硬关闭，环境变量不能回退打开。
对象把五个分项全部显式关闭时同样视为整体关闭（例如
`{ "continuity": { "enabled": true, "execution": false, "checkpoints": false, "background": false, "work": false, "acceptance": false } }`）。

状态目录默认 `<agentDir>/continuity`，子目录为 `executions/`、`checkpoints/`、`background/`、
`work/`，只创建已启用分项对应的子目录。

### 分项依赖关系

- `execution`、`checkpoints`、`acceptance` 相互独立，可任意单独开启；acceptance 的回执采集不依赖
  checkpoint，checkpoint 也不需要执行所有权。
- `background` 的普通 bash 后台任务（`background=true`）独立于 `work`；`work` 的前台 Work 账本
  也独立于 `background`。
- **后台子代理 Work 是唯一组合能力**：`spawn_subagent_with_work_in_background` 同时需要
  `background` 与 `work`。只开启其中之一时调用会返回明确错误
  （`background work requires continuity.background` 或
  `background work requires a durable work store`），不会静默降级。平台不会自动替用户打开
  另一个分项，需要两者都显式启用。

### 执行所有权

- 每个会话在启动时申请 claim；另一个存活进程持有 claim 时，配置诊断显示
  `execution ownership: session is already being executed by <owner> (pid <pid>)`，启动 run 会报
  `Cannot start a run: session is already being executed by ...`。
- 正常结束时释放 claim；崩溃后下次启动会接管并增加尝试计数，默认最多 10 次；耗尽后报
  `execution_attempts_exhausted: ...`。
- 打开同一会话的多个只读宿主也会申请 claim，因此可能互相阻塞。

### 私有 git checkpoint

- 在 `write`、`edit`、`multiedit`、`apply_patch`、`patch`、`str_replace`、`create_file`、`delete_file`、
  `bash`、`powershell` 等 mutating 工具执行前创建；每个 turn 每个目录最多一次。
- 使用独立 git dir 与 `refs/kiana/checkpoints/<key>`，不碰项目的 `.git`；依赖系统里可用的 `git`。
- 跳过 root/home（及 home 祖先）、`node_modules`、`target`、`.git`、`.kiana`；超过 20,000 个文件或
  256 MiB 时跳过该次快照。
- 恢复会核对 agent 最后一次写入的内容。只有明确记录为 agent 删除的路径才会因缺失而还原。重命名还会核对目标文件，避免覆盖用户后续编辑。用户自行修改或删除的文件、符号链接和嵌套仓库等会被跳过。
- 恢复复用快照树的对象号与权限，通过本次恢复内按需启动的 Git 批读逐对象校验类型和长度；快照中对象缺失、读入中断或格式错误时报告失败，并尝试回滚已写文件。Windows 临时 Git 项目对照中，1、10、50、1,000 个小文件三轮的恢复 Git 启动数分别由 16、43、163、3,028 降为 12、12、12、27；该[单次对照](https://github.com/shirosoralumie648/kiana/actions/runs/52518781034)先跑新实现再跑基线，受缓存和机器负荷影响，不保证耗时。
- 恢复、回滚和撤销写文件时先在目标目录写临时文件并落盘，再原子替换并同步目录；写入失败时原文件保持不变，也不留下临时文件。已有文件保留原权限和可执行位；新建文件按快照记录的 git 权限位创建（可执行文件 0755，其余 0644）。回滚按备份时的权限还原，撤销按恢复前的权限写回，但只保留 `0777` 权限位，不恢复 setuid、setgid 或 sticky 位。
- **恢复入口需要 continuity**：启用 continuity 后，TUI 与 `-p` 文本模式的 `/restore` 会预览最新
  checkpoint，只有 `/restore confirm` 才真正写回工作区；未启用时输出
  `Checkpoints are not enabled for this session.`。没有对应 CLI flag；Rust SDK 也可用
  `AgentSession::restore_checkpoint`。
- 每轮首次执行上述工具前，会话 JSONL 会追加并同步 `type: "custom"`、`customType: "kiana.checkpoint"` 的映射。
  `data` 中的 `commitSha` 和 `turnEntryId` 关联快照与用户轮次，还记录工具调用、创建时间和可选的
  `workId`。工作区内容没变时，当前轮次也会记录复用的快照。快照创建或会话记录写入失败时，该工具不会执行。
  快照只覆盖会话项目。已解析的写入路径超出范围时，工具执行前会提示。一次调用同时修改项目内外时，
  可以回退项目内有记录的修改。动态 shell 命令的全部目标无法预先确定，回退范围仍限于会话项目。
  达到快照上限、只调用读工具或只修改项目之外时，这轮可以没有可恢复的快照。

### 在 Agent 项目中回退

等待当前回合和审批结束后输入 `/rewind`。列表按时间倒序展示当前分支的提问。选择一轮，先看文件预览，再选“只回退代码”“只回退对话”或“两者”。默认取消。只回退对话会把当前分支切到提问前，文件保持现状。回退代码会跳过之后经用户编辑的文件、没有写入记录的文件、不支持的路径，以及没有快照的被 Git 忽略的文件（如 `.env`）。

Agent 通过 `bash` 等命令执行的删除和改名也会记入写入账本：同一次命令里“消失的旧文件”和“新出现的同内容文件”配成一对，撤销时恢复原名并删掉新名字；整个目录被 `mv` 移走时，里面的文件和空目录也会复原。缺少写入记录时，相同内容不足以证明改名是 Agent 所为，预览与恢复均保留未记录的路径并说明原因；若有未记录的消失文件，也会保守保留有记录的新文件，反之亦然，因此无关的增删也可能被跳过。目前不能在预览中确认并整对处理这些路径。改名后的新文件已被用户改过，或者任一端无法安全恢复时，**两端都不动**。

恢复和撤回恢复时先写回需要保留的内容，再删除另一端；写回失败时不先删除另一端。撤回中途失败报告并允许继续，不承诺跨文件原子性。

**在做**（#759，最后核对 2026-12-29）：预览把唯一的同内容候选作为来源未确认的可能改名展示，默认保留；用户可逐对确认，确认仅对所见检查点与文件状态有效。内容有多个候选或任一端发生变化时不猜配对、不按旧确认处理。

恢复后的终端提示先写“没恢复：<文件名>（原因）”，默认列前 5 个，后面的完整清单单独放在下一条提示里（点击可折叠）。用户手改的文件保留在 `skipped_user_edits`（界面显示为“手动修改”），计数保持不变。

每次 `/undo` 都选当前分支的上一轮。该轮有快照时一并回退当前项目内可恢复的代码；没有对应快照时先问是否只回退对话，默认取消。连续输入 `/undo` 会依次回退更早的轮次。Work 管家和团队任务不使用此入口。

对有可信写前、写后记录的 UTF-8 文件，`write`、`edit` 和 `apply_patch` 可以撤销 Agent 修改的行，同时保留用户对其他行的改动。同一行发生冲突时保留整份文件，并列出冲突位置和仍保留的 Agent 改动。普通命令和旧会话记录仍按已观测的完整文件校验恢复，证据不足时会保留文件。逐次写入历史只保存在私有 checkpoint 状态目录，默认保留 30 天，每项目上限 128 MiB。

对实际做过逐行合并的文件，回退和 `/redo` 会保留原文件，终端提示给出恢复路径。关闭仍打开这些文件的编辑器后，请检查原文件备份，确认后手动清理；Kiana 不会自动删除。逐行合并需要同一文件系统上可核验的项目外私有恢复目录和硬链接支持。无法建立安全恢复路径时会保留原文件并提示，Windows 也会保守跳过这类逐行合并。整份文件按精确记录恢复时，不会保留这样的原文件备份。恢复后仍持有旧文件句柄的编辑器若继续写入，可能需要从编辑器自身找回改动。

用 `/redo` 撤回上次撤销。发新消息或切换分支后，上次撤销的记录会失效。撤回前会检查文件或父目录是否变成符号链接，以及回退后的文件内容、大小、权限是否仍匹配；检查失败时保留现状。多文件撤回中途失败时，再次 `/redo` 只继续处理尚未撤回的文件。

#### JSON Lines RPC

1. 发送 `{"type":"list_checkpoints"}`，从响应的 `data` 读取 `sessionId`、`leafId` 和 `points`。每项提供 `entryId`、提问摘要、时间和可为空的 `checkpoint`。如果当前会话有一次仍可撤回的回退，还返回 `canUndo: true` 和 `undoId`。
2. 有快照时，向 `preview_checkpoint` 提交所选 `entryId` 和 `checkpoint`，并传回 `sessionId` 和作为 `expectedLeafId` 的 `leafId`。预览包含 `affected` 受影响文件、各类跳过文件列表，以及 `unrestored`（每项含 `path` 和中文 `reason`）。
3. 用户确认后以同一组参数调用 `restore_checkpoint`，再指定 `mode` 为 `code`、`conversation` 或 `both`。若会话、分支末端或快照已变化，重新取列表并请用户重选。只恢复对话无需快照。回退响应同样带 `unrestored`，并附带本次回退对应的 `canUndo` 与 `undoId`。若保留了原文件，`retainedOriginals` 中每项给出 `path` 和 `recoveryPath`。
4. 撤回上次回退：发送 `{"type":"undo_checkpoint","sessionId":...,"expectedLeafId":...,"undoId":...}`（`undoId` 取 `list_checkpoints` 返回的值）。服务端会先核对每个文件自回退后仍是回退写入的普通文件（文件或其父目录被换成符号链接、内容、大小或权限变化都会拒绝），再写回恢复前的内容并切回原对话分支；任一文件不满足则整体拒绝，不会覆盖。多文件撤回中途失败时，已经撤回的文件不会重做，再次调用只继续处理剩下的文件。撤回成功后该 `undoId` 失效。若撤回时保留了原文件，响应也会返回 `retainedOriginals`。

`/checkpoint` 是 `/rewind` 的别名。旧的 `/restore` 未接入当前 Agent 终端。

### 旁路提问 `/side`

关闭旁路后，延迟状态回复不会重新打开浮层；创建途中关闭不会启动旧提问，重新打开时保留当前旁路历史，旧浮层事件不会改变新浮层。

旁路沿用主会话的模型请求能力；请求失败时浮层显示原因和中文操作建议。

主任务运行中也能输入 `/side 问题`（或 `/side` 打开空浮层）另开一个独立会话提问，不打断当前任务。浮层里能看到主会话已提交的消息，可以连续追问；`Esc` 关闭浮层并回到原来的输入和滚动位置。`Ctrl+B` 只把浮层当前可见的那段答案作为一条 `kiana.side.conclusion` 自定义消息带回主对话：主任务运行中排队到本轮结束，空闲时立即追加，都不触发新回合。旁路默认不带工具，`Ctrl+T` 或 `/side tools on|off` 显式开启只读工具（只有 `read`、`grep`、`find`、`ls`）；`/side model <provider/model>` 可指定模型，目前默认使用所选的实体主模型，不自动跨提供方；主模型未选或为虚拟路由时需先显式选择旁路实体模型。可信聊天能力元数据和同家小模型自动选择尚未实现。显式选过的模型在主会话存续期间重新打开旁路时记住；旁路失败时不自动切换到其他提供方。浮层头部显示旁路自己的模型、费用和 tokens，与主会话分开。主任务的审批卡和对话框始终盖在浮层之上。旁路只在内存里，不写入主会话，也不落会话文件。

### 会话维护与保留

`sessionRetention` 根据更新时间、各项目的会话数量和保留名单生成清理计划。默认预览，
实际清理默认将会话移入会话根目录下的 `.trash/<run-id>/`，该目录会从普通会话列表和后续扫描中排除。
活跃写入中的会话会跳过。

`kiana sessions list|doctor|repair|purge` 是会话维护 CLI 入口。用 `list` 查看会话，
用 `doctor` 只读诊断，用 `repair` 预览修复并在确认后添加 `--apply`，用 `purge` 执行保留策略。
`purge --apply` 真正执行保留清理时，还会删除 `<agentDir>/outputs/` 中超过保留期的完整命令输出文件，跳过仍被运行中命令锁住的文件；`--dry-run` 不删输出文件。
详见 [保留策略设置](settings.md#sessionretention)。

### 后台任务

continuity 的 background 子功能在本地交互终端和 `--serve` 下默认开启（`-p`、SDK 需显式开启）。
开启后，内建 `bash` 工具会多出一个可选参数 `background`：

```json
{ "command": "cargo build 2>&1", "background": true }
```

任务启动后，工具结果返回：

```text
Background task started: <task-id>
Output file: <continuity 状态目录>/background/<task-id>.output
The task continues after this turn; its terminal status is delivered to this session.
```

- `background: true` 启动的任务不受工具自身 `timeout` 或默认 120 秒限制，不会被工具超时杀掉；
  非法的 `timeout` 参数仍会报错。
- 前台 `bash` 到达 `timeout`（省略时为 `shell.defaultTimeoutMs`，默认 120 秒）后不再杀进程，
  而是转成后台任务继续运行：返回 `Background task started: <task-id>`、输出文件路径和已产生的
  输出尾部（最多 4 KiB），命令只启动一次。continuity 或 background 关闭时保持旧行为，到时间终止
  命令并返回超时结果。
- 模型可用 `background_task`（`task_id` 必填，`action` 为 `status` / `output` / `wait`；
  `wait` 的 `timeout_ms` 默认 30000、最大 300000，等待超时不取消任务）和
  `cancel_background_task`（`task_id` 必填，停止运行中的任务并返回最终状态）。两个工具都只
  接受本会话创建的任务，其他会话或不存在的 id 返回 `Background task not found: <task-id>`；
  子代理不继承这两个工具。显式配置 `defaultTools` 且不含它们时需要按名加入。
- 父回合结束不会取消后台任务；输出文件默认上限 8 MiB，超出部分会截断。
- 终态通知先写入 durable journal；下一轮 run 开始时以 `kiana.background-task` 自定义消息注入
  父会话。通知正文末尾附上输出文件最后 2 KiB 的输出尾部（`content` 仍是字符串，`details` 新增
  `outputTail`）。若进程在“取走通知、写入 canonical 条目”之间退出，下次会话启动的 sweep 会重放；
  按 `task_id:terminal_seq` 去重，属于 at-least-once 投递。本地交互 Agent 在命令完成时显示状态和用时，默认等下次输入再把结果交给模型。可在 [后台命令设置](background-tasks.md#终端里的后台命令) 开启限次自动处理。
- 进程崩溃后**没有进程收养/重跑**：生产构造没有配置 resumer，下次 sweep 会把仍在 Running
  的记录终止为 `interrupted/process_lost`。恢复尝试计数上限默认 3，仅在配置了 resumer 时
  才会真正重跑。
- `/tasks` 列出后台任务和停止入口，`/tasks closeout` 查看完整收尾清单，`/tasks closeout cancel <任务ID>` 停止单项任务；未启用时输出 `Background tasks are not enabled for this session.`；
  若还有子代理隔离副本未放进项目，`/tasks` 会在列表后追加「未放进项目的隔离副本」段落（含占用空间和编号），
  并支持 `/tasks diff <编号>`、`/tasks apply <编号>`（可多个编号或 `--all`，可加 `--check "<命令>"`）与
  `/tasks discard <编号>` 来预览、合回或丢弃子代理保留副本，详见[子代理](subagents.md#工作区隔离与清理)；
  停止任务可用模型工具 `cancel_background_task` 或 Rust API `AgentSession::cancel_background_task`。
- `-p` 正常退出时，宿主在关闭会话前最多等待 10 秒让后台任务结束；到时限后取消仍未结束的任务，
  短暂等待后调用 `kill_tracked_detached_children()` 兜底，不留下本进程管理的子进程。总时限目前是
  固定常量，不是设置项。
- continuity 未启用或 background 子功能关闭时，`background: true` 会报
  `background execution requires continuity (set the continuity setting or KIANA_CONTINUITY=1)`；
  不会静默改成前台执行。

### 验收记录

continuity 开启且 `acceptance` 启用时，会为工具执行保存回执（参数/输出的 SHA-256、状态、序号），
并可对 `file:<path> exists|non-empty|json-valid|json-exact:<JSON>|csv-columns:...`、`file_written:<path>`、
`tests_passed:<command>` 等条件做判定。

在支持写操作的[兼容模式](headless.md#work-读取与写入)中，`/work submit <id>` 提交 Work，
`/work verify <id>` 复核。验收依据当前工作树的 Git 版本和工具执行后的签名记录。同一最终版本下的多条测试可共同作为证据。
先前版本的测试、执行期间改动工作树的命令和无法确认版本的记录都不能证明当前测试通过。先完成修改，再运行验收命令。
没有可复核证据时会得到 `unverified`。

需要返工时用 `/work rework <id> [reason]`。它会把修改请求记入评审状态和会话历史，保留当前生命周期，不自动启动新 Run。
`/work accept`、`/work reject` 和旧 RPC 方法 `work.verify`、`work.accept`、`work.reject` 已移除。
工作台客户端的操作见 [G7 迁移说明](interactive-mode.md#g7-破坏性变更与迁移)。

## 导出会话

### `--export`（命令行）

```bash
kiana --export ~/.kiana/agent/sessions/--home-me-proj--/session.jsonl
kiana --export session.jsonl output.html
```

- 读取一个已有会话文件，导出为 HTML，然后退出；不启动会话，也不要求模型可用。
- 成功时 stdout 打印 `Exported to: <路径>`；失败打印 `Error: ...` 并退出 `1`。
- 输出路径是 `--export <file>` 之后的第一个位置参数；省略时默认文件名为
  `kiana-session-<输入文件名去掉 .jsonl>.html`。相对路径相对进程 cwd。
- 导出内容是完整会话文件（所有条目与 leaf），不是只导出当前分支。
- 旧会话导出时在内存中迁移到当前格式，不改写源文件；旧记录中缺失的缓存读取证据仍为未知。

### `/export`

`/export` 默认在项目目录中新建一个带随机编号的 HTML 文件。用 `/export notes.html` 或 `/export branch.jsonl` 指定路径和格式。文件已存在时会停止，避免覆盖已有导出。导出仅写入本机，文件可能包含工具输出、项目代码、路径或凭据，请在转发前检查内容。

### `/export share`

`/export share` 在写文件前先检查要分享的内容，把疑似敏感内容替换成占位符并给出预览，确认后才写入。

- 范围：`--scope final`（默认，当前分支最后一条非空 assistant 回复）、`--scope full`（当前分支的 user/assistant 文本与工具调用摘要）、`--scope selected --messages 2,4-6`（按 `--list` 的 1-based 序号选择）。
- 格式：`--format md`（默认）或 `--format html`。默认文件名为 `kiana-share-<随机编号>.md|.html`，用 `--out <路径>` 指定（相对 cwd，也可以给绝对路径；路径含空格时用引号包住）。文件扩展名要和 `--format` 一致（`--format md` 用 `.md`，`--format html` 用 `.html`）。目标文件已存在时不会覆盖。
- 预览只显示遮罩后的文本和 finding 的编号、类别、行号，不显示原值；用 `--keep` 保留原样的编号会在正文和预览里原样显示。确认时用预览给出的 `--confirm <token>` 重新核对；内容变了 token 会失效，需要重新预览。
- 被遮罩的类别：密钥、`.env` 内容、邮箱、电话、本地路径。默认全部遮罩；`--keep <编号,...>` 可保留指定编号（用预览里的编号，只接受逗号分隔的正整数，编号必须出现在本次预览的 finding 里）。
- `--list` 列出可选的可见消息（序号、角色、首行摘要），摘要也按同样规则遮罩。预览和确认都在本地完成，不发网络请求。
- 输出是干净的 Markdown/HTML 分享页，不含完整会话 JSON、内部 ID、原始工具参数或隐藏的完整记录；HTML 页面可见正文与预览的遮罩后正文一致，不含 session-data base64 payload。
- 目前只写本地文件、不上传；链接上传、打开密码、到期、访问次数、随时收回、可见范围、分享列表、组织管理员关闭外部分享、PDF/Word、接收方另开会话尚未实现（依赖 #172、#178，见 #243）。

### `/session` 与 `/name`

`/session` 显示模型、权限、消息和工具使用量，以及项目目录、设置文件和会话编号，还有 Kiana 自身耗时（首次、最新、最大）和空闲 CPU（没有样本时显示暂无数据）。`/name 新标题` 只修改本会话的显示名。要给另一个会话改名，请从 `/resume` 选择对应记录。

会话投影和请求前缀摘要有进程内缓存，任何写入都会使投影失效；缓存只影响当前进程的计算，不改会话文件格式和已有记录。

## 参考：会话相关设置

| 键 | 类型 | 默认 | 作用 |
| --- | --- | --- | --- |
| `sessionDir` | string | — | 会话存储目录；被 `--session-dir` / `KIANA_CODING_AGENT_SESSION_DIR` 覆盖 |
| `compaction.enabled` | bool | `true` | 自动压缩开关 |
| `compaction.trigger` | string | 模型窗口的 80% | 自动压缩触发线，最高为窗口的 90% |
| `compaction.reserveTokens` | number | 按窗口计算 | 显式设置时以窗口减去预留量计算触发线 |
| `compaction.keepRecentTokens` | number | 窗口的四分之一，最多 20000 | 近期保留量 |
| `compaction.modelOverrides` | record | — | 按 `provider/model-id` 覆盖 token 设置 |
| `branchSummary.reserveTokens` | number | `16384` | 分支摘要 token 预算 |
| `branchSummary.skipPrompt` | bool | `false` | 跳过摘要询问，默认不总结 |
| `retry.enabled` | bool | `true` | 自动重试开关 |
| `retry.maxRetries` | number | `3` | 最大自动重试次数 |
| `retry.baseDelayMs` | number | `2000` | 指数退避基数 |
| `retry.maxAgentDelayMs` | number | `60000` | 单次退避上限 |
| `retry.provider.*` | object | 见上表 | provider 请求超时与内部重试 |
| `doubleEscapeAction` | `tree`/`fork`/`rewind`/`none` | `tree` | 空编辑器双击 Esc 的动作 |
| `treeFilterMode` | 见上文 | `default` | `/tree` 初始过滤模式 |
| `continuity` | bool 或对象 | 本地交互及 `--serve` 默认启用检查点、Work 和验收，例外见上文 | 总开关提供分项默认值，显式分项可独立设置 |
| `continuity.checkpointRetention` | object | 见设置参考 | checkpoint 清理与列表上限 |
| `sessionRetention` | object | 见设置参考 | 会话文件清理与保留 |

settings 的层级、项目信任与写入方式见 [设置（settings）](settings.md)。

## 限制与排查

### 当前限制

- **平台**：只验证 Linux x86_64；会话路径编码、checkpoint 的 `flock`/`O_NOFOLLOW` 等行为在其他平台未实测。
- continuity 的分项开关通过 settings `continuity` 或 `KIANA_CONTINUITY_*` 设置。
- 代码恢复依赖 continuity 在写工具执行前创建的快照。先用 `/rewind` 确认对应轮次是否可恢复代码。
- **后台任务入口需要 continuity**：本地交互终端和 `--serve` 默认启用，`-p`、SDK 或显式
  `continuity: false` / `continuity.background: false` 时关闭。启用后 `/tasks` 列出后台任务，`/tasks closeout cancel <任务ID>` 可停止任务，查看、等待和停止用模型工具 `background_task` / `cancel_background_task`
  或宿主 API；未启用时调用 `bash` 的 `background: true` 会报 continuity 必需。终态通知可以在下次
  启动时重放，但运行中的任务崩溃后不会被收养或重跑。
- **会话文件迁移会重写原文件**：v1/v2 → v3 自动迁移前保留最多 5 个 `.bak-*` 备份，更旧的备份会删除；重要历史仍应另行归档。
- **分支位置不持久**：只切换 leaf 而不追加条目时，重开会话 leaf 回到文件最后一条条目。
- **内存会话不能导出**：`--no-session` 下 `/export` 会失败。
- **`/help` 交互与无头帮助**：TUI 可用 `/help` 打开交互帮助对话框，无头文本模式可用 `/help [query]`；CLI 选项见 `kiana --help` 或 `kiana <command> --help`。

### 常见错误

| 现象 | 原因 | 处理 |
| --- | --- | --- |
| `No session found matching '<x>'` | `--session`/`--fork` 的 ID 或路径不存在 | 用 `kiana -r` 看可用会话，或检查路径 |
| `Session already exists with id '<id>'` | `--fork --session-id` 指定的 ID 在当前项目已存在 | 换一个 ID，或先删除旧会话文件 |
| `No session selected` | `--resume` 选择器被取消 | 正常退出（`0`），重新运行并选择 |
| `Session found in different project` | `--session` 命中了别的项目的会话 | 按提示 fork，或先 `cd` 到那个项目 |
| `Already at this point` | `/tree` 选中了当前 leaf | 选其他条目 |
| `Nothing to compact (session too small)` | 没有足够历史可压缩 | 继续对话后再试 |
| `Already compacted` | 分支末尾已是压缩条目 | 无需重复压缩 |
| `Wait for the current compaction...` | 压缩/树导航进行中再次导航 | 等待当前操作结束 |
| `background execution requires continuity...` | 在 `-p`/SDK 或显式关闭时未开启 background 分项 | 设置 `continuity.background: true` 或 `KIANA_CONTINUITY_BACKGROUND=1` |
| `session is already being executed by ...` | 另一个存活进程持有该会话 claim | 关闭另一个进程，或等待其释放 |
| `Failed to export session: Cannot export in-memory session to HTML` | 对 `--no-session` 会话执行 `/export` | 去掉 `--no-session`，或先保存会话 |

更多启动、权限和网络排查见 [故障排查](troubleshooting.md)。

## 相关页面

- [CLI 参考](cli.md)：完整 flag、子命令与退出码
- [交互模式](interactive-mode.md)：斜杠命令、键位与界面
- [设置（settings）](settings.md)：settings 分层、项目信任与写入方式
- [模型与 provider](models-and-providers.md)：模型选择、thinking 等级与认证命令
- [权限与审批](permissions.md)：工具审批与权限模式
- [故障排查](troubleshooting.md)：通用启动与运行问题
