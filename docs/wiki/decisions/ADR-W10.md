# ADR-W10 Wasm PTC 编译缓存、资源配额与宿主审批

> 当前模块归属。Code Mode 的内建扩展与 admission 接线归 `kiana-extensions::builtins`，VM、缓存和预算运行时在 `kiana-codemode`。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。对应 Master PRD §7.1、§8.2、§11.1、§12 `PTC-01` 与 §14.2。原 Master PRD v2.2 对应章节，仅供历史追溯

## 背景与约束

`kiana-codemode` 默认使用 Wasmtime/Cranelift 和仓库嵌入的 QuickJS-WASI。`load_quickjs_wasm` 在进程内按路径合并并发加载，先准备 default 模块。首次需要 inline 时再加载或编译该档的模块。Linux 上启用 Wasm 的异步加载路径已使用 `KIANAPTC` 磁盘缓存，默认目录为 `~/.cache/kiana/codemode/v1`。缓存不可用或未命中时重新编译。显式同步编译不使用缓存。产品入口 `execute_codemode` 当前把 worker 准入、初始化及脚本执行计入同一超时，冷编译仍可能侵占脚本实际执行预算。PTC 的宿主工具使用现有 `ExtensionToolContextApi::execute_tool`，须承接完整的权限、Hooks、沙箱和审批链。[Wasm 加载](../../../crates/kiana-codemode/src/wasm.rs) · [磁盘缓存](../../../crates/kiana-codemode/src/wasm/disk_cache.rs) · [产品入口](../../../crates/kiana-extensions/src/builtins/codemode/execute.rs) · [扩展宿主上下文](../../../crates/kiana-extensions/src/runner/context.rs)

## 架构决策

1. 高密度只读、聚合或批量校验进入 `codemode`，以预计四次及以上工具调用作为提示阈值。工具名与参数仍按会话公开的注册表及当前 policy 解析。脚本只收到受控宿主工具返回的数据，在 VM 中聚合后向模型返回受输出预算限制的最终值及必要错误状态。中间结果、工具入参、stdout 和调试栈仅进入有权访问的有限审计引用或 UI 投影，经过脱敏。QuickJS WASI imports 禁止直接文件系统、网络和启动宿主进程，写工具仅在常规授权链通过后可用。提供模型能力的宿主全局函数仍受 [ADR-W03](ADR-W03.md) 的模型入口约束和各自预算。

2. `kiana-codemode::wasm` 管理本地私有 `cache/codemode/v1`。键为规范 JSON 引擎描述的 SHA-256，覆盖原始 Wasm 字节 SHA-256、嵌入 prelude/宿主桥 ABI 版本、schema 版本、Wasmtime 和 Cranelift 的准确构建指纹、目标 triple、CPU features、default 或 inline 档及影响代码生成的配置（含 epoch/fuel、优化、栈/内存标记）。同一路径更换 Wasm 字节产生新键，两档分开读写且互不替代。启用磁盘缓存前处理并验证引擎版本；跨版本、跨 ABI、跨平台与不同 CPU feature 视为 miss。

   缓存单条记录采用固定 magic `KIANAPTC`、大端 `u16` 格式版本、大端 `u32` 元数据长度和大端 `u64` 负载长度，随后为有界规范 JSON 元数据、Wasmtime `Module::serialize` 的本机负载及认证标签。元数据含上述描述、键与负载 SHA-256。标签使用宿主私有密钥计算 HMAC-SHA-256，绑定文件头、键、元数据和负载。校验大小上限、实际长度、兼容指纹、SHA-256、认证标签、文件属主与隔离访问权限后，才将本机编译资产交回 Wasmtime。完整性哈希用于检错，认证标签用于验证宿主来源。缺少可信密钥/宿主私有存储时禁用持久缓存。禁止从项目、共享 Cargo 缓存、扩展包、云端或 Worker 上报反序列化已编译资产。现有内置或管理员选定的原始 Wasm 在 miss 时仍走安全编译路径。[ADR-W06](ADR-W06.md)

   单进程合并 in-flight 编译；跨进程填充按键序列化、在同目录新建临时文件并写完同步后原子发布，避免读取半写条目。缓存由宿主独占写权，拒绝链接及不安全 ACL。对损坏或失配条目只记录原因、隔离并重编译。宿主按总字节和条目数执行有界清理。后台低优先级预热向 UI 反馈 `预热沙箱引擎…`；冷编译进入有界独立准备预算，从排队阶段及脚本 `timeout_ms` 中分开计时。脚本执行时限从 VM 真正可执行时开始，另有 Work 总墙钟上限和取消负责约束整次调用。

