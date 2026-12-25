# ADR-W11 双向 ACP 与 Protocol v3 的统一控制面

> 当前模块归属。RPC、ACP 与 v3 控制实现位于 `kiana-server`。[ADR-021](ADR-021-KIANA-IDE.md) 的 Kiana IDE 原生模块复用 `kiana-desktop-core` 的本地 Host 监督与事件恢复。VS Code 启动扩展通过集成终端启动 CLI。本 ADR 保留外部客户端控制面设计与已实现 ACP 路径。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。对应 Master PRD §3.1、§9.1、§12 `ACP-01` / `DESK-01` 与 §14.2。原 Master PRD v2.2 对应章节，仅供历史追溯

## 背景与约束

CLI `run_acp_mode` 与 `kiana-host` `serve_acp` 已共享 `kiana-server::acp::run_acp_stdio`。当前服务端协商 ACP v1 与 v2 基线，支持 `session/new`、`session/prompt`、`session/cancel`、流式更新和 `session/request_permission`，v2 还支持同连接的 `session/list`、`session/resume`、`session/close` 与内存中的重复 prompt 合并。ACP 的 `Session` 仍有 `active_turn`、等待队列、内存 history 和 `inserted` 映射，Protocol v3 `LiveTurns` 也有自己的执行预留。持久化重连幂等、完整 v1/v2 双向能力和外部 ACP Agent 纳管是本 ADR 的实施目标。[ACP stdio](../../../crates/kiana-server/src/acp/mod.rs) · [当前 ACP 生命周期](../../../crates/kiana-server/src/acp/session.rs) · [ACP 线格式](../../../crates/kiana-server/src/acp/wire.rs) · [v3 轮次](../../../crates/kiana-server/src/v3_control/turns.rs)

## 架构决策

1. Owner 管理会话选择、轮次准入与真实执行，复用 `AgentSession` 的时间线、Work 生命周期和统一策略；Protocol v3 是外部客户端控制面。ACP Agent 适配器负责 JSON-RPC 2.0 stdio 传输、能力协商、请求翻译和事件投影。外部客户端可以消费 v3 的读取、写命令、事件信封和快照。映射允许为了线协议保留关联和短缓存，Turn 运行、审批、幂等、验收、事件水位和终态各以单一宿主决定为准。ACP Agent 与 v3 客户端同时操作时，共用同一个 Owner 的 Session 写锁、Focus CAS 与执行准入。[ADR-W01](ADR-W01.md) · [ADR-W02](ADR-W02.md) · [Protocol v3 清单](../../../protocol/manifest.json)

2. 以 `Thread → Turn → Item` 作为两方向的身份和事件映射。适配器只能生成展示身份或建立外部 ID 映射，持久授权和版本绑定由宿主确认。

   | 层级 | ACP 入站与出站 | Protocol v3 / 域映射及约束 |
   | --- | --- | --- |
   | `Thread` | `sessionId` 与受控 `cwd`。`session/new` 创建，协商支持时 `load` / `resume` / `list` 读出或重接，`close` 断开附着，`delete` 为单独授权的删除语义。 | 按客户端身份与规范化工作区绑定 `session_id`。Work 以 `work_uid` 和 Focus 关联，可以多 Work；更换 Work 并不更换 ACP session 身份。创建、附着、关闭和删除走宿主会话生命周期，子会话带父 Thread/Work 的绑定。 |
   | `Turn` | `session/prompt`，v1 返回终态 `stopReason`，v2 返回稳定 `messageId`，随后投递状态和更新；`session/cancel` 取消本轮。 | 翻译为 `SessionPrompt` / `session.prompt` 和 `PromptAccepted.turn_id`，在该 Thread 下建立 v2 `messageId → turn_id`。`SessionInterrupt` / `session.interrupt` 绑定当前轮次；Run 与 attempt 的关联归 Owner，焦点改变后的旧写请求拒绝。 |
   | `Item` | agent 文本/思考增量、工具调用与结果、diff、plan、terminal、compact、可用命令及审批事件按协商能力投影为 `session/update` 或对应 RPC。 | 用 Turn、消息 ID、`tool_call_id` 或审批 ID 挂接已有事件，附 `seq`、`owner_epoch` 与脱敏证据引用。复用 `EventEnvelope` 的工作修订及序列水位。`tool_call/cancel`、`terminal/cancel` 和 `$/cancel_request` 分别指向已有 item、终端或请求，禁止扩大取消范围。 |

   前台 Turn 可以 idle，后台 Work 由 `kiana-core::storage` 生命周期继续。ACP v2 的 Background Work 展示由真实 Work/Run 状态产生。连接 EOF 释放本连接订阅并结算其前台请求。已有后台 Worker 继续由耐久监管和租约处理。`session/load`、`session/delete`、认证、文件、终端与 `elicitation/create` 等新增能力先落 Owner，再对支持客户端开启。`locations: [{path,line}]` 从可公开的、规范化的受控路径构造，校验真实操作位置；Follow Mode 的元数据和代理 `title` 均无读写授权效力。[ADR-W07](ADR-W07.md) · [事件信封](../../../crates/kiana-session-core/src/work_protocol/envelope.rs)

