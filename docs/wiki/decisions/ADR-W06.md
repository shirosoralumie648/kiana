# ADR-W06 Worker 委派授权与 Worktree 构建缓存

> 当前模块归属。委派的会话入口在 `kiana-session`，权限、Hooks 与子代理作用域使用 `kiana-policy`，WP21 分发在 `kiana-server`。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。会话内 `task` 家族、Worker 权限交集、Worktree 所有权与分支清理已有实现。显式 `/delegate` 移交、统一 `/work` 写控制、跨信任边界缓存策略和全部入口的发布门禁按本 ADR 接入。

## 背景与约束

模型委派、用户显式派活和远端目标授权来源不同。子代理应从独立上下文接收完整子任务。写入型 Worker 要与父会话和同批 Worker 隔离，同时避免并发 Worktree 重复生成超大构建目录。工作树本身无法隔离共享 `.git` 元数据、进程网络或构建脚本产物。依据 原 Master PRD v2.2 对应章节，仅供历史追溯。

## 架构决策

1. `task` 只在父会话可调度且工具表允许时暴露。模型只能选择已准入角色、任务范围与更小预算，可请求受限后台执行。该路径的目标仅为本设备已授权 Worker，不接受远端目标、外部凭据、附加挂载、宿主网络、禁用沙箱或权限放宽参数。`task_send`、`task_wait`、`task_interrupt`、`task_resume` 校验归属会话、Work/Run 与当前有效授权。普通 Worker 从工具表移除全部委派控制。明确授予的 Sub-PM 通过同一 Owner 路由另领有限深度、并发、子树范围和剩余预算，拒绝超界与循环委派。 [ADR-W01](ADR-W01.md) · [ADR-W05](ADR-W05.md)
2. `/delegate` 与 `/work` 的显式派活共享 Protocol v3 Work 命令和同一执行准入。先呈现目标设备、源版本、路径、工具、网络、可移交的材料、预计配额和审批者，再将确认绑定到该 Work/Run、目标、有效期及幂等键。`/work` 同时提供本地选择、查看与生命周期管理。切换焦点或选中预设不会授予权限。接收设备解密后重新执行 Workspace Trust、权限及沙箱检查，外部 ACP Child Session 适用相同规则。用户审批沿父级冒泡，拒绝、超时、撤销或信任改变后停止相应执行。 [ADR-W04](ADR-W04.md) · [ADR-W11](ADR-W11.md) · [ADR-W13](ADR-W13.md)
3. `effective = user_grant ∩ parent_effective ∩ delegated_scope ∩ profile_request ∩ local_policy`。工具使用规范 ID，路径以规范根和动作校验，deny、父级安全 Hook、沙箱最低基线及目录保护继续有效。交集同时约束文件、命令、MCP、网络、时间、Token、费用、槽位和可见性。嵌套 PTC/扩展工具回到 Worker 的 `NestedToolScope`，重新执行准入与审批。消息和工具回执携带来源与版本，模型生成的数据无授权效力。 [ADR-W03](ADR-W03.md) · [ADR-W10](ADR-W10.md)
4. 只读 Worker 可共享经约束的仓库读视图。写 Worker 用宿主创建受管 Git Worktree（目标根 `.kiana/worktrees/<work-run>/`），固定基线并记账，工作区、临时目录和输出按 Run 划分。Worktree 的 Git 管理操作由宿主执行，来自子代理的产物经路径核验和显式合并入口。每次测试回执记录实际受检 `git_head`、dirty diff 摘要、工具链及环境指纹、Run ID 与日志定位。缓存命中只描述构建输入复用。独立验证器在组合版本上重新执行验证，并以该版本的 `acceptance_key` 保存证据。 [ADR-W07](ADR-W07.md) · [ADR-W08](ADR-W08.md)
5. `CARGO_TARGET_DIR` 由宿主分配至工作树之外。仅在相同信任域、仓库身份、工具链、目标三元组、Cargo profile、配置及构建输入兼容的 Worker 间共享可写分片，使用 Cargo 原生目录锁与宿主管理的引用租约。依赖配置、锁文件、工具链、wrapper 和关键构建环境变化触发新分片或隔离回退。可执行产物、构建脚本状态、Git hook 配置与 Cargo 凭据不能跨信任域共用。未知项目、不兼容配置或独立验证使用私有、有配额的目录，可信的预热缓存仅以只读源提供。宿主覆盖请求方的目标目录，禁止指向其他 Run、父工作树或 symlink/reparse point 下的目录。默认 `CARGO_BUILD_JOBS=4`，按机器总 CPU、内存及磁盘预算下调。清理仅触及无活跃租约的缓存分片，配额压力先淘汰可丢缓存，Worker 数据按 Work 所有权保全。

