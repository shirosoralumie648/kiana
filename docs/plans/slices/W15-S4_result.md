# W15-S4 执行结果

本切片实现了 LoopGuard 正常硬停、工具并发屏障、请求尾部提醒、分页与批次检测修正、运行中墙钟抢占、Steering 和 L1 编辑轻提醒。**DEF-002 的生产内置只读工具标注未完成。** 内置注册和包装位于本切片禁止修改的其他 crate，当前未声明的内置工具仍按 `Exclusive` 调度。

实施前完整阅读了 [任务切片](W15-S4_task.md)、[Agent Core 缺陷审计](../../../reports/crate-gap-audit/kiana-agent-core.md)与[前沿论文和仓库审计](../../../reports/crate-gap-audit/01-frontier-papers-and-new-repos.md)，按后者第二节第 8 项的 L1 思路实现编辑后的轻提醒。代码改动限定在 `crates/kiana-agent-core`。保留进入任务时已有的工作树改动，未执行 Git 写操作。根 `Cargo.toml` 和 `Cargo.lock` 的任务前后 SHA-256 校验一致。

## 实现与回归

| 要求 | 实现及验证 |
| --- | --- |
| DEF-001 硬停事件 | 在观察模型回复和观察工具结果两条路径统一走 `finish_turn → TurnEnd → AgentEnd`。已产生的工具结果保留，硬停前已声明但未执行的调用有配对失败结果。末轮 assistant 保留真实内容、token 和费用，终态带 `raw_stop_reason = "loopDetected"`，完整命中信息保留在 LoopGuard 快照。状态型 `Agent` 按 run 守卫 `emitted_agent_end`。两条状态型回归均检查事件顺序、末轮账单和运行汇总。 |
| DEF-002 工具调度 | 保留 `AgentTool` 的既有公开字段和 `ToolExecutionMode`。`AgentTool::with_concurrency_safety` 与 `AgentToolExecute::concurrency_safety` 支持显式、按参数分类，调度器用实际执行参数复判。连续 `Shared` 调用按配置分组并发，默认上限 8，`Exclusive` 在组间独占。测试覆盖参数改写为写操作、并发上限、同名未声明的读工具仍独占和工具 panic 后兄弟调用继续。 |
| DEF-003 请求尾部提醒 | 预算提醒、价格未知提醒、Final Turn 指令与 LoopGuard 提醒合并为本次 provider 请求尾部的 `UserMessage`，外层标记为 `<system-reminder>`。提醒只追加到请求副本，并随该副本经过上下文投影和签发；持久消息历史和事件均不包含提醒。Final Turn 保持工具声明，发出 `ToolChoice::None`，并在 core 拦截模型仍然返回的工具调用。测试比较了跨轮序列化的首条 System 字节、工具声明和重置后的 System 前缀。 |
| DEF-004 LoopGuard 精度 | 读文件检测纳入 `offset`、`limit`、`start_line` 与 `end_line`，推进式分页计为进展。长周期按 UTF-8 字符边界取后缀，达到硬停阈值需要完整周期逐字重复。工具结果按调用 ID 回填并从匹配位置跨相邻批次回溯，Steering 跳过的调用不计为执行失败。 |
| DEF-005 预算 | 由 `remaining_wall_clock()` 建立全程共用的 Tokio 截止点，超时能抢占挂起的 provider 流和工具等待，使用 `TimeCapped` 收尾并保留已经取得的用量。通过 `on_model_changed` 同步两个准备钩子切换的模型价格，并在请求尾部提示当前价格不可用。回归覆盖流与工具超时、保留流式草稿和动态切模。 |
| DEF-006 取消与 Steering | provider `recv` 和最终结果等待都与取消竞争，已就绪的最终结果保留实际用量。工具阶段在执行组之间轮询 Steering，跳过余下未开始的调用时补齐结果，并把用户纠偏交给下一轮。测试覆盖打开后不再发事件的流、取消后的工具调用配对和同轮后续执行组被跳过。 |
| L1 编辑轻提醒 | `post_edit_reminder_threshold` 默认 2，`Agent::set_post_edit_reminder_threshold` 支持配置，`None` 或 0 关闭。达到连续成功的 `edit`、`write`、`apply_patch` 或 `notebook_edit` 阈值后，下一次请求追加一条轻量验证提醒。状态型回归验证开关、提醒仅存在于请求尾部及重置行为。无需验证门控即可结束 run。 |