3. ACP v2 `idempotencyKey` 绑定授权客户端身份、已验证 Thread、操作和规范化请求摘要，转入 v3 幂等入口，使用当前 Focus 校验。Owner 在首次模型或工具副作用前记录请求锚点和稳定 `turn_id` / `messageId`。同身份、同键、同内容返回原结果或进行中状态，内容变化返回幂等冲突。重连先复验身份、Owner 与工作区绑定，再按 epoch/水位补发。历史不可用时走 v3 Resync，提供当前快照，再从确认水位继续。旧键过期或无法证明曾否执行时返回显式冲突或过期并要求重新确认，禁止盲重放；v1 无可用重试键时仅用连接级请求相关性，断线后通过状态对账。重复投影 Delta 或事件按宿主 ID/序列去重。

4. Kiana 作 ACP Client 时，通过显式批准的 `harness.type = "kiana" | "acp"` 与绑定的可执行文件、参数、协议版本和能力清单启动外部 Agent，外部子会话首个通知前就须绑定父 Work/Run、attempt、隔离 Worktree 与预算。Desktop 通过 v3 请求派发或审批，宿主启动该执行器；相关协议消息作为 Worker 进展和证据，不产生独立的 Work 状态。低层 `kiana-agent-core` 仅提供协议无关 Agent 执行和上下文约定，具体 ACP transport 由高层安装，外部 Harness 在 Work 的独立验收后才能贡献 `Accepted`。[ADR-W03](ADR-W03.md) · [ADR-W05](ADR-W05.md) · [ADR-W06](ADR-W06.md) · [ADR-W08](ADR-W08.md)

5. `subagent_update`/Child Session 仅申报结构关系，在父 scope 和授权深度内绑定 Child ID 后才能处理其回调。实际能力恒满足 `child.capabilities ⊆ parent.capabilities ∩ delegated_scope ⊆ user_grant`，再取 Workspace Trust、企业基线、Hook、工具、路径、网络和运行时配额的交集。对外部代理的 `fs/*`、`terminal/*`、`session/request_permission`、`elicitation/create`，宿主按消息来源、实参、规范路径、命令与参数、当前 Work/Run 和风险重新做政策决策。审批显示经验证的 `kind` / `locations` / 命令，不授予声明字段本身权威。通过现有 broker 和 `ApprovalDecide` 的 CAS/`decision_seq`/TTL 完成一次性选择，客户端或模型生成的内容不作为许可证。拒绝未知 Child、超出父级范围、失联或迟到审批，取消与超时撤销该项未使用许可证。文件读写、终端执行及代理子进程均受本地 OS 沙箱，不从远程编辑器的回调参数取得额外宿主权限。[ADR-W04](ADR-W04.md) · [审批契约](../../../crates/kiana-session-core/src/work_protocol/commands.rs) · [Child 权限传播](../../../crates/kiana-session/src/subagent/permissions.rs)

## 备选方案与权衡

- ACP 独立写本地状态可以更快适配编辑器，必须重复实现 Focus、审批、冲突、Resync 和写锁；统一 Owner 投影保留多端语义与数据一致性。
- 强制 ACP 版本升级可简化幂等与更新渲染，会使 v1 编辑器失去服务。能力协商保留 v1 稳定子集，逐步发布可实测的 v2 功能。
- 相信外部代理的 `title` 和能力描述可以减少宿主接线，会把授权建立在非权威数据上。采用真实入参、本地 policy 和隔离进程。

## 代码落位与不变量

