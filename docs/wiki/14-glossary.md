# 术语表

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 工程与产品 Wiki 使用的 Kiana 术语、易混概念及其实现入口 |
| 负责维护者 | Wiki 总维护者协调；各术语所属模块的维护者核对定义和代码落点 |
| 最后核对 | 2026-12-13 |
| 权威性 | 本页用于导航和统一用词。精确行为以链接的源码、协议 schema 与持久化定义为准 |

产品角色与模式边界见[产品模式与边界](02-product-modes.md)，Work 的生命周期见[Work 与 PM 生命周期](06-work-pm-lifecycle.md)，模块职责见[系统架构](03-architecture.md)。

## 工程与构建

| 术语 | 定义 | 主要实现入口 |
| --- | --- | --- |
| workspace（工作区） | Cargo 管理的一组成员。本仓库根 workspace 当前包含 29 个 Rust crate，共享依赖版本和构建配置 | `Cargo.toml` |
| crate | Rust 编译单元，可以是库 crate 或二进制 crate | `crates/*/Cargo.toml`、`src/lib.rs`、`src/main.rs` |
| Cargo feature | 控制条件编译和可选依赖的开关。某个 feature 存在不代表所有发行入口都会启用它 | 各 crate 的 `Cargo.toml` 中 `[features]` |
| `build.rs` | Cargo 在编译 crate 前执行的构建脚本，可检查输入或生成编译期数据 | `crates/kiana-ai/build.rs`、`crates/kiana-env/build.rs` |
| `!Send` | 不能安全地跨线程移动的类型。QuickJS 句柄和部分会话状态使用单线程所有权 | `crates/kiana-coding-agent/src/main.rs`、`crates/kiana-extensions/src/` |
| `LocalSet` | Tokio 的本地任务集合，允许运行不满足 `Send` 的异步任务 | `crates/kiana-coding-agent/src/main.rs` |
| `CancellationToken` | 可向下游传递的取消信号。取消表示停止工作请求，不会自动证明外部副作用尚未发生 | `crates/kiana-core/src/abort.rs` |
| `kiana-json` | 提供与 Kiana 兼容性约定相符的 JSON 值和序列化语义。持久化或协议 JSON 的精确约束见兼容规格 | `crates/kiana-json/src/` |

## Agent、会话与模型