### 接口与范围限制

- `kiana-tools` 的读工具经通用执行器包装后，与扩展工具共用同一种 core 注册形态。用名称直接放行会使同名替换继承 `Shared` 分类。现有 core 接口可显式声明 `Shared`，本切片内没有可信途径替 `read`、`grep`、`find`、`ls` 和 `lsp` 的生产注册项补上声明。
- LoopGuard 运行硬停现在返回 `Ok` 并发出正常终态。旧的 `AgentLoopError::LoopDetected` 枚举项保留源代码兼容。`kiana-evals` 的旧调用仍通过匹配该错误分类，现有分类逻辑需要读取终态原始原因或 LoopGuard 快照才能识别本次定义的正常硬停。[现有调用分支](../../../crates/kiana-evals/src/native.rs#L1386)
- 本次验证使用 crate 测试和请求快照，System 前缀逐字节一致的断言不依赖供应商。真实供应商的 KV 命中率与导出链路未做联测。Span 生命周期依据 core 的有序终态及现有会话消费代码验证。[会话事件消费](../../../crates/kiana-session/src/agent_session/agent_events.rs#L301)

## 验收

六项验收使用任务指定环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 验收命令 | 退出码 | 最终输出 |
| --- | ---: | --- |
| `cargo fmt -p kiana-agent-core -- --check` | 0 | 无输出 |
| `cargo check -p kiana-agent-core --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.98s`` |
| `cargo clippy -p kiana-agent-core --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.49s`` |
| `cargo nextest run -p kiana-agent-core --test-threads 4` | 100 | `Summary [   1.419s] 278 tests run: 257 passed, 21 failed, 0 skipped` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | `[PASS] ratchet`、`[PASS] serde`，扫描 1,914 个文件，`Architecture checks: PASS (2/2)` |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7 个 crate 全部 `blockers=0`，`WASM portability checks: PASS (strict-all)` |

全量 Nextest 的 run ID 为 `dfe4a54b-505b-457f-b444-e21a6756ca38`。失败分布如下。

- 20 个 `proxy` 测试在创建本机 TCP 测试服务器时返回 `PermissionDenied: Operation not permitted`。独立的 Python TCP socket 探针在创建 socket 时也返回 `[Errno 1] Operation not permitted`。同一二进制中的其余 7 项通过。
- `session_telemetry::tests::drain_flush_consumes_all_signals_once` 的末次 `flush().await.attempted_requests` 实测为 1，断言期望 0。单项复验同样失败，run ID 为 `7ae54b8d-c4d7-4e4b-9b3f-ae27ece494a5`。该用例直接调用遥测 API，当前导出器会把失败丢弃计数作为指标发送，连续 flush 存在额外请求。[失败断言](../../../crates/kiana-agent-core/src/session_telemetry.rs#L1285) · [导出器 flush](../../../crates/kiana-telemetry/src/otel/exporter.rs#L684)

定向复验另跑了以下命令，250 项全部通过，覆盖本切片新增和更新的回归。该次 run ID 为 `783dc6b6-2654-4d55-8ae1-14f96a267492`。

```bash
cargo nextest run -p kiana-agent-core --test-threads 4 -E 'not binary(proxy) and not test(=session_telemetry::tests::drain_flush_consumes_all_signals_once)'
```

生产源码新文件中最大为 561 行，新增生产函数均在 120 行以内。既有文件符合各自 ratchet 基线，未新增 `serde_json::to_string` 调用。最终 `git diff --check -- crates/kiana-agent-core` 退出 0，无输出。

本机完整日志位于 `/tmp/kiana-w15-s4-result/`，按 `fmt.log`、`check.log`、`clippy.log`、`nextest.log`、`architecture.log` 和 `wasm.log` 记录六项命令，另外保存了两次定向复验输出。
