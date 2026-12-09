# WP-D2 上下文编译与精确失效

> 阶段：B-Core。工时：12–16d。
> 前置：D0、D1；WP11 版本化记忆、WP17 稳定工具桶按 A2 接口对接；以现有独立 sandbox oracle 先跑配对，D3 收口后用其冻结 verifier 复跑门禁。
> 上游：[ROADMAP.md](../ROADMAP.md) §3、§7、§10；[00-DYNAMIC-AMENDMENT.md](../design/work-design/00-DYNAMIC-AMENDMENT.md)；[work-dynamic-architecture-survey.md](../../research/work-dynamic-architecture-survey.md) §1、§2、§4、§5。
> 执行边界：遵循 [CLAUDE.md](../../../CLAUDE.md)。落盘、模型请求和协议 JSON 经 `kiana-json` 编码；会话保持单线程 `LocalSet`；显式传递 `CancellationToken`；禁止用 `cargo fmt` 写文件，仅可 `--check`。

## 目标与明确不做

为 Work 请求编译四区视图，保留可追溯原件、固定约束和稳定前缀。
交付编译前 Concord、行级失效和意图反向索引；候选策略按物理端点配对晋升。
请求级有效性由 Rust 判定，模型采纳率单独统计，派工必须验证必要证据。

- 排除 Sculptor 通用上下文改写、AdaCoM 零训练基线和 ReFold+Retrieval。
- 禁止每轮重排 Native Tools；权限撤销即刻阻断 dispatch，切桶开启 epoch。
- TRACE 默认仅做确定性恢复准入；LLM 隐式扫描为关闭的可选插件，独立计预算。
- 模块 24/25/28/29 的企业扩展留 D7；来源索引按单 Work 切分。
- D5 预算扩展不阻塞；未晋升的端点及任务组维持 `SingleAgent+C1`。

## 现有代码对接点

| 调研 §4.1 / §5 已核对路径 | 落点 |
|---|---|
| `crates/kiana-session/src/work_context.rs` | `resolve_scope`、`scope_projection_with_history_for`、`WorkContextCheckpoint`、`ContextRevision`。 |
| `crates/kiana-session/src/agent_session/agent_events.rs` / `crates/kiana-session/src/agent_session/plan_artifacts.rs` | append 时注册 observation；复用 `Core::enforce_aggregate_tool_result_budget`、`ContextEdit` 和原件引用。 |
| `crates/kiana-session/src/agent_session/request.rs` / `crates/kiana-session/src/agent_session/core_init.rs` | `Core::prepare_request` 共用 Work finalizer；接 `scoped_request_projection`、`record_context_revision`；完整 envelope 补容量终检。 |
| `crates/kiana-session/src/agent_session/compaction.rs` / `crates/kiana-compaction/src/lib.rs` | Work 的 `Core::check_compaction`、`run_auto_compaction` 统一进编译器；保留非 Work 路径。 |
| `crates/kiana-evals/src/harness.rs` / `crates/kiana-evals/src/native.rs` / `crates/kiana-evals/src/report.rs` | 真实会话入口、fixture/sandbox、实验臂身份与配对报告。 |

## 核心 Rust 契约

沿用 D0 `ContextCompiler`。以下为编译器内部类型及拟议接口。

