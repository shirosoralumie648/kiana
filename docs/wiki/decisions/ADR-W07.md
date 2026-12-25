# ADR-W07 后台 Worker 与远端环境的进程监管

> 当前模块归属。后台会话监管在 `kiana-session`，存储和工作流检查点在 `kiana-core::storage`。远端客户端与部署位于 `kiana-tools::remote`，远端进程仍由 `kiana-env` 承载。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。当前 `AgentSession` 的后台 Work 在调用方 `LocalSet` 内异步运行，`kiana-env` 协议 1 仍按 stdin 连接管理进程。持久 Worker 宿主、按 Run 重新挂接与跨进程资源监管为本 ADR 目标。

## 背景与约束

关闭 TUI、合盖或丢失 SSH 链路与明确停止 Work 有不同语义。继续执行需要证明 Owner、租约、作用域和剩余配额都有效。恢复状态依赖落盘的 Work/Run、执行身份和证据水位。`!Send` 的 `AgentSession` 仍在它所属进程的 `LocalSet` 运行。依据 原 Master PRD v2.2 对应章节，仅供历史追溯、[durable ADR](durable.md) 和 [仓库架构](../reference/ARCHITECTURE.md)。

## 架构决策

1. 持久 Work 由独立于 UI/SSH 连接寿命的本机或目标设备 Worker 宿主监管。宿主为每个有效 Run 先持久保存关联 Work/Run、执行身份、租约代次、资源限额和宿主身份，再启动执行器。`kiana-core::storage` 的调度、事务、执行 claim 与幂等投递机制负责持久任务。`WorkStore` Owner 决定 Work/Run 状态，`DurableTaskJournal` 提供执行记录、输出定位和通知对账。进程注册表保有正在监管的进程句柄，投影与事件从提交后的记录产生。旧宿主的 `LocalSet` 内任务、只读请求及临时 PTY 继续采用连接绑定生命周期。 [ADR-W01](ADR-W01.md) · [ADR-W06](ADR-W06.md)
2. 控制连接心跳与执行租约独立。失联只撤去该连接的观察、交互输入和待消费 UI 权限，标记连接状态。已授权且配额与租约有效的受管 Run 在宿主离线继续，等待人审的动作暂停。SSH 只连受管服务，服务用 OS 监管单元、独立进程组或不可继承 Job 管理任务，不继承前台 stdin、PTY、密钥或显示环境。宿主仍须续约，运行硬截止、权限撤销和明确取消始终可终止。持久宿主无法提供时拒绝断线保活模式或提示使用已知的连接绑定路径。
3. 重新连接先验证目标和操作者身份，重新检查本机信任与权限，通过协议能力协商恢复同一运行并领取从 `last_seen_seq` 之后的输出。接收端以执行身份、所有权代次和单调序号去重。输出窗口过期时返回有界的落盘证据与缺口，随后从新水位订阅。幂等重连无权再次派发旧副作用。仍活的 Run 允许观察和经授权的控制。宿主已死时通过执行 claim 单赢家标记中断，按 Safe/Idempotent/ReconcileRequired 分类显示恢复预演，外部副作用未知则先对账，恢复追加新 Run 或明确 attempt。 [ADR-W02](ADR-W02.md) · [ADR-W05](ADR-W05.md) · [ADR-W13](ADR-W13.md)
4. 配额随 Run/账户/设备分别记账并取最小生效值，覆盖活跃 Worker 数、进程树、CPU、RAM、磁盘与输出、运行/空闲截止、模型预算与远端连接。Linux 优先用受管 cgroup v2 或容器配额，macOS 使用可核验的监管进程组与可用资源限制，Windows 用不可继承 Job Object 和受控宿主。无法提供任务要求的硬限制时拒绝准入。达到限额按阶段回压输出、截断保留摘要、拒绝新增工作、记录配额原因并终止必须停机的执行。运行区、输出与证据分开管理，磁盘预算含临时文件。共享缓存与编译并发遵循 ADR-W06。 [ADR-W06](ADR-W06.md) · [ADR-W14](ADR-W14.md)
5. 明确取消进入短宽限期，先传取消 token 并尝试 `SIGINT`/`SIGTERM` 或 Windows 对应取消，超时终止整个经过身份核验的进程树并等待回收。启动巡检、租约过期与宿主关停均按同一所有权规则工作。先核对 Run/attempt、Owner epoch、进程开始标识 `process_start_token` 或同等 OS 句柄、监管组和工作区 lease，再回收。PID 复用或身份无法确认时保守挂起人工对账。进程退出与卷清理分别幂等。保留不确定副作用、未发布结果、脏工作树和用户已保留证据。最后由 Work 账本 CAS 决定终态，晚到回执仅归历史。 [ADR-W08](ADR-W08.md)

## 备选方案与权衡

