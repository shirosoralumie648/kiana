# ADR-W05 Work、Run 与 AgentProfile 的版本绑定

> 当前模块归属。持久化原语由 `kiana-core::storage` 提供，Work、Run 和 AgentProfile 的会话侧身份与恢复入口仍由 `kiana-session` 承载。

## 状态

已决策（PRD v2.2 强制前置，实施状态见正文）。现有 Work 请求和恢复路径已有 `profile_hash` 与绑定检查。跨版本稳定的哈希输入格式和无绑定旧记录的统一迁移政策在本 ADR 定义。

## 背景与约束

同名 Profile 的行为会随模型路由、提示、扩展、沙箱或预算变化。历史 transcript、审批、检查点和工具回执必须仍能解释执行时的配置。一次续跑还须独立检查本机的实时权限和信任。依据 [Master PRD §5.1、§5.2、§12.2 的 SDK-01 及 §14.2](../specs/KIANA_MASTER_PRD_v2.md) 和 [Work 编排 ADR](work-orchestration.md)。

## 架构决策

1. `work_uid` 是稳定 Work 身份。Work 变更按 `expected_revision` 与 `expected_owner_epoch` 提交，当前契约用 `contract_sha256` 绑定实际读取的验证契约字节。台账里的默认 Profile 是可解析引用，更新它只影响后续 Run。一次 Run 用不可复用的 `run_id` 与 Work 身份绑定，创建时固定 Profile 标识、`profile_hash`、工具 schema 指纹、执行器版本、契约指纹、授权范围与预算，重试、返工及人工确认的迁移都追加新 Run 或独立 attempt，历史快照保持不可变。输入版本和证据用 ADR-W08 的组合锚点管理。 [ADR-W01](ADR-W01.md) · [ADR-W08](ADR-W08.md)
2. Profile Registry 的实现边界放在现有 `kiana-session::agent_definition`。复用可信 `AgentDefinitionLoader` 及其定义和来源治理。采用显式 `id`，旧定义用其唯一、规范的解析名称，重复 ID 或有歧义的历史绑定必须停止并要求确认。`revision` 表示人工声明的配置代次。新版本 `profile_hash` 取 `SHA-256(UTF-8("kiana.agent-profile.v2\n" + canonical_json))` 的 64 个小写十六进制字符，算法版本与摘要一起落盘。JSON 使用 `kiana-json::stringify_canonical_lexical`，对象键按 UTF-8 字典序，显式补齐缺省值，集合按稳定 ID 去重排序，具有执行顺序的数组原样保序。新增影响行为的字段须走新 schema，并提供已知向量，避免 `Debug` 格式跨发行版造成不可解释的差异。
3. 版本化行为快照纳入 Profile 的 ID、代次、实际合成的系统提示与初始提示、规则/技能/Hooks 的内容指纹、模型及回退配置和 effort、工具及 MCP Server/能力绑定、`tools` 与 `disallowedTools`、权限审批与沙箱/隔离、预算与后台参数、记忆与阶段。提示可用精确内容的 SHA-256 参与对象，含凭据的配置只放稳定引用 ID 或脱敏指纹。绝对机器路径、展示名称等纯 UI 元数据、密钥原文、时间戳与动态用量排除。可用的临时授权和当轮 `ContextRevision` 各自留档，当前授权仍经 [ADR-W06](ADR-W06.md) 单调收窄。
4. 在分配新 Run、装载接续上下文或调用模型之前，根据历史算法重算当前定义并检查 `ResumeBinding`，返回发生漂移的字段。`ProfileHash`、`ToolSchemaHash`、`BinaryVersion`、`ContractSha256` 与 `MissingBinding` 均阻止旧 Run 恢复和旧审批消费。同标识但哈希不同可重新选用当前仍获授权的原 Profile 快照，或由用户审阅变化后在同 Work 追加新的 Run。新 Run 以最小契约、经核验事实与证据重新编译上下文，重新授权，审批和 checkpoint 不跨绑定复用。无法确认外部副作用时按恢复预演对账。 [ADR-W03](ADR-W03.md) · [ADR-W07](ADR-W07.md)

## 备选方案与权衡

