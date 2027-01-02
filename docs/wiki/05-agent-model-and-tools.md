# Agent、模型与工具执行

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | Agent 多轮执行、模型/provider 调用与目录、工具注册和执行边界 |
| 负责维护者 | `kiana-agent-core`、`kiana-ai`、`kiana-config`、`kiana-session`、`kiana-tools` 模块维护者，按各自源码目录维护对应章节 |
| 最后核对 | 2026-12-27，补充提示词前缀快照、工具参数说明、动态工具表、验收策略，以及主会话 `<environment>` 动态段与系统提示 patch |
| 权威性 | 描述当前 Rust 实现。遇到文档和实现冲突时，以对应源码与协议契约为准，并更新本页 |

切到 Anthropic 时，同一轮不同工具调用的编号归一化后仍唯一，合法编号优先保留，结果按原编号配对；同一轮重复源编号无法区分时报告助手消息轮次。原会话记录不变。

## 当前行为

从 Codex 或 Claude Code 转到 Kiana 时，可以先按[独立 Agent 能力对照](reference/agent-capability-matrix.md)复查项目指令、Skill、MCP、钩子、权限和会话分叉。每一项都标明了核对入口和证据范围。

Agent 的模型执行循环由 `kiana-agent-core` 驱动。会话层提供模型流函数、当前消息、激活的工具、权限前置与工具结果处理。模型请求通过 `kiana-ai` 的 `Models` 抽象交给 provider 实现。交互 UI 不直接调用 provider，也不拥有会话或工具执行状态。

一次普通 Agent 运行大致经过以下路径：

1. `kiana-session` 根据工作区设置构造或更新 `AgentSession`，准备模型运行时、资源与工具定义。
2. Agent 收到输入后组装本轮上下文，调用 `kiana-agent-core` 的 `run_agent_loop` 或继续运行入口。
3. `kiana-config::models::runtime::ModelRuntime` 根据当前模型选择 provider、解析凭据并请求 `kiana-ai` 流接口。
4. 流式响应被转换为统一的助手消息事件。若包含工具调用，Agent loop 交给调度器执行，并把工具结果放入后续模型上下文。
5. `kiana-session` 接收 Agent 事件，处理会话历史、审批、扩展生命周期、用量与运行状态。

## 模块职责

| 模块 | 职责 | 主要入口 |
| --- | --- | --- |
| `kiana-agent-core` | Agent 状态机、单轮/多轮循环、事件、预算、循环检测与工具调度 | `crates/kiana-agent-core/src/agent.rs`、`agent_loop.rs`、`agent_loop/run_turns.rs`、`agent_loop/tool_scheduler.rs` |
| `kiana-ai` | Provider API 适配、消息和流事件类型、模型目录、鉴权协议辅助、HTTP 抽象 | `crates/kiana-ai/src/lib.rs`、`api/`、`providers/`、`models/`、`auth/`、`event_stream.rs` |
| `kiana-config` | 用户/项目设置、凭据存储、模型配置合成、`ModelRuntime`、目录缓存与刷新 | `crates/kiana-config/src/models/runtime.rs`、`models/config_file.rs`、`models/composer/`、`models/remote_catalog/`、`auth/` |
| `kiana-session` | Agent 会话、工具注册、权限衔接、提示词/资源衔接、持久化和 Work/Fleet 编排 | `crates/kiana-session/src/agent_session/`、`agent_session_services.rs`、`agent_session_runtime.rs` |
| `kiana-tools` | 内置文件、搜索、shell 等工具的定义、执行与呈现 | `crates/kiana-tools/src/index.rs`、`definition.rs`、各工具模块、[`bash_executor.rs`](../../crates/kiana-tools/src/bash_executor.rs)、`renderers/` |
| `kiana-policy` | 工具调用的授权决策、规则解析与 hook 策略 | `crates/kiana-policy/src/lib.rs`、[`policy/`](../../crates/kiana-policy/src/policy/)、`request.rs`、`hooks/` |
| `kiana-sandbox` | 命令进程的文件系统和网络隔离后端 | `crates/kiana-sandbox/src/lib.rs`、`spawn.rs`、`execution_policy.rs` |

这些职责有意分开。`kiana-policy` 判定一次操作是否可以继续或需要询问，`kiana-sandbox` 实施进程隔离。工具执行器负责真正读写文件或启动命令。Agent loop 负责安排模型轮次、处理取消/预算及工具结果。

## Agent 执行与工具循环

核心循环位于 `crates/kiana-agent-core/src/agent_loop/`。每轮准备模型请求、接收流式响应、记录 usage，并从助手消息中提取工具调用。终止预算、取消、模型错误、循环保护或最终回复策略可以阻止后续工具调用；这些调用会获得明确的未执行结果。

循环保护触发硬停时，会话内存和 JSONL 中对应的助手消息都保留 `kiana_loop_stop` 诊断，记录检测类型、工具名和重复次数。若扩展在 `message_end` 替换了消息，回填终态时保留扩展编辑后的诊断，只补入本轮硬停诊断。若找不到对应记录或写回失败，会话会报告持久化错误。

多个工具调用由 `tool_scheduler.rs` 调度。并发数量受会话配置限制；标记为可共享的调用可以分组并行。排他调用会等待前一组结束。调度期间检测 steering 输入或取消后，尚未开始的调用会被跳过，并产生工具结果以保持对话协议完整。结果按原始调用顺序并入后续消息。

一次发出的只读命令和联网查询可以同时执行。默认只读白名单下静态可证明只读的 `bash` 命令（不含重定向、命令替换、动态变量、非白名单命令、后台运行或非空 `shell.commandPrefix`）、`web_search`、`web_fetch` 以及 MCP 声明 `readOnlyHint: true` 的工具按共享调用分组并发；会写文件的命令、无法判断的命令、Space 未知范围命令和 MCP 未声明只读的工具仍独占。只读调用不跨过写调用。同一服务（`web_search`、`web_fetch` 或同一个 MCP server）的并发上限为 4，且不超过会话的 `max_tool_concurrency`。

内置会话在回合结束时读取当前回答和工具结果，准备下一轮时从当前 Work 重建历史。外部钩子仍能读取完整快照。即使在回合收尾时替换下一轮回调，新的回调也能读到刚结束的回合，排队的用户消息在回调完成后追加。

普通 Agent 发送请求前会检查输入长度和可供回答的空间。若本轮预检后没有追加材料，沿用刚算出的结果。加入提醒、技能变更或恢复材料后按最终内容复核。PM 和指定 Work 的请求始终复核。工具声明完全相同时沿用已有声明，更新系统提示只回放系统消息的分段变更。每次发送仍按当前 Work 选取历史并核对请求摘要。