| 术语 | 定义 | 主要实现入口 |
| --- | --- | --- |
| Agent（产品入口） | 用户直接指挥编程 Agent 的应用入口，可独立于 Work 启动 | `crates/kiana-coding-agent/src/app/modes/` |
| Agent（运行时对象） | 持有当前代理状态并发起模型回合的核心对象。它不是产品入口或会话存储 | `crates/kiana-agent-core/src/agent.rs` |
| Agent loop | 驱动“请求模型、接收事件、调度工具、继续请求或结束”的状态机 | `crates/kiana-agent-core/src/agent_loop.rs` |
| AgentSession | 会话业务门面，连接 Agent、运行时配置、资源、工具、权限和会话服务 | `crates/kiana-session/src/agent_session/mod.rs` |
| AgentSessionRuntime | 持有一组会话运行所需服务和状态的运行时容器 | `crates/kiana-session/src/agent_session_runtime.rs` |
| Agent 回合（turn） | 一次输入触发的 Agent 执行过程，可包含多次模型请求和工具调用 | `crates/kiana-agent-core/src/agent_loop.rs` |
| `AgentMessage` | Agent 内部消息类型，能表达模型消息以外的工具状态或界面事件 | `crates/kiana-agent-core/src/types.rs` |
| `Message` | 提供给模型 API 的消息类型。它与 Agent 内部消息不是同一数据结构 | `crates/kiana-ai/src/types.rs` |
| 内容块（content block） | 消息正文中的一种结构化内容，如文本、图像、思考片段或工具调用 | `crates/kiana-ai/src/types.rs` |
| 工具调用（tool call） | 模型提出的一次带名称和参数的工具请求；执行前还要经过会话工具和权限管线 | `crates/kiana-ai/src/types.rs`、`crates/kiana-session/src/agent_session/` |
| 工具结果（tool result） | 工具调用结束后产生的结果、拒绝或错误，按模型协议需要时回送给 Agent loop | `crates/kiana-agent-core/src/types.rs`、`crates/kiana-ai/src/types.rs` |
| `ModelRuntime` | 根据配置解析并持有当前模型、provider 能力和运行期模型选择行为 | `crates/kiana-config/src/models/runtime.rs` |
| Provider（模型提供方） | 对一个模型服务或 API 协议的认证、请求和响应适配 | `crates/kiana-ai/src/providers/`、`crates/kiana-ai/src/api/` |
| Model（模型条目） | Provider 下可被选择的具体模型及其能力、价格等元数据 | `crates/kiana-ai/src/models/`、`crates/kiana-ai/data/` |
| 模型目录（model catalog） | 用于查找模型条目的数据集合。Kiana 有编译时离线数据、运行时远端发现或缓存，以及用户添加和覆写配置；遥测是独立的数据流 | `crates/kiana-ai/src/model_catalog.rs`、`crates/kiana-config/src/models/` |
| `AssistantMessageEvent` | Provider 流经 AI 层后供 Agent 消费的统一消息事件 | `crates/kiana-ai/src/types.rs`、`crates/kiana-ai/src/event_stream.rs` |
| `AssistantMessageEventStream` | 缓冲并接收助手消息事件的流式接口 | `crates/kiana-ai/src/event_stream.rs` |
| 思考级别（reasoning effort） | Kiana 到 provider 的模型推理强度设置。可用取值由模型能力、设置和协议适配共同决定 | `crates/kiana-ai/src/types.rs`、`crates/kiana-config/src/models/` |
| 上游网关池（`UpstreamGatewayPool`） | 根据网关状态与故障信息选择上游模型请求目标的组件 | `crates/kiana-ai/src/api/upstream_gateway.rs` |
| 压缩（compaction） | 为满足上下文限制而对会话历史进行裁剪或摘要，保留后续交互所需的上下文 | `crates/kiana-session-core/src/compaction/` |
| 分支摘要（branch summarization） | 为从历史节点分出的会话创建供新分支使用的摘要 | `crates/kiana-session-core/src/compaction/branch_summarization.rs` |
| 计划状态（`PlanState`） | 会话级计划、步骤和相关审批事实的持久状态 | `crates/kiana-session/src/agent_session/plan_state.rs`、`plan_approval.rs` |

## Agent 与 Work 产品术语

