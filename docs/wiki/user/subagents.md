# 子代理

[Agent 和 Work](agent-and-work.md) 共用执行能力。Agent 可以直接操作 Fleet 和工作流。Work 的个人 PM 通过 `task` 为具体目标派工，可选 `subagent_type="sub-pm"` 与 `sub_pm={"worker":"explore","token_budget":24000}`。此路径把一次无工具规划与一名前台执行者绑定到同一工作包。

## 定义与委派

子代理（subagent）是由父会话派生出的独立代理实例：它有自己的 system prompt、工具集合、transcript、turn/token 预算和终态，运行结束后把结构化结果交回调用方。本页说明 Kiana 当前版本中子代理的定义方式、创建与恢复协议、权限收窄、结果格式、工作区隔离和后台任务边界。

> 具备委派能力的本地会话使用默认工具集且没有设置 `defaultTools` 时，默认启用 `task`、`task_send`、`task_wait`、`task_interrupt` 和 `task_resume`。模型可以委派任务、追加消息、等待、停止或恢复子代理。显式工具列表、`--exclude-tools` 和宿主权限仍可限制该组工具。

版本说明：`kiana --version` 输出 workspace 包版本，由 `crates/kiana-core/src/config.rs` 的 `VERSION` 在编译期取自 `CARGO_PKG_VERSION`。

验收策略按调用角色区分。普通 Agent 委派使用 `AllowUnverified`：`explore`、`plan`、`reviewer` 等只读助手和没有可自动检查条件的任务可以省略 `acceptance_criteria`，结果记为 `Unverified`，不算失败；只有明确失败的检查才会判失败。Project PM 派工仍使用 `RequirePassed`，`acceptance_criteria` 必须非空且全部通过，Work 的独立验收要求不变。`task` 的参数 schema 也会按当前角色裁剪：普通 Agent 不显示 Work 专用的 `work_id`、`final_submission`、`sub_pm`，没有后台任务管理器时不显示 `run_in_background`。

## Work 中的 Fleet、RoleCharter 与工作流