连续调用工具时，调度器和嵌套工具共享这一批的上下文。后台提醒只在准备请求成功且尚未取消时追加，保留原钩子读取上下文的方式。内置会话在准备请求时重新生成当前 Work 的上下文，工具前后处理只使用本次调用的参数、结果和会话状态。这三处不用另复制一份对话。通过常规接口安装的钩子仍能读到完整上下文。工具处理结束后，仍持有旧上下文的读者可以继续读取当时的记录。

### 工具进度与最终历史为何顺序不同

假设模型依次请求 A、B、C。A、B 都允许共享，并发上限至少为 2，C 需要独占。若 B 先完成，用户可能先看到 B 的结束事件。模型历史仍按 A、B 排列，C 要等这一组收尾才执行。如果 B 在准备阶段被钩子改写成独占调用，调度器将保留它的准备结果，等 A 收尾后单独处理 B。

| 调试位置 | 需要区分的状态 |
| --- | --- |
| [并发分类](../../crates/kiana-agent-core/src/tool_concurrency.rs) | 整轮串行或工具强制串行时不合组。其余按参数分类，再回退到工具声明。没有声明时默认独占 |
| [批次准备与结算](../../crates/kiana-agent-core/src/agent_loop/tool_scheduler.rs) | `ToolExecutionStart` 在准备阶段发出，不能用来统计实际执行次数。用调用 ID 关联审批、结束事件和最终结果 |
| [停止控制](../../crates/kiana-agent-core/src/agent_loop/run_control.rs) | `interruptible` 优先报告中断，工具批次的 `drain_at_deadline` 到期后仍等待结算。墙钟上限不能保证外部操作在同一时刻结束 |
| [嵌套工具](../../crates/kiana-agent-core/src/agent_loop/tool_scope.rs) | 父工具可能转发子调用用量。复核预算时需要扣除已记账部分，不能直接把每层上报值相加 |

### 被打断的回答如何回到历史

用户按 Esc 打断模型输出后，`StopReason::Aborted` 的助手消息保留已经显示给用户的文本，清空签名并丢弃未完成的思考块与工具调用，再在末尾追加固定说明 `The user stopped this response here.`；`StopReason::Error`（断线等错误）仍整条不重放，不冒充用户打断。没有可见文本的被打断回答也不保留。被打断或出错回答留下的“未执行”工具结果及其工具调用对应的结果都会被清理，避免成为孤立的工具结果。请求变换在发请求时按原样重放这些内容，说明文本固定，不改动被打断之前的历史，因此前面的提示缓存不受影响；重复变换不会重复追加说明，关闭后重新打开会话结果相同。

本地 Unix Bash 在命令前后比较当前读取作用域中已读路径的内容；发生变化、删除或重新创建时，在命令结果中列出路径，并说明并发变化不一定由命令造成。自动比较只访问当前明确允许读取的路径，每阶段最多尝试 32 个文件、每个最多 256 KiB；无法完成、超时或超出预算会说明未比较的数量。比较使用限时阻塞任务，已进入内核的读取可能在取消后继续等待，返回后不再开始新的采样。远端 shell、PowerShell 和非 Unix 文件内容比较不在此支持范围；取消或执行器错误沿用原错误结果，不报告变化。该说明对应的真实会话、fleet 与跨平台行为尚待运行验证（#419，2026-12-29）。

前台命令的父进程看护不作为用户 shell 的后台任务；命令里的 `wait` 等待用户启动的任务，取消、超时和父进程退出仍按原有路径清理命令。

失败的命令工具结果若以 `Command aborted`、`Command timed out after … seconds`、`Command terminated without an exit code` 或 `Operation aborted` 结束，请求变换会追加固定说明，区分用户停止、超时与程序未提供退出码退出；成功输出、普通失败输出和带退出码的退出不加说明。

### 回答达到单次输出上限

模型以 `length` 结束时，Kiana 保留已收到的回答。输出量低于模型标称上限本身不能证明窗口已满。只有输出量为零且输入和缓存命中合计达到窗口的 99% 时，才根据 `length` 触发溢出恢复。上下文占用达到常规阈值时仍可压缩。

本轮结束时若回答仍被截断，终端 Agent 提示“达到单次输出上限”，可输入“继续”接着写。若模型明确拒答且同时达到输出上限，保留专门的拒答提示。两种截断都会暂停排队消息，空回车不会重发原问题，也不会提示检查认证配置。进行中的长期目标会计入本轮花费后暂停。用 `/goal resume` 恢复时仍会检查剩余预算。工具参数被截断时不会执行该调用，模型会收到缩短参数、分次写入再追加的提示。后续回答成功时不再显示截断警告。

`-p` 和 `-p --output-format json` 都保留本次回答的文字。若最终仍为 `length`，两种模式都向标准错误写入截断提示并以非零状态退出。JSON 结果在 `result` 中返回部分回答，`stop_reason` 为 `length`。

在本机原生终端的普通 Agent 输入框直接发送文字，且没有聚焦任何 Work 时，首个回答若只有被截断的文字，预算有余量就会沿用当前会话和模型自动接着写最多一次。续写沿用已有自动重试设置，要求 `retry.enabled` 为 `true` 且 `retry.maxRetries` 至少为 1，默认分别为 `true` 和 3。续写会产生一次额外的模型请求，按实际用量计费。关闭自动重试或将次数设为 0 可关闭续写。

续写不执行工具，不开启服务端搜索、预热、自动压缩或额外重试，不在会话中插入“继续”。预算提醒不会占用续写机会，用户追加的输入优先处理。界面合并相邻两段，去掉完全相同的一段或前后重叠的文字。为避免误删短字词，两段不完全相同时，仅去掉重叠文字去除首尾空白后至少占 4 个 UTF-8 字节的部分。续写仍被截断时可手动输入“继续”。取消、失败和拒答仍保留各自的结果。

脚本、远程会话、外部 RPC、Work、未结束的长期目标、后台任务、斜杠命令、排队消息、含工具调用的回合和结构化输出、虚拟模型和附带图片的输入不启用此行为。续写段在收到结束事件后显示。会话记录分别保留两次的用量，通过助手消息现有的诊断字段关联前一段（#416）。

### 模型限流后的等待

Chat Completions、Responses、Anthropic Messages 和 Gemini 的 HTTP 429 支持 `Retry-After` 秒数与 HTTP 日期。模型接口层先按自己的设置串行重试。会话接到最终 429 后，以本地退避和服务端剩余等待时间中较长的值为准。等待超出配置上限或已配置的 Agent 剩余墙钟时间时，当前请求停止并显示还需等待多久。两个层次的等待都可取消。等待提示无效或缺失时使用本地退避。

