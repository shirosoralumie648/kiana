# 持久记忆

[个人 PM 的项目记忆](agent-and-work.md#重启和记忆) 从已核验的检查产生候选，用户明确批准后才可复用。批准后的检查条目在正文来源引用之后保存 `Work context:`，记录规范化逻辑工作目录和验收时的 `workspace revision`；进入具体 Work 时只复用与当前 `tests_passed:` 验收命令、逻辑工作目录和验收版本匹配的已审核检查，按验收条件顺序最多六条，PM Home 保留旧规则，旧格式条目对具体 Work 不注入。可选的设备对话记录使用独立配置，不会把这些候选一并上传。

持久记忆按项目或用户保存可跨会话复用的偏好、项目事实和引用。启用后，Kiana 把索引载入系统提示，并在后续对话中按需召回条目正文。

## 启用与配置


在受信任的项目且会话持久保存（非临时对话）时，记忆默认打开，后台自动抽取（`autoExtract`）仍默认关闭。未受信任的项目、临时会话或非持久会话不会默认开启。用 `kiana --no-memory` 或 `/memory off` 关闭，`kiana --memory` 或 `/memory on` 打开。`--memory` 与 `--no-memory` 同时出现时以最后一个为准。

要持久启用，可在 `<agentDir>/settings.json` 中加入下面的 `memory` 对象。

```json
{
  "memory": {
    "enabled": true,
    "autoExtract": false,
    "scopes": { "user": true },
    "lockTimeoutMs": 2000,
    "writes": {
      "requireApproval": true,
      "rememberApproval": true,
      "autoApproveSources": ["extraction"]
    }
  }
}
```

| 优先级 | 来源 | 生效规则 |
| --- | --- | --- |
| 1 | SDK 显式 `AgentSessionConfig.memory` | 显式接线选项优先 |
| 2 | `--memory` / `--no-memory` | 覆盖会话开关，其余记忆配置仍按原来源解析 |
| 3 | 合并后的 settings | 对象中的 `memory.enabled` 缺省为 `true`，`memory.autoExtract` 缺省为 `false`。也接受 `"memory": true` 或 `"memory": false` |
| 4 | `KIANA_MEMORY`、`KIANA_MEMORY_AUTO_EXTRACT` | 仅在合并设置缺少 `memory` 键时使用。去除首尾空白后，`1`、`true`、`yes`、`on` 表示开启，大小写不限 |
| 5 | 默认值 | 受信且持久的会话默认打开记忆、抽取关闭；其他情况记忆关闭 |

设置中出现 `memory` 键即屏蔽这两个环境变量。无效块（例如 `null`）会关闭记忆并产生诊断，CLI 仍可覆盖会话开关。用 `/memory status` 查看解析结果和诊断。

| 配置项 | 行为 |
| --- | --- |
| `memory.root`、`memory.userRoot` | 分别覆盖项目和用户根目录。使用绝对路径，文件系统根目录无效。项目、本地、profile 和会话层的覆盖会被忽略并产生诊断 |
| `memory.scopes.user` | 默认为 `true`，可设为 `false` 关闭会话中的用户作用域 |
| `memory.scopes.project` | 项目作用域已经启用时，设为 `false` 会产生诊断并保留该作用域 |
| `memory.limits` | `maxIndexLines`（200）、`maxIndexBytes`（25,000）与 `maxTotalBytes`（2,000,000）分别限制索引和单个作用域的条目文件总量 |
| `memory.recall` | `maxSelected`（5）与 `tokenBudget`（2,000）控制每轮召回 |
| `memory.extraction` | `minSessionAgeMs`（300,000）、`maxRunsPerDay`（12）与 `maxBytesPerDay`（4,000,000）控制抽取门槛和每日预算 |
| `memory.lockTimeoutMs` | 默认 2,000 毫秒。整数取值限制在 100 至 60,000，超出范围按边界值处理 |
| `memory.redactSecrets` | 脱敏始终启用。设为 `false` 会产生诊断 |
| `memory.writes` | 配置写入审批，见下文 |
| `memory.model`、`memory.consolidationModel` | 保留键。设置后会产生诊断，抽取与整合仍使用当前会话的模型 |

## 作用域与文件

| 作用域 | 默认根目录 | 用途 |
| --- | --- | --- |
| `project` | `<cwd>/.kiana/memory` | 项目事实、约定与决定。未信任的项目会跳过默认项目根，显式可信配置指定的记忆根仍可用 |
| `user` | `~/.kiana/memory` | 跨项目偏好和背景。默认用户根不可用时，项目作用域仍可用 |

启用会话记忆时，Kiana 为可用作用域创建目录骨架。无法加载项目存储或显式指定的用户存储时，当前会话仍可启动，记忆初始化失败会写入诊断。管理命令可以检查已有文件。

```text
<scope root>/
  MEMORY.md            # v1 索引，包含 revision
  memory_summary.md    # 自动抽取整合后的摘要
  topics/<id>.md       # 条目 frontmatter 和正文
  audit.jsonl          # 已应用或已拒绝的写入记录
  state/
    extraction.json    # 抽取进度、lease 和每日预算
    extraction.lock    # 抽取状态锁
    audit.lock          # 审计追加锁
    tombstones.jsonl   # forget 的墓碑记录
  .memory.lock         # 作用域写锁
```

索引首行为 `<!-- kiana-memory-format: 1 -->`，第二行记录 revision。索引项含名称、相对 topic 路径和简述。条目的 id、类型、revision 与完整正文保存在 topic 文件中。超出索引限额时会出现截断提示，磁盘上的其他条目仍可参与召回。

## 管理记忆

在 Agent 终端里输入 `/memory` 显示首页：是否已打开、共记了多少条、最近用到的条目，以及开关和撤销提示。`/memory check` 打开「检查其他记忆」。状态、列表和审计各有独立命令。即使关闭了会话记忆，仍能主动检查已存在的本机存储。


| 交互命令 | 作用 |
| --- | --- |
| `/memory` | 记忆首页：开关状态、条目总数、最近用到的条目和可用操作 |
| `/memory on` / `/memory off` | 持久写入 `memory.enabled` 并立即在当前会话启用或关闭记忆 |
| `/memory undo` | 撤销最近一次保存（删除刚新增的条目，或恢复被替换/修改前的正文），并立即刷新系统提示与召回快照 |
| `/memory check` | 先选项目或个人范围，再在本地输入要查找的文字 |
| `/memory status` | 查看开关、写策略、作用域路径、revision 和条目数量。启用记忆时还会显示自动抽取开关，有设置诊断时一并显示 |
| `/memory list` | 按作用域列出条目，显示 id、类型和名称 |
| `/memory show <id>` | 显示条目的元数据和完整正文 |
| `/memory edit <id>` | 提示在单独终端使用 `kiana memory edit` 打开外部编辑器 |
| `/memory overview --scope project` | 只读核对总览，列出未覆盖、需复核和来源失效的记录 |
| `/memory source <id>@<版本> --scope project` | 回查核对报告中仍有效的原文 |
| `/memory withhold <id> --scope user --days 14` | 暂停召回指定个人条目 14 天，省略天数则保持停用直至手动恢复 |
| `/memory resume <id> --scope user` | 解除这条记忆的停用，保留原有效期和复核条件 |
| `/memory revalidate <id> --scope project` | 核对内容与当前来源后，确认这条记忆仍然成立 |
| `/memory rebuild` | 从 topics 重建索引，可用 `--force` 处理未知索引版本 |
| `/memory audit` | 显示所选作用域最近 20 条写入审计 |

`list`、`show`、`edit`、`rebuild` 和 `audit` 接受 `--scope user` 或 `--scope project`。`list` 默认列出两个范围，`show` 未指定范围时先找项目，再找个人。

项目检查候选批准后，条目正文的 `Summary reference:` 与 `Source references:` 之后会记录 `Work context:`，其中包含规范化逻辑工作目录和验收时 `workspace revision`。具体 Work 只引用与当前验收条件中的 `tests_passed:` 命令、逻辑工作目录和验收版本严格匹配的已审核检查，按当前验收条件顺序去重、最多六条；没有匹配或纯人工审阅不注入。PM Home 仍按旧规则显示最多六条项目级已审核检查，旧格式正文没有工作上下文，只对 Home 生效。

### 总览与出处

在 Agent 终端运行 `/memory overview --scope project`，面向个人记忆时将范围改成 `user`。例如显示 `finance@3` 时，用 `/memory source finance@3 --scope project` 查看原文。命令行可直接使用 `kiana memory overview --scope project --json`。核对报告不含正文。回查只读取指定范围的有效版本。更正、停用、过期或删除后，旧链接不能恢复旧正文。

新生成的总览只保存来源编号、修订号和正文摘要值。读取时逐条核对出处，合并空白不同但文字相同的记录。对 `财务部格式 = XLSX` 这样的明确赋值，如果同一个字段有多个不同值，会同时列为待核对。旧总览保留兼容读取。未找到原句的转述会列为未匹配，需人工判断。自由文本的同义关系、范围变化及隐含冲突无法靠字面核对确定。审计不会调用模型或改写来源。

### 后台提取的证据

启用自动提取时，模型提交用户原句、消息位置和候选类别。Kiana 核对说话人、当前会话片段和被采纳的原文，再生成来源标识。助手计划、假设、未确认的工具观测、转述和被否决的方案留在历史里。若用户后来明确复述并确认某个值，可从该用户消息提取。未知来源和不明确的更正计入跳过原因。第二次整理不能任意改写新增事实，或靠一段自由摘要绕过核对。

核对使用保守的字面规则，不能理解所有语言和复杂指代。重要约定请用完整陈述明确确认，并在记忆列表检查结果。

### 查找旧会话

在受信任的项目 Agent 中，`/memory history` 只列出当前项目的本地会话。依次输入
`/memory history <会话编号>` 查看分支，再输入
`/memory history <会话编号> <分支编号> <关键词>` 生成本地预览。预览不会自动进入模型上下文，确认后再输入
`/memory history-use <预览码>`，它只对下一条消息生效，也可以用
`/memory history-cancel` 清除。系统会在确认和实际使用前重新核对会话文件、当前分支和记忆遗忘边界。会话被删除、停用或无法核对时会拒绝使用，历史内容会带有仅供参考的提示，不会被写回记忆。

### 临时停用与复核

上述三个命令都要求指定条目 ID 和单个范围（`user` 或 `project`），也可将 `/memory` 换成 `kiana memory` 在命令行执行。先用 `/memory list` 核对 ID。停用后，正文和来源留在原处，仍能通过 `/memory show` 查看。新一轮召回会排除该条目的标题、简介和正文。没有逐条出处的旧总览在停用期间也会暂时隐藏。已经进入会话的历史文字不会被清除。停用不自动处理同义记录或派生项，需要时可分别指定。

更正来源正文后，记录了 `derived_from` 的直接和间接依赖项标为待复核。旧总览失效。先检查并编辑过时内容，再对已核实的条目执行 `revalidate`。确认一条不会替其他条目确认。没有来源编号的独立文字无法自动追踪。

### 检查其他记忆

例如项目和个人都存有「代码格式」。忘记项目版本后，同名的个人版本仍可能被召回。

1. 在终端输入 `/memory check`。先选择一个范围，随后在面板里输入文字，按 Enter 查找。请把查询词留在这个输入框里。命令行没有查询词参数。
2. 输入会被遮蔽。搜索按大小写在名称、编号、简介和正文中匹配连续原文，最长 4096 字节。它不调用模型，也不保存查询词。结果列表只显示名称、编号和所属范围。未初始化、读取失败和没有字面匹配会分别提示。
3. 点击条目或按 Enter 查看正文。按 Esc 退出检查。查看和取消都不会写入记忆。
4. 要删除，请在详情选择「忘记此条…」，核对范围和版本后选择「确认忘记」。默认选中「取消」。删除需要对应范围已启用并通过当前写入权限检查。条目发生变化时需要重新查找。成功提示会给出具体范围与实际删除总数，计入同一范围的派生条目。
5. 若要核对其他范围，重新选择「检查其他记忆」。查询和详情面板退出后不再保留其内容。打开正文时屏幕上会显示原文，请留意录屏或共享屏幕。

**只查了所选本地记忆。** 没有字面匹配无法证明旧会话、备份或远端副本已被清除，也无法排除从其他信息推断出相同内容的可能。

### 命令行

```bash
kiana memory list --json
kiana memory show deploy-rule --scope project
kiana memory edit deploy-rule --scope project
kiana memory rebuild --scope project --force
kiana memory audit --scope user --json
```

| 子命令 | 默认作用域 | 选项 |
| --- | --- | --- |
| `list` | `all` | `--scope user\|project\|all`、`--json` |
| `show <id>` | `project` | `--scope user\|project`、`--json` |
| `edit <id>` | `project` | `--scope user\|project` |
| `rebuild` | `all` | `--scope user\|project\|all`、`--force` |
| `audit` | `all` | `--scope user\|project\|all`、`--json` |

成功退出码为 `0`。用法错误、条目未找到、操作需要已初始化的作用域但目录不存在、不可读写以及阻止操作的格式错误返回 `1`。只读列表可以报告未初始化的作用域，且不会创建目录。用 `--scope user` 查看只有用户作用域才有的条目。

### 编辑、重建与写锁

- `edit` 使用 `externalEditor`、`VISUAL`、`EDITOR` 或平台默认编辑器。保留条目 `id` 和原 revision，成功保存改动时 Kiana 递增 revision。交互式编辑器返回相同内容时直接结束。编辑器失败或检测到并发改动时保留原条目。正文或 frontmatter 无效时，Kiana 尝试将草稿保存在 `state/rejected-edits/`，并在错误中显示保存路径。
- `rebuild` 以现有 topics 为准。索引已一致时保持原字节和 revision。索引损坏时先备份旧内容到 `MEMORY.md.bak`，再重建；未知格式版本需要显式 `--force` 才执行备份和重建。作用域不存在时返回未初始化错误。
- 写入或重建等待 `.memory.lock` 达到 `memory.lockTimeoutMs` 后会返回 `memory lock timed out after … ms at …`。本次争锁超时的操作不会修改锁保护的索引、主题和业务状态文件，独立锁保护的 `audit.jsonl` 仍可能追加拒绝记录。锁释放后可重试。

## 模型写入与审批


记忆已打开时，对模型说「记住这个项目只在工作日部署」「以后提交信息都写英文」「别再自动 push」等明确指令，宿主会识别意图并直接保存（0 次额外确认），保存后显示「已记住：…」回执，并提示可用 `/memory undo` 撤销。若记忆尚未打开，宿主会先弹一次「要打开记忆吗？」，同意后持久开启 `memory.enabled`、立即在当前会话生效并保存这一条；之后的新对话也会带着这条记忆。临时对话（未落盘的会话）里要求「记住」只会提示「临时对话不保存记忆」，不会写盘。内容命中疑似密钥、密码或私钥时直接拒绝保存并明确报错，不静默写入。

模型主动调用 `memory` 工具写入时，若权限层要求确认，终端弹出确认框，写明要记的正文和保存范围（项目 `project` 还是个人 `user`），提供「记住」「改一下再记」「不记」三个选项。选「改一下再记」可直接输入修改后的正文再保存。不支持问答框的宿主（或自定义 `ScriptedUi`）回退到原权限确认卡（单次允许、`Always allow` 本次会话记住、拒绝），无 UI 时仍 fail-closed。权限引擎先检查每个写入意图，任何 `Deny` 都优先。`memory.writes.requireApproval` 默认为 `true`，`autoApproveSources` 默认为 `["extraction"]`。显式关闭权限层时仍会校验写入 id、脱敏并记录审计。

工具说明要求模型只有收到成功的写入结果后才能说「已记住」。如果模型在上下文里有记忆相关操作、但没有成功的 `memory` 写入时回复「已记住」「我记住了」「已经记住」，终端消息下方会附一行提示说明实际并未保存（提示只改终端显示，不改会话历史和模型输入前缀）。`/dream` 在记忆未打开时给出中文提示，引导先用 `/memory on` 打开。

### 无 UI 时的默认处理

无审批 UI 时，需要确认的工具写入默认 fail-closed 并返回 `no UI is available`。后台抽取属于默认自动批准的 `extraction` 来源。可在 `<agentDir>/settings.json` 的 `memory.writes` 中选用以下任一配置来放行需要确认的工具写入。

- `"autoApproveSources": ["extraction", "tool"]`，同时自动批准这两类来源。
- `"requireApproval": false`，取消记忆写入层的确认要求。

权限引擎的 `Deny` 仍生效。两种设置影响模型工具的记忆写入审批。用户主动执行的 `edit` 和 `rebuild` 走管理命令的写入路径。

### `memory` 工具

| 动作 | 必需参数 | 作用 |
| --- | --- | --- |
| `add` | `name`、`description`、`body` | 新建条目 |
| `replace` | `id` 或唯一名称，及 `name`、`description`、`body` | 替换条目 |
| `patch` | `id` 或唯一名称，及 `old_text`、`new_text` | 替换正文中的一次精确匹配 |
| `remove` | `id` 或唯一名称 | 从文件和索引中删除条目 |
| `forget` | `id` 或唯一名称 | 删除条目及其 `derived_from` 后代，记录无正文的墓碑。可附 `reason` |
| `list` | — | 列出 id、名称、简述和类型 |
| `batch` | `operations` | 按顺序处理 `add`、`replace`、`remove`、`patch`，整批校验通过后写入 |

可用 `target` 指定作用域。同名时应使用唯一 id。`name` 和 `description` 必须为非空单行，最多分别 120 和 300 字符。`body` 必须非空。`type` 接受 `user`、`feedback`、`project`、`reference`，缺省为 `project`。其中 `feedback` 和 `project` 条目的正文须含规则或事实、`Why:` 和 `How to apply:`。下面是一组记录部署约定的参数。

```json
{
  "action": "add",
  "target": "project",
  "name": "部署时间",
  "description": "在值班人员到岗期间安排部署",
  "type": "project",
  "body": "在工作日安排部署。\n\nWhy: 周末值班覆盖有限。\nHow to apply: 排期时核对值班表。"
}
```

## 系统提示、召回与自动抽取

会话加载时，含索引项的作用域会把索引放入系统提示的 `<memory>` 段。两个作用域都含索引项时，会分别显示用户和项目标题。成功压缩上下文、工具写入、`/memory on|off` 或 `/memory undo` 后会刷新索引快照并重建当前会话的系统提示；撤销/关闭后下一次请求的系统提示不再包含被撤销或关闭前的记忆内容。

每个新用户 turn 最多召回一次。Kiana 合并项目和用户候选，同 id 或同名时以项目为先。模型选择失败时回退到启发式匹配。命中的正文经预算裁剪后，和当轮读取的摘要一同作为 `<memory-context>` 参考资料发送。即使没有条目命中，非空摘要仍可随请求发送。

合并重复记忆后，被归档条目的旧名会作为保留项的别名继续参与召回。用旧名查询时仍只注入当前项正文，回执会标出命中的旧名（`matched_alias`）；模型选择器候选只在别名非空时附带 `aliases` 行。别名不额外占用正文位置或 token 预算，每次召回都会重新核对来源版本、归档状态和同名活跃条目。停用、遗忘、撤销合并或来源改名后不再通过旧名命中；保留项改成旧名时按当前名命中且不标旧名命中，改成其他名时别名仍有效。

摘要文件 `memory_summary.md` 支持纯文本或 v1 版本头。去掉版本头和正文首尾空白后，最多注入 4,000 个字符。`forget` 同时使该作用域的派生摘要失效，后续请求会重新读取磁盘。已发送给模型的内容、原始会话和审计记录单独保留。

打开 `memory.autoExtract` 后，会话初始化会安排一次后台任务，对当前项目已落盘的旧会话做增量抽取并整合到项目作用域。抽取跳过当前会话与子代理会话，单次最多处理 10 个会话。抽取会把所需会话文本发给当前会话的模型 provider。写入路径会脱敏常见密钥和令牌。原始会话文件由会话存储独立保管，清理记忆时也可按需清理这些源会话。

### 后台如何处理补充和撤销

后台仍需显式启用。整理器收到旧条目索引和本次草稿，旧正文留在本机。它能提出逐条补充和撤销。宿主仅为候选目标核对正文和版本，沿用原有脱敏、审批和写锁。旧格式的同名整条覆盖会被跳过，新条目沿用来源键去重。

例如原文为「工作日发布，先通知值班人」，可以依次发送以下两条消息。库中有多个条目时，建议用准确标题加冒号指明对象。

- `部署安排：补充晚上不要发布` 会保留工作日发布和先通知值班人这两条约定。
- `部署安排：撤销先通知值班人` 只移除对应的完整分句。成功修订会让原有摘要失效，防止从摘要再次带回旧要求。

以上示例需要整理器给出相应的修订操作。宿主限于核对该会话最后一条用户消息的原文和完整分句，不会猜测代词或同义表达。目标不唯一、同批提议冲突、正文超过 12 KiB、涉及疑似密钥、文件不可用或在整理期间被编辑或删除时，保留用户当前的状态。版本冲突会跳过本次整批写入，避免重放已过时的草稿。`/memory status` 会提示最近一次后台整理有多少项未合并，`/memory status --json` 中对应 `lastExtraction.unmergedUpdates`。可查看原文后手动编辑。

验证使用临时目录和固定模型回复。部署场景的新要求写对 1/1，两次修改中未变事实保留 4/4，撤销后误留 0/1，重复处理没有新增写入。两次明确修订跳过 0/2，六次不完整或缺乏证据的提议跳过 6/6，另测了并发修改、删除、过长正文、重复分句和摘要失效。真实会话解析夹具仍调用两次假模型，额外模型调用和额外 API 费用均为零。它们检验本地写入规则，无法估算实际模型的抽取准确率。

本地启发式回退检索优先匹配主体词（如「出差」「住宿」及常见叫法「差旅」「住店」等近义说法），并降低「上限」「标准」「额度」等通用度量后缀的权重，避免后缀字面值盖过主题。用户也可以直接把自己常用的叫法写进条目名称或简述来稳定命中；合并后仍有效的旧名会并入名称匹配，不改变无别名条目的得分。普通英文词按整词边界匹配，只有同义组里分词器拆不出的多字中文词（如「计算机」）才做子串匹配。查询明确带「上限/下限/补贴」方向或额度类型时，只有与查询主体出现在同一分句的相反方向规定才会降权，避免把「酒店最低评级」这类其他指标的描述当成报销下限；只问「那个上限」这类没有主体线索的泛化问题时不强行偏袒某条记忆。同义说法只用于提高基础相关性，不当作额外缺失事实参与覆盖补位；只写路径（如 `/a/`）时，即使路径片段全是停用词也仍保留路径命中。本地匹配不加载额外模型，复杂度为 O(候选数 × 查询词数)（默认候选扫描上限 200 个文件）。

## 迁移旧版配置与 v1 数据

- 既有 `KIANA_MEMORY=1` 仍可沿用，前提是合并设置中没有 `memory` 键。迁移到 settings 时可设 `memory.enabled: true`，并用 `memory.autoExtract` 显式表示是否启用抽取。
- 旧版为取得记忆审批而单独设置的权限模式可以按当前会话需求重新选择。默认权限策略已接入记忆写入。无 UI 的脚本应确认所需来源已在 `memory.writes` 中放行。
- 原有 v1 索引、topics、审计和状态文件可在原目录直接读取。先用 `/memory list` 或 `kiana memory list` 核对条目。需要从手工更新的 topics 同步索引时，再用 `rebuild`。

## 相关页面

- [权限与审批](permissions.md)
- [设置（settings）](settings.md)
- [无头模式](headless.md)
- [会话、分支与恢复](sessions.md)

### 本轮记忆预览

在受信项目的 Agent 空闲时，输入 `/memory preview start 要发送的消息`。预览使用本地关键词选择器，准备时不调用模型。面板列出当前项目和个人候选、编号、摘要份数，以及预算内实际保留哪些条目。用 `/memory preview remove 1` 或 `/memory preview add 3` 修改本轮选择，用 `/memory preview summary off` 单独关闭摘要。使用 `/memory preview clear` 清空本轮新增的条目和摘要，使用 `/memory preview cancel` 放弃整条消息。

用 `/memory preview send` 确认发送。条目状态、版本、会话分支或摘要变化时，请重新预览。预览仅适用于纯文本，选择只应用于本轮。模型仍能看到之前对话已出现的信息。预览显示即将附加的内容，模型回答使用哪些信息由实际生成结果决定。直接发送仍使用原有自动召回。

### 明确的偏好范围

对已确认的用户偏好或反馈，可用 `/memory scope project 条目编号 {"original":"调试时给我三句话结论","scene":"debug","audience":"self"}` 修订范围。个人记忆用 `user`。可选字段为 `scene`、`topic`、`audience`、`goal`，至少填一项。用 `clear` 恢复默认范围。修订增加版本号，保留条目正文、来源和验证日期。

每个交付物前单独写一行标签，例如 `@deliverable scene=debug audience=self`，下一行描述自己要看的调试结论。若同轮还需要给导师的文本，用另一行 `@deliverable scene=experiment audience=advisor` 标记第二个交付物。范围内每个条件都要匹配。普通自然语言和条件不全时默认跳过范围偏好，也不会推断持久偏好。无范围的旧记录继续使用原召回策略。包含范围偏好的存储区会暂停附加摘要，避免摘要在别的任务间带入范围内偏好。

`/memory scope-check project 条目编号 @deliverable scene=debug audience=self` 可查看当前版本、用户原话和范围判断。停用、过期、来源变化、预算等规则继续生效。

派生自其他条目的记录（`derived_from`）取自身范围与所有来源范围的交集，并沿来源链逐层追溯。来源条目的范围后来改窄或改宽，派生记录在下一轮召回直接按新范围生效，不需要重新写入或人工复核。只认显式写下的 `derived_from`，文字相似的旧记录不会被自动关联；没有 `derived_from` 的普通记录仍按原规则处理。

多个来源的范围交集为空时（例如一条只给内部周报、另一条只给对外周报），合成出的记录不会附加到任何请求，并在写入时标为待复核，两条原始记录各自保留、按各自受众照常召回。来源被停用、删除或无法读取时，依赖它的派生记录保守地不附加，来源解除停用后恢复。预算只剩一个名额时，因范围不符被拦下的派生记录不占名额，不会挤掉不依赖该偏好的独立记录。