| 术语 | 定义 | 主要实现入口 |
| --- | --- | --- |
| Work | 有稳定身份、目标与约束、执行记录和独立验收状态的工作对象。它不等同于某条聊天消息 | `crates/kiana-session/src/work_d0/`、`crates/kiana-session/src/subagent/work_store.rs` |
| PM（个人 PM） | Work 产品入口中的主项目经理 Agent。负责理解目标、派工、跟进状态和说明交付，不因 PM 身份自动获得执行者权限 | `crates/kiana-session/src/agent_session/pm_tools.rs`、`crates/kiana-resources/src/system_prompt/` |
| PM Home | 持续的个人 PM 对话与首页上下文，与 Agent 对话及单项 Work 的对话投影分开 | `crates/kiana-session/src/work_engine.rs`、`crates/kiana-session/src/agent_session/` |
| Worker | 在绑定到 Work 的任务包与授权范围内执行代码或核验工作的 Agent 运行实例 | `crates/kiana-session/src/subagent/` |
| Sub-PM | 可选的单次任务包计划者。它的输出受已授权执行者、预算和工作范围约束，不能自行递归派工 | `crates/kiana-session/src/subagent/task_tool/sub_pm.rs` |
| Run | 某个 Work 执行请求的唯一运行实例，记录执行者、状态、结果和可关联证据。Agent 回合和 Work Run 是不同概念 | `crates/kiana-session/src/subagent/work.rs`、`crates/kiana-session/src/work_d0/ledger.rs` |
| Work ID | 当前会话或旧接口使用的数字编号，便于命令输入；不用于跨记录的全局稳定身份 | `crates/kiana-session/src/subagent/work.rs` |
| Work UID | Work 的稳定标识，用于关联账本、运行和恢复记录 | `crates/kiana-session/src/work_d0/types.rs` |
| Work revision | Work 状态的修订号。写入者可携带期望版本，防止基于旧状态覆盖新状态 | `crates/kiana-session/src/work_d0/`、`crates/kiana-session/src/work_engine/` |
| Work owner | 唯一拥有 Work 持久写入权的会话或 owner 标识。切换界面焦点不会转移该所有权 | `crates/kiana-session/src/work_d0/`、`crates/kiana-session/src/work_engine/` |
| Work Engine | `kiana-session` 中拥有 Work 状态变更、派工、审批关联、工作流和验收业务规则的服务层 | `crates/kiana-session/src/work_engine.rs`、`crates/kiana-session/src/work_engine/` |
| Fleet | Agent 可用的一组执行者和角色编排能力。Work 中的派工还需要经过 Work 专属授权与所有权检查 | `crates/kiana-session/src/fleet/`、`crates/kiana-session/src/subagent/` |
| Workflow（工作流） | 有顺序或依赖关系的一组执行节点及其运行状态。定义、授权和执行结果由对应工作流实现管理 | `crates/kiana-session/src/work_engine/workflows/`、`crates/kiana-session/src/workflow/` |
| Evidence（证据） | 可关联到目标、Work、Run、版本和来源的执行或验证事实。文本自述不自动成为验收证据 | `crates/kiana-session/src/work_d0/`、`crates/kiana-session/src/work_engine/verification.rs` |
| Acceptance（验收） | 对已提交候选依据冻结条件和可核实证据作出的独立判断。用户接受与系统验证通过是不同状态 | `crates/kiana-session/src/work_engine/verification.rs`、`crates/kiana-session/src/agent_session/work_api/verification.rs` |
| Durable work state | 持久保存 Work、Run、检查点或运行账本所需的状态。它与 Agent 聊天 JSONL 历史分开管理 | `crates/kiana-session/src/durable_store.rs`、`crates/kiana-session/src/work_d0/` |
| Worktree | 单独的 Git 工作目录，可减少并行任务对同一文件树的冲突；它本身不提供工具授权或安全沙箱 | `crates/kiana-session/src/subagent/isolation/`、`crates/kiana-session/src/workspace_home.rs` |

## 配置、安全与执行

| 术语 | 定义 | 主要实现入口 |
| --- | --- | --- |
| SettingsManager | 读取、合成、验证和更新多层设置的配置服务 | `crates/kiana-config/src/settings/manager.rs`、`crates/kiana-config/src/settings/layers.rs` |
| `EnvDefault` | 由注册的环境变量提供的设置默认层。是否接线和字段来源由环境变量注册表决定 | `crates/kiana-config/src/settings/layers.rs`、`crates/kiana-config/src/settings/env_registry.rs` |
| `EnvVarSpec` | 环境变量注册表中的一项定义，记录变量分类、关联设置键和来源行为 | `crates/kiana-config/src/settings/env_registry.rs` |
| `EffectiveEnv` | 根据生效设置和可信来源生成、供会话或子进程使用的环境变量视图 | `crates/kiana-config/src/settings/env.rs` |
| 项目信任（project/workspace trust） | 用户对项目来源配置、扩展或其他项目资源的信任状态。各功能是否受它约束须查对应加载路径 | `crates/kiana-config/src/trust/` |
| Policy（策略） | 根据工具身份、参数和上下文决定允许、拒绝或请求批准的规则层 | `crates/kiana-policy/src/`、`crates/kiana-session/src/agent_session/tool_policy/` |
| Approval（审批） | 对一个具体待执行操作作出的用户决定。批准只允许该操作继续，不等于操作已成功执行 | `crates/kiana-session/src/agent_session/approval.rs`、`crates/kiana-session/src/approval_broker/` |
| Sandbox（沙箱） | 操作获得授权后对其子进程施加的操作系统执行限制 | `crates/kiana-sandbox/src/`、`crates/kiana-tools/src/` |
| provenance（来源记录） | 用于说明文件或执行结果由哪个请求、运行和工具操作产生的关联信息 | `crates/kiana-session/src/provenance/`、`crates/kiana-session/src/` |
| Extension API | 扩展作者可见的工具、事件、Hook、上下文和界面类型契约 | `crates/kiana-ext-api/src/` |
| ExtensionHost | 扩展宿主，创建并持有扩展运行时与注册状态 | `crates/kiana-extensions/src/lib.rs`、`crates/kiana-extensions/src/host_runtime.rs` |
| MCP | Model Context Protocol。Kiana 用它连接外部工具、资源或提示服务 | `crates/kiana-mcp/src/`、`crates/kiana-extensions/src/builtins/mcp/` |
| Codemode / PTC | 受限的编程式工具调用能力，允许脚本组合已向模型开放的宿主工具 | `crates/kiana-codemode/src/`、`crates/kiana-extensions/src/builtins/codemode/` |
| LSP | Language Server Protocol。Kiana 可连接语言服务器读取诊断、符号或编辑建议 | `crates/kiana-lsp/src/`、`crates/kiana-tools/src/` |
| `call_host_tool` | Headless `stream-json` 控制请求，用于将一次工具请求交给客户端声明的宿主处理器 | `crates/kiana-protocol/src/`、`crates/kiana-sdk/src/`、`sdks/` |
| Cedar | 用于求值受信任主机请求授权策略的策略引擎集成 | `crates/kiana-policy/src/cedar_engine.rs` |

