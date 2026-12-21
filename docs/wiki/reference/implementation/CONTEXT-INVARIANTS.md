# Kiana V1.1 — Context Compiler Invariants

> 历史快照：状态与阶段描述反映 2026-11-11 的 V1.1 计划。不要据此判断当前请求编译或 Work 上下文是否已经验证；当前状态见[历史实现记录索引](README.md)中的主题页和验证矩阵。

- 状态：设计已裁决；P2 已实现（`9c85181`、`eaed322`），待独立 Gate 审查
- 目标：所有最终 Provider Request 经过唯一强制路径，任何入口不能旁路
- 证据：V1.1 审计 F-02（`agent_session/request.rs` 的 `ensure_request_fits_context`、`agent_session/request.rs:361/469`）

## 0. 能力边界（V1.1 评审补充）

| 能力 | V1.1 目标 | 状态 |
|---|---|---|
| 显式 Focus 下的上下文正确性 | 必须实现并验证（I1–I12） | 本轮目标 |
| 无 Focus 时的隔离与历史选择策略 | 必须定义并执行（见 §3） | 本轮目标 |
| 自然语言自动识别 Work（“继续之前那个项目”） | 需由用户明确选择或 Work 产品路径返回。当前范围见 [Work 与 PM 生命周期](../../06-work-pm-lifecycle.md) | 未承诺自动识别 |
| 多 Work 显式比较 | V1.5，需 ACL 标注 | 后续 |

无 Focus 不等于“自动具备 Work 级隔离”。V1.1 不得把完整历史当作已隔离。

## 1. 唯一编译器

```rust
struct CompiledRequest {
    context: AgentContext,          // 最终消息 + 工具
    revision: ContextRevision,      // 来源、排除、摘要、attestation
    attestation: RequestAttestation, // 一次性 token + digest
}

impl Core {
    async fn compile_request_view(&self, purpose: RequestPurpose)
        -> Result<CompiledRequest, ContextCompileError>;
}
```

- `prepare_request` **只**调用编译器，不再自行拼消息。
- `ensure_request_fits_context` / `compact_before_next_assistant_response` 不再直接
  赋值 `context.messages`；压缩由编译器循环完成并在循环后重新作用域。
- provider 分发层（`dispatch_provider_request` / stream wrapper）校验
  `RequestAttestation`：digest 必须等于即将发送的 context；缺失/不匹配 →
  typed `ContextAttestationMissing`，零请求失败。
- 子代理/reviewer 的 `run_prepared_subagent` 也安装同一 wrapper：其 initial state
  由自己的 transcript 经编译器生成 attestation（LegacyChat 为完整投影；已有 Work
  但无焦点 → `WorkFocusRequired`）。
- SDK 自定义 `stream_fn` 经现有 session policy wrapper；wrapper 必须要求 attestation。
- RPC/print/interactive 不直接构造请求。

### 1.1 已声明豁免与覆盖边界（2026-11-11，`eaed322`）

以下路径不经过会话 dispatch attestation，是显式声明的辅助/受信通道；它们不承载
Work 作用域的主请求，也不得把 Work 内容提升为 system：

- **memory side query**（`ProviderMemoryModel::complete`）：辅助查询，与会话 turn 分离；
- **cache warmer replay**（`kiana-config/src/cache/warmer.rs`）：重放一次已准入请求的快照；
- **扩展 `modelRegistry` / `kiana-ai.provider-stream`**：受信扩展传输，扩展自行负责；
- **`on_payload` / `before_provider_request`**：发生在 digest 计算之后。attestation 覆盖
  “编译/分发输入”，不覆盖 provider adapter 的最终 wire body；需要 wire 完整性时应增加
  adapter 级摘要，当前不在 V1.1 范围。

上述路径若提升为强制路径，必须先补测试再改代码；在此之前不得宣称“所有请求均有
attestation”。

## 2. 不变量