- 只比较名字或人工代次，接入简单，但会漏掉内容、授权和模型变更。
- 对源文件字节整体哈希最容易实现，但路径搬迁、展示字段、注释与格式会导致无意义拒绝。版本化、类型化行为对象需要维护字段清单和测试向量，换取可审计、可跨机器比较的版本契约。
- 任何漂移都强制新 Work 会割裂同一任务的取证链。在同一 Work 追加受治理的 Run 保存 lineage，且有效证据仍须按新版本判定。

## 代码落位与不变量

| 责任层 | 当前源码锚点与实施不变量 |
| --- | --- |
| 定义与请求 | `kiana-session::agent_definition::{AgentDefinition, AgentDefinitionLoader}` 解析来源和定义。`subagent::work::{build_work_request, compute_profile_hash}` 当前用 `kiana_json::stringify(normalize_numbers(...))` 对行为字段哈希，多个类型经 `Debug` 编码。现有算法只承诺同版本复现，保留为旧账本校验实现。 [定义](../../crates/kiana-session/src/agent_definition/mod.rs) · [Work 请求及哈希](../../crates/kiana-session/src/subagent/work.rs) · [规范 JSON 写出](../../crates/kiana-json/src/canonical.rs) |
| 落盘 | `WorkHeader` 管理 `work_uid`、`default_profile`、`revision`、`owner_epoch` 与 `runs`，`WorkRecord.request.profile_hash` 和 `recovery_binding` 归属执行尝试。使用 `DurableWorkStore` 的 Owner/CAS 保存绑定，与 Run 开始一并提交，外层协议通过加性字段表达，历史哈希和旧线字段原样保留。 [持久 Work](../../crates/kiana-session/src/subagent/work_store.rs) |
| 恢复与审批 | `AgentSession::validate_resume_binding` 已对现存摘要拒绝漂移，老 `profile_hash: None` 有兼容放行分支。`recovery_protocol` 路径对匹配的已记录哈希有独立要求。`kiana-session-core::recovery::checkpoint::{ResumeBinding, ResumeBindingCheck, ResumeDrift}` 定义对比维度，`approval_broker` 对授权绑定复查。产品切换后把所有可写恢复入口收口到相同检查。 [会话续跑](../../crates/kiana-session/src/agent_session/subagent/resume_api.rs) · [恢复协议](../../crates/kiana-session/src/agent_session/recovery_protocol.rs) · [检查点](../../crates/kiana-session-core/src/recovery/checkpoint.rs) · [审批](../../crates/kiana-session/src/approval_broker.rs) |

## 兼容性与回滚

按三类旧数据迁移。有旧摘要且当前运行时可按历史算法确认时，可重建产品要求的其他绑定后提出显式恢复。对已有摘要但算法未知、定义变更或其他锚点无法确认的记录保留为历史，按对账后新 Run 处理。无摘要记录继续可读、可审计，按当前授权创建新 Run，并标明源记录绑定缺失。禁止按现有配置回填旧 Run 或代替旧版本审批。切换先部署双读和只读比较，再让新 Run 写新摘要版本。回滚停写新版本，已产生的新 Run 走支持该版本的构建或只读恢复预演，缺绑定旧路径继续禁止自动执行。

## 可执行验证门禁

```bash
cargo test --locked -p kiana-session --lib profile_hash_tracks_behavior_but_not_source_paths
cargo test --locked -p kiana-session --test subagent_work_durable resume_work_rejects_profile_drift_before_touching_the_ledger
cargo test --locked -p kiana-session --test work_d6_recovery_engine f15_changed_tool_schema_requires_a_resume_proposal
cargo test --locked -p kiana-session-core --test work_d6_recovery_planner f15_resume_and_pending_approval_fail_closed_on_binding_drift
```

发布 G2 `SDK-01` 时在上述测试入口加入固定 v1/v2 向量及跨平台/跨二进制版本复现。逐项改变行为字段都应改变新哈希，路径迁移及对象键重排应保持一致，顺序有语义的字段应检测漂移。模拟无摘要、未知算法、旧审批和双写进程竞争，断言被拦截时没有新 Run、模型请求或审批消费。接受显式重新规划后只追加一个绑定当前版本的新 Run。