连接被对端重置时沿用断线重试，重试耗尽后才按策略切换备用模型；不可达端点和限流等待规则不变。

### 空回答、纯思考与文字工具调用的重试

非交互模式在空回答失败时保留已有的 `--output-last-message` 文件；有效的结构化输出仍可作为成功结果导出。

模型以正常结束（`StopReason::Stop`）给出回答、没有工具调用，且正文去掉空白后为空、只有思考块，或整段正文只由顶层的 `<tool_call>…</tool_call>`、`<tool_calls>…</tool_calls>`、`<function=…>` 标记组成时，会话不把它当成完成。正文里夹带示例、代码围栏或前后有说明文字的标记不算；解析出的内容只用于识别，绝不执行。会话用独立的内容重试计数自动重试，最多 2 次，沿用错误重试的退避、取消和失败回答省略；只省略这次无效回答及其未执行的工具结果，之前已执行工具的结果保留，工具不会重复执行。提醒作为一次性用户消息只加到下一次请求副本，不写入历史，也不改系统提示词；取消或开始新一轮时清理。重试原因写入 `AutoRetryStart.error_message` 和 `RetryEvent.reason`。重试耗尽后发出 `AutoRetryEnd{success:false}`，说明“模型没有给出回答”并提示重试或换模型；非交互 `-p` 返回非 0，JSON 结果 `is_error:true`。请求超时（`The network request timed out. Target endpoint …`）按断线走既有重试并保留已执行工具结果；不可达端点仍不重试。

### 长对话里的模型请求

普通模型分发沿用会话交来的请求副本，列工具目录时按当前启用状态判断可见性。终端重画时复用已完整测量的短行列数，改变窗口宽度后仍按新宽度判断截断。颜色控制符、制表符和宽字符沿用原来的显示规则。

写出紧凑 JSON 时逐项处理数组和对象，按 JavaScript 键序排列的对象直接读取原字段，只有需要重排数字索引键时才暂存字段。工具参数、消息顺序和转义规则不变（#465）。

连续调用工具时，每轮仍发送完整的授权历史。已经就绪的模型实现直接读取本轮消息，等待异步加载时保留独立的请求快照。Chat Completions 按模型能力处理一次中途的系统消息，工具参数预算按同样的 JSON 转义和字符权重计算。160 步测试比较开头和末尾各 20 步的耗时中位数，增幅不超过 20 毫秒。首末单步耗时仍会显示，方便排查偶发停顿（#1275）。修复 #1302 时，dev 还额外核对了第 160 步相对第 1 步的增幅也不超过 20 毫秒。

### Chat Completions 明确拒答

Chat Completions 的非空 `delta.refusal` 通过独立的文本块流式展示，块开头标注“模型拒答”。会话回放保留这些块。JSON 消息用 `diagnostics` 中的 `model_refusal` 条目标识拒答块，`details.contentIndex` 指向 `content` 中对应的下标。明确拒答结束本次运行，非交互退出非零，不自动重发、换模型或补发结构化输出提醒。空字符串、null 或缺失的拒答字段仍按上述空回答规则处理。服务端的 `content_filter` 和 `length` 保留各自的结束原因。

### 工具定义和可执行实例

- `ToolDefinition` 是工具目录定义，包含名称、JSON Schema、提示贡献、暴露级别、渲染器和执行逻辑。类型由 `kiana-ext-api` 定义，工具通过 `kiana-tools` 或扩展注册提供。
- `AgentTool` 是 Agent loop 执行所需的精简表示。会话使用 `kiana-extensions` 的适配逻辑将定义包装为 Agent 工具，并将执行连接到会话上下文和策略。

内置工具由 `AgentSession::build_runtime` 相关构造路径准备，主要逻辑见 `crates/kiana-session/src/agent_session/builtin_tools.rs`。会话工具注册、激活名单和模型可见工具表在 `agent_session/tool_registry.rs` 管理。工具成功时返回给模型的 `content`，以及给 UI/调用方消费的 `details` 和可选 `structured_content`，用途不同，不应随意互换。

会话内置 `bash` 可用 `purpose` 一句话说明为何需要这条命令，勿填密钥等私密内容。原生终端审批卡标注“用途（模型或扩展填写）”。说明取自最终参数，最多显示 160 个字符并按行宽裁剪。空间足够时放在正文顶部，空间不足时放到末尾，可翻页查看。实际命令、目录、风险、授权范围和默认选项仍按原有策略显示。用途本身不会触发审批或授予权限。终端仍要求当前调用与审批参数匹配，无法匹配时不批准。

工具审批拒绝理由仅在全空白时视为未填写，非空原文保留首尾空白回传模型。拒绝沙箱重跑时，工具失败结果另附用户填写的说明。取消和界面不可用不作为用户反馈。此处只扩展会话工具参数，未改变协议、SDK 和会话存盘格式（#400）。

模型可见工具的参数说明必须完整：每个 `properties` 参数（包括嵌套对象属性与数组 `items`）都要有非空 `description`，写清填什么、何时填、默认值和多个参数之间的关系。`crates/kiana-session/tests/agent_session_dynamic_tools.rs` 会递归检查默认会话可见的全部工具参数，`web_search`、`web_fetch`、`internal_docs`、`git_status`、`git_diff` 与 `ide_diagnostics` 也有对应检查。`task` 家族的 schema 按当前角色和宿主能力生成：普通 Agent 不暴露 `work_id`、`final_submission`、`sub_pm` 等 Work 专用参数，没有后台任务管理器时不暴露 `run_in_background`，Project PM 的 `acceptance_criteria` 仍为必填。`background_task` / `cancel_background_task` 只在会话有后台任务管理器时注册为默认工具，绑定父会话 id，子代理工具池排除它们；前台 `bash` 到达超时后转后台的 promotion 也走同一个管理器，结果带 `promotedFromTimeout` 与已有输出尾部。`get_tool_definition`、`get_all_tools`、请求投影和工具装载都在同一份动态 schema 上应用这些裁剪。

提问和派工工具的说明按参数组织，避免重复占用小窗口的回答预算。Work 压缩后仍保留当前角色可用的工具声明和用户本轮原话。预检扣除安全余量后，若剩余空间不足以生成最低长度的回答，本轮仍会在发送前报错（#845）。

系统提示词 `<tools>` 段与发给模型的工具清单由同一份 `declared_tools` 生成：没有 `prompt_snippet` 的已声明工具也以 `- <name>` 列出，不再追加“In addition to the tools above…”占位句；隐藏工具仍不列出，规则也只引用已声明工具。`ide_diagnostics` 只在诊断启用且 IDE 已连接时注册；IDE 连接或断开后，非流式会话会重建扩展，使工具表随连接状态更新。