| ID | 不变量 | 失败语义 |
|---|---|---|
| I1 | 活动 Work 的请求只包含基线 + 该 Work 片段 + 当前消息 + 必要引用 | fail-closed |
| I2 | 无关 Work 片段仅从请求副本排除，JSONL 永不删改 | fail-closed |
| I3 | 自动压缩/超窗口后重新作用域，不允许回退全量 | fail-closed |
| I4 | `focusApplied=true` 仅当实际消息来自 scoped 投影 | fail-closed |
| I5 | ContextRevision digest = 最终 payload（含 transform 后） | 失败即零请求 |
| I6 | ephemeral（memory/hook/recovery/work）在每次重建后重新附加，永不持久化 | 丢弃时记诊断 |
| I7 | 不可信内容不得成为 system；工具结果保持 toolResult | 拒绝提升 |
| I8 | XML/标签注入被转义；Work context 仅来自账本可信字段 | 转义/拒绝 |
| I9 | Fork/Import 的 Work 引用必须重绑或显式 detached | 不猜测 |
| I10 | 编译器失败时不得发送“看起来正常”的全量请求 | typed error |
| I11 | 压缩摘要不得把其它 Work 内容带入当前 Work | scoped checkpoint |
| I12 | token 预算裁剪不得留下孤立 tool 对 | 修复或 fail-closed |

## 3. 作用域判定

```rust
enum ScopeStatus {
    LegacyChat,                 // 从未启用 Work 的普通会话：完整投影（旧行为）
    FocusRequired { works, .. },// 已有 Work 但未选择焦点：拒绝请求
    Applied { work_uid, .. },   // 找到 focus 标记并过滤
    Degraded { reason },        // 标记缺失/账本不可读/owner 不匹配
}
```

- `LegacyChat`：会话从未创建/引用任何 Work（work ledger 为空且无 focus 历史）→
  完整投影合法；revision 标 `workOnly=false`。
- `FocusRequired`：会话已有至少一个 Work，但当前无 active focus。**不得回退全量**；
  编译器返回 `WorkFocusRequired`，提示 `/work use <id>` 或显式 `/work legacy on`
  （用户确认后进入 LegacyChat 请求视图，revision 标 `focusApplied=false`）。
- `Applied`：正常。
- `Degraded`：**不得静默发送**。返回 `ContextScopeUnavailable`；仅当调用方显式
  `allow_degraded_scope`（用户确认）才允许完整投影，并在 revision 标
  `focusApplied=false` + `degradedReason`。
- 旧会话/压缩裁剪导致标记消失同样走 `Degraded`，不猜测归属。
- `legacy on` 是显式会话开关（custom entry），不是默认；新建 Work 后自动关闭。

## 4. 编译顺序（固定）

1. `projection = SessionManager::build_session_projection()`
2. `scope = work_context::resolve_scope(projection, history, input)?`
3. 基础消息 = scope.messages（或 LegacyChat 的 projection.messages）
4. 附加 trusted/ephemeral：hook、recovery、memory、`<work-context>`
5. 预算/裁剪：保留 tool 对；必要时触发压缩循环
6. 压缩后：回到步骤 1（最多 N 次；N 次仍超窗 → typed error）
7. 最终 transformContext（隐藏声明/强制 system prompt）
8. 计算 revision + attestation（digest 覆盖最终消息与工具名）

注意：步骤 7 的 transform 由 session wrapper 执行；attestation 在 transform 之后
生成/校验，确保 revision = 实际发出内容。

## 5. 压缩与 Work 隔离

V1 的全局 compaction entry 会把摘要写入会话，后续所有 Work 都可见；若摘要在 Work B
期间生成，会把 B 的独有内容带入 A。V1.1 裁决：

- **活动 Work 时**：压缩写 `kiana.work.context_checkpoint` custom entry：
  ```json
  {"workUid":"...","summary":"...","coveredEntryIds":["..."],
   "createdAtMs":0,"policyVersion":1}
  ```
  编译器只用该 Work 最新 checkpoint 作为基线；全局 compaction entry 不写入。
