# ADR-W03：强制 ContextCompiler 与请求级 Ephemeral 隔离

> 当前模块归属。Work D2 编译器和策略位于 `kiana-session::work_d2`，`kiana-evals` 重导出该模块供评测使用。会话请求边界由 `kiana-session::agent_session::request_compile` 接入。CLI RPC、ACP 和 WP21 的入口由 `kiana-server` 提供，PTL 位于 `kiana-session-core::compaction`。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。Work 上下文编译已接入会话请求边界，默认以 `shadow` 运行。下文架构决策描述目标，不能单凭代码落点认定所有入口或最终 Provider HTTP 载荷均已通过发布验证。原 Master PRD v2.2 对应章节，仅供历史追溯 · [Work 编排 ADR](work-orchestration.md) · [仓库架构](../reference/ARCHITECTURE.md)

## 背景与约束

同一个会话可以在 Work A 与 B 之间切换，会话原始时间线保留全部合法事件。模型收到的却是某个请求用途、Work/Run、授权和版本下的一次受限投影。现有多条准备、压缩、路由和流式回调可以重建请求。缺少统一的最终校验时，临时注入的材料可能消失、重复或跨 Work 进入模型请求。历史 `work-orchestration.md` 的早期 opt-in/Shadow 决策用于平滑迁移，PRD v2.2 确立生产链路的强制边界。

## 当前实现与使用

设置 `work.context.compiler` 可选择 `off`、`shadow` 或 `on`，默认 `shadow`。可将以下配置写入设置文件。

```json
{"work": {"context": {"compiler": "shadow"}}}
```

- `off` 不启用 D2 编译，原有请求作用域与 attestation 检查仍然适用。faux provider 在非 `on` 模式保留测试豁免。
- `shadow` 编译对照请求，但发送原请求，也不写入遮蔽用的归档。编译失败时沿用原请求。存在 continuity 运行时时会记录诊断。焦点或授权变化等发送边界校验仍可能拒绝请求。
- `on` 发送编译后的请求，编译失败、绑定变化或编译结果校验失败时拒绝发送。

在 `on` 后可以显式开启 [PM 上下文编辑和自动整理](../user/subagents.md)。两者默认独立关闭，不改变只用 D2 的请求字节。用户层配置、当前 Work 所有者、焦点标记、权限和分支必须匹配。Worker 无法提议编辑。分支中保存操作和差异摘要，发送前用同一组操作重新计算完整请求，连同系统前缀、工具定义和所有消息一起校验。`/context undo` 会追加撤销记录，原始历史不重写。

接入范围以请求用途和角色为准。当前绑定覆盖 PM 请求与 `SubagentTurn`，包括 Project PM、Worker、Reviewer 及原生 Fleet 入口，非 PM 的普通请求不启用此编译。候选输入在已有作用域投影和扩展转换后处理。系统前缀与 Work 附加材料分开，原始时间线不因编译重写。默认 C1 仅遮蔽满足条件的旧工具结果，失败、非文本、未完成或无法存档的结果不会因此被替换。C2、C3 只在宿主为匹配的物理端点和推理档位提供已准入配置时选用，否则回退 C1。

非内部请求收到上游 usage 后，编译报告以 `kiana.work.compile` 条目写入会话。报告包含模式、策略、估算 token、缓存命中与未命中 token、前缀摘要和遮蔽数量，不包含完整请求正文。未收到 usage 或写入失败时不应假定一定有报告，能否落盘取决于会话存储。Host 的 `compile.report` 读取当前分支中会话、Work 和运行身份相符的记录。`run_id="@latest"` 可取该 Work 最新的一条。`prefixDigest` 对应共享系统和初始工具，`workPrefixDigest` 还包含该 Work 的冻结目标和约束。

## 架构决策

以下为历史目标与约束，实际覆盖范围以当前实现和验证结果为准。

