# ADR-W01：WorkStore 单一可写 Owner 与事务切换

> 当前模块归属。WorkStore 及其事务调用由 `kiana-session` 使用 `kiana-core::storage`。WP21 控制和 RPC 分发位于 `kiana-server`，公共 JSONL 协议位于 `kiana-protocol`。

## 状态

已决策（PRD v2.2 强制前置，实施状态见正文）。现有分支具备独立的 v3 账本、迁移原语和部分线上控制命令。全面收敛至同一写入口属于后续发布门禁。[Master PRD §5.1–5.5、§12.2、§14.2](../specs/KIANA_MASTER_PRD_v2.md) · [Durable ADR](durable.md) · [Work 编排 ADR](work-orchestration.md)

## 背景与约束

用户时间线、Work 生命周期和 Run 执行记录各有自己的持久化边界。前台 JSONL 上的一条焦点标记只说明当前会话选择了哪个 Work。桌面卡片、CLI 输出、ACP 投影、SDK 响应和 Worker 汇报都从提交结果派生。迁移必须保留原有身份和审计证据，也必须容忍断线、重复请求、迟到回执和进程崩溃。[仓库架构与依赖方向](../../ARCHITECTURE.md)

本地独立模式由目标 Work 所属宿主提供写入口。用户明确切换为账号云主 PM 后，账号 Work 通过该云 PM 的顺序提交面写入。设备上的会话时间线、运行记录、权限判断和脱机补丁由设备本地持有，脱机提交以待同步提案进入账号流。[ADR-W02](ADR-W02.md) · [ADR-W11](ADR-W11.md) · [ADR-W13](ADR-W13.md) · [云侧架构 §1、§3](../../../kiana-cloud/docs/ARCHITECTURE_AND_PRD.md)

## 架构决策

1. 每个 `work_uid` 在一个 `owner_epoch` 只有一个可写 Owner。在本地同一会话槽位内，进程内写句柄可共享一个 `DurableSessionStore`，跨进程由稳定路径的 `owner.lock` 挡住第二个打开者。Owner 迁移、接管或关闭必须通过账本命令提交，接管递增 `owner_epoch`，缓存、客户端、Worker 和可读镜像只接收已提交的投影。脱离当前会话的 Work 必须先完成授权归属变更，才可以在目标端继续写入。
2. Work 状态转移统一走 Protocol v3 `work.command` 语义。进程内 CLI/TUI 或 Worker 回执使用同一命令处理器，不需要绕本地 TCP。调用绑定操作者、`work_uid`、`idempotency_key`，以及适用的 `expected_revision`、`expected_owner_epoch`、Run/焦点/图修订。涉及机器验收时同时核对 `acceptance_key`，并校验它关联的当前 Run、契约与受检版本（`git_head`、dirty diff 摘要和环境指纹）。建立新 Work 时使用创建请求身份和初始修订，避免重复建档。CAS 冲突返回当前可见状态，引导重新读取。过期命令和旧 Owner 回执只作为历史证据。Worker 成功最高提交到 `Submitted`，独立验收决定 `Accepted`。[ADR-W05](ADR-W05.md) · [ADR-W08](ADR-W08.md)
3. 在同一 `kiana-core::storage` 文档事务中校验 Owner、前置条件和状态转移，原子写入新修订、权威状态、事件序号和幂等收据。收到相同键与相同规范请求摘要时返回已提交收据。同键请求内容不同则冲突。发布、通知或应答延迟时，从已提交日志按水位补发，通过事件身份去重，维持一次用户可见结果。传输层缓存可以加速重复查找，重启正确性由持久收据保障。跨槽位、进程或服务用已提交事件及命令收据协调，任何发生歧义的外部效果进入对账流程。[ADR-W07](ADR-W07.md) · [ADR-W14](ADR-W14.md)
4. WorkStore 负责领域 `Work`、当前 Run 引用和提交凭据。`kiana-core::storage` 提供 `Session`/`Tx`、任务与 inbox、租约、重试、watermark、存储耐久原语。执行监管以不可变 `run_id` 或显式 attempt 记录派工和结果，Work 状态与需可靠投递的意图同批提交，调度方按该身份取件并幂等确认。现有 `LocalSet` 中的 `AgentSession` 驱动前台与子代理执行，`kiana-tools::remote` 适配远端执行。前台 `SessionManager` 承载用户时间线，不能与 Work/后台账本组成一次跨文件提交。[ADR-W02](ADR-W02.md) · [ADR-W07](ADR-W07.md)

## 备选方案与权衡

| 备选 | 权衡 |
| --- | --- |
| 继续由每个前端直接修改可读投影 | 实现快，但离线编辑、迟到回执与协议桥接可覆盖新修订，无法保留一致的验收版本。 |
| v2/v3 并行双写再比对 | 容易接纳旧客户端，但会在两次提交之间产生故障窗口，回滚时无法判明哪一版已产生外部效果。 |
| 直接用 `TaskScheduler` 接管当前子代理 | 能复用 Harness 调度，但当前子代理依赖 `!Send` 的 `AgentSession`，直接切换需要分裂运行时。复用 durable 的 `Session`/`Tx`，按已有执行模型桥接。 |

## 代码落位与不变量

