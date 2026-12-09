# ADR-W03：强制 ContextCompiler 与请求级 Ephemeral 隔离

> 当前模块归属。当前会话上下文在 `kiana-session`。Work D2 编译器的评测实现及专用测试在 `kiana-evals`。CLI RPC、ACP 和 WP21 的入口由 `kiana-server` 提供，PTL 位于 `kiana-session-core::compaction`。

## 状态

已决策（PRD v2.2 强制前置，实施状态见正文）。会话主路径已有 Work 投影、临时覆盖与请求 attestation，D2 已有编译接口和检验夹具。所有入口和请求用途收敛至同一编译器、校验最终 Provider 载荷属于发布门禁。[Master PRD §3.1、§5.1、§6.1–6.4、§12.2、§14.2](../specs/KIANA_MASTER_PRD_v2.md) · [Work 编排 ADR](work-orchestration.md) · [仓库架构](../../ARCHITECTURE.md)

## 背景与约束

同一个会话可以在 Work A 与 B 之间切换，会话原始时间线保留全部合法事件。模型收到的却是某个请求用途、Work/Run、授权和版本下的一次受限投影。现有多条准备、压缩、路由和流式回调可以重建请求。缺少统一的最终校验时，临时注入的材料可能消失、重复或跨 Work 进入模型请求。历史 `work-orchestration.md` 的早期 opt-in/Shadow 决策用于平滑迁移，PRD v2.2 确立生产链路的强制边界。

