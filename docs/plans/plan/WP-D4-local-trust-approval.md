# WP-D4 单机信任与 Work 审批

> 阶段：B-Hardening。工时：WP 总估算 20–25d（路线图）；S1–S5 实施小计 12–16d，余量覆盖单机集成、负测和收口。
> 前置：WP04 rule stage、WP07 项目信任、D0 写权契约；接 D1 派工、事件与控制面；与 WP13/WP20 并行，门 B 与门 A2 解锁 WP21。
> 上游：[ROADMAP.md](../ROADMAP.md) §3、§7、§10；[00-DYNAMIC-AMENDMENT.md](../design/work-design/00-DYNAMIC-AMENDMENT.md)；[work-dynamic-architecture-survey.md](../../research/work-dynamic-architecture-survey.md) §1、§2、§4、§5。
> 执行边界：遵循 [CLAUDE.md](../../../CLAUDE.md)。落盘、模型请求和协议 JSON 经 `kiana-json` 编码；会话保持单线程 `LocalSet`；显式传递 `CancellationToken`；禁止用 `cargo fmt` 写文件，仅可 `--check`。

## 目标与明确不做

交付单机个人助手授权链，覆盖调用主线程、委派 worker、本地副作用及 egress。
复用 WP04 匹配与规则裁决；在 Work 入口绑定作用域、TrustLabel、一次性令牌和决定收据。
TUI 生产者与卡片连通，所有审批终态可重放，Headless 保持显式拒绝或配置规则路径。

- 模块 24 跨租户、跨主体移交及模块 29 外部 OAuth 连接器移出至 D7。
- 模块 25 全存储 epoch 与模块 28 跨 Work 组合也由 D7 承接，默认不排期。
- 不重写 WP04 解析、匹配或持久规则；卡片只批准一次，不写永久或本会话允许。
- 不增加并行副作用权威或外部账户凭据库。未知渠道、标签或范围按拒绝处理。
- 排雷：交互批准不覆盖规则 deny，模型/工具文本不能改变 TrustLabel，UI 请求不代表已授权。

## 现有代码对接点

前四行来自调研 §4.1；审批与 TUI 入口沿 WP12 的已核对工程路径。

| 路径 | 接入 |
|---|---|
| `crates/kiana-session/src/subagent/work_store.rs` | `WorkChange` 事务绑定 Work、Run、版本及准入收据。 |
| `crates/kiana-session/src/agent_session/work_lifecycle.rs` | `prepare_work`、`run_work_lifecycle` 接权限检查、取消与审批绑定。 |
| `crates/kiana-session/src/durable_store.rs` / `crates/kiana-durable/src/lib.rs` | `Tx::doc`、`SessionChange` 与原子批次持久化决定和准入。 |
| `crates/kiana-session/src/work_context.rs` | `resolve_scope` 限制来源证据和审批投影的 Work 作用域。 |
| `crates/kiana-session/src/approval_broker.rs` / `crates/kiana-session/src/agent_session/approval.rs` | `ApprovalRecord`、`begin_approval`、`decide_approval`、`expire_approval` 与事件投影。 |
| `crates/kiana-session/src/agent_session/session_admin.rs` / `crates/kiana-session/src/subagent/runtime.rs` | `approve_work`、`deny_work`；执行前复核 broker 绑定。 |
| `crates/kiana-config/src/settings/mod.rs` | `is_project_trusted`，为 D1 定义目录提供稳定信任门禁。 |
| `crates/kiana-interactive/src/interactive_mode/events.rs` / `crates/kiana-interactive/src/render_core/approval.rs` / `crates/kiana-interactive/src/render_core/modal.rs` | 权限事件、`ApprovalCard`、`ModalArbiter`，复用队列和焦点。 |
| `crates/kiana-rpc-print/src/rpc_mode.rs` | 复用 `work.approvals`、`work.approve`、`work.deny`，显式协商交互 transport。 |

## 核心 Rust 契约

```rust
enum TrustLabel { Host, LocalUser, TrustedProject, Untrusted, Unknown }
enum ApprovalTransport { Headless, Interactive }
struct ApprovalBindingV3 {
    work: WorkUid,
    run: RunId,
    attempt: AttemptKey,
    action: ActionDigest,
    scope: ScopeDigest,
    profile: ProfileDigest,
    policy: PolicyRevision,
    authority: AuthorityDigest,
    intent: IntentRevision,
}
struct ApprovalToken {
    id: ApprovalId,
    binding: ApprovalBindingV3,
    decision_seq: DecisionSeq,
    expires_at: Deadline,
}
enum Decision { ApproveOnce, Deny, Expire, Cancel }
enum Admission {
    Deny(DenyReason),
    Ask(ApprovalId),
    Allowed(ExecutionPermit),
}
fn decide(writer: &mut dyn WorkWriter, id: ApprovalId, expected: DecisionSeq,
    action: Decision) -> Result<DecisionReceipt, CommitError>;
fn consume(writer: &mut dyn WorkWriter, token: ApprovalToken, current: &ActionView)
    -> Result<ExecutionPermit, AdmissionError>;
```

令牌为宿主内部能力，UI/RPC 只见审批 ID、序号和经过最小化的说明。
令牌消费和许可均绑定规范化参数摘要、权限版本、执行作用域及当前 Run。

## 授权管线与失败收口