| 现有落位 | 已有行为与后续不变量 |
| --- | --- |
| `kiana-session-core::work_protocol::commands::{WorkCommandRequest, AcceptanceKey}`、`kiana-protocol::control` | 前者拥有 Work 命令与验收键，后者承载通用控制消息及 wire schema。新增字段使用现有权威类型和协商能力。 [命令](../../crates/kiana-session-core/src/work_protocol/commands.rs) · [控制信封](../../crates/kiana-protocol/src/control.rs) |
| `kiana-server::v3_control::dispatcher::V3Dispatcher`、`live_adapter::LiveAdapter` | 现有分发器鉴权、预检 CAS 并缓存幂等结果。`LiveAdapter` 对 v3 账本已有 archive 实现，且仍保有 legacy 的归档与验收分支。后续切换以 durable 事务校验结果为准，未接线的命令显式按 `FeatureDeferred` 拒绝，运行时缓存不能代替持久命令收据。 [分发器](../../crates/kiana-server/src/v3_control/dispatcher.rs) · [适配器](../../crates/kiana-server/src/v3_control/live_adapter.rs) |
| `kiana-session::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange}`、`DurableWorkLedgerV3::commit_async` | `kiana.work_ledger_v3` 已将修订、状态和 journal 同批提交，并校验会话归属与单活动顶层 Run。`LedgerRequest` 当前显式携带 `WorkUid`、`ConversationId`、`WorkRevision`。目标契约在该边界补齐 Owner epoch、持久命令收据与全部命令映射。 [账本](../../crates/kiana-session/src/work_d0/ledger.rs) |
| `kiana-session::subagent::work::WorkStore`、`subagent::work_store::DurableWorkStore`、`durable_store::DurableSessionStore` | legacy `kiana.work_records` 仍有 `WorkHeader`、Run 分配及 CAS；`AgentSession::create_work` 当前调用此路径。迁移按槽位启用，启用后该源文档只能做封存和兼容投影。同一规范目录在进程内复用一个 `SessionImpl`。 [旧账本](../../crates/kiana-session/src/subagent/work_store.rs) · [会话 API](../../crates/kiana-session/src/agent_session/work_api.rs) · [存储适配](../../crates/kiana-session/src/durable_store.rs) |
| `kiana-core::storage::session::SessionImpl`、`storage::jsonl` 与 `kiana-session-core::session_manager::SessionManager` | Durable 提交标记界定已提交的领域数据；用户时间线仍使用独立的 Session writer lease。保持现有依赖方向，durable 无需理解 Work 领域对象或反向链接 `kiana-agent-core`。 [Durable 入口](../../crates/kiana-core/src/storage/mod.rs) · [SessionManager](../../crates/kiana-session-core/src/session_manager/mod.rs) |
| `kiana-json` 与 `work_d0::types::canonical_json_string` | wire 维持仓库的 JSON 键序与数字约定，命令身份摘要与迁移摘要从规范编码计算。v2 存储中可能以十进制字符串保留大于 JavaScript 安全整数上限的标识，转换时保留精确值与外部身份映射。 [JSON 基础层](../../crates/kiana-json/src/lib.rs) · [领域类型](../../crates/kiana-session/src/work_d0/types.rs) |

## 兼容性与回滚

1. 用 `work_d0::migration::dry_run_v2_to_v3` 按槽位扫描原生账本与导出，记录通用标识、源指纹、转换计划和拒绝项。保留 `WorkUid`、旧数字 ID 与 Run 的映射。未知 schema、损坏、重复身份和语义无法证明的项不进入自动切换，未验证结果沿用未验证语义。
2. 排空或记录在途命令，确保旧写者停止后，用 `adopt_v2_to_v3` 创建带摘要的可验证备份，凭全量 v2 源摘要在同一个事务内写入 v3、迁移收据和 v2 封条。封条使旧写路径因缺失其必需记录字段而失败。用同一个 `migration_id` 在崩溃后重试，依据已提交收据重放投影。上线先灰度只读投影，再按能力开放已接线写入口。[迁移实现](../../crates/kiana-session/src/work_d0/migration.rs)
3. 切换前可取消计划并恢复原 Owner。切换后先冻结写入口与外部派工，封存 v3 journal、收据和外部副作用对账记录。`rollback_from_backup` 仅向新根目录恢复原始 v2 槽位，核对源摘要并重开读验后才允许人工切回。v3 后新写入的数据需单独对账和显式迁移。旧客户端在未协商写能力时只读，单 Agent 的会话 JSONL 照常打开。

## 可执行验证门禁

当前基线可运行以下测试，覆盖事务单写、迁移故障点 C1–C4、备份回退以及协议侧双客户端竞争。

```bash
cargo test -p kiana-session --test work_d0_ledger_migration
cargo test -p kiana-server --test protocol_v3_leases_and_cas
cargo test -p kiana-server --test dual_client_cas_race
```

G0 `DUR-01/03`、G2 `ORCH-01` 与 G5 `COMP-01` 发布时，在上述迁移与双端测试入口补齐真实二进制夹具并重跑。以独立 Desktop/CLI 客户端并发争写，期望一个修订和一个终态事件。提交后应答前停进程，重启后同键返回原收据，改参重发被拒，旧 Owner/旧 Run 的迟到回执只归档。对 legacy 数据演练 dry-run、切换、重开、备份回滚及版本前后的只读访问，核对源摘要、同槽位唯一提交线以及零重复副作用。将测试产物中的请求、修订、事件序号和迁移收据关联存证。[Master PRD §12.2](../specs/KIANA_MASTER_PRD_v2.md#122-可执行端到端门禁矩阵g0--g5)