3. 产品默认每 VM Wasmtime 线性内存硬上限 256 MiB，QuickJS heap 与栈独立限制，采用更小的用户或企业限额；每会话与进程汇总限制同时存活的 VM 和内存。现有 `CodemodeToolCallLimits` 默认最多 32 并发等待和总计 1024 宿主调用，内置 `NestedToolBudget` 可继续收紧。由宿主配置每次执行固定的 Wasmtime fuel/QuickJS 中断和单调墙钟上限，epoch 驱动取消及及时停止运行。限制内存还须约束桥接 payload、待审批队列、全局函数、最终结果与代码缓存大小。等待审批时当前 VM 不自旋，占用的 worker、执行总时限、审批 TTL 均有界。超限产生明确 `budget_exhausted` 或既有细分错误，清除 pending、释放 worker；已经完成的写副作用按回执对账。 [VM 限制](../../../crates/kiana-codemode/src/runtime/vm/host.rs) · [调用预算](../../../crates/kiana-codemode/src/runtime/execution/admission.rs) · [产品 Worker 准入](../../../crates/kiana-extensions/src/builtins/codemode/execute/admission.rs)

4. Wasm import 的同步调用只复制有界参数、登记 `(work_id, run_id, attempt, outer_tool_call_id, nested_call_id)` 并提交异步工作，立即返回已排队状态给 JS Promise；VM 以结果回调继续，等待线程不持有 `Store`、同步锁、审批 broker flow 或许可证之外的宿主临界资源。`Execution::receive` / `handle_call` 对重复 ID、未注册目标、已取消 attempt 和超限请求失败关闭。`build_sandbox_tools` 通过会话 `execute_tool` 在宿主异步执行 `PreToolUse`、结构化权限求值、沙箱检查及批准。若须人审，等待带 `decision_seq` 的一次性结果，批准绑定实际工具和参数摘要，Hook 改写或策略改变后复核。拒绝、超时、断线、取消或终态之后的晚到决定不启动工具。回调只向同一 call ID `deliver` 一次，终态收敛；模型输出与脚本对象无法伪造许可。[宿主桥](../../../crates/kiana-codemode/src/runtime/execution/bridge.rs) · [异步投递](../../../crates/kiana-codemode/src/runtime/execution/calls.rs) · [宿主权限](../../../crates/kiana-session/src/agent_session/tool_policy.rs) · [ADR-W04](ADR-W04.md)

5. 对同一活跃 `(Work, Run, 模型、Profile)` 连续两次由模型生成的 JS 语法或运行时错误，后续轮次自动改用已批准的原子工具循环并发一条结构化降级事件。成功重置计数，新模型、新 Run 或用户明确重开 PTC 后允许按策略重试。基础设施、缓存、审批拒绝、取消、预算超限与宿主策略阻断不计入模型脚本编写失败；此类错误沿原路径报出。降级保留原授权与工具可见集，也不自动重放已产生副作用的脚本调用。

## 备选方案与权衡

- 仅保留进程内缓存没有落盘信任开销，但每次冷启动仍重编译。采用可认证的本机磁盘缓存，加速命中并保留安全重编译路径。
- 在 VM 同步回调里阻塞等待审批实现简单，会阻塞调度并可能让 `LocalSet` 死锁。采用消息和 Promise 驱动，取消与审批由宿主处理。
- 失败后无限重试难以标定弱模型成本。采用两次可归因脚本错误后降级，阈值由 PRD §14.1 `OQ-04` 真机评测复核。

