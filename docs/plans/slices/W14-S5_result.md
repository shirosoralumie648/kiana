# W14-S5 实施与验收结果

执行日期为 2026 年 12 月 3 日（北京时间）。实施范围为 `crates/kiana-codemode`，交付报告位于 `docs/plans/slices/W14-S5_result.md`。Git 操作限于读取状态、文件列表和差异。根 `Cargo.toml` 和 `Cargo.lock` 的 SHA-256 在实施前后相同。

## 实施结果

| 项目 | 实现与验证 |
| --- | --- |
| CODEMODE-01 | 确定性 `start()` 在 `timeout_ms: None` 时使用 `f64::INFINITY`。普通 `execute()` 继续使用沙箱默认值或本次执行的覆盖值。移除了 VM 中独立的 300 秒墙钟截止。虚拟时间回归测试覆盖 301 秒后仍能结算的默认 run、显式 600 秒截止及普通执行的沙箱超时。 |
| CODEMODE-02 | `Exports::new_string` 和 `write_c_string` 返回 `Result<i32, Failure>`。检查长度转换、分配指针、线性内存写入、JS 句柄以及 guest 异常。初始化和结果投递传播失败并清理已分配句柄，只有宿主字段缺省才传入 JS `undefined`。测试分别验证了工具结果和错误属性分配失败时显式产生 `crash`。 |
| CODEMODE-03 | 畸形百分号转义与非法 UTF-8 使引用分支渲染为 `unknown`。本地引用遍历 JSON 自有字段。测试覆盖 256 种百分号编码字节、恶意引用及已有黄金数据。新增 `CodemodeWorkerHooks`，准入与启动回调通过 `Result` 返回错误。测试覆盖拒绝时跳过启动、启动回调返回错误时终止 worker，以及冷加载途中取消时跳过准入。 |
| CODEMODE-04 | Wasmtime epoch 仅检查独立的 `Arc<AtomicBool>` 强停标志。QuickJS 中断轮询和 promise job 批次继续按确定性步数计费。测试手动推进 epoch，比较推进前后的轮询计数，并验证宿主强停可中断在途投递。 |
| CODEMODE-05 | Tokio 通过 `spawn_blocking` 执行 wasm 文件读取和编译，并发加载共享一份结果。等待方取消后仍复用在途编译。运行时关闭并丢弃排队作业时释放对应槽位供重试。VM 启动和异步投递使用各自的 `oneshot`，worker 与 inline 调用路径异步等待。内置 worker 的正常关闭在 VM 释放后发出退出通知。当前线程运行时的测试覆盖冷加载、VM 启动及工具结果投递期间的任务调度。 |
| CODEMODE-06 | 使用 `sandbox.base().set_tool_call_limits(CodemodeToolCallLimits { max_concurrent_calls, max_total_calls })` 配置上限，每次 `start()` 或 `execute()` 启动时取快照。默认并发 32、累计 1024，任一上限为 0 时禁止发起调用。超限返回名为 `ToolCallLimitExceeded` 的错误，消息包含受限维度和阈值。测试覆盖并发上限、累计上限、运行中配置快照和已准入调用的记录。 |
| CODEMODE-07 | `SchemaContext` 在递归、展开引用、生成字符串和序列化字面量时扣减工作量，达到上限即停止当前渲染。在预算内允许去掉注释标签重试。工具与全局函数的输出 Schema 默认最多生成 16,000 个 UTF-16 码元，超限回退为 `unknown`。测试覆盖共享引用扇出、大字面量与 Unicode 边界。 |

兼容性处理集中在 crate 内。已有下游以结构体字面量初始化沙箱选项，并穷举匹配 `CodemodeErrorKind`。所以调用上限通过 `CodemodeSandboxBase` 的配置方法设置，超限名称随现有 `Script` 错误结构返回。旧 worker 回调仍可通过原字段传入，兼容适配器会捕获旧式回调的 unwind。新调用通过 `CodemodeSandbox::with_worker_hooks` 使用类型化准入和启动错误。跨 crate 的旧回调迁移超出本片允许的修改路径。