## 备选方案与权衡

- 每个 Worker 完全复制构建缓存边界简单，但并发编译耗费磁盘、I/O 和时间。全机共享的复用率较高，同时把跨身份产物投毒和锁竞争放大为全局故障。采用同信任域、同构建边界的共享分片，并保留每 Run 隔离路径。
- 复用父对话和工具句柄能降低编排成本，但会把私有上下文、目录和审批一并下发。传递最小工作包与受验证的证据定位，保留归属检查及追溯能力。

## 代码落位与不变量

| 责任层 | 当前源码锚点与实施不变量 |
| --- | --- |
| 模型入口与权限 | `kiana-session::subagent::task_tool::{TaskDelegator, TaskControl, is_delegation_tool_name}`、`run_delegation_with_options` 和 `AgentSession::subagent_parent_context` 处理工具与父能力。`SubagentPermissionContext`、`stricter_mode`、`NestedToolScope`、`SubagentRuntime::prepare` 复用父权限、Hooks 与隔离。实施时同样校验后台及恢复。 [工具](../../../crates/kiana-session/src/subagent/task_tool.rs) · [调度](../../../crates/kiana-session/src/subagent/task_tool/delegation.rs) · [能力](../../../crates/kiana-session/src/subagent/permissions.rs) · [嵌套执行](../../../crates/kiana-session/src/subagent/nested_scope.rs) · [运行时](../../../crates/kiana-session/src/subagent/runtime.rs) |
| 显式入口 | `kiana-coding-agent::work_cli` 与 `kiana-session::work_ops` 有既有管理/投影入口，原生终端使用 `kiana-coding-agent::app::work_tui` 和 `kiana-session::panel_commands::work`，远端桥经 `kiana-server` 的 v3 分发器和 `kiana-host`，SSH 执行由 `kiana-tools::remote` 适配。路由声明统一到 `kiana-session-core::work_protocol::WorkCommandRequest` 与唯一 Owner，目标设备继续用本地规则。 [CLI](../../../crates/kiana-coding-agent/src/work_cli.rs) · [终端工作台](../../../crates/kiana-coding-agent/src/app/work_tui/mod.rs) · [投影](../../../crates/kiana-session/src/work_ops.rs) · [协议](../../../crates/kiana-session-core/src/work_protocol/commands.rs) · [分发](../../../crates/kiana-server/src/v3_control/dispatcher.rs) |
| 文件与缓存 | `WorkspaceOwnership`、`IsolatedWorkspace`、`create_workspace` 管 Worker 执行落位，`ManagedWorktrees` 具工作树租约与 sweep 路径。分配和回收共享构建目录由宿主在这层衔接，`kiana-sandbox::SandboxManager` 只向当前 Run 暴露必要目录权限，`kiana-tools` 的 Bash 启动只消费受控环境。 [隔离](../../../crates/kiana-session/src/subagent/isolation.rs) · [工作树](../../../crates/kiana-session/src/integrations/worktree.rs) · [沙箱启动](../../../crates/kiana-sandbox/src/spawn.rs) |

威胁与不变量包括伪造任务控制 ID、项目自授权、嵌套工具提升能力、用户控制的路径重定向、跨 Worker Git 元数据写入、共享缓存投毒及资源耗尽。对应验收分别断言父域/Run 绑定、可信工作区门控、物理写范围、关键路径被保护、风险域隔离及配额/并发限制。进程无法证明这些能力时，该动作停在受限、只读或审批状态。

## 兼容性与回滚

先部署本地 `task` 归属核验及私有构建目录，再为同信任域放开缓存复用，最后按显示的能力协商开放显式远端派活。保留现有任务控制响应与 Worktree 保留指针。退回时禁用缓存共享及新远端分派，等待原 Run 发布终态或依 ADR-W07 取消，已产出的证据挂在原 Run 下。远端或老客户端缺少授权绑定字段时仅允许既有可验证的本地/只读路径。

## 可执行验证门禁

```bash
cargo test --locked -p kiana-session --tests -- task_tool:: subagent_read_scope:: work_ops_and_worktree::
cargo test --locked -p kiana-session --lib subagent::nested_scope
cargo test --locked -p kiana-sandbox --tests -- execution_policy::
```

未来发布测试在前述任务及工作树入口验证 A/B 互换工作树、错误 Run 控制、嵌套工具、权限撤回与拒绝、相同信任域缓存命中、跨信任域缓存隔离、构建进程总量上限及活跃分片清理保护。在两种缓存路径分别并发跑至少 3 个 Worker，记录峰值框架 RSS、目录占用和阻塞，验证 §11.1 的参考机预算及组合版本再验收。