## 代码落位与不变量

| 现有落位 | 实施职责 |
| --- | --- |
| `kiana-codemode::wasm::{load_quickjs_wasm, compile_quickjs_wasm, shared_engine}`、`runtime::vm::{session, host, imports}` | 编译、引擎档位与缓存，以及 VM 的 WASI imports、heap、fuel/epoch 和硬内存边界。叶子 VM 保持对会话/权限实现无依赖，认证与哈希沿用 workspace 的 `hmac`、`sha2` pin。 |
| `kiana-codemode::runtime::execution::{bridge, calls, admission}`、`CodemodeSandbox::execute` | 管理有界消息与取消，按身份递交宿主结果及更新执行生命周期。 |
| `kiana-extensions::builtins::codemode::execute::{execute_codemode, build_sandbox_tools}`、`kiana-ext-api::types` 的 `ExtensionToolContextApi` | 产品编排、预热可见状态、降级计数、工具代理和限量结果投影。 |
| `kiana-extensions::runner::context::ExtensionContext`、`kiana-session::agent_session::{tool_policy, hooks}` 与 `kiana-policy`、`kiana-policy::hooks`、`kiana-sandbox` | 解析已注册目标，按会话策略求值与执行；所有实际调用均产生可关联回执。 |

[Wasm VM](../../../crates/kiana-codemode/src/runtime/vm/session.rs) · [扩展 API](../../../crates/kiana-ext-api/src/types.rs) · [审批契约](../../../crates/kiana-session-core/src/work_protocol/commands.rs) · [架构分层](../reference/ARCHITECTURE.md) · [ADR-W09](ADR-W09.md) · [ADR-W14](ADR-W14.md)

## 兼容性与回滚

- 保留现有 JS 工具桥、结果主类型和显式 `codemode` 调用。新内部诊断、分类和配额基于能力逐步启用。旧应用无需读取盘缓存；缓存格式切换使用版本目录，旧目录按宿主配额清理，脚本原文、回执与会话格式不参与迁移。
- 磁盘缓存不可用时回退到进程内编译。准备与脚本分别计时仍是设计目标。出现运行时或平台兼容问题时可在配置中撤下 `codemode` 暴露，回到常规注册工具。同一脚本已发出的写入按原有恢复与审批规则处理。
- 原生缓存只用于已有 Wasmtime 后端。`kiana-codemode::portable::RemoteCodemodeSandbox` 继续通过受控客户端桥接，Cloudflare 原生 `wasm32` 云主 PM 不加载本机 Cranelift 产物。[架构文档 §8](../reference/ARCHITECTURE.md#8-未决事项与风险) · [ADR-W13](ADR-W13.md)

## 可执行验证门禁

当前仓库回归入口覆盖进程内编译合并、VM 内存和中断、宿主调用预算及 Worker 排队和退出。

```bash
cargo test -p kiana-codemode --lib wasm::cache_tests
cargo test -p kiana-codemode --tests -- vm::
cargo test -p kiana-codemode --tests -- execution::
cargo test -p kiana-extensions --tests -- codemode_worker_admission::
```

发布 `PTC-01` 通过真实 CLI/Provider 记录比较同一任务的 20 次以上读/搜聚合与原子工具调用，PRD 门槛为输入 token 至少减少 50%，典型批处理规格目标为 70%。另验证冷启动独立计时、跨进程命中小于 50 ms、双档指纹、文件篡改和并发原子填充、OS 边界拒绝、真实 `PreToolUse` 与交互审批等待/取消、旧审批拒绝、连续两次有效脚本错误后降级，以及内存、CPU 和回调次数上限。检查最终 Provider 载荷仅含允许的有界输出，记录命令、真实环境、退出码和脱敏审计。文档验收不计为产品通过，这组产品门禁为 `UNVERIFIED`。