## 验收

命令使用以下环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### `cargo fmt -p kiana-codemode -- --check`

退出码为 `0`，标准输出和标准错误均为空。

### `cargo check -p kiana-codemode --all-targets`

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.16s
```

### `cargo clippy -p kiana-codemode --lib --bins --no-deps -- -D warnings`

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 07s
```

### `cargo nextest run -p kiana-codemode --test-threads 4`

退出码为 `0`。

以下为本次运行的部分回归记录与完整汇总。

```text
 Nextest run ID b667f7ce-a2a9-40ee-8446-788f030c2779 with nextest profile: default
    Starting 353 tests across 13 binaries
        PASS [   0.013s] ( 41/353) kiana-codemode wasm::cache_tests::a_blocking_job_rejected_by_a_closed_runtime_releases_its_cache_slot
        PASS [   0.011s] ( 82/353) kiana-codemode::declarations percent_encoded_ref_bytes_are_checked_as_utf8
        PASS [   0.027s] ( 94/353) kiana-codemode::declarations render_work_limits_shared_ref_expansion_even_when_output_would_be_small
        PASS [   0.015s] (103/353) kiana-codemode::declarations tool_and_global_output_schemas_obey_the_default_utf16_cap
        PASS [  22.463s] (106/353) kiana-codemode runtime::vm::wasm_impl::tests::startup_yields_to_host_tasks_and_epoch_does_not_poll_the_step_budget
        PASS [   0.011s] (148/353) kiana-codemode::execution execute_snapshots_the_concurrent_tool_call_limit
        PASS [   0.012s] (149/353) kiana-codemode::execution execute_uses_the_sandbox_timeout_without_an_override
        PASS [   0.010s] (161/353) kiana-codemode::execution start_honors_an_explicit_timeout_above_five_minutes
        PASS [   0.011s] (162/353) kiana-codemode::execution start_reports_the_total_tool_call_limit_after_a_completed_call
        PASS [   0.012s] (170/353) kiana-codemode::execution start_without_timeout_has_no_deadline_after_five_minutes
        PASS [  20.224s] (292/353) kiana-codemode::vm allocating_tool_result_strings_reports_a_crash
        PASS [  19.098s] (293/353) kiana-codemode::vm async_delivery_allows_the_host_to_force_stop_the_vm
        PASS [   0.015s] (335/353) kiana-codemode::worker_lifetime cancellation_during_wasm_loading_skips_worker_admission
     Summary [ 660.908s] 353 tests run: 353 passed, 0 skipped
```

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

退出码为 `1`。

```text
[FAIL] ratchet (scanned_files=1896, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-ai/src/api/openai_codex_responses.rs: inline_test_lines 2251 exceeds limit 2246
  crates/kiana-ai/src/http/reqwest_client.rs: prod_lines 1103 exceeds limit 1075
  crates/kiana-ai/src/model_catalog.rs: prod_lines 10263 exceeds limit 10255
  crates/kiana-mcp/src/oauth/discovery.rs: prod_lines 1113 exceeds limit 1106
  crates/kiana-mcp/src/oauth/discovery.rs: max_fn_lines 101 exceeds limit 99
  crates/kiana-mcp/src/oauth/flow/orchestration.rs: prod_lines 451 exceeds limit 446
[PASS] serde (scanned_files=1896)
Architecture checks: FAIL (1/2)
```

全仓 ratchet 复查列出的 6 项超限均位于 `kiana-ai` 或 `kiana-mcp`，超出本片的写入范围。同一检查器单独扫描 `kiana-codemode` 的 37 个源码文件时，ratchet 及 serde 均为 0 项错误。

本次执行的完整日志在 `/tmp/kiana-w14-s5.rvx8e9/`。根文件的 SHA-256 复核值如下。

```text
d302d8c8f1bf5ae1d76d4fcab4e4259ee46de3b71fb6b196f2917cfa27447afe  Cargo.toml
e4fd9de15c134793f66b32369359a698e5a43b1f5aa2987b85a5dc965ff29a21  Cargo.lock
```