子代理验收按角色区分：Project PM 派工仍要求 `acceptance_criteria` 非空并采用 `RequirePassed`；普通 Agent 委派采用 `AllowUnverified`，只读助手（`explore`、`plan`、`reviewer`）以及没有可自动检查条件的任务可以省略 `acceptance_criteria`，结果记为 `Unverified` 而不是失败。Work 的独立验收要求不变。

### 当前环境与生效边界

主会话的分层系统提示词包含动态的 `<environment>` 段，由 `crates/kiana-session/src/agent_session/tool_registry/environment_prompt.rs` 根据当前生效状态生成，排在 `cwd`/`git_status`/`memory` 之后、`planning` 之前。它只陈述本轮实际生效的事实，包括：

- 本地日期与时区、操作系统/架构/平台族、解析到的 shell、当前工作目录与工作区根。
- 权限层是否启用、权限模式及说明、工作区根、是否由托管策略禁用 bypass、按网站批准的网络域名和当前工作区的 shell 联网授权。
- 沙箱请求/生效模式与后端、平台、可用性、降级差异、未受保护的只读子路径、文件读取范围、可写根、只读子路径、不可读路径和临时目录。沙箱不可用时明确说明依赖沙箱的命令会被 fail-closed 拦截。
- 沙箱网络状态：不可用、禁网、受管代理（只列允许与拒绝的域名 host 模式）或全放行。
- 当前谁能审批权限提示（外部审批处理器、交互用户、仅自动批准普通 Ask，或无审批通道）以及 `AskUserQuestion` 是否可用。
- 当前模型（provider/id/名称，不含请求地址与请求头）、项目信任状态及未受信任时不会加载的项目资源。

段尾固定提示：工具或命令被拦截或拒绝时，不通过换路径、换工具、换参数重试，不关闭沙箱或绕过审批，不反复重试沙箱禁止的网络操作，如实报告拦截并继续做允许的事。

该段只展示生效状态，不输出密钥、token、cookie、认证头、环境变量值、代理地址中的账号密码、`Model.base_url`/`Model.headers`、`SandboxSummary` 的调试文本或 `ShellSettings.command_prefix`；域名只输出 host 模式，临时目录只使用 `std::env::temp_dir()`。状态变化时通过下一轮系统提示 patch 追加 `environment` 段，不改写首条系统提示词；测试见 `crates/kiana-session/tests/environment_prompt.rs`。

### 审定工具样例的失效提示

`tool_search` 仅在宿主授予有效的限时只读样例，且工具名称、服务、版本与输入/输出约定全部匹配时，才在首次发现中展示固定样例。比较约定时会忽略对象键序、保留数组顺序，并排除 `title`、`description`、`$comment` 这类只影响显示的字段。若本次运行已经展示过该工具的样例，之后工具的输入或返回约定、或已审核版本变化，下一次重新发现会在预算允许时附一条固定的“旧样例已失效”提示，并继续要求使用现场结果中的 ID；它不会复述旧样例或从服务端文本生成提示。同一工具的重叠调用按工具串行处理，提示只出现一次；预算不足时暂时不提示并保留记录，之后预算足够的下一次发现仍会提示一次。

## 模型目录与请求

启动或重开会话时，先应用本地渠道配置，再构造首份模型目录。读取对话模型只复制所需的模型。保留动态目录按类型和 ID 覆盖、追加的顺序，不跨刷新复用旧结果。

**在做**（#1131，最后核对 2026-12-29）：自动默认选择按推荐表与可信能力判断，目录顺序不决定结果；没有可信候选时提示用户选择。默认列表隐藏已知非对话型号，可查看全部。官方 OpenAI 的部分未知型号仅展示同家族窗口估算，不把估算用于预算或自动选择；明确配置优先。旧版 OpenAI 目录缓存需联网刷新后恢复。空会话固定内容超过窗口时提示换模型，不压缩空对话。日期型号的可靠能力与价格继承、真实目录顺序样例及真实首句验收仍待完成。

`kiana-ai` 提供 provider 协议适配和统一流类型。`kiana-config::models::runtime::ModelRuntime` 组合以下来源并实现模型运行时查询：

- 内置 provider 及其编译期模型目录。
- 用户 `models.json` 配置和模型 drop-in。
- 原生扩展 provider、配置式扩展 provider 与虚拟模型。
- 对受支持 provider 的账号目录发现，以及单独刷新的签名公共模型资料。
- 用户凭据、进程内临时凭据和可选 OAuth 流程。

OpenAI Responses 服务端搜索无法执行 `webSearchMaxUses` 次数预算；请求指定该预算时在发送前返回错误。本地搜索优先且服务端搜索关闭时不受此限制（#276，最后核对 2026-12-29）。

OpenAI Responses 的 Changes 模式在显式 `webSearch=true` 时，将服务端搜索作为 `additional_tools` 放在输入开头，顶层不附加工具。没有快照的首请求只适合单次调用；多轮低层调用方须在首请求之前创建 `WebSearchReplay` 并在每次请求带回，包括撤销时。适配器核对此前请求的消息前缀；缺少事实的已有助手历史、撤销或中途加入本地搜索时返回错误，避免改写历史或同时开放两种搜索。这个运行时快照由调用方持有，不会自动写入会话，跨重启恢复、会话权限和搜索费用仍未完成（#276）。

需要多轮回放的 Rust 调用方使用新增的 `stream_simple_with_web_search_replay` 入口；原有 `StreamOptions` 和 `stream_simple` 签名不变。这个运行时快照不改变会话文件或三个进程 SDK 的协议。

`kiana-ai` 的 Anthropic Messages 与 OpenAI Responses 适配器在 `StreamOptions.extra` 的 `webSearch` 为 `true`、模型 provider 为官方 `anthropic` 或 `openai`、且上下文里没有本地 `web_search` 工具时，在请求工具列表末尾追加服务端搜索工具：Anthropic 为 `web_search_20250305`（`max_uses` 取 `webSearchMaxUses` 或默认 8），OpenAI Responses 为 `web_search`。会话在 `build_request_options` 中按 `web.search` 是否配置本地搜索引擎凭据决定是否注入 `webSearch` 和 `webSearchMaxUses`。响应里的 `server_tool_use`、`web_search_tool_result`、`web_search_call` 与引用注解保存为 `AssistantContentBlock` 的新变体，搜索次数记入 `Usage.web_search_requests`；历史回放把 Anthropic 的搜索块和 OpenAI 的搜索调用带回请求。Claude 返回 `pause_turn` 时适配器自动把本轮已产生的助手内容追加到请求上下文继续请求，最多 8 次，遇到本地工具调用则先以 `StopReason::ToolUse` 返回，跨轮累加 usage。费用计算仍只按 token 计，不含搜索次数费用。