1. 生产模型调用统一进入 `ContextCompiler::compile`，包括主回合、工具续轮、重试、模型路由所需调用、压缩与分支摘要、Worker、Reviewer 及其他内部模型调用。编译输入包含请求用途、会话、Work/Run/版本与焦点 epoch、权限及信任快照、模型窗口与预算，输出不可二次拼装的请求和 `ContextRevision`。传输适配器按 Provider 格式编码，发送前以实际编码内容校验已绑定的请求及其策略。无凭证、凭证已消费、焦点/策略/版本变化或载荷改动均拒发。真实产品阻断测试与测试缝的 faux 流分开。`kiana-ai` 承担 Provider 适配，它的纯客户端 API 可以独立使用，产品 `StreamFn` 入口则必须受编译门禁约束。
2. `Canonical Base` 先以来源、信任、授权、当前 Work/Run、焦点和版本筛选，再按优先级与预算装配可信系统要求、当前用户输入、相关目标和约束、已验证事实、证据引用与必要近邻消息。A→B→A 在每次调度重新计算。A 活跃时排除 B 的私有消息、摘要、工具结果、记忆、附件、图片和缓存内容，B 活跃时对 A 执行对称规则。缓存键和异步投递绑定 Work/Run、焦点 epoch 与策略版本，切换即使旧编译产物和晚到任务失效。用户显式选择多 Work 对比时，编译器逐段检查 ACL 并标示来源。无显式 Work 的单 Agent 会话沿用其有权可见的原时间线；有焦点历史但不能解析作用域时，停在 `WorkFocusRequired` 或结构化错误。私有工作树与工具可读范围沿用 Worker 的隔离契约，共享项目事实仍受显式授权和版本核验。 [ADR-W06](ADR-W06.md)
3. `Request-Only Ephemeral` 只从当前作用域且仍有效的候选注入，例如按需发现的子目录规则、工具前后 Hook 附加数据、实时 LSP 诊断、经 JIT 验证且可披露的记忆。候选以稳定来源 ID、版本摘要、信任级别和成本标记，单次请求内去重；回合内续轮允许复用仍有效材料并重新判权。注入发生在最后一次因缩窗、PTL、路由或其他处理导致的投影重建之后，并在发送前计入最终输入预算。后续重试如需重建，则以当前授权和候选重新编译。数据写入独立的请求视图，不写权威时间线、Work 事实或历史压缩摘要，也不复用已失效的临时候选。当前 Work 的持久记忆和临时请求注入的生命周期分别由存储与编译器负责。[ADR-W12](ADR-W12.md)
4. 逐段保留 provenance。外部文件、网页、工具/MCP 输出、检索结果与版本证据以数据身份处理。受信任 Plan、Skills 与规则按用户批准、工作区信任和当前 scope 确认其适用等级。最终预算不足时按优先级删减可选材料，保留完整 tool call/result 配对和必需约束，超出硬上限则返回可审计错误。发送前记录 `ContextRevision` 的 revision、来源 ID/Hash、纳入与排除原因、Token 估算、策略版本和载荷 SHA-256，审计默认仅保留可安全披露的元数据。[ADR-W04](ADR-W04.md) · [ADR-W14](ADR-W14.md)

## 备选方案与权衡

| 备选 | 权衡 |
| --- | --- |
| 只在 UI 层切换历史 | 改动最小，无法约束后台续轮、摘要、重试及 SDK 自定义 `StreamFn`。 |
| 只在 Provider 包装器检查最终字符串 | 能看见发送内容，但失去来源、Work 归属、授权和版本信息，无法可靠做预算和失效处理。 |
| 持久化临时注入或永久双轨 Shadow | 能重现单次快照，但会把过期材料固化或发送两套不同请求；Shadow 只适用于切换前无副作用的比对。 |

## 代码落位与不变量