## 存储、协议与界面

| 术语 | 定义 | 主要实现入口 |
| --- | --- | --- |
| Session（会话） | 一段 Agent 交互上下文及其运行期状态。它可以被保存和恢复，但不是 Work 账本本身 | `crates/kiana-session/src/agent_session/`、`crates/kiana-session-core/src/session_manager/` |
| Session JSONL | 会话持久化记录格式。每行保存一个条目，父子关系用于组织消息分支 | `crates/kiana-session-core/src/session_manager/` |
| Session branch | 从既有会话条目延伸出的历史路径。分支记录属于会话数据，不会自动复制或隔离工作区文件 | `crates/kiana-session-core/src/session_manager/` |
| storage backend（存储后端） | 实现会话或应用数据读写的持久化或内存后端 | `crates/kiana-core/src/storage/`、`crates/kiana-session-core/src/` |
| `kiana-env` daemon | 接收远端工作区操作并在目标环境中执行的独立进程 | `crates/kiana-env/src/`、`crates/kiana-tools/src/remote/` |
| frame protocol（帧协议） | `kiana-env` 客户端与 daemon 间的分帧协议，承载请求、结果、错误、取消和存活信息 | `crates/kiana-env/src/frame.rs`、`crates/kiana-env/src/` |
| Host | `kiana-host` 控制面进程，提供本机 HTTP、stdio 多客户端或 ACP 接入 | `crates/kiana-host/src/` |
| ACP | Agent Client Protocol，供支持该协议的编辑器或客户端连接 Agent | `crates/kiana-host/src/`、`crates/kiana-server/src/` |
| `stream-json` | Kiana headless 模式使用的 JSONL 会话输入输出协议，由 Rust、Python 和 TypeScript SDK 消费 | `crates/kiana-protocol/src/`、`crates/kiana-server/src/` |
| JSON-RPC | 以请求 ID、方法和参数表示调用关系的消息格式；MCP 与部分本机接口会使用相近结构 | `crates/kiana-mcp/src/jsonrpc.rs`、对应协议模块 |
| Telemetry（遥测） | 对运行过程产生追踪、指标、用量或诊断信息的数据通道。它不是模型目录服务或 Work 持久化账本 | `crates/kiana-telemetry/src/` |
| OTLP | OpenTelemetry Protocol，遥测信号导出的协议。网络启用、端点和隐私控制由配置决定 | `crates/kiana-telemetry/src/otel/` |
| TUI | Terminal User Interface，以键盘操作为主的终端界面。Kiana 提供 Agent 会话和 Work 个人工作台 | `agent_tui/`、`app/work_tui/` |
| Kiana 终端组件 | 两种视图共用的布局、输入、色深、光标和屏幕生命周期 | `crates/kiana-coding-agent/src/terminal_ui/`、`crates/kiana-tui/src/` |
| Codex bridge | 可选客户端在本机把 Codex app-server 请求和事件适配到 Kiana 会话及 Work 服务的边界层 | `crates/kiana-coding-agent/src/codex_ui/` |
| `kiana-codex` | 按固定上游 revision 构建并与 Kiana bridge 配合的可选兼容客户端 | `third_party/codex/REVISION`、`scripts/build_codex_ui.py` |
| VS Code extension | 提供 Agent 和 Work 命令并启动 Kiana 集成终端的扩展，不是原生桌面 IDE 工作台 | `desktop/` |
| print mode | `kiana -p` 单次运行入口，通常将最终文本输出到 stdout | `crates/kiana-server/src/print_mode/` |
| RPC mode | 由外部程序通过 Kiana RPC 流驱动会话的运行入口 | `crates/kiana-server/src/rpc_mode/` |