Provider 注册和模型配置合成由 `ModelRuntime` 管理。显式允许联网的 `refresh` 会在校验凭据后查询账号目录。原生终端和 CLI 在解析首选模型前调用 `discover_configured_models`，同步查询只读快照。账号列表取代渠道的参考名单。已知模型缺少的字段可用签名资料和内置资料补全，用户可额外定义私有模型或覆盖指定字段。详见[账号目录与模型详情](user/models-and-providers.md#账号目录与模型详情)。

[目录解析器](../../crates/kiana-config/src/models/remote_catalog/gateway/metadata.rs)提取有类型的语义字段。[模型详情](../../crates/kiana-config/src/models/runtime/discovery/profile.rs)为每个字段标出来源。[本地请求统计](../../crates/kiana-config/src/models/runtime/discovery/observations.rs)在扩展替换消息前只处理成功的助手响应，按渠道、模型和接口聚合。不会根据观察到的峰值调高上下文预算。

编译目录位于 `crates/kiana-ai/data/`，由 `build.rs` 验证 manifest/hash 并生成 Rust 表。它支持首次启动与离线回退。具体模型元数据可以由运行时目录和用户配置覆盖或扩展，不能把编译表误认为实时目录。OpenCode Go 目前从本机 OpenCode 模型缓存导入兼容模型描述；该来源尚未通过 Kiana 远程目录刷新。

**目录来源与选中原因要分开看。** 编译快照提供初始能力数据，用户配置和发现结果可以覆盖它。新会话优先使用明确指定的模型、作用域和已保存偏好。缺省时，[模型解析器](../../crates/kiana-config/src/models/resolver/selection.rs)按[离线偏好文件](../../crates/kiana-config/data/offline-model-preferences.json)的顺序在可用模型中选择可信候选，随后按稳定顺序检查有明确工具能力的可信候选；均不满足时提示用户选择。已有会话先尝试恢复上次选择，只有无法恢复才按当前配置回退。更新目录不会自动改变已保存的模型偏好。要稳定复现一次 Agent 和 Work 的对照，给两边显式传同一 `--model PROVIDER/MODEL_ID`，然后核对接口、选项与权限。参见[启动优先级](user/models-and-providers.md#启动时的模型与思考等级优先级)。

一次请求经过以下组件。

```text
AgentSession
  → ModelRuntime / kiana_ai::Models
  → provider API adapter
  → HttpClient 或 provider 专用传输
  → provider event stream
  → AssistantMessageEventStream
  → agent loop
```

`kiana-ai` 的流式 setup 错误通常作为终态错误事件进入流，而不是在同步创建流时返回。排障时需要区分 provider 配置/认证、网络传输、流解析、Agent 预算和会话处理阶段。

### IDE Host 保存默认模型

IDE 设置保存默认模型时，Host 让仍无实际模型的已打开会话立即使用新默认值。已有实际模型的会话保留原模型。会话查询把初始化占位返回为空，会话模型切换仍按当前对话单独执行。现有客户端的默认保存请求继续支持切换全部在线会话。

### 签名公共模型目录

[公共目录客户端](../../crates/kiana-config/src/models/public_catalog/mod.rs)随 `ModelRuntime` 装配，使用配置的账号服务源和编译时的 `KIANA_CATALOG_PUBLIC_KEY`。联网刷新单独请求 `/api/models/catalog/manifest.json` 及清单指定的数据对象，无需登录。程序校验签名、数据版本和内容。刷新失败时继续使用可用的已验证缓存或内置快照。正常检查会复用四小时内的结果，`/model refresh` 可主动重查。`/model info` 可查看字段来源和已知时间。

签名资料只补充已列入目录的同渠道、同 ID 对话模型。账号发现仍决定该账号的可用名单；账号声明和用户显式填写的字段优先。公开资料不改变推理端点、认证或账号的可调用权限。托管 `kiana` 模型通过自己的账号可用性与资料入口处理。

[更新工作流](../../.github/workflows/catalog-update.yml)收集候选资料并向 `dev` 发审阅 PR。[发布工作流](../../.github/workflows/catalog-publish.yml)从默认分支发布经核对的资料；签名和存储配置均缺失时仅校验。发行流程核对已审阅的内置快照，配置线上签名目录时也检查当前发行代码的资料是否落后。见[目录数据从审阅到客户端](reference/model-catalog-data.md#从审阅到客户端)。

### 最终请求、压缩和缓存统计

压缩后，恢复附件仅附上读取时完整显示且能对应原始版本的最近一段文件内容；超出预算、版本无法确认、文件变化或消失时提示重新读取。Work 中若不能确认读取范围归属，只保留路径与重读提示。恢复写入门禁仍会核对文件指纹。

每次构造模型请求时，会在内存中的请求上下文按当前模型输入能力投影图片：不支持图片的模型收到的用户与工具结果图片替换为固定中文占位说明，工具结果保留 `tool_call_id` 与原有其他块；会话 `.jsonl` 与 `foreground_entries()` 始终保留原图，切回支持图片的模型后原图随下一次请求恢复。PDF 读取优先用 `pdftotext -layout` 提取文字：非空白字符不少于 20 个、乱码占比不超过五分之一（过滤纯页码行后统计）的页给文字；混排 PDF 只对连续无字页区间调 `pdftoppm` 渲染，图片按页码与对应文本块交错返回；整份无可用文字才整段渲染为图片。文字拼接受字符预算上限约束，预算耗尽或未写全时停止输出后续页（混排时后续图片页也不再附加），标题改为实际写入页码并附「…(已截断，请用 pages 参数分段读取)」。`pdfinfo` 或 `pdftotext` 报密码错误时返回明确的中文密码提示（请提供密码或先解密），不调用 `pdftoppm`。非图片媒体（声音、文件等）在模型不支持或原始块无法解析时替换为非空中文占位且不丢 `tool_call_id`。

会话按实际模型窗口、输出预留和 `compaction.trigger` 判定自动压缩。发送前会用同一套估算扣掉 4096 token 输出安全余量检查剩余回答空间；低于最低值时先压缩再发，压缩后仍不足或自动压缩关闭时不发送只能输出极少 token 的请求，并给出窗口占用构成与调整建议。正常回合优先用与当前投影匹配的模型用量，缺失时用本地估算。可恢复的长度错误会尝试压缩后重试一次。超出预算的大工具结果可在首次持久化时保留存档，历史与模型请求只带预览及 `artifact://` 引用；`read` 用行号分页，并核对该会话和 Work 的归属。会话保留、上下文与记忆预览见[数据、会话与记忆](08-data-and-memory.md)。

[Work 请求编译器](../../crates/kiana-session/src/agent_session/request_compile.rs)在符合条件的 PM 和子 Agent 请求发送前核对最终记录的 Work、权限及版本。`work.context.compiler` 默认是 `shadow`，计算结果供回执观察，实际发送原请求。`on` 使用编译后的上下文，`off` 停用编译。Worker 只获得自身任务和工具范围。焦点、权限或工作版本变化时，被绑定的请求会被拒绝并提示重发。编译器核对预算时使用按当前模型投影图片后的请求上下文，纯文字模型不会因原图体积被误判超出窗口，投影后的请求仍受同一预算约束。

[`compile.report`](reference/control-protocol-v3.md) 按 Work 与 Run 返回编译策略、推理预留量、失效计数以及缓存和未缓存输入。缓存读入取上游响应的读缓存 token，未缓存输入含普通输入和缓存写入。账本另外记录编译前后的本地输入估算。终端 `/status` 查看当前会话缓存读入与命中率，`/usage` 查看累计输入、输出和缓存读写，`/context` 查看下次请求估算以及最近一次读缓存。命中率以普通输入、缓存读取和缓存写入合计为分母，缓存统计依赖上游上报。

空会话也以已写入的快照条目定位当前分支。子目录指令首次随读取结果送达时只附加一次正文，后续修改仍按差异提醒。重载同时改动多个文件时，每次请求按队列补一个片段，已送达的内容不再重复。

规则文件更新优先发送实际改动，每次请求最多发送一个 4,000 字符的片段；未送达部分保持待补。提示先仅放入请求副本，收到正常结束、输出长度结束或工具调用的助手回复后才与版本 2 快照一起写入历史。发送前文件变化或权限撤销时拒绝旧片段；分片期间再次改写时提示读取当前文件，未送达内容继续标记为待补；完整读取结果与当前文件一致并送达后恢复增量提醒，截断或分页结果仍待补。旧版快照仍可读取，并保留版本 1 基线供旧版使用；旧版不认识待补队列，降级后可能重复发送，且仍有截断后遗漏的缺陷。

同一个会话的系统提示词和工具表只定一次：首次构造请求时，会话把系统提示词各段的文本、工具名顺序、git status 快照、指令文件（AGENTS.md、CLAUDE.md）内容和 skills 段存为 `kiana.prompt.snapshot` 记录（`schemaVersion: 2`，`revision` 递增），之后续聊原样重放这份系统提示词和工具表，不再重新编译，也不按名字重排工具。续聊之间的变化（git 状态、规则文件改了哪几行、技能与工具的增删、系统段变化）只在请求末尾追加一条 `Session context changed (the earlier system prompt and messages are unchanged):` 的短说明，不改写前面的消息；没有变化就不加。用户主动换系统提示词、换模型或压缩后允许重建快照。子目录 AGENTS.md 第一次读到时写进对话记录，之后不再挪动；压缩后规则不在上下文里会再补一次。没有这份快照的旧会话照常编译一次并补上。

按网站批准会话或项目联网后，已放行域名会更新到环境段。工具结果后可能跟着一条使用 `user` 角色的上下文变化说明。这条说明属于当前轮次，终端测试仍核对本轮工具结果和命令执行次数。

同一分支和焦点下，Work 编译用量回执不改变模型消息，不阻止确认已送达的规则更新；焦点或消息变化仍阻止确认。

每个 Work、管家主页和普通对话依据焦点标记各自恢复系统提示词快照；当前投影没有系统消息时重新发送完整提示词，返回已有对话时复用其快照和原有前缀（#860）。

连续调用工具时，会话和结构化输出的回合结束回调共用同一份只读历史快照。准备下一轮时，若没有回调保留这份快照，就把它直接交给下一轮。按值接收的旧回调仍可独立修改自己的副本，保留的快照也不会随下一轮改变。

OpenAI 兼容的 Chat Completions 接口在准备请求时会先检查消息顺序。沿用同一模型、只有普通文本和按顺序配对的成功工具调用时，编码器直接读取现有消息。遇到切换模型、思考块、图片、失败、中断或缺失的工具结果，仍按完整规则处理。系统消息按渠道能力合并，原会话不变。

Agent 计算计划提醒时，只查当前分支。分支有 Work 标记但没有任何计划记录时，直接按当前会话已选中的消息判断。存在计划时，按原有范围过滤后借用分支记录，继续识别切换 Work 前或压缩前的暂停、取消和继续指令。

请求构造、压缩检查和提示词快照共享当前分支的只读历史。连续向当前分支末尾追加消息时，如果先前的快照已无人使用，就只把新消息追加到缓存，继续复用分支中的自定义条目索引。若有读者仍在使用旧请求快照，或发生了分支切换、消息改写、非消息写入或写入回滚，下次读取时重新构建历史。旧快照内容不变。

前缀摘要按消息前缀增量缓存，只序列化新增消息，输出与整份重算逐字节一致。新增消息会使已有摘要失效并重新计算，截断或替换前缀也会清除旧摘要，避免沿用上一轮的请求指纹。没有扩展处理 `context` 或 `context_with_system` 时直接复用原消息，不再走整份转换；读取当前模型只读取状态中的模型字段，不复制对话。

### 不认识的新 Claude 型号、最少思考与提醒保留

- 目录解析对 Claude 的 opus/sonnet/haiku/fable/mythos 按族内版本比较：`claude-opus-5-6` 按 `claude-opus-5-5` 的规则处理，`claude-sonnet-5-6` 按 `claude-sonnet-5-5`，`claude-fable-5-2` 按 `claude-fable-5-1`。未知型号的兼容标记、思考级别、mid-convo effort 与 system message 判定覆盖 5.6/5.2 及以后的小版本，并保留 `-YYYYMMDD` 日期后缀。`disabled` 思考只发给确认支持的型号（`claude-opus-5`、`claude-haiku-5-5`）。
- 不能关闭思考的型号（`off` 映射为 `null`）在界面和选择器中最低档显示为「最少思考」，请求发送最低支持的思考强度；不会发送 `thinking: {type:"disabled"}` 或省略思考参数。`claude-opus-5-5`、`claude-opus-5-6` 选最低档时发送 adaptive thinking 和 `output_config.effort` 的最低值，mid-convo effort 标记使用同一个值。
- 自定义 Claude 型号找不到时，按同族最新已知型号构造请求并沿用其规则，警告写明基座型号（例如按 `claude-opus-5-5` 的规则处理）；其他 provider 的自定义型号警告文案不变。
- Agent 循环产生的提醒（预算、循环保护、跨参数失败、编辑后验证等）写入会话历史后保留，后续请求只在前一次消息序列后追加，不改写已有前缀；旧提醒不会被删除或替换。
- 新写入的循环提醒会标明来源，压缩时不占最近三条用户原话的保留名额。重开会话后，提醒仍按原顺序和时间进入模型请求。用户输入与提醒完全相同的文字仍算用户消息，旧会话中未标明来源的消息保持原归类。
- 首次请求已有计划时先建立请求范围，再开始计数；范围变化时仍重新计数。
- 计划提醒按末尾追加：连续多轮或多次工具调用没有更新时最多中途提醒一次，准备结束时若仍有未完成步骤最多再提醒一次。明确取消或搁置后保留计划但不催旧步骤；明确继续后恢复提醒，已完成步骤不再催办。支持部分中英文明确操作句、当前计划的追问和补充条件；不能识别所有自由表述，归属不清时不强制追加收尾轮，通知里提供“继续原计划”入口。计划模式下后置说明明确旧步骤仅作参考；先前执行说明仍保留在消息前缀，系统提示词不变。会话重开和 Work checkpoint 从授权的原始分支恢复提醒归属，其他 Work 的步骤不用于本轮通知。
- Anthropic 请求收到 400 `invalid_request_error` 且消息指出 thinking/signature/block_binding/prefix mismatch 无效时，剥掉历史中的 thinking 块后重试一次并记录诊断；第二次仍失败才把错误交给用户。压缩前缀与对话撤销/恢复后也会显式剥离或校验边界处的 thinking/signature：压缩截断的前缀整体剥离，撤销/恢复后请求投影命中截断处最后一条 assistant 消息时剥离其思考块和签名，不依赖 400 兜底。

### 确认实际模型和遥测

在 Agent 或 Work 输入 `/runtime` 或 `/runtime --json`，无界面运行 `kiana --offline --app agent -p '/status --runtime --json'`。原 `/status --json` 字段不变。新视图读取当前模型的 provider、模型 ID、API、目录来源、窗口、最大输出、推理能力，以及会话实际装配的 OTLP 信号、内容采集、日志桥、安装统计偏好、分析偏好与派工预算。不包含模型 URL、认证头、目录和会话标识。该查询本身不触发模型发现。离线启动会关闭当前会话的网络导出，核对在线运行时应在该会话中查看。文本模式 `/status` 另显示 Kiana 自身耗时（首次、最新、最大）和空闲 CPU；`/status --json` 仍只有原有 7 个键。

来源 `seed` 指基础目录，`discovered` 指网关发现，`override`、`define` 指覆盖或新增，`unlisted` 指选择的模型不在运行时目录。来源仅表示最高优先级的一层。没有选定模型时为 null。没有导出信号、未捕获内容、没有安装统计授权是三个独立状态。已配置导出不证明服务收到数据。Doctor 检查开关策略，运行时视图检查会话实际装配。

在 `telemetry` 中分别检查保存的 `installPreference`、启动安装上报的 `installReportPolicy`，以及模型请求的 `attributionEnabled` 和 `attributionSource`。例如启动时带 `KIANA_TELEMETRY=on` 和 `--offline`，安装上报会跳过，模型请求仍可能带归因头。`attributionHeaders` 只列出当前渠道按身份策略自动生成的头名，不包含值、认证字段或用户自定义头。详见[遥测与离线](user/telemetry-and-offline.md#归因请求头)。

`model.adapter` 复用 HTTP 适配器合并内置默认值和模型覆盖项后的结果。它表示当前客户端构造请求时使用的协议选项。请求是否带某个字段还取决于本轮有没有设置该参数。远端是否接受要结合真实服务的回执判断。

| 接口 | `outputLimitField` | 还可以查看 |
| --- | --- | --- |
| `openai-completions` | `max_tokens` 或 `max_completion_tokens`。其他名称只显示 `custom` | 流式用量、推理档位、开发者角色、动态增加工具、工具结果名称 |
| `openai-responses` | `max_output_tokens`。禁用该字段时为 `null` | 工具搜索、附加工具、开发者角色、显式提示缓存 |
| `anthropic-messages` | `max_tokens` | 温度、工具输入流式输出、工具缓存控制、会话中更换工具 |

三者均展示 `supportsStrictTools`、`supportsLongCacheRetention` 和 `supportsMidConvoSystemMessages`。支持工具严格格式时，具体工具仍需按其 schema 和调用选项决定是否开启。未支持的适配器返回 `adapter: null`。诊断不回显任意兼容参数、模板、请求头或端点。实现见 `crates/kiana-session/src/readonly_commands/adapter.rs`，本机三协议对照见[验证记录](12-validation.md#个人工作台和独立-agent-的本机验证)。

[网关目录](../../crates/kiana-config/src/models/remote_catalog/gateway.rs) 使用 `gateway:v2:` 与供应商、API、实际请求地址、按名称排序的最终请求头的长度分隔摘要标识缓存。换凭据或租户不会把旧 ETag 发给新身份。旧键保留但不读取。重启时只用可在本机直接还原的静态配置或环境变量，无法无副作用确认身份时等待显式重新发现。刷新失败且没有匹配缓存时移除先前的内存发现列表。暂时不可用时可以返回同身份的缓存和告警。收到 401 或 403 时删除该身份对应的目录项，不再使用旧列表。缓存中的模型名和验证器仍是用户数据。

### 模型只输出状态词时查什么

例如，读完文件后执行者只返回 `Submitted`。先检查本轮真正发出的系统提示和任务说明。项目的文件条件是否混入了测试命令说明？[输出语言规则](../../crates/kiana-core/src/locale/output_language.rs)是否举了协议字段的例子？执行者是否看到了工具返回的正文？这些区别在用户输入框里都看不到。

可以用[同一工具结果的配对重放](reference/desk-model-probe.md#输出语言设置是否影响汇报)定位可能的影响。在本机的小模型上，去掉语言规则中的状态词示例后，有的答复直接复制了文件。改动提示时应一起检查多余的工具调用、遗漏信息、误报验收和不必要的正文披露。排查使用合成输入，避免为此打开生产会话的正文采集。

## 工具权限、审批与沙箱

主会话 `PreToolUse` 钩子单独询问时，工具结果保留钩子的说明。只有明确选择拒绝时才标记为用户拒绝，并原样附上非空白理由。未绑定界面或派发失败时提示界面不可用。旧选择框关闭和宿主未返回选项都会得到空结果，统一提示取消或未收到选择。无效选项、无效范围也会阻止执行。通过钩子的询问后仍要走工具本身的权限检查。原生终端仍不接受以 `Permission required` 开头的旧式审批选择框（#400）。

工具调用在执行前会经过会话的 `before_tool_call` 链路，主要实现位于 `crates/kiana-session/src/agent_session/tool_policy.rs`。执行顺序包括角色/会话限制、安全地板、PreToolUse hook、扩展回调、权限判断、工作区约束复核，以及变更工具执行前的 provenance/checkpoint 记录。扩展或 hook 改写参数时，相关安全检查会对最终参数重新进行。

扩展在 `tool_call` 里能看到全部工具参数，包括新增字段。只有扩展实际修改、添加或删除的参数才写回。扩展拦截时工具不执行。审批和 shell 执行都使用最终参数中的 `workdir`，其他参数如 `background`、`read` 的 `pages`、`byteStart`、`byteEnd`、`previewVersion` 不因监听事件而丢失。

`kiana-policy` 返回规则允许、拒绝或需要询问等决策。`Ask` 是否展示给用户由会话审批层处理。[会话审批](../../crates/kiana-session/src/agent_session/approval.rs)和[审批代理](../../crates/kiana-session/src/approval_broker.rs) 管理待批准操作、决定及 Work 状态关联。审批存储失败时必须保持 fail-closed，不能静默继续执行。

任务读过工作区外/敏感文件、个人或项目记忆、邮件/聊天 MCP 后，联网或写外部服务的工具请求会被再确认一次，不能授予长期范围；子代理继承父会话的标记。实现见 [`private_content.rs`](../../crates/kiana-session/src/agent_session/private_content.rs)，规则和边界见[安全与协议边界](07-safety-and-protocol.md#私人内容保护)。

`kiana-sandbox` 包装需隔离的进程。Linux 自动选择通常优先 bubblewrap，必要时可以回退 Landlock；macOS 走 Seatbelt。Landlock 不支持在可写根中表达所有 bubblewrap 可表达的只读子路径约束，因此降级信息应纳入运行诊断。沙箱不负责审批，审批系统也不负责创建隔离环境。

改动 shell 或文件工具时，分别检查：

1. 工具参数如何变成权限请求和最终执行参数。
2. 是否经过用户可见审批以及审批结果绑定到哪个工具调用。
3. 工具采用何种执行策略和沙箱后端，降级/拒绝是否可观察。
4. 执行前后是否记录 provenance、审计、运行账本或恢复所需信息。

## 当前边界与限制

- Agent 的交互终端由 `agent_tui` 绘制。模型、会话、工具执行与权限策略由运行时管理。
- Agent/Work 共享 `kiana-agent-core` 和模型/工具底层。Work 的 PM 调度、工作账本和独立验收由会话层 Work 子系统负责，细节见工作编排 Wiki 页面。
- 同步模型读取使用缓存快照；需要验证目录刷新时应检查网络允许配置、provider 刷新结果和缓存状态。
- 模型目录中的静态数据是构建时快照，来源与生成日期见 `docs/wiki/reference/model-catalog-data.md`。修改模型数据必须同步 manifest 和生成/验证流程。
- 在线 provider、真实 OAuth、外部命令工具及不同平台沙箱的完整行为不能仅凭单元测试推出。具体运行验收需注明模型渠道、平台、沙箱后端和模拟/真实服务边界。
- `kiana-tools` 的部分搜索工具依赖 `rg`、`fd` 等外部可执行程序；缺少它们会返回工具错误或触发安装/解析路径，不应描述为纯 Rust 内置搜索。
- **在做**（#1112，最后核对 2026-12-29）：`find` 按路径排序时，不让 `fd` 按并发发现顺序提前截断。为确定性地选出路径最前面的候选，完整读取 `fd` 的匹配输出；Rust 用有界最大堆保留路径最小的 `max(max_scan_entries, ceil(limit))` 项，结束后排序并截取 `limit`。`max_scan_entries` 限制候选驻留量并驱动超限提示，不限制目录枚举或匹配计数；大目录可能比 `fd --max-results` 早停多耗时和 I/O，取消仍会终止查找。默认 mtime 排序、路径过滤及取消保护保持原样。回归覆盖乱序候选、超过输出 limit 和超过候选保留上限的结果。
- （#723）本地 `find` 的搜索进程异常退出时，已获准显示的匹配仍按原规则排序和截取，正文提示结果可能不全，`details.isPartial` 和扩展事件的 `structuredContent.isPartial` 为 `true`。没有可显示的匹配时仍报错。启用路径过滤后，提示和错误均不回显标准错误中的路径。`rg --files` 退出码为 1 且标准输出和标准错误均为空时仍按正常空结果处理，可补充符号链接。取消仍返回取消错误，单独触及数量上限时只提示上限。

## Personal PM 派工偏好

Work 模式的路由偏好由用户层 `workEngagement` 设置提供。`kiana-config` 负责 schema、范围校验和诊断，`kiana-session::subagent::task_tool::engagement` 负责确定性推荐并把推荐与有效路径同时写入回执。Project PM 的预算在 `projectPmBudget` 中声明，规划调用和 Worker 共享这一额度。项目目录不能提高个人预算。用量在回合结束后核对，因此[最终数值可能超过阈值](15-personal-pm-and-work-architecture.md#实际用量为什么可能超过预算)。

## 变更检查清单

- [ ] Agent loop 的正常完成、工具循环、模型错误、预算停止、steering 和取消都能生成闭合且可解释的事件/消息。
- [ ] 工具 schema、模型可见名称、暴露级别、提示片段、渲染 `details` 与执行结果结构同步更新。
- [ ] 并发/顺序分类正确，文件写入和其他排他工具不会因并行分组产生竞争。
- [ ] 权限最终判定针对经过 hook/扩展改写后的参数执行；安全地板、deny 优先级和角色边界仍有效。读过私人内容后的联网/MCP 写入再确认只对当前调用生效，子代理与父会话共享标记。
- [ ] 审批决定绑定当前调用、Work 和 Run。拒绝、过期、取消及持久化失败不会执行未授权操作。
- [ ] 沙箱实现与实际配置一致；后端选择、能力差异、降级和 fail-closed 行为有明确诊断。
- [ ] provider 目录配置、目录刷新、认证、请求协议、事件解析、usage/cost 和错误阶段一致。
- [ ] 更新 `crates/kiana-ai/data/` 时重建 manifest/hash，并验证 provider 顺序和编译生成表。
- [ ] 改动 UI 可观察字段时核对协议桥接和用户可见说明，但不把 UI 的显示行为误当成后端策略。
- [ ] 若公开 API、协议结构或稳定用户文案变化，同步更新相应协议/Wiki 页面和兼容契约。

### 上游限流等待

托管网关收到上游 429 时，只转交经过校验的 `Retry-After` 秒数或 HTTP 日期；缺失或无效时沿用两秒兜底。不转交上游错误正文或其他响应头，自有额度重置时间保持独立。