```rust
enum ContextStrategy { C1Masking, C2ReFold, C3Sch }
struct ModelTierProfile {
    endpoint: PhysicalEndpointId,
    thinking: EffectiveThinking,
    admitted: BTreeSet<ContextStrategy>,
    context_window: u64,
    completion: CompletionCap,
    max_thinking_reserve: u64,
    min_visible_output: u64,
}
enum CompletionCap { Independent(u64), Shared(u64) }
struct InputStamp {
    work: WorkUid,
    intent: IntentRevision,
    evidence: EvidenceRevision,
    workspace: WorkspaceDigest,
    epoch: ContextEpoch,
    authority: AuthorityDigest,
}
struct CompiledContext {
    stamp: InputStamp,
    strategy: ContextStrategy,
    prefix_digest: Digest,
    envelope_digest: Digest,
    included: Vec<ObservationId>,
    excluded: Vec<ObservationId>,
    fold_boundary: Option<u64>,
}
enum DependencyChange {
    Evict { observation: ObservationId, reason: InvalidReason },
    Restamp { observation: ObservationId, dep: SourceDep },
}
fn reconcile(view: ScopedEvidence<'_>, files: TrustedFileSnapshot<'_>)
    -> Result<ReconciledView, ReconcileError>;
fn invalidation_delta(index: &ReverseDeps, edit: &CommittedEdit)
    -> Vec<DependencyChange>;
```

## 编译时序与策略

1. 解析句柄与 Work 作用域，采集稳定快照；旧 checkpoint 作为有覆盖范围的历史候选导入。
2. 处理已准入 overlays，以 Concord 对账。虚拟路由用对账后视图选物理端点，随后查 profile。
3. Zone A 固定系统前缀、有序授权工具 schema、原文 `GoalContract`、`must_not` 和 intent revision。
4. 权限桶、系统指令或确认的意图修订切 epoch。epoch 内固定 A 的字节与 schema 顺序。
5. Zone B 纯 Rust 提取修改路径、退出码、失败 attempt、验证版本与引用。确定排序，有界表附游标及省略数。
6. Zone C 用同一对账视图选择已准入策略；档案未知或策略解析失败走 C1。
7. Zone D 保留近期往返和当前输入原文、未解决失败与待确认事项；过期或无权原件抑制并给原因。
8. 计量完整 provider envelope，含工具 schema、Work 附件、消息框架及回复预算。未知计量时保守拒绝或降级重编译。
9. 独立 completion cap 中扣 `max_thinking_reserve` 后校验最低可见输出；共享 cap 确认同时覆盖两项。
10. 在物理与虚拟请求共用 finalizer 记录 stamp；发送及工具派工前复核有效性、权限和 digest。
11. threshold、响应前压缩和 overflow 全部回到同一路径；容量不够时保护 A、必要证据与当前轮。

| 策略 | 操作与验证 |
|---|---|
| C1 Masking | 旧工具载荷替换为类型化归档占位符；保持 call/result 配对及可寻址性。 |
| C2 ReFold k=3 | 完整 action–observation 计数 `t`；边界 `3 * (t.saturating_sub(3) / 3)`。只折叠严格早于边界的完整组，组间布局稳定。 |
| C2 精确恢复 | `STALE` 仅接受此前三步的 ID；重复载荷比较字节后复用指针。restore 按 Work、ID、预算返回标记 historical 的归档。 |
| C3 SCH | 稀疏 delta 与拟议动作共同绑定 intent/evidence revision。先验 delta、再准入动作；ack 只修改可见性。 |
| C3 回放 | 修订触发有界回放，优先 pending 与安全关键项；非法或跨 Work delta 阻断动作，重复违规切 C1 并保留 pending。 |

历史恢复只重放已归档内容；当前事实由授权 fresh read 注册新证据。
物理文件、确认意图与权限变化均应使旧 attestation 失效。

## Concord 与 Invalidation Contracts

- 读取时登记规范路径、字节 SHA-256、行范围和锚点。编译前对授权文件重新核对摘要。
- 摘要变化时用差异映射和锚点比对；唯一可验证匹配才重定位。歧义、删除、越界、权限撤销均抑制当前视图。
- 受影响行的现行观测淘汰；仅行号移动且内容不变时对有效项重戳摘要及范围。未知范围按整文件保守处理。
- 同一事务提交差异、失效、重戳、观测 revision 和索引游标。换内容后重新读取并生成新证据 ID。
- 维护 clause ID → 观测、计划输入、缓存编译视图的反向引用。Delete/Replace 淘汰依赖旧 ID 的项。
- Add 或约束调整切 intent epoch，重新检查新条款覆盖的派工 precondition；无法证明范围时阻断必要动作。
- 原件保持不可变，派工对必需观测做现行检查；仅降低权重无法满足门禁。
- TRACE 插件输入为已准入候选，输出只作复查提案；禁用、取消、超预算均走确定性准入。