| 入口或职责 | 当前符号与强制插桩位置 |
| --- | --- |
| 交互式 CLI、Print、JSON | 交互式请求经 `kiana-coding-agent` 的 Codex bridge 进入 Kiana 会话；Print/JSON 调用归入 `AgentSession::prompt`。复用 `kiana-session::agent_session` 的准备链，入口只提供输入来源和用途元数据。[终端桥接](../../../crates/kiana-coding-agent/src/codex_ui/mod.rs) · [Print/JSON](../../../crates/kiana-server/src/print_mode.rs) |
| Legacy RPC、Protocol v3 RPC | Legacy `rpc_mode::server::commands::prompt` 调用 `session.prompt`；v3 `LiveAdapter::session_command_with_events` 将 `session.prompt` 交给 `v3_control::turns::drive_prompt`，再进入 `AgentSession::prompt`。RPC 不自行编译或绕过焦点 epoch。 [Legacy prompt](../../../crates/kiana-server/src/rpc_mode/server/commands/prompt.rs) · [V3 入口](../../../crates/kiana-server/src/v3_control/live_adapter.rs) · [V3 turn](../../../crates/kiana-server/src/v3_control/turns.rs) |
| ACP、VS Code | `kiana-server::acp::turn::drive_turn` 调用 `AgentSession::prompt`。VS Code 扩展通过集成终端启动 CLI，交互会话仍走 Codex bridge 与同一 Kiana 会话入口。ACP 子会话需用自己的有效 Work/Run 与继承授权。[ACP](../../../crates/kiana-server/src/acp/turn.rs) · [VS Code 扩展](../../../desktop/extension.js) · [Host](../../../crates/kiana-host/src/wp21.rs) · [ADR-W11](ADR-W11.md) |
| Rust SDK 与嵌入 SDK | `kiana-sdk::client::KianaSession::query` 把输入交给子进程行协议，子进程仍进入会话编译边界。嵌入 `AgentSession` 时，`core_init` 的流包装对默认和自定义流函数都生效。生产自定义流只能传送经校验的编译结果。 [SDK](../../../crates/kiana-sdk/src/client.rs) · [嵌入包装](../../../crates/kiana-session/src/agent_session/core_init.rs) |
| Subagent、Worker、Reviewer | `agent_session/subagent.rs` 将 `Core::attested_subagent_stream_fn` 交给子代理，`subagent::runner::request::resilient_stream` 可重整并重发子上下文。目标是从子代理自己的上下文取材，并在每个实际重试的 send 之前完成同一编译与校验。`verification::critic::ModelCritic::review` 当前可以调用默认流，亦需统一接入，无父会话时使用独立只读编译输入。 [子会话](../../../crates/kiana-session/src/agent_session/subagent.rs) · [子请求](../../../crates/kiana-session/src/subagent/runner/request.rs) · [独立 Critic](../../../crates/kiana-session/src/verification/critic.rs) |
| 单一编译边界 | `Core::prepare_request_with_model` 签发请求绑定，发送包装在转换后消费单次 attestation，并在适用角色下调用 D2 编译。实现会核对消息摘要、用途、Work、权限与版本绑定，并验证编译渲染结果。Provider 后续实际 HTTP 编码及所有入口的端到端覆盖仍需验证。 [编译契约](../../../crates/kiana-session/src/work_d0/extensions.rs) · [D2 编译器](../../../crates/kiana-session/src/work_d2/compiler.rs) · [运行时接入](../../../crates/kiana-session/src/agent_session/request_compile.rs) · [会话请求](../../../crates/kiana-session/src/agent_session/request.rs) · [发送包装](../../../crates/kiana-session/src/agent_session/setup.rs) |
| Durable Harness 与 Provider | `kiana-session::workflow::generation::stream_response` 当前通过 runtime `models().stream_simple` 发送。在其生产集成路径由宿主注入受同一编译器约束的模型分发能力，缺失能力时拒发。现有 `GenerationHooks::before_request` 可供前置整理输入，最终校验必须位于最后一次转换与实际发送之间。沿用现有依赖方向并保留已冻结的 `StreamFn` 和 `HttpClient` 公共签名。 [Generation](../../../crates/kiana-session/src/workflow/run.rs) · [Hooks 契约](../../../crates/kiana-session/src/workflow/definition.rs) · [冻结契约 §4.9](../reference/ARCHITECTURE.md#49-骨架中已固定的跨-crate-契约实现者直接编码不要改签名) |
| Work 投影、摘要和 PTL | `kiana-session::work_context` 负责现有作用域与 `ContextRevision`；`Core::attach_pending_memory_overlays` 在重建后装配临时材料。`Core::attested_stream_fn` 现为压缩、分支摘要等单独签发消息摘要，将它们各自的有效投影交给同一编译器。`kiana-session-core::compaction::ptl::plan_ptl_retries` 定义带配对的紧缩顺序，压缩后的模型请求要重新编译。 [Work 投影](../../../crates/kiana-session/src/work_context.rs) · [装配与摘要](../../../crates/kiana-session/src/agent_session/core_init.rs) · [压缩](../../../crates/kiana-session/src/agent_session/compaction.rs) · [PTL](../../../crates/kiana-session-core/src/compaction/ptl.rs) |

## 兼容性与回滚

先用 side-effect-free 对照验证历史无 Work 会话的请求字节与事件顺序，再按入口切换到统一编译路径。原始 JSONL、历史 Work 标识、版本化证据不重写。较旧 `ContextRevision` 可按其原策略版本读取，缺失来源或最终证明的区段标不可验证，不补造原始载荷。回滚时选择仍经过同一作用域校验的上一个策略和编译器版本。某入口若无法验证，只保留只读能力或拒绝模型调用，尤其是曾有显式 Work 焦点的既有会话。

## 可执行验证门禁

以下是相关回归入口。是否通过需以对应提交的实际运行结果为准，faux provider 测试不等同于真实二进制或网络适配器验收。

```bash
cargo test -p kiana-session --test work_compiler
cargo test -p kiana-evals --test work_d2_compiler_concord --test work_d2_invalidation_strategies
cargo test -p kiana-session --test work_context_projection --test memory_wiring_integration --test context_invariants
cargo test -p kiana-server --test acp_stdio --test daemon_prompt_lifecycle
cargo test -p kiana-sdk --test lifecycle
```

G2 `CTX-01/02/03` 发布需要在现有入口回归增补真实二进制与本地受控 Provider 的 HTTP 请求捕获，逐一覆盖上表入口、内部摘要、Worker/Reviewer、自定义流和故障重试。为 A/B 分别植入唯一私密标记和共享可见对照，分别执行创建、切换、工具续轮、压缩/满窗、模型回退、返回 A 和显式授权比较。逐请求核对私密标记零跨 Work、相同有效临时条目恰出现一次、过期条目无发送、修改 attestation 时零请求，并校验完整时间线的原有条目 ID/内容及新增合法事件。证据绑定真实入口、请求/焦点、最终载荷摘要和 Session 快照摘要。现有 faux 或渲染器测试只能作为回归基线。原 Master PRD v2.2 对应章节，仅供历史追溯