- 只延长 `kiana-env` 的 stdin 超时可降低部分弱网误判，但进程仍依赖连接，无法可靠重新挂接。
- 直接放后台或无人监管地启动能实现退出 UI 后存活，但缺少可撤销授权、资源核算和可靠清理。独立监管宿主加 durable 租约增加部署复杂度，同时能确认继续执行的身份与边界。

## 代码落位与不变量

| 责任层 | 当前源码锚点与实施不变量 |
| --- | --- |
| 本地 Worker 与恢复 | `AgentSession::spawn_subagent_with_work_in_background`、`BackgroundTaskManager::{start_local, cancel, sweep}` 与 `DurableTaskJournal` 已分离 Work 终态、任务输出与通知。`WorkerTools` 拥有嵌套 Bash 任务并在退出后送出取消。Work 流程调度在 `kiana-session::workflow::run`，持久基础复用 `kiana-core::storage` 的 `Session`、`Tx` 和工作流检查点。可 detached 的 Work 应由受管宿主拥有 `LocalSet`，Work-backed 记录在 `AgentSession::recover_work` 对账，普通 sweep 不抢写。当前 background 并发默认值是 8，日志默认 8 MiB，恢复 attempt 默认上限为 3。这些既有值仍受有效机器预算约束。 [入口](../../../crates/kiana-session/src/agent_session/subagent.rs) · [管理器](../../../crates/kiana-session/src/background/mod.rs) · [子进程追踪](../../../crates/kiana-session/src/background/worker.rs) · [日志上限](../../../crates/kiana-session/src/background/output.rs) · [调度](../../../crates/kiana-session/src/workflow/run.rs) |
| 远程启动与握手 | `kiana-tools::remote::deployment::{Deployment, SshDeployment}`、`ssh::connect_ssh` 和 `Connection` 支持当前传输及生命周期。已有协议中的 `request_detached` 只是发帧无需等待。持久 Run 的重连和水位由受管上层及协商扩展实现。`kiana-env::session_loop` 当前心跳为 5 秒，30 秒 stdin 静默触发该连接的所有进程组清理。新受管模式将该语义保留给连接绑定的任务，并将持久任务的启动与归属置于独立监管服务。 [部署](../../../crates/kiana-tools/src/remote/deployment.rs) · [SSH](../../../crates/kiana-tools/src/remote/ssh/connection.rs) · [客户端连接](../../../crates/kiana-tools/src/remote/connection/client.rs) · [daemon 会话循环](../../../crates/kiana-env/src/session_loop.rs) |
| 进程隔离、回收与输出 | `kiana-env::exec::Groups`、Unix 进程组、Windows Job Object 处理当前进程树生命周期，`exec::spill` 有 256 MiB 上界。持久模式需在溢出后用截断标记保存可用摘要，进程继续受 Run 总预算约束。`kiana-session::process_identity::process_is_alive` 用进程启动时间核对记录，缺少 token 且 PID 仍可能存活时保守保护。Worktree sweep 使用保存的所有权记录及 keep-set。 [组回收](../../../crates/kiana-env/src/exec/groups.rs) · [Unix](../../../crates/kiana-env/src/sys/unix/process.rs) · [Windows](../../../crates/kiana-env/src/sys/windows/process.rs) · [Spill](../../../crates/kiana-env/src/exec/spill.rs) · [进程身份](../../../crates/kiana-session/src/process_identity.rs) · [工作区](../../../crates/kiana-session/src/subagent/isolation.rs) |

## 兼容性与回滚

以能力协商开启受管持久模式，旧 `kiana-env` 协议 1 连接继续保留原有 EOF、取消和静默清理语义。上线先启本机持久 Worker，再验证 SSH/容器/云目标。每条 Run 固定监管模式与版本，已有 Run 可原宿主继续监管至完成。回滚停止新持久派发，先记录进度并有界排空或明确取消原执行。遗留未决尝试仍可读及对账，连接绑定工具继续遵循原协议。

## 可执行验证门禁

```bash
cargo test --locked -p kiana-session --tests -- background_durable:: w18_worker_resilience::
cargo nextest run --locked -p kiana-session --test background_concurrency --test background_limits
cargo test --locked -p kiana-core --lib storage::workflow_checkpoint::tests
cargo test --locked -p kiana-env --tests -- exec:: hardening:: pty::
cargo test --locked -p kiana-tools --tests -- remote:: resource_lifecycle::
```

发布门禁在对应 integration targets 覆盖主控进程退出、SSH 断线超过旧版 30 秒阈值后的重复重连、宿主崩溃、取消与晚到终态竞争、输出尾端重传、PID 复用、额度耗尽与截断、含孙进程树回收。检查有效租约下任务持续且只运行一次，租约/授权终止后进程不残留，不明副作用进入人工对账，终态及通知只提交一次。三平台分别收集真实进程退出与资源记录，并按 `REM-01` 在真实 SSH 链路断网超过 60 秒后确认任务仍在运行且输出可按水位续传。