## 四臂实验与晋升

| 实验臂 | 同预算配对检验 |
|---|---|
| `O0m+C1` | SingleAgent + Masking，主基线。 |
| `O0m+C2_ReFold` | 同拓扑检验折叠与精确恢复。 |
| `O0m+C3_SCH` | 同拓扑检验稀疏协议和回放。 |
| `O1_Adaptive+C2` | 与 ReFold 单 Agent 臂共享编译策略，检验动态路由。 |

- DeepSeek/Qwen 各锁定物理端点、thinking 配置与计价；Claude/GPT 若运行按同门禁单列。
- 配对键含任务、初始快照、变更日程、端点和 seed。共享工具、权限、verifier、资源上限。
- 沿用 D1 的 20–30 私有任务及 k=3，覆盖串行、宽图、反复压缩、漂移、死锁、恢复、冲突和交接。
- 计入 planner、worker 与验收全部费用；报告 cached/uncached input tokens、thinking 和总 tokens、实际成本及墙钟。
- 缓存用量取 provider 报告；缺失标未知。记录每通过任务成本、独立验收率及 k 次全通过的 pass^k。
- 假完成用声称完成但缺有效独立验收计数；假验收用错误进入 Accepted 计数，各按预登记分母与上限报告。
- 独立报告过期拦截、无关变更误失效、采纳率和任务收益，披露全量、预声明可委派子集及配对不确定区间。
- holdout 前冻结适用范围、质量门槛、成本/时延收益、风险上限。缺证据或未达标保持基线。

## 任务切片

| 切片 | 工时 | 落地 | 前置 | 验收 |
|---|---|---|---|---|
| S1 | 2–3d | 统一 finalizer、A/B/D 与 stamp | D0、D1 | AC01 |
| S2 | 2–3d | Concord、差异与行级事务 | S1 | AC02 |
| S3 | 2–3d | 意图反向索引、恢复门禁 | S2 | AC03 |
| S4 | 2–3d | profile 预算、C1/C2 | S1–S3 | AC04 |
| S5 | 2d | C3 与有界回放、TRACE 扩展位 | S4 | AC05 |
| S6 | 2d | 四臂 harness、报告及门禁 | S1–S5 | AC06 |

## 验收条件与命令

- **AC01** 同 epoch 前缀逐字节相等；跨域 canary 缺席；任一 attestation 不符时发送计数为零。
- **AC02** 行编辑、移动、删除、歧义、无权、无关修改 fixtures 校验失效及重戳；过期拦截与误失效率达预登记门槛。
- **AC03** IntentEdit 正反向索引一致；过期或未知必要证据阻断动作；历史恢复可寻址且不能充当当前事实。
- **AC04** 输出预留超窗零请求；C1 配对无损、C2 边界 golden 覆盖 2/3/5/6/9 步与精确恢复。
- **AC05** 非法 delta 零派工；多次违规退 C1 且 pending 保留；默认 TRACE 额外调用为零。
- **AC06** 四臂均走真实会话路径，identity 配对完整；报告及门槛判定可复算，失败或缺失不能晋升。

实施时登记对应测试前缀。真实端点 holdout 须保存运行清单和独立验收证据，离线测试只验 harness 及判定逻辑。

```bash
cargo nextest run -p kiana-session -p kiana-compaction -E 'test(work_d2_)'
cargo nextest run -p kiana-evals -E 'test(work_d2_)'
cargo nextest run -p kiana-coding-agent --test product_e2e -E 'test(work_d2_)'
```

门 B 收集端点快照、四臂配对报告和 E2E-03/04 归档；未实测的端点保持基线。