1. 构造 typed action，规范化 cwd、路径及目的地；路径歧义、非法符号链接或未知目的地拒绝。
2. 从宿主来源附 TrustLabel，向委派和派生证据传播最弱有效标签。用户信任动作须经 WP07 权威接口。
3. 检查 Work、owner、attempt generation、profile、执行模式和沙箱能力；detached 无可写许可。
4. 调用 WP04 rule stage。匹配拒绝优先；批准只能解决 Ask，不能改变规则结果或沙箱边界。
5. 对 egress 另作默认拒绝，权限和目标需显式授权，不能从本地读写或工具级允许推导。
6. Ask 需要明确交互能力；仅有 extension UI 上下文不足以选 Interactive。Headless 无决策人时显式停在拒绝结果。
7. 创建 Pending 与当前 `decision_seq`；批准、拒绝、取消、过期在相同序号上竞争，只有一次成功迁移。
8. 批准创建单次令牌；执行前重新计算绑定、有效期和 WP04 结果，版本变更或已消费时拒绝。
9. 原子提交已消费水位与 effect admission；获得许可后才启动效果，重试沿同一 effect key 对账。
10. 恢复不能盲重发未知副作用。可重放依稳定 key，其他走已注册补偿或用户裁决。
11. 取消传播到等待与执行；中断、过期和启动对账清理 Pending，终态序号单调。
12. 审计记录规则、标签、动作摘要、决定、消费与效果收据，屏蔽令牌、秘密和敏感参数原文。

## 本地 egress 与交互审批

- 默认禁止向网络、外部命令通道及未授权 MCP 转发工作区材料；所有出站路径共用准入结论。
- shell、子进程及工具运行时通过能力隔离落实结论。入口无法约束出站能力时限制执行，不依赖文本黑名单。
- 已授权目的地也须复核协议、主机、端口、数据范围；重定向或目的地变化重新授权。
- 路径/目的地归一化与实际使用绑定；权限撤销或 generation 改变，使旧许可失效。
- Work 审批卡消费已提交的 PermissionRequested/PermissionDecided，显示 Work/Run、动作、作用域、原因和到期。
- 重用现有 FIFO 和焦点；危险动作默认拒绝焦点。一次批准、拒绝、过期、取消给独立收据。
- UI 回填通过 `approve_work` / `deny_work`，绑定卡片所见序号；重连以 snapshot 加增量重建。
- `task_interrupt` 清理当前 Run 的等待与待批卡，`task_resume` 不继承旧 Run 令牌。
- `--agents` 与 `/agents` 由 D1 接线；D4 提供来源标签及项目定义信任门禁，前端显示未加载原因。
- 仅交互具备响应能力时弹卡；显式 RPC 能力按同一检查处理，print 未协商时维持 Headless。

## 状态转换与负测矩阵

| 当前状态 | 提交条件 | 结果 |
|---|---|---|
| Pending | 有效序号且批准 | Approved，生成绑定一次的内部令牌。 |
| Pending | 有效序号且拒绝、过期或取消 | 唯一终态，取消等待并发决定收据。 |
| Approved | 令牌有效且消费 CAS 通过 | 记录消费及 effect admission，派发一次。 |
| Approved | 令牌到期、Run 中断或绑定漂移 | 不发许可，记录失效原因。 |
| 已消费或其他终态 | 重复决定或重复提交令牌 | 返回当前状态或冲突，零新增效果。 |

期限与当前 generation 在消费事务中复核；旧 UI 决定由序号拦截。
过期的批准收据保留历史，消费端不会把它解释为可执行许可。

| 负测输入 | 断言 |
|---|---|
| 允许规则与匹配 deny 并存 | 无令牌、无许可、无效果。 |
| 本地授权用于网络或未授权 MCP | egress 拒绝，目的地接收计数为零。 |
| 已授权目的地通过重定向改变 | 下一跳零传输，要求新授权。 |
| 消费后进程退出，效果状态未知 | 不盲发第二次，进入对账或显式裁决。 |
| 回填卡片时 Run 已取消或版本已更换 | 旧卡无效，无许可，界面消费最新终态。 |

## 任务切片

| 切片 | 工时 | 落地 | 前置 | 验收 |
|---|---|---|---|---|
| S1 | 2–3d | WP04 适配、TrustLabel、定义加载门禁 | WP04、WP07、D0 | AC01 |
| S2 | 3–4d | 审批绑定、序号 CAS、原子消费 | S1 | AC02、AC03 |
| S3 | 3–4d | 默认拒绝 egress、执行隔离和效果对账 | S1、S2 | AC04 |
| S4 | 2–3d | Work 卡、transport 与 RPC 决定接线 | S2、D1 事件 | AC05 |
| S5 | 2d | 取消、崩溃恢复与真实入口负测 | S1–S4 | AC06、AC07 |

## 验收条件与命令

- **AC01** deny 优先，越 scope、detached、未信任定义与伪造标签均拒；无第二套规则解析。
- **AC02** 并发批准/拒绝/过期/取消只有一个终态；同序号重放及二次消费拒绝。
- **AC03** 过期 grant 或绑定中任一字段已漂移时执行次数为零；审计可复算当前拒绝原因。
- **AC04** shell、worker、MCP 与重定向的 egress 绕过负例全拒，授权目的地的正常请求执行一次。
- **AC05** 真实 TUI 卡片焦点、FIFO、批准/拒绝/过期/取消收据 golden；Headless 不挂起，RPC 只按显式 transport。
- **AC06** 中断、恢复、已消费后崩溃覆盖旧令牌失效、Pending 清空与副作用对账。
- **AC07** 真实二进制 E2E-06 审批前零执行，同 Run 批准后仅一次。收口矩阵越权成功数为零。

实现后以对应前缀运行回归，真实入口用例使用隔离 Work 和可计数副作用。

```bash
cargo nextest run -p kiana-session -p kiana-durable -E 'test(work_d4_)'
cargo nextest run -p kiana-interactive -p kiana-rpc-print -E 'test(work_d4_)'
cargo nextest run -p kiana-coding-agent --test product_e2e -E 'test(work_d4_)'
```

门 B 归档审批时序、序号、效果计数、egress 负测与产品入口快照。