- **LegacyChat（从未启用 Work 的会话）**：保留全局 compaction（旧行为）。
- checkpoint 只覆盖“请求视图”，不改变原始 JSONL；原始消息仍可按 id 审计。
- 切换 Work 时各自使用自己的 checkpoint；不会互相污染。
- 已知限制：checkpoint 生成需要模型摘要；失败时回退到未压缩的 scoped 消息，
  若仍超窗则 typed error（不发送全量）。

## 6. 信任级别与指令权威

| 来源 | 信任级别 | 可成为 system？ |
|---|---|---|
| 系统/开发者/权限策略 | trusted | 是 |
| 当前用户消息 | user | 否（不提升） |
| Work objective/acceptance（账本） | user_data | 否；作为带来源标签的数据注入 |
| 工具输出/文件/网页/参考项目文档 | untrusted | 否 |
| hook additionalContext | trusted_config（来源可审计） | 是，但需转义 |
| Reviewer findings | verifier_data | 否（结构化证据） |

- Work 字段由受信代码读取 **不等于** 指令可信：objective、用户粘贴的资料、外部文档
  摘要必须标记 `source=user_data|untrusted`，并放在带边界标签的数据段中。
- XML 转义只解决格式注入；指令权威混淆通过“永不提升不可信来源为 system”解决。
- 编译器在 revision 中记录每个 ephemeral 的来源类型与信任级别（不含正文）。

## 7. 请求级 ephemeral

- `memory`：typed overlay，每次编译重新附加，不写会话。
- `hook`：只来自可信 hook 配置；XML 转义；level 记录。
- `recovery`：压缩恢复附件；放不下时丢弃并诊断。
- `work-context`：账本可信字段；有界、转义；零/多 Run 按 §4 选择规则。
- 所有 ephemeral 在 revision 中记录来源类型/hash，不记录正文。

## 8. revision 与 attestation

```text
revision.final_request_digest = sha256(kiana-json({"messages","tools"}))
revision.source_entry_ids     = scoped 来源 id
revision.work_uid/work_id     = 活动 Work
revision.focus_applied        = ScopeStatus::Applied
revision.policy_version       = 2
revision.degraded_reason      = optional
attestation = {token, digest, purpose, created_at}
```

- digest 在 transform 之后计算；测试用同一函数对捕获的最终请求复算。
- 每次请求独立 token；并发压缩/子代理请求不得共享单个 slot。
- 旧 `work_context_projection.rs` 的 digest 断言随 policy_version=2 更新。

## 9. 测试矩阵（必须）

| 测试 | 断言 |
|---|---|
| 强制阈值压缩 + A→B→A | A 请求不含 B canary；revision 与 payload 一致 |
| 超窗口 overflow + scope | 压缩后仍只含 A；无全量回退 |
| 压缩 no-op/失败 | 返回 typed error 或保持 scoped，不得发送全量 |
| 多分支交错 | 每分支 Work 归属正确；tool 对完整 |
| 恶意注入 | `<system>`/`</work-context>` 等被转义，不提升为 system |
| custom stream_fn | 旁路 wrapper 被拒绝（attestation missing） |
| subagent/reviewer | 子会话请求有 attestation；无 Work 泄漏 |
| fork/import | detached 可见；不注入其它 Work |
| revision 复算 | 捕获请求 digest == revision digest |
| 预算裁剪 | 不产生孤儿 toolResult |
| 已有 Work 但无 focus | 返回 `WorkFocusRequired`，不回退全量 |
| legacy 显式开关 | 仅该会话生效；新建 Work 后自动关闭；revision 标记 |
| Work objective 注入 | 以 user_data 边界注入，不能成为 system 指令 |
| 其它 Work 的只读引用 | 标记 external/owner；不写状态；detached 不注入 |