| 现有落位 | 实施职责 |
| --- | --- |
| `kiana-server::acp::{run_acp_stdio, session, turn, projection, wire}` | 保留入口与 SDK 线格式，`Session` 的活跃轮次、队列和重放数据迁移为单一运行时许可及投影。`Publisher` 的权限回调接入同一个本地审批来源。可复用 SDK 连接层实现出站 ACP Client，版本兼容收敛在这一层。 |
| `kiana-server::v3_control::{dispatcher, turns, live_adapter}`，`kiana-session-core::work_protocol::{commands, envelope, errors}` | `LiveTurns` 与 `LiveAdapter` 是现有 session prompt/interrupt 入口；将准入、关联、重放及 CAS 统一交给 Owner。使用 `ProtocolError` / `UiError` 的结构化诊断映射到 ACP，并保留 `EventEnvelope` 水位、原 source 与错误类别。 |
| `kiana-session::agent_session::AgentSession`，`kiana-session::subagent::{runtime, permissions, runner}` | 复用原生会话、Context Compiler、Approval Broker 和 Work/Run 权威。外部 Harness 通过上层注入的执行接口返回结果，`kiana-session` 和 `kiana-agent-core` 不反向依赖 RPC 或桌面。 |
| `kiana-coding-agent/src/app/acp_runtime.rs`、`kiana-host::lifecycle` | CLI 与 host 复用 ACP runtime 和受信执行构造。外部客户端的断线、只读降级和水位恢复由其连接适配器负责。 |

[CLI ACP 接线](../../../crates/kiana-coding-agent/src/app/acp_runtime.rs) · [Host 生命周期](../../../crates/kiana-host/src/lifecycle.rs) · [v3 Live 适配器](../../../crates/kiana-server/src/v3_control/live_adapter.rs) · [VS Code 启动器](../../../desktop/extension.js) · [架构分层](../reference/ARCHITECTURE.md)

## 兼容性与回滚

- ACP 通过 `initialize` 协商版本及能力，v1 保留现有 prompt 终态、流式更新和权限请求，未声明的能力不能从版本号推断。当前 [v2 会话](../../../crates/kiana-server/src/acp/session.rs)支持列举、恢复和关闭，取消作用于会话，恢复限于仍在服务进程中的空闲会话、相同目录以及从头回放。见 [stdio 测试](../../../crates/kiana-server/tests/acp_stdio.rs)。`authenticate` 与 v2 `auth/login` / `auth/logout` 接入宿主认证后才声明。stdio `stdout` 专用于协议帧，诊断输出至经脱敏的 `stderr` 或本地日志；原有 v3 客户端继续使用既有 schema 与分区。
- 渐进顺序为复用 v3 轮次准入和事件投影、合并重连幂等、打开外部 Harness 与客户端回调、逐个开启 v2 能力。回滚时优先撤回相应 capability 或外部 Harness 配置，保留原 Owner 的记录、已生成 `turn_id` 和审批/验收审计。未能安全重接的连接以可观测错误或只读快照降级，不恢复另一个可写控制面。

## 可执行验证门禁

当前仓库回归入口分别覆盖 v1/v2 stdio、真实 `kiana-host` 初始化、v3 调度、CAS 及旧控制面兼容。

```bash
cargo test -p kiana-server --tests -- acp_stdio::
cargo test -p kiana-host --tests -- host_acp::
cargo test -p kiana-server --tests -- protocol_v3_dispatch::
cargo test -p kiana-server --tests -- protocol_v3_leases_and_cas::
cargo test -p kiana-server --tests -- protocol_v3_legacy_compat::
```

发布 `ACP-01` 须使用真实 `kiana --acp` 与标准 v1/v2 客户端测试，并在 Zed、JetBrains、Neovim、VS Code 的已声明组合实机验证。跨重连重放同一 v2 prompt、旧键与冲突键、审批等待期间按粒度取消、跨端并发 Focus CAS、子会话权限边界、终端/文件回调、Follow `locations` 和真实外部 Agent Worktree 执行逐项检查。`DESK-01` 在同一宿主验证 Sidecar 断连后的只读与按水位恢复，同时从 ACP 观察同一 Turn 与 Work 的投影。记录真实二进制、客户端版本、运行命令、退出码及无密钥事件轨迹。本切片验收为文档检查，这组产品门禁为 `UNVERIFIED`。