## 架构决策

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
| CLI Interactive、Print、JSON | `kiana-interactive::interactive_mode::main_loop` 的提交与 `kiana-server::print_mode::run_print_mode` 的 Print/JSON 调用都归入 `AgentSession::prompt`。复用 `kiana-session::agent_session` 的准备链，CLI 命令只提供输入来源和用途元数据。 [TUI](../../crates/kiana-interactive/src/interactive_mode/main_loop.rs) · [Print/JSON](../../crates/kiana-server/src/print_mode.rs) |
| Legacy RPC、Protocol v3 RPC | Legacy `rpc_mode::server::commands::prompt` 调用 `session.prompt`；v3 `LiveAdapter::session_command_with_events` 将 `session.prompt` 交给 `v3_control::turns::drive_prompt`，再进入 `AgentSession::prompt`。RPC 不自行编译或绕过焦点 epoch。 [Legacy prompt](../../crates/kiana-server/src/rpc_mode/server/commands/prompt.rs) · [V3 入口](../../crates/kiana-server/src/v3_control/live_adapter.rs) · [V3 turn](../../crates/kiana-server/src/v3_control/turns.rs) |
| ACP、Desktop | `kiana-server::acp::turn::drive_turn` 调用 `AgentSession::prompt`。桌面 `live_backend` 通过 `kiana-host::wp21::serve` 的 `run_rpc_mode_with_io` 使用同一会话门，不在 Tauri/React 组装模型请求。ACP 子会话需用自己的有效 Work/Run 与继承授权。 [ACP](../../crates/kiana-server/src/acp/turn.rs) · [Desktop Sidecar](../../desktop/src-tauri/src/live_backend.rs) · [Host](../../crates/kiana-host/src/wp21.rs) · [ADR-W11](ADR-W11.md) |
| Rust SDK 与嵌入 SDK | `kiana-sdk::client::KianaSession::query` 把输入交给子进程行协议，子进程仍进入会话编译边界。嵌入 `AgentSession` 时，`core_init` 的流包装对默认和自定义流函数都生效。生产自定义流只能传送经校验的编译结果。 [SDK](../../crates/kiana-sdk/src/client.rs) · [嵌入包装](../../crates/kiana-session/src/agent_session/core_init.rs) |
| Subagent、Worker、Reviewer | `agent_session/subagent.rs` 将 `Core::attested_subagent_stream_fn` 交给子代理，`subagent::runner::request::resilient_stream` 可重整并重发子上下文。目标是从子代理自己的上下文取材，并在每个实际重试的 send 之前完成同一编译与校验。`verification::critic::ModelCritic::review` 当前可以调用默认流，亦需统一接入，无父会话时使用独立只读编译输入。 [子会话](../../crates/kiana-session/src/agent_session/subagent.rs) · [子请求](../../crates/kiana-session/src/subagent/runner/request.rs) · [独立 Critic](../../crates/kiana-session/src/verification/critic.rs) |
| 单一编译边界 | `work_d0::extensions::ContextCompiler` 与 `work_d2::compiler::{compile, ContextCompilerAdapter, verify_send_attestation}` 已定义编译与发送 attestation 能力。接入点为 `Core::prepare_request_with_model` 的作用域、模型与最终请求准备，和 `kiana-agent-core::agent_loop::request::stream_assistant_response` 的 transform、LLM 转换后、流发送前。现行包装 `verify_dispatch_attestation` 主要核对消息摘要。收敛实现要同时涵盖最终编码、工具选择、请求用途和策略绑定。 [编译契约](../../crates/kiana-session/src/work_d0/extensions.rs) · [D2 编译器](../../crates/kiana-evals/src/work_d2/compiler.rs) · [会话请求](../../crates/kiana-session/src/agent_session/request.rs) · [发送包装](../../crates/kiana-session/src/agent_session/setup.rs) · [模型分发](../../crates/kiana-agent-core/src/agent_loop/request.rs) |
| Durable Harness 与 Provider | `kiana-session::workflow::generation::stream_response` 当前通过 runtime `models().stream_simple` 发送。在其生产集成路径由宿主注入受同一编译器约束的模型分发能力，缺失能力时拒发。现有 `GenerationHooks::before_request` 可供前置整理输入，最终校验必须位于最后一次转换与实际发送之间。沿用现有依赖方向并保留已冻结的 `StreamFn` 和 `HttpClient` 公共签名。 [Generation](../../crates/kiana-session/src/workflow/run.rs) · [Hooks 契约](../../crates/kiana-session/src/workflow/definition.rs) · [冻结契约 §4.9](../../ARCHITECTURE.md#49-骨架中已固定的跨-crate-契约实现者直接编码不要改签名) |
| Work 投影、摘要和 PTL | `kiana-session::work_context` 负责现有作用域与 `ContextRevision`；`Core::attach_pending_memory_overlays` 在重建后装配临时材料。`Core::attested_stream_fn` 现为压缩、分支摘要等单独签发消息摘要，将它们各自的有效投影交给同一编译器。`kiana-session-core::compaction::ptl::plan_ptl_retries` 定义带配对的紧缩顺序，压缩后的模型请求要重新编译。 [Work 投影](../../crates/kiana-session/src/work_context.rs) · [装配与摘要](../../crates/kiana-session/src/agent_session/core_init.rs) · [压缩](../../crates/kiana-session/src/agent_session/compaction.rs) · [PTL](../../crates/kiana-session-core/src/compaction/ptl.rs) |

## 兼容性与回滚

先用 side-effect-free 对照验证历史无 Work 会话的请求字节与事件顺序，再按入口切换到统一编译路径。原始 JSONL、历史 Work 标识、版本化证据不重写。较旧 `ContextRevision` 可按其原策略版本读取，缺失来源或最终证明的区段标不可验证，不补造原始载荷。回滚时选择仍经过同一作用域校验的上一个策略和编译器版本。某入口若无法验证，只保留只读能力或拒绝模型调用，尤其是曾有显式 Work 焦点的既有会话。

## 可执行验证门禁

当前可执行的回归验证编译一致性、失效、A→B→A、请求覆盖和主要传输入口。

```bash
cargo test -p kiana-evals --test work_d2_compiler_concord --test work_d2_invalidation_strategies
cargo test -p kiana-session --test work_context_projection --test memory_wiring_integration --test context_invariants
cargo test -p kiana-server --test acp_stdio --test daemon_prompt_lifecycle
cargo test -p kiana-sdk --test lifecycle
```

G2 `CTX-01/02/03` 发布需要在现有入口回归增补真实二进制与本地受控 Provider 的 HTTP 请求捕获，逐一覆盖上表入口、内部摘要、Worker/Reviewer、自定义流和故障重试。为 A/B 分别植入唯一私密标记和共享可见对照，分别执行创建、切换、工具续轮、压缩/满窗、模型回退、返回 A 和显式授权比较。逐请求核对私密标记零跨 Work、相同有效临时条目恰出现一次、过期条目无发送、修改 attestation 时零请求，并校验完整时间线的原有条目 ID/内容及新增合法事件。证据绑定真实入口、请求/焦点、最终载荷摘要和 Session 快照摘要。现有 faux 或渲染器测试只能作为回归基线。[Master PRD §12.2](../specs/KIANA_MASTER_PRD_v2.md#122-可执行端到端门禁矩阵g0--g5)