WorkEngine 的 [Fleet 实现](../../../crates/kiana-session/src/fleet/mod.rs)维护代理树、派工与回执。各个子代理持有独立的运行身份、记录和结束状态。`/flow` 在交互会话和 `kiana -p` 里都能用（命令行是 `kiana flow ...`，见[用 /flow 运行项目里的流程](agent-and-work.md#用-flow-运行项目里的流程)）；旧版面板的 `/fleet`、`/charter` 在交互会话和无头模式中均不可用。VS Code 扩展只负责启动终端。

`RoleCharter` 是为单次委派提供的角色授权书。它记录签发者、基础角色模板、专业领域、任务、项目规范、风险、冻结接口及交付和验收要求。可选覆盖项收窄工具、写入范围、权限模式和预算，也可在授权范围内选择模型及思考级别。接收方先验证授权上限和验收 ID，再把通过验证的指令加入子代理的动态上下文。正文有 400 token 估算上限。 [授权书](../../../crates/kiana-session/src/role_charter.rs) · [Fleet 授权边界](../../../crates/kiana-session/src/fleet/authority.rs)

DAG 工作流将节点依赖、代理任务与人工门编排在同一份定义中。命名定义位于 `.kiana/workflows/<id>.yaml`，启动前会校验节点及图结构。运行时记录状态与检查点，支持查询、等待人工决定、取消和恢复。 [工作流定义](../../../crates/kiana-session/src/workflow/definition.rs) · [依赖图校验](../../../crates/kiana-session/src/workflow/graph.rs)

### 查询工作流中的派工

通过个人 PM 查看当前任务的执行进展。接入 Host API 的客户端可按下文查询工作流。对同一节点的多次运行，用图版本、派工时间和 `agent_id` 区分。

接入本地 Host 时，通过已授权的 `GET /api/v1/workflows/{id}?space_id=…` 读取当前对话中该定义的最新运行。先核对 `run.run_id` 和 `run.work_uid`。Space 进度事件不附带执行者明细或评审正文。只读查询不会接管执行权。离线检查点里尚未结束的执行者按暂停显示。

| 字段 | 如何解读 |
| --- | --- |
| `run.activity` | `total` 是匹配这次运行和所属 Work 的派工总数，`workers` 返回最近 32 条。空列表表示没有关联记录，旧检查点也可能出现这种情况。`null` 表示无法读取明细。 |
| `workers[].needs_approval` | 原生 Fleet 仅用这个标记表示当前是否等待审批。它不提供审批历史，也无法证明某个操作曾获准。 |
| `workers[].requests` | 有预算记录时，`admitted`、`settled`、`declined` 是这名执行者的累计次数。`settled` 已计入 `admitted`。`recent` 最多保留最近 8 次决定。字段值为 `null` 时无法从这里判断请求次数。 |
| `requests.recent[]` | `reserved` 已获准并保留预估费用，实际发送和最终用量仍待确认。`settled` 已按可核对的用量结算。`declined` 在准入阶段被拒绝，可对比 `estimate_usd` 和当时的 `available_usd`。 |
| `run.budget` | 所属 Work 多次运行共用的预算。执行者的单次请求受其自身额度限制。预留、释放和重试规则见[怎么看剩余预算](agent-and-work.md#怎么看剩余预算)。 |

Host 异常退出后，未结算的执行者只能查看最后保存的检查点。旧进程中受预算限制的 Work 执行者不可直接原地恢复，原分配额度会保留。请核对余额和已有结果，再通过工作流重新派工。

运行明细不包含任务提示词、工具参数或模型原始输出。它可用于定位故障。交付验收仍需核对签名回执及证据。[派工记录](../../../crates/kiana-session/src/fleet/activity.rs) · [查询与恢复](../../../crates/kiana-session/src/work_engine/workflows/inspection.rs)

## 快速开始（宿主 API）

CLI/TUI 可在普通本地会话中直接委派。如果自行指定 `defaultTools` 或启动工具列表，请按需加入委派工具。以下步骤面向嵌入 `kiana-session` 的 Rust 宿主。

### 1. 写一个定义文件

```bash
mkdir -p .kiana/agents
cat > .kiana/agents/reviewer.md <<'EOF'
---
description: Review code changes without editing files
tools: [read, grep, find, ls]
permissionMode: read-only
model: inherit
---
You are a read-only code review subagent. Inspect the requested changes,
report concrete problems with file paths, and do not modify files.
EOF
```

### 2. 加载并启动

```rust
use kiana_session::agent_definition::AgentDefinitionLoader;
use kiana_session::subagent::SubagentRuntimeOptions;

let cwd = std::env::current_dir().expect("current dir");
// 生产路径使用 SettingsManager::is_project_trusted() 的最终值。
let project_trusted = true;
let report = AgentDefinitionLoader::with_default_roots(&cwd, project_trusted).load();
for error in &report.errors {
    eprintln!("agent definition error: {error}");
}

let definition = report
    .get("reviewer")
    .cloned()
    .expect("reviewer agent definition");

let outcome = session
    .spawn_subagent(
        definition,
        SubagentRuntimeOptions::default(),
        "检查 src/ 中的错误处理，列出三个最重要的问题",
        None, // 可选的 CancellationToken
    )
    .await?;

println!("terminal: {:?}", outcome.terminal);
if let Some(result) = outcome.terminal.result {
    println!("{result}");
}
```

只想用内置定义时，可以少写一步加载：

```rust
let outcome = session
    .spawn_named_subagent(
        "general-purpose",
        SubagentRuntimeOptions::default(),
        "总结这个仓库的会话恢复逻辑",
        None,
    )
    .await?;
```

`spawn_named_subagent` 从默认目录（用户、项目、策略，加上内置定义）按名字查找。项目目录仅在项目受信任时参与查找。名字不存在时错误信息会列出可用名字。内置定义始终包含 `general-purpose`、`explore`、`plan`、`reviewer`。

内置助手各有固定职责和交结果格式（先结论，再列 `文件:行号` 依据，最后列没查到/不确定的内容，不贴大段文件内容）：

| 内置助手 | 默认工具与权限 | 默认项目指令 | 说明 |
| --- | --- | --- | --- |
| `general-purpose` | 继承父工具表；继承父权限模式 | 继承 | 完成完整委派任务（调研或实现）；有验收标准时按标准自检，没有自动检查条件时可省略并记为 `Unverified` |
| `explore` | `read`、`ls`、`grep`、`find`；只读 | 省略 | 只读查代码，可省略 `acceptance_criteria`。委派时用 `task` 的可选参数 `thoroughness`（`quick`/`medium`/`thorough`，默认 `medium`）指定快速、中等或彻底三档细致程度；只在 `subagent_type` 为 `explore`（或省略）时可传，传给其他类型会报错 |
| `plan` | `read`、`ls`、`grep`、`find`；只读 | 省略 | 只读做实施计划（可省略 `acceptance_criteria`），与主会话 plan mode 共用基础计划要求，并包含目标与范围、要改的文件（带 `文件:行号` 依据）、有序步骤、验证方式和风险/未决问题 |
| `reviewer` | `read`、`ls`、`grep`、`find`、`git_status`、`git_diff`；只读 | 继承 | 可省略 `acceptance_criteria`。用 `git_status`/`git_diff` 和只读工具审查改动，审查重点与严重程度与 `/review` 一致；默认按结论 + 带严重程度的依据汇报，任务要求 JSON 时返回 `/review` 可解析的 findings JSON。仍在允许列表内且确认来自内置 `git-tools` 扩展的只读 git 工具按子代理当前工作目录受限放行（见“权限继承与收窄”），写文件和执行 shell 仍被拒绝。若父会话未激活 `git_status`/`git_diff`（如 `--tools` 限制、非 Git 目录无 `git_status` 或远端会话），则退回只用文件只读工具审查 |

## 定义子代理

### 文件位置与覆盖顺序

一个子代理是一份 Markdown 文件：`---` 包围的 frontmatter 是配置，正文是 system prompt。

| 来源 | 位置 | 默认是否加载 | 说明 |
| --- | --- | --- | --- |
| `builtin` | 代码内置 | 总是 | `general-purpose`、`explore`、`plan`、`reviewer` |
| `plugin` | 宿主调用 `AgentDefinitionLoader::add_plugin_dir` | 否 | 插件目录 |
| `user` | `<agentDir>/agents`（默认 `~/.kiana/agent/agents`） | 是 | 用户级定义 |
| `project` | `<cwd>/.kiana/agents` | 仅项目受信任时 | 项目级定义 |
| `policy` | `/etc/kiana/agents` | 仅 Unix | 系统策略目录 |
| `flag` | `--agents <json>` 或 `--agents @<文件>`，也可由宿主添加 | 否 | 接受以子代理名称为键的 JSON 对象；定义仅在本次启动中生效 |

覆盖优先级固定为 `builtin < plugin < user < project < policy < flag`，与目录添加顺序无关；同名定义以后者为准。

补充：

- `AgentDefinitionLoader::with_default_roots(cwd, project_trusted)` 始终包含 `builtin`，加入 `user` 和适用平台的 `policy` 目录。只有 `project_trusted` 为 `true` 时才加入 `<cwd>/.kiana/agents`。
- 调用方负责判定项目信任并把结果传给加载器。生产路径使用 `SettingsManager::is_project_trusted()`，未受信时跳过项目 agents。
- 单个文件解析失败只记录到 `AgentDefinitionLoadReport::errors`，不会中止整个目录。
- 单个文件上限 1 MiB。
- 加载器不做文件监听；重新加载需要再次调用 `load()`。

### Markdown 格式

```markdown
---
name: reviewer
description: Review code changes without editing files
tools: [read, grep, find, ls]
disallowedTools: [bash]
model: inherit
effort: medium
permissionMode: read-only
maxTurns: 12
isolation: shared
initialPrompt: Start by reading the requested diff.
omitClaudeMd: true
---
You are a read-only code review subagent. Report concrete problems with file paths.
```

`name` 缺省取文件名（去掉扩展名）；`description` 和正文（system prompt）必填。frontmatter 字段名区分大小写，未知字段直接报错，但只影响该文件。

### frontmatter 字段参考

| 字段 | 类型 | 缺省 | 当前行为 |
| --- | --- | --- | --- |
| `name` | string | 文件名 stem | 定义名；需非空 |
| `id` | string | 无 | Phase 4 profile 身份；只解析与透传给宿主 |
| `revision` | 正整数 | 无 | Phase 4 profile 修订号 |
| `kind` | string | 无 | Phase 4 profile 种类 |
| `capabilities` | string 或 string[] | 空 | Phase 4 能力引用；只解析与透传，重复项报错 |
| `schemaVersion` | 正整数 | 无 | 定义 schema 版本；使用 Phase 4 facet 且声明 1 时报错 |
| `description` | string | 无（必填） | 给父代理看的能力说明 |
| `prompt` | string | 正文 | JSON 定义可直接给 `prompt`；Markdown 正文优先 |
| `tools` | string 或 string[] | 继承父代理全部工具 | allowlist；`*` 等价于全部，空数组表示没有工具 |
| `disallowedTools` | string 或 string[] | 空 | denylist；始终优先于 allowlist |
| `model` | string | `inherit` | `inherit`（大小写不敏感）或模型名；具名模型找不到时显式报错，不回退 |
| `effort` | 枚举或正整数 | 无 | 显式运行选项优先，其次用枚举档位，再回退到父会话。运行时按目标模型支持的档位调整。正整数表示 token 预算，不转换成固定档位。见 [runner.rs](../../../crates/kiana-session/src/subagent/runner.rs) |
| `permissionMode` | string | 继承父模式 | 只能比父代理更严；见下表 |
| `mcpServers` | string 或数组 | 空 | 已解析保存，子代理运行时不挂载 |
| `hooks` | JSON | 无 | 已原样保存，子代理运行时不执行 |
| `skills` | string 或 string[] | 空 | 只在 system prompt 里列出技能名，**不加载技能正文** |
| `maxTurns` | 正整数 | 30 | 超过后写 `failed` + `turn_capped` 并中止；快到上限（剩余约 2 轮）时提醒一次收尾，错误里附最后一条非空结论 |
| `memory` | `user`/`project`/`local` | 无 | 已解析，子代理运行时不消费记忆 |
| `background` | bool | `false` | 已解析，但不会自动转成后台任务（见“后台任务与通知”） |
| `isolation` | `shared`/`worktree`/`cow-clone` | `shared` | 工作区隔离模式 |
| `initialPrompt` | string | 无 | 子会话 transcript 为空时先写入的文本 |
| `omitClaudeMd` | bool | `false` | 设为 `true` 时省略从父会话继承的项目指令。内置 `explore`、`plan` 默认开启此标志，`reviewer` 默认继承项目指令 |

接受的值和别名：

| 字段 | 可用值 |
| --- | --- |
| `permissionMode` | `read-only`、`workspace`、`default`、`accept-edits`、`bypass`；另接受 `readonly`/`plan`/`ro`、`ask`、`acceptedits`/`accept`/`workspace-write`、`bypass-permissions`/`danger-full-access` 等别名；`dontAsk`/`auto` 映射到 `default`。子代理不能从非 Workspace 父会话获得 `workspace` |
| `isolation` | `shared`/`none`、`worktree`/`git-worktree`、`cow-clone`/`cowclone`/`reflink`/`overlayfs` |
| `background` | YAML 布尔，或字符串 `true`/`false`/`yes`/`no`/`on`/`off`/`1`/`0` |

frontmatter 解析器是手写的 YAML 子集：支持 map、sequence、行内数组、引号、布尔、null、整数、浮点与行内注释；多行折叠（`|`/`>`）、锚点等复杂写法会显式报错。

### 工具选择与命名空间

工具名先被规范化为带命名空间的形式：`builtin:read`、`mcp:<server>:<tool>`、`plugin:<plugin>:<tool>`、`ext:<name>`。模式匹配同时检查规范展示名和原始工具名（裸名字不会跨命名空间匹配同名工具）。

| 写法 | 含义 |
| --- | --- |
| `*` | 全部工具 |
| `read` | 原始名精确匹配；内建 `read` |
| `builtin:*` | 全部内建工具 |
| `mcp:github:*` | 某个 MCP server 的全部工具 |
| `mcp__github__*` | 同上，兼容 `kiana-policy` 的规则写法 |
| `plugin:ci:*` | 某个插件的全部工具 |

规则：

- `tools` 缺省或 `*` → 继承父代理当前可调用工具表。
- `tools: []` → 没有任何工具，不是“继承全部”。
- `disallowedTools` 在 schema 与 dispatch 两处都检查；即使父规则里有更宽的 `Allow` 也不能把它放回来。
- 父代理工具表已经应用了激活名单、exposure 与 `--exclude-tools` 过滤；子代理只能在这张表内取子集。
- 如果父会话启用了记忆且 `memory` 工具可调用，子代理默认也会继承它，除非被 `tools`/`disallowedTools` 收窄。

### 隔离模式

| 模式 | 实现 | 适用场景 | 限制 |
| --- | --- | --- | --- |
| `shared` | 直接使用父会话目录 | 只读调研、无副作用任务 | 无隔离 |
| `worktree` | `git worktree add --detach` | 并行改代码 | 需要 git 仓库和外部 `git`；不自动带入父工作区未提交改动 |
| `cow-clone` | btrfs/XFS reflink，失败后尝试 overlayfs | 非 git 项目或完整目录克隆 | reflink 依赖文件系统；overlayfs 需要 root/CAP_SYS_ADMIN |

隔离状态目录默认是 `<cwd>/.kiana/subagents`；`IsolationOptions::state_dir` 可覆盖。`shared` 不写 ownership 记录，也不会创建该目录。

隔离不可用时返回 `IsolationError::Unsupported`，**不会静默退化成 `shared`**。`SubagentRuntime` 被丢弃时会清理隔离工作区；进程启动时还会扫描 ownership 记录，清理崩溃遗留的资源。

## 创建与运行协议

### 父上下文快照

`AgentSession::subagent_parent_context()` 构造父上下文：

- `tools`：父会话 `get_callable_tools()` 的不可变快照（已应用激活名单、exposure 与 exclude 过滤）。
- `allowed_tools`：`ToolPermissionSet::all()`；真正的收窄发生在与子代理定义求交时。
- `permission_policy` / `permission_mode`：取当前权限引擎的策略与模式；父会话的“总是允许”记录**不**复制。
- `model`：父会话当前模型；`model: inherit` 使用它。
- `project_context` 是父会话系统提示指令的快照。所有子代理（包括自定义助手）的 system prompt 开头都会先注入 `<environment>` 段（当前工作目录、日期 `YYYY-MM-DD`、操作系统与架构），再接原助手提示词，原内容不改动。子代理默认将 `project_context` 追加到自己的系统提示，`omitClaudeMd: true` 时跳过整段。按需子目录指令保留在父会话的请求 overlay 中。[项目指令](project-instructions.md#子目录与子代理)
- `provider_capabilities`：默认全 false；`AgentSession` 当前没有声明 prompt cache 能力。
- `loop_guard`：父会话当前防死循环配置的快照；子助手据此新建独立 `LoopGuard`，父会话没有配置时用默认配置，显式 `enabled=false` 时保持关闭。

### 入口方法

| 方法 | 作用 |
| --- | --- |
| `subagent_parent_context()` | 生成父上下文快照 |
| `prepare_subagent(definition, options)` | 建立独立 tool pool、system prompt、权限上下文、token 预算、transcript，可选隔离工作区；**不启动模型循环** |
| `spawn_subagent(definition, options, prompt, cancel)` | `prepare` + `run_subagent`，驱动完整模型循环；返回 `SubagentRunOutcome`，并按 `acceptance_criteria` 自动判定验收；有改动的隔离工作区保留并在 `outcome.isolation` 报告路径 |
| `spawn_named_subagent(name, options, prompt, cancel)` | 从默认目录（含内置定义）按名字加载定义后调用 `spawn_subagent` |
| `resume_subagent(definition, options, session_path)` | 打开已有子会话，复用 transcript；工具与权限按当前父上下文重建 |
| `resume_and_run_subagent(definition, options, session_path, prompt, cancel)` | `resume_subagent` + `run_subagent` |

`resume_subagent` 会校验会话里的 `kiana.subagent.link`：agent 名或父会话 id 不匹配时返回 `ResumeMismatch`；缺少链接条目返回 `MissingLink`。恢复时不会重新创建隔离工作区，而是沿用子会话 header 记录的 cwd；记录的目录已不存在（无改动的隔离运行会被清理）时退回父上下文 cwd，调用方也可以自行重建工作区或改用 `shared`。

### 手动驱动协议

如果宿主想自己控制模型循环，可以只用 `prepare_subagent`：

1. 用 `runtime.system_prompt()` 作为 system prompt。
2. 用 `runtime.tool_schemas()` 交给模型；工具调用通过 `runtime.dispatch_tool(tool_call_id, tool_name, args)` 执行。
3. `dispatch_tool` 的顺序固定为：工具表注册检查 → allow/deny 二次检查 → 权限引擎 → 执行。
4. 流式 chunk 通过 `runtime.record_chunk(...)` 累积 usage/receipt；结束时调用 `try_set_terminal(...)`。

直接调用工具实现会绕过 allow/deny 与权限引擎，因此宿主应始终走 `dispatch_tool`。

### 结果契约

`SubagentRunOutcome` 的字段：

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `terminal` | `SubagentTerminalState` | 终态、`stop_reason`、结果/错误文本、usage、`seq` |
| `messages` | `AgentMessage[]` | 运行结束时的完整子会话 transcript |
| `usage` | `SubagentUsage` | 累计输入/输出/缓存 token 与费用 |
| `receipts` | `ToolReceipt[]` | 每次工具执行的参数/输出 sha256、状态与稳定序号 |
| `output` | `JsonValue?` | 配置了 yield 契约时的装配输出 |
| `acceptance` | `AcceptanceReport?` | 终态验收报告；`spawn_subagent` 会按 options 自动填充 |
| `session_file` | `string?` | 持久化子会话路径；内存会话为 `None` |

`terminal` 取值：`completed`、`failed`、`cancelled`、`timed_out`、`polling_timed_out`。

`stop_reason` 说明提前结束的原因，可取 `token_capped`、`turn_capped`、`cost_capped`、`time_capped`、`loop_capped`、`model_length_capped`、`permission_denied` 或 `error`。例如 token 预算耗尽时终态是 `failed`，`stop_reason` 是 `token_capped`。工作流运行明细另有诊断值 `budget_declined`，表示执行者失败且最近一次请求被预算准入检查拒绝。

成功结果的文本按以下优先级产生：yield 装配输出的 JSON 字符串 → 最后一条 assistant 文本。两者都没有时不会兜底成 `"completed"`：运行时会追问一次结论，仍为空则写 `failed` + `error`，错误文本包含“没有给出结果”、执行步数与读过的文件。

`acceptance` 支持 `file:<path> exists`、`file:<path> non-empty`、`file:<path> json-valid`、[`file:<path> json-exact:<JSON>`](agent-and-work.md#让验收检查-json-内容)、`file:<path> csv-columns:[...]`、`file_written:<path>`、`tests_passed:<command>` 等 criterion；无法用代码判定的条目会记为 `unverified`，criteria 为空时报告也是显式的 `unverified`，不会静默通过。普通 Agent 委派（`AllowUnverified`）下 `unverified` 不使运行失败；Project PM 派工（`RequirePassed`）要求非空 criteria，未通过或无法验证都不能算通过。

终态槽只允许写入一次（`TerminalCell::try_set_terminal`）：完成、超时、取消同时发生时先到者赢，后到者不会覆盖，`seq` 从 1 开始。

子代理**不会自动把结果写回父会话**：`spawn_subagent` 只返回 `SubagentRunOutcome`，由调用方决定如何展示或持久化。子会话自身带 `parentSession` header 和 `kiana.subagent.link` 自定义条目；父会话侧的 `kiana.subagent.spawned` 记录需要显式调用 `record_spawn_in_parent`（当前生产入口没有调用它）。

### yield 工具

如果 `SubagentRuntimeOptions.yield_contract` 存在，运行时会额外注册一个名为 `yield` 的工具：

- payload 形状：`{"label":"summary","value":...}`、`{"labels":{"summary":...}}`，或直接 `{"summary":...}`。
- 同一 label 的数组增量 append；标量和对象后提交者覆盖。
- `Strict` 模式下类型变化或 schema 校验失败会报错；`Permissive` 模式记录 warning 后接受。
- 失败重试上限默认 2 次；超过后 `exhausted=true`，调用方应把子代理置为失败，而不是把不完整结果当成功。
- 失败的提交不会写进装配状态：下一次提交从上一次成功的 label 继续，不会把错误内容重复 append。
- 模型结束回合时 runner 会调用最终校验（`finish()`）：`required` 字段缺失或 schema 不合法时子代理终态为 `failed`，不会把半成品当成功。只区分“从未调用 yield”（回退到最后一条 assistant 文本）与“调用过但结果不完整”（判失败）。
- 最终装配结果放入 `SubagentRunOutcome.output`，并序列化进 `terminal.result`（文本走 `kiana-json`，与 `JSON.stringify` 的数字/键序一致）。

## 防死循环、轮数上限与结果收尾

- **继承防死循环**：子助手使用和主对话相同的 loop guard 规则，启动时从父会话继承 `LoopGuardConfig`；父会话没有配置时使用默认配置，父会话显式关闭（`enabled=false`）时保持关闭。每个子助手创建独立的 `LoopGuard` 实例，不与父会话共享计数。
- **轮数上限**：`maxTurns` 缺省为 30，助手定义里可以覆盖。剩余约 2 轮且尚未提醒过时，运行时会提醒助手收尾并交回已查到的内容；`maxTurns=1` 不会因此多发一轮。超过上限时终态为 `failed`、`stop_reason` 为 `turn_capped`，错误文本保留 `maxTurns limit (N) exceeded` 前缀并附最后一条非空 assistant 结论（没有留下文字时明确说明）。
- **空结果不写成功**：最后一条 assistant 文本为空时，运行时会追问一次结论；仍然为空则终态为 `failed`、`stop_reason` 为 `error`，错误文本包含“没有给出结果”、执行步数/轮数以及读过的文件（按读取工具参数里的路径去重并限量）。不再用 `"completed"` 兜底。
- **四种未完成情况可区分**：被防死循环硬停写 `failed` + `loop_capped`，到达轮数上限写 `failed` + `turn_capped`，空结果写 `failed` + `error` 并带“没有给出结果”，超时写 `timed_out`。都不写成成功。
- **父会话收到失败回执**：`task` 工具返回的结果 `is_error=true` 时，在原有 `task failed: ... (stop reason: ...)` 之后追加“结果不完整：可以自己接着做，或者缩小范围后重新派一次。”，并保留 `status`/`terminal` 等 details。

## 权限继承与收窄

子代理的权限在三个层次上做“只能收窄”的投影：

1. **工具集合**：有效集合 = 父代理可调用工具表 ∩ 父允许集合 ∩ 子代理 `tools`，再减去 `disallowedTools`。
2. **显式 denylist**：`disallowedTools` 在 schema 与 dispatch 两处都检查，先于权限引擎规则。
3. **权限引擎**：复用父策略的规则与工作区，模式取更严者。四个非 Workspace 模式的严格度顺序为 `read-only < default < accept-edits < bypass`；`Workspace` 按读/写/执行分维度处理：非 Workspace 父会话不能把子代理提升为 `Workspace`，`Workspace` 父会话只允许收窄为 `read-only`。

关键行为：

- 父会话的“总是允许”（session allow）**不继承**；父代理批准过的操作不会泄漏给子代理。
- headless 子代理没有交互 UI：权限引擎返回 `Ask` 时一律转换成 `Deny`，不会触及工具实现。
- 交互模式（`SubagentApprovalMode::Interactive`）遇到 `Ask` 时，[运行时](../../../crates/kiana-session/src/subagent/runtime.rs)通过审批代理等待决定。批准只对发起请求的那次工具调用有效。执行前会再次核对参数摘要、授权范围和策略。缺少审批代理或有效绑定时不会执行。
- 隔离模式下，权限策略的 `workspace_roots` 会被替换为子代理工作区；相对路径规则按子代理 cwd 重新解析，依赖绝对路径的规则不受影响。
- 父会话工具注册表里的 MCP annotations 会随父上下文快照传给子代理：`destructiveHint`/`openWorldHint` 仍强制 `Ask`（headless 下转 `Deny`），`readOnlyHint` 只收紧、不放行；显式 deny 规则优先于任何 hint。
- 子代理调用 `git_status`/`git_diff` 时，临时 `Allow` 只适用于工具池里最终生效的宿主 Git 执行器，以及授权目录内当前工作目录下的普通 Git 管理目录。Git 链接工作树、从仓库子目录发现的上级仓库以及使用外部对象目录的仓库先按普通权限判断；原判断允许但管理目录无法确认时拒绝。路径 Deny/Ask 规则检查已识别的 Git 管理目录和可能包含在结果中的路径；无法识别的管理目录不在该范围检查内，Git 配置和环境也可能引入其他读取；`git_diff` 的 `path` 必须是工作目录内的字面相对路径，不接受通配符、`..` 或绝对路径。SDK 或其它扩展注册的同名工具按普通 `Other` 工具处理；父策略显式 Deny/Ask 规则仍优先，headless 下 `Ask` 仍转 `Deny`。
- 扩展在子代理中通过 `ctx.executeTool` 或 `ctx.tools[i].execute` 发起嵌套调用时，[嵌套调用检查](../../../crates/kiana-session/src/subagent/nested_scope/execute.rs)仍使用该子代理的工具范围和权限。即使父会话能执行某个工具，子代理也可能被拒绝。

## 并发、取消与队列

- Kiana **没有**为子代理提供内建并发上限、排队、重试或公平调度。每个 `SubagentRuntime` 是独立实例，宿主可以并发驱动多个；`sidechain_id` 用来区分同一父会话下的并行子代理。
- `SubagentRuntimeOptions.depth` 是元数据，直接子代理为 1；代码没有强制最大嵌套深度，也没有把子代理创建能力放进子代理工具池，因此运行时不会自动产生“孙代理”。
- 取消通过 `CancellationToken` 传入 `spawn_subagent` / `run_subagent`；触发后中止当前 run，终态为 `cancelled`。
- `maxTurns` 缺省为 30，在每个 turn 开始时计数；快到上限时提醒一次收尾，超过后写 `failed` + `turn_capped` 并中止，错误保留 `maxTurns limit (N) exceeded` 前缀并附最后一条非空 assistant 结论。
- token 预算按输入、输出、缓存读、缓存写四项累计；预算耗尽写 `failed` + `token_capped`，并中止 run。
- 没有自动超时定时器：`SubagentRuntime::timeout()` 和 `timed_out` / `polling_timed_out` 终态存在，但需要宿主或后台任务层显式调用。
- `fork` 字段当前只参与 prompt cache 共享判定，不会把父 transcript 前缀复制进子会话。prompt cache 共享还要求显式 `share_prompt_cache=true` 且 provider 声明 `prompt_cache=true`；`AgentSession` 构造的父上下文没有声明该能力，因此通过 `spawn_subagent` 实际不会开启。
- 子代理会话默认是内存会话；只有设置 `SubagentRuntimeOptions.session_dir` 才会落盘。落盘后才能用 `resume_subagent` 恢复。

## 工作区隔离与清理

- `worktree` 使用 `git worktree add --detach` 创建独立工作树；如果父 cwd 位于仓库子目录，子代理工作区会映射到 worktree 内对应的相对子目录。
- 在 Windows 上，Fleet 只有确认父会话的短路径和 Git 报告的项目根目录指向同一个目录，才会按这两种写法把规则带入工作树。可写范围仍取父权限和角色范围的交集。父会话的只读、禁读、拒绝和审批要求也保留，尚未创建的文件也受约束。
- 在 Windows 上，Kiana 会先确认普通盘符路径或网络共享路径指向同一目录，再把它交给 Git 和子代理。续跑时仍按原项目的规范路径核对身份。路径可以包含空格和中文。如果无法确认目录相同，或 Git 报告路径过长，请将项目或工作树状态目录移到更短的路径。
- `cow-clone` 先尝试逐文件 `FICLONE`（btrfs/XFS reflink），失败后尝试 overlayfs。两者都不可用时显式返回 `Unsupported`。克隆目录位于仓库内时，父 cwd 必须是 git 仓库顶层：子目录克隆里没有 `.git`，子代理的 git 命令会向上发现原仓库并改写父 checkout，因此显式拒绝（改用 `worktree` 或从仓库根运行）。linked worktree / submodule 的 `.git` 是 `gitdir:` 指针文件，克隆无法把它物化成独立仓库，同样显式拒绝。
- 隔离能力还包括 baseline/delta：`capture_baseline` 记录 HEAD、staged、unstaged、untracked 与 nested repo；`capture_delta` 先在临时 index 上重建 baseline 快照（HEAD + staged + unstaged + untracked），再以 index→worktree 生成可被 `git apply --binary` 重放的补丁（untracked 文件的 mode-only 变化也会生成 mode 补丁，应用后按 `new mode` 复核权限）。因此脏父工作区的既有改动不会混进子代理的 delta，baseline 时的 untracked 文件被修改/删除或 `git add` 成 tracked 都表现为修改/删除，而不是“新建”；`apply_delta` 负责应用，且要求传入的根就是 delta 捕获时的仓库根（在子目录应用会被拒绝，避免 `git apply` 静默跳过目录外路径）。`create_workspace` 不会自动把父工作区的未提交改动 seed 进 worktree。baseline 会序列化成 JSON，无法表示非 UTF-8 文件名：这类路径在 baseline 里以 `skipped` 报告，delta 遇到时显式返回 `DeltaUnsupported`，不会静默漏掉改动；因大小/类型被 baseline 跳过的路径同样无法生成可应用到 baseline 快照的补丁，delta 会显式失败。delta 只覆盖 git 跟踪与 untracked（非 ignored）文件：写进 `.gitignore` 的交付物不会出现在 `capture_delta` 里，`/tasks apply` 会在写盘前检查副本里的 ignored 改动（根仓库和 nested 仓库都比对），发现补丁合不进去的交付物时拒绝合入并保留副本，需要把它们移到未忽略路径或显式 `/tasks discard <编号>`，不会出现“补丁合上了但文件丢了”。
- 生产入口 `spawn_subagent` 的收尾策略：终态后**有改动（或保留必要）就保留**独立副本（ownership 记录标记 `retained`），**无改动才自动清理**。保留时把创建/运行前的 baseline 快照和验收标准写入 `<state_dir>/changes/<id>.json`（`version: 1`，JSON 经 `kiana-json` 读写），因此关掉程序再打开，`/tasks` 依然能找到这些副本并重新计算最新差异（副本后来 `resume_subagent` 继续改过、或子代理在副本里 `git commit` 过，也会重新捕获）。同一副本恢复后再次结束不会用新 baseline 覆盖最早记录，新旧验收标准按出现顺序合并保留，所以续跑前一轮的改动不会从补丁里消失；没有改动的续跑也不会把仍有旧改动的副本当成无改动清理。`retained` 记录不会被启动 sweep 回收；有改动但 ownership 记录写入失败时，`outcome.isolation.retain_error` 会携带错误且 `retained=false`：本进程仍靠 `Drop` 守卫保住工作区，但下一个进程的 sweep 可能回收它。`cow-clone`/`overlayfs` 复制的是父工作区当前状态，无法区分父改动与子代理改动，因此一律按“有改动”保留。
- 副本改动不会悄悄留在 `.kiana/subagents` 里让任务显示“完成”就算交付。`task` 工具回执在副本保留时会明确写出「改了 N 个文件，还没有放进你的项目」、副本编号/目录和三个选择（放入、看差异、丢掉）。默认状态目录 `<root>/.kiana/subagents` 在创建隔离工作区时会被幂等追加进 git common dir 的 `info/exclude`（`.kiana/subagents/`），不修改用户跟踪的 `.gitignore`，因此 `git status` 不会列出这批副本目录；调用方自定义了 `state_dir` 时不改动全局排除文件。
- 用户在终端（经典/headless `-p` 的 `/tasks` 文本入口同样支持）可以用 `/tasks` 处理副本：
  - `/tasks`：列出后台任务，并在下方列出「未放进项目的隔离副本」：每个副本的文件改动数、目录、占用磁盘空间，以及 `apply` / `diff` / `discard` 提示。没有后台任务管理器时也会显示这一段；完全没有副本时输出保持原样。
  - `/tasks diff <编号>`：重新捕获该副本相对 baseline 的最新 delta，输出改动文件清单和补丁 diff（超长补丁截断展示）。
  - `/tasks apply <编号>...`（支持编号唯一前缀，或 `--all` 全部合入，可与 `--check` 组合）：先把每个副本的最新 delta 在用户真实仓库里做 `git apply --check` 预检；只要与用户未提交的改动或当前文件内容冲突，就拒绝写入并列出冲突文件位置（原始未提交改动一行不少，副本保留），提示可以把冲突交给助手解决。预检通过后，在临时 git worktree 中重建「用户当前未提交状态 + 各副本补丁」并逐个 `git apply`：若两份副本文本合不来，报错明确指出是哪两份副本（编号）和冲突文件。补丁涉及的 nested 仓库会先按各自当前快照重建到临时树（复制 tracked 与非 ignored untracked 文件，不复制 nested `.git`），因此被 `.gitignore` 忽略的 nested checkout 也能接收补丁。补丁合并后，在临时 worktree 中运行合并后检查命令（优先用 `--check "<命令>"` 显式传入的若干条命令；未指定时自动收集各副本验收标准里的 `tests_passed:<命令>`，单条超时 180 秒）。每条检查保留发起它的副本原目录（相对 git 顶层），在临时合并树的对应目录运行，去重按“目录 + 命令”而不是只看命令文本。检查走当前会话的权限、审批与沙箱执行路径：工作区根、不可读路径和空间边界都重映射到临时合并树，原始 git 根用于权限规则换算，验收命令本身不会额外授予权限；需要审批但未获批准、权限拒绝或沙箱不可用时检查不会执行。任一命令非零退出即返回「合并后没有通过」并列出参与的副本编号，用户项目完全不变、所有副本保留（对应 ADR-W08：合并后把整体当新版本重新检查，不把合并前各自通过当成整体完成）。检查期间还会比对一个项目状态指纹，若用户在验证期间又改了文件则中止写入。合回入口接收调用方的 `CancellationToken`：准备阶段、每条检查前后和写回前都会检查，取消后不写项目、副本保留（没有配置检查命令时同样生效）。只有全部检查通过后才把补丁写回用户仓库（先全量 check 再 apply），写回成功后删除已合入副本的 worktree/克隆目录、ownership 记录和交接 sidecar；若连 `--check` 和 `tests_passed:` 都没有，会明确说明「未配置合并后检查命令」而不是谎称测过。
  - 如果副本修改了 Git 忽略的文件，合回会停止并保留副本。提示用 Git 的相对路径（如 `build/artifact.bin`）标出文件，Windows 上也用 `/` 分隔目录。
  - `/tasks discard <编号>...`：删除副本工作区、`git worktree` 登记、ownership 记录和交接 sidecar，不改动用户项目。
  - 设置 `workbench.subagentAutoApply: true`（放在 `workbench` 下是因为其 schema 允许扩展键，不触发未知顶层字段报错；当前尚未提升为独立的严格类型化 settings 字段）可开启「没有冲突就自动放进项目」：前台 `task` 工具完成且副本被保留时自动执行同一套冲突预检 + 临时 worktree 合并 + 合并后检查流程；成功则在回执里写明已放进项目，失败则写明原因并保留副本。前台调用被取消时取消令牌会一路传给自动合入，检查被拒绝或取消都不会写项目；含 ignored 交付物时同样拒绝合入并保留副本。合并后检查命令失败会把回执标记为未全部完成（`is_error = true`），不会显示成全部完成。
- ownership 记录写在 `<state_dir>/ownership/<id>.json`；`Drop` 会清理工作区，启动时 `sweep_ownership_records` 清理崩溃遗留记录。加载记录时会校验路径在状态目录内（必须是严格后代）且符合本记录自己的 `<state>/worktrees|clones/<id>` 布局，拒绝被篡改的记录诱导删除其它会话的工作区；worktree 的 git 操作只对注册在该仓库里的 worktree 生效，伪造的 `gitRoot` 不会删除任意仓库的分支。记录里的 pid 是本进程时 sweep 跳过（同一进程里的 `/new`、`/resume` 可能还有别的会话在用），崩溃残留由下一次进程启动回收。`resume_subagent` 恢复上次的隔离工作区时会认领记录（pid 刷新为当前进程）并接管工作区句柄：认领前先 canonicalize 会话头里的路径，记录指向的工作区必须真实位于声明根之内；若记录仍被另一个存活进程持有（pid 不同且进程存在）则拒绝认领。有改动的恢复运行照常标记 `retained`，接管的工作区不会在提前失败时被 `Drop` 删除。
- 平台支持是 Linux 优先；overlayfs 需要 root/CAP_SYS_ADMIN，当前未实测（无特权环境会明确返回 `Unsupported`）。

## 后台任务与通知

子代理与后台任务共享同一套 journal / 通知机制；Phase 1c 提供显式的后台 Work 入口：

- 定义里的 `background: true` 只被解析保存；`spawn_subagent` 不会因此把子代理变成后台任务。后台执行需要宿主显式调用下面的后台 Work 入口。
- 真正可用的后台执行入口是 `bash` 工具的 `background: true` 参数，以及前台命令到达超时后自动转后台，需要启用 continuity 的 `background` 分项：
  - 本地交互终端和 `--serve` 默认开启；`-p`、SDK 需要显式设置；
  - settings 中设置 `"continuity": true` 或 `{"enabled":true,"background":true,...}`（该键不在 settings schema 的 58 个类型化键中，由运行时读取）；
  - 或设置 `KIANA_CONTINUITY=1`，用 `KIANA_CONTINUITY_BACKGROUND=0` 单独关闭后台能力。
- 启用后 `bash` 的 JSON Schema 会增加可选的 `background` 属性。`background: true` 和前台超时转后台都会立即返回 `task_<uuid>` 与输出文件路径，任务在 manager 拥有的 tokio task 中继续，父 turn 结束不会取消；`background: true` 的任务不受工具 `timeout` 限制，前台转后台的命令只启动一次，结果附已有输出尾部（最多 4 KiB）。
- 输出文件位于 `<continuity state dir>/background/<task_id>.output`，默认状态目录是 `<agentDir>/continuity`；单文件硬上限 8 MiB，使用 `O_NOFOLLOW` 打开，超限后截断并置 `outputTruncated`。
- 终态通知在下一轮 `run` 开始时作为 `kiana.background-task` 自定义消息注入父会话，包含 `taskId`、`terminalSeq`、`status`、`reason`、`exitCode`、`outputPath`、`outputBytes`、`outputTruncated`；`content` 仍是字符串，末尾附输出文件最后 2 KiB 的输出尾部，`details` 额外带 `outputTail`。
- 模型可以用 `background_task`（`status` / `output` / `wait`，`wait` 超时不取消任务）和 `cancel_background_task` 查看、等待和停止本会话的后台任务；两个工具绑定父会话 id，只接受本会话创建的任务，其他会话或不存在的 id 返回 `Background task not found: <task-id>`，**子代理不继承**这两个工具。子代理如需后台执行仍走显式后台 Work 入口。
- 后台 Work：`AgentSession::spawn_subagent_with_work_in_background(...)` /
  `spawn_named_subagent_with_work_in_background(...)` 在会话线程的常驻 `LocalSet`
  上运行 `!Send` 子代理，立即返回
  `BackgroundWorkHandle { taskId, workId, runId, outputPath }`。需要 continuity 的
  `background` 与 durable work 存储（`work`）；未显式传 `store` 时注入会话的
  durable 账本。Work 记录是权威状态，后台记录带 `workBacked` 标记；启动时
  `recover_work()` 先对账，再跑 background sweep，通用 sweep 不会落定
  `workBacked` 记录（只能由所属会话的 `recover_work` 对账）。
- 取消后台任务可用模型工具 `cancel_background_task` 或宿主 API `AgentSession::cancel_background_task(task_id)`。
  `start` 启动的 bash 任务会 abort 并立即抢占终态；后台 Work 只传播 `CancellationToken`
  （协作式），终态由 Work 生命周期写出后映射。
- 当前限制：journal 只做记录与一次性 CAS，**不是队列**；通知只投递到当前进程，跨进程投递未接线；`BackgroundTaskResumer` 没有生产实现，进程崩溃后启动 sweep 会把仍为 `Running` 的普通记录置为 `interrupted/process_lost`，不会收养或重跑子进程。`workBacked` 记录例外：sweep 保持它 Running，等所属会话启动时由 `recover_work` 对账；若所属会话不再打开，这条 attempt 记录会一直停在 Running（fail-closed，不会写错终态）。

## Work envelope 与崩溃恢复

Work 是宿主 opt-in 的结构化委派协议（[早期 Work 编排记录](../decisions/work-orchestration.md) Phase 1a）；默认 `spawn_subagent` 路径完全不变。

- 账本：`AgentSession::durable_work_store()` 在 continuity 启用且 `work` 未关闭时返回 `Arc<DurableWorkStore>`。每个父会话一个 `kiana.work_records` durable 文档，记录只有 `running` / `terminal` 两态。
- 注入：`WorkOptions.store` 被 `spawn_subagent_with_work` / `spawn_named_subagent_with_work` 与两个后台入口使用；不传时 Work 事件与结果不落盘（后台入口例外：它要求 durable 账本，缺省会自动注入）。
- 写前记录：运行前 `begin` 写入 Running（同一 workId 重复 begin 会在启动前拒绝），随后 `attach_session` 补齐持久会话文件；结束用一次 CAS `finish` 落定终态，只有赢家写入结果。
- 崩溃恢复：`AgentSession::recover_work()` 扫描本会话 Running 记录。默认 `recovery = Fail` 把 pid 已死的记录落定为 `Failed { stopReason: "interrupted" }` 并保留 `sessionFile`；`Recovery::Resume` 不自动重放，只把记录放进 `resumable`（Phase 1b 的 `resume_work` 由宿主显式调用）。只有 `pid == 当前进程` 且命中本进程活 Work 登记表的记录进入 `skipped_live`；其它 pid（包括仍存活的其它进程）不视为运行中——能读到账本已证明本进程持有会话目录租约，而 `kill(pid, 0)` 会因 pid 复用把崩溃记录永久误判为存活。
- 锚点：只有 `Success`，或“仍可被 `resume_work` 接受的 interrupted 记录”
  （`resumable && sessionFile`，即 lineage tip）保留 `resumedFrom` 占用；其余终态
  在 `finish` 成功后归还。`recover_work` 在落定终态后逐层修复，把非 tip 终态的
  占用全部释放，因此一条全崩溃的恢复链（W1←W2←W3）只有 tip 可恢复，原记录也不会
  永久不可重试。
- 后台 Work 对账：`recover_work` 用 `reconcile_background_work` 把 Work 的权威
  终态写回带 `backgroundTaskId` 的 attempt（`finish_task` 幂等；崩溃恢复落定的
  interrupted 映射为 task `interrupted/process_lost`）。`WorkRunOutcome.store_error`
  非空时后台入口会重读账本，只有本 run 的终态确实落账才发布 Completed。
- 图投影：`AgentSession::work_graph()` 从本会话 durable 账本重建 `WorkGraph`
  （节点 = WorkRecord，边 = `resumedFrom`）；`work_graph_set_view()` 按父会话分组
  返回跨会话集合。`runnable()` 标出 Running 记录与仍可恢复的 lineage tip，不启动
  任何 Work；编码把 `WorkId` 写成十进制字符串。
- 事件：`WorkEvent` 是提交后的投影——`Created` / `Started` 在 `begin` 成功后，
  `AcceptanceEvaluated` / `Terminal` 在 `finish` CAS 成功后；每个事件携带
  `planId`（`WorkOptions.plan_id`）。事件是 best-effort，权威状态仍是 WorkRecord。
- 遥测：每次账本提交后产生 `kiana.work.commit` span（operation/id/runId/
  parentSessionId/duration/status），不改变既有 agent-run/turn span。
- 报告：`WorkRecoveryReport { terminalized, resumable, skipped_live }`。
- 宿主应在会话启动时调用 `recover_work()`；它不是 `run` 的隐式步骤。

## Context Shadow（Phase 4）

先在空闲的 Work 会话输入 `/context peek`。Kiana 会列出当前能预览的分段、来源和字节数。它不会调用模型或消耗一次性授权。未来的输入、扩展转换和新增的工具结果仍会改变实际请求。未启用编辑时只显示元数据。

要让 PM 试提修改，把下列字段合并到用户设置 `~/.kiana/agent/settings.json`，再重新打开会话。两个实验开关默认都关，规则编译器默认在 `shadow` 档。项目设置无法替你同意编辑或选择整理模型。

```json
{
  "work": {
    "context": {
      "compiler": "on",
      "edits": "shadow",
      "manager": {
        "enabled": false,
        "model": "provider/model-id",
        "pmTier": "standard"
      }
    }
  }
}
```

1. 切入自己持有的 Work，使用支持 PM 工具的会话。`edits: "shadow"` 允许 PM 用 `propose_context_edit` 先读取 `peek`，再用返回的 `base` 和分段编号提交理由和改动。`/context` 或 `/context all` 显示结果，预览不会改变实际发送的历史。
2. 将 `edits` 改成 `"enforce"` 才能让 PM 的提议生效。它可删除、压缩改写、合并或置顶最多四段较早的普通助手文本。用户消息、系统指令、硬约束、工作台、推理块、工具调用与结果、当前轮次全部受保护。发送前宿主重新核对授权和每一段，独立重建请求并逐字节比对。过期、增大预算或越界的提议无法生效。
3. 在 `/context` 查看实际变动、记录编号和整理开销。用 `/context undo` 撤销当前编辑，也可附记录编号防止误撤。原始消息始终保留，下一次请求恢复规则编译结果。切换 Work、权限或分支后，旧提议不能沿用到新范围。

**自动整理会多发请求。** 将 `manager.model` 替换成已配置的精确 `渠道/模型`，再设置 `manager.enabled: true`。它与 `edits` 独立，开启后允许自动应用通过校验的编辑，即使手动工具只预览。只想观察 PM 时请保持 `manager.enabled: false`。

整理模型与 PM 必须使用同一渠道、接口类型和服务地址。每个用户回合最多发起一次整理，候选来自最早的 12 段可编辑回复，每段最多 400 个字符，另附脱敏的目标摘要和 Work 标识摘要。模型不可用、超过 20 秒或结果无效时继续使用原请求。自动整理不会把改动带到下一个用户回合。

| PM 档位 `pmTier` | 整理强度 | 最多影响的段数 |
| --- | --- | ---: |
| `strong` | 轻 | 1 |
| `standard`（默认） | 中 | 2 |
| `small` | 重 | 4 |

同一设置对象中的 `strongModels` 和 `smallModels` 接受精确的渠道和模型名数组。两者同时命中时优先使用轻档。Kiana 不根据名称猜测档位。

SDK 的 `AgentSession::context_shadow(options)` 仍提供 token 和分段差异。独立捕获快照、仅记录或仅预览都不会令 `is_enforced()` 返回真。只有本次运行确认带编辑的请求进入供应商流式调用，状态才会变成已应用。实现与实验见 [ADR-W03](../decisions/ADR-W03.md) 和 [对照实验](../reference/research-agent-work.md)。

## 限制与排查

| 现象 | 原因 | 处理 |
| --- | --- | --- |
| 在 TUI/CLI 里模型没有 `task` 工具 | 显式工具列表或排除规则限制了委派，或宿主没有提供本地派工能力 | 核对 `defaultTools`、`--tools`、`--exclude-tools` 与宿主权限；在显式列表中加入所需的委派工具 |
| `kiana --agents ...` 没有加载子代理 | 参数未传给当前会话，或内联 JSON、文件内容没有按名称定义子代理 | 用 `--agents <json>` 或 `--agents @<文件>` 启动，在 `/agents` 查看本会话的定义来源 |
| 定义文件没有被加载 | 加载器只在宿主调用 `load()`/`spawn_named_subagent` 时读取。未受信时跳过 `<cwd>/.kiana/agents` | 检查定义文件路径及 `AgentDefinitionLoadReport::errors`。项目未受信时用 `--approve` 启动本次运行，或在普通交互启动时通过项目信任选择器保存决定。在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源 |
| 定义文件报 unknown frontmatter field | 解析器只接受上表字段，且大小写敏感 | 删除或改正字段名；多行 `|`/`>` 也要改成单行/行内写法 |
| `spawn_named_subagent` 报 unknown subagent | 名字不存在或来源目录没有加载 | 错误信息会列出可用名字；内置 `general-purpose`/`explore`/`plan`/`reviewer` 始终可用 |
| 子代理没有工具或工具比预期少 | 有效工具 = 父工具表 ∩ `tools` − `disallowedTools`；`tools: []` 是空集 | 检查父会话的 `--tools`/`--exclude-tools`、exposure 和子代理定义 |
| 子代理工具调用被拒绝 | 父/子权限模式取更严者；headless 下 `Ask` → `Deny` | 提高父模式或调整规则；不要把 `bypass` 给不可信子代理 |
| 交互式审批没有弹卡 | 使用了 headless 模式、宿主没有接入审批代理、调用绑定失效，或权限规则已直接拒绝 | 核对运行模式、宿主审批记录和工具返回的拒绝原因 |
| worktree 隔离报 Unsupported | 不在 git 仓库、没有 commit、外部 `git` 不可用、状态目录不可写 | 先提交一个基线 commit；或改用 `shared`/`cow-clone` |
| worktree 里看不到父工作区的未提交改动 | `git worktree add` 从 HEAD 创建，不 seed 父 delta | 先提交，或由调用方用 `capture_baseline`/`capture_delta` 自行叠加 |
| overlayfs 报 Unsupported | 需要 root/CAP_SYS_ADMIN；当前只在 Linux 验证 | 用 `cow-clone` 的 reflink 路径，或改用 `worktree`/`shared` |
| resume 报 MissingLink / ResumeMismatch | 子会话没有 `kiana.subagent.link`，或 agent/父会话不匹配 | 只恢复由本运行时创建的会话；默认内存会话没有文件，需创建时设置 `session_dir` |
| resume 后工作目录不存在 | 恢复不重建隔离工作区；记录目录不存在时退回父 cwd | 需要继续在隔离工作区工作时自行重建，或改用 `shared` 后重新运行 |
| 隔离子代理的文件验收结果不符合预期 | 新建隔离运行在清理前以子代理工作区根目录检查相对路径。恢复时，原目录缺失会退回父 cwd | 核对恢复后的工作目录和验收路径，必要时重建隔离工作区后再运行 |
| 真实模型下行为与测试不同 | 模拟渠道的响应、价格和用量可能与实际渠道不同 | 核对渠道、模型、请求是否获准、用量和停止原因。若执行者已完成，继续检查节点对返回内容的校验结果 |

本页事实核对自 `crates/kiana-session/src/subagent/`、`crates/kiana-session/src/agent_definition/mod.rs`、`crates/kiana-session/src/agent_session/subagent.rs`（`spawn_subagent` / `spawn_named_subagent` / `resume_subagent`）、`crates/kiana-session/src/background/` 与 `crates/kiana-session/src/continuity.rs`。`effort`、`mcpServers`、`hooks`、`skills` 正文、`memory`、`background` 的“已解析但未消费”状态来自上述源码，不是推测。

## 相关页面

- [权限与审批](permissions.md)
- [设置（settings）](settings.md)
- [内置工具](tools.md)
- [会话、分支与恢复](sessions.md)
- [持久记忆](memory.md)
- [故障排查](troubleshooting.md)