## 测试与验证

| 术语 | 定义 | 主要实现入口 |
| --- | --- | --- |
| Fixture | 固定的测试输入或预期输出，用于重复覆盖某个边界 | `crates/*/tests/fixtures/` |
| Snapshot | 由快照测试保存并审查的结构化或文本输出 | `crates/*/tests/snapshots/`、`*.snap` |
| Golden test | 将当前实现输出与人工审查过的固定基准比较的测试 | `crates/*/tests/`、`crates/*/tests/golden/` |
| Conformance test（一致性测试） | 对同一公共行为契约运行一组共同用例，检查多个后端或实现的结果 | `crates/kiana-telemetry/src/store_conformance.rs`、`crates/kiana-tools/tests/conformance.rs` |
| Wire format（线格式） | 跨进程或网络传输的字节与字段契约。改变它可能影响旧客户端或已有数据 | `crates/kiana-env/src/frame.rs`、`protocol/`、`crates/kiana-protocol/` |

## 容易混淆的概念

- **Agent 入口与 Agent 对象**：前者决定用户进入哪种产品体验；后者是 Agent loop 使用的运行时对象。
- **Agent 与 AgentSession**：Agent 负责模型执行循环；AgentSession 负责会话级服务、工具和持久化接线。
- **Agent 回合与 Work Run**：回合是一次 Agent 执行过程；Run 是某项 Work 的有身份运行记录。
- **PM 与 Worker**：PM 负责目标治理和派工；Worker 在某个已授权任务包内执行。
- **Work、Session 与工作区目录**：Work 保存目标和执行/验收状态；Session 保存交互历史；工作区目录是被操作的文件系统。
- **Work ID 与 Work UID**：ID 是便于当前会话命令操作的编号；UID 用于稳定关联持久记录和恢复。
- **工具授权、审批与沙箱**：策略判断请求能否执行；审批表示用户允许某个请求继续；沙箱限制获准进程的运行环境。
- **Provider 与 Model**：Provider 表示服务和协议适配；Model 是该 Provider 下可选择的具体条目。
- **模型目录与遥测**：目录用于读取模型能力和元数据；遥测报告运行过程和用量，二者走不同的接口。
- **压缩与分支**：压缩缩短当前会话用于模型上下文的历史；分支从已有条目延伸出另一段会话路径。
- **扩展 API 与扩展运行时**：`kiana-ext-api` 定义扩展可使用的契约；`kiana-extensions` 加载并执行它们。
- **会话历史与持久 Work 状态**：两者有关联但分别存储和负责，读取聊天记录不能替代 Work 账本恢复。
- **会话视图和团队工作台**　会话视图服务 Agent、项目 Work 和 `--classic`。个人工作台额外展示团队分工、运行状态和验收入口。
- **Worktree 与沙箱**：Worktree 隔离 Git 文件目录；沙箱限制进程可访问的系统能力，二者解决的问题不同。
- **证据、执行成功与验收通过**：工具成功是一次调用的结果；证据用于关联执行事实；验收通过是依据目标和证据得出的独立结论。
