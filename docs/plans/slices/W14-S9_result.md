# W14-S9 结果报告

本切片完成了 `kiana-lsp` 的线程安全迁移、文档诊断与同步、语言服务器发现、生命周期管理和子进程环境净化。实施依据为 [W14-S9 任务](W14-S9_task.md)和[完整 crate 审计](../../../reports/crate-gap-audit/kiana-lsp.md)。

## 实施结果

| 审计编号 | 实现与行为 |
| --- | --- |
| LSP-007 | `LspClient` 和 `LspServerManager` 以 `Arc` 共享状态，使用互斥锁和原子请求 ID 协调访问。stdio 读写、进程监控和懒启动均由 `tokio::spawn` 承载。挂起请求在入队前登记，运行中的连接由多个调用方共享。编译期断言验证两个公开类型均为 `Send + Sync`。 |
| LSP-001 | 按 URI 自动缓存 `textDocument/publishDiagnostics`，过滤落后于文档版本的 Push 通知，提供 `diagnostics` 读取缓存。新增 `pull_diagnostics`，支持 `textDocument/diagnostic` 的 `full`、`unchanged` 和 `previousResultId`，并防止旧请求结果覆盖新版本。 |
| LSP-002 | 旧配置用默认的 `None` 加载，可传入 `initializationOptions` 与 `settings`。握手声明诊断、文档同步、配置查询和 UTF-16 能力，按点分路径与请求顺序响应 `workspace/configuration`，并在有设置时通知 `workspace/didChangeConfiguration`。退出帧写完后关闭 stdin。Linux 以 pidfd 观察退出，在保留 Unix 进程组清理顺序的前提下回收子进程。 |
| LSP-003 | 新增 `close_document` 与 `save_document`。按 `(mtime, size)` 跳过未变化文件的内容读取，元数据变化时仍用内容摘要去重。支持按照同步能力发送完整或 UTF-16 增量变更，以及按保存能力附带正文。关闭文档后清除本地文档和诊断缓存。 |
| LSP-004 | 内置 Rust、TypeScript/JavaScript、Python 和 Go 预设。显式配置优先，无匹配时从 PATH 懒发现 `rust-analyzer`、`typescript-language-server`、`pyright-langserver`、`basedpyright-langserver` 和 `gopls`。Python 优先选择 Pyright，可以回退到 BasedPyright。沿工作区边界内的最近 `root_markers` 选择项目根，按项目根复用服务器。文档相对路径仍以管理器的工作区根为基准。 |
| LSP-005 | 默认允许 3 次重启，首轮退避 100 毫秒并逐次翻倍，上限 2 秒。一次初始化超时后可通过后续调用重试。启动超时可配置，默认仍为 10 秒。`shutdown_all` 取消等待中的启动与退避，并行关闭活跃服务器，完成后可重新启动。 |
| LSP-006 | 子进程继承环境和显式配置均按变量名过滤任务列出的 11 个加载器、解释器注入变量，采用大小写无关匹配，并保留已有的凭据变量过滤。安全单测检查两种来源，假服务器集成测试验证实际子进程环境。 |

原有 `client_for_file` 保留 `Rc<LspClient>` 返回类型，供 `kiana-tools` 中显式使用该类型的调用方使用。每次调用返回独立的 `Rc` 包装，包装内共享同一个连接。原生共享入口 `client_for_file_shared` 返回 `Arc<LspClient>`。现有 `LspServerConfig::new` 和旧 JSON 配置可以继续使用，直接以 Rust 结构体字面量初始化的调用方需要补足新增字段。

自动发现只选择绝对 PATH 路径中的已安装执行文件，并排除位于当前工作区的候选项。协议行为参考 [LSP 3.17 文档诊断](https://raw.githubusercontent.com/microsoft/language-server-protocol/gh-pages/_specifications/lsp/3.17/language/pullDiagnostics.md)和[工作区配置请求](https://raw.githubusercontent.com/microsoft/language-server-protocol/gh-pages/_specifications/lsp/3.17/workspace/configuration.md)。

## 验收环境

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 规定验收命令

五条命令退出码均为 0。以下为最终验收轮次的终端输出。

### `cargo fmt -p kiana-lsp -- --check`

退出码 `0`。 无输出。

### `cargo check -p kiana-lsp --all-targets`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 39s
```

### `cargo clippy -p kiana-lsp --lib --bins --no-deps -- -D warnings`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 10.69s
```

### `cargo nextest run -p kiana-lsp --test-threads 4`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Finished `test` profile [unoptimized] target(s) in 2.26s
────────────
 Nextest run ID 23ce776e-1d59-49a5-9615-a0ac79c8ccc6 with nextest profile: default
    Starting 32 tests across 3 binaries (1 test skipped)
        PASS [   0.012s] ( 1/32) kiana-lsp client::documents::tests::synchronization_distinguishes_legacy_and_explicit_options
        PASS [   0.017s] ( 2/32) kiana-lsp config::tests::loads_config_and_matches_extensions_in_order
        PASS [   0.016s] ( 3/32) kiana-lsp client::documents::tests::incremental_range_uses_lsp_line_endings_and_utf16
        PASS [   0.016s] ( 4/32) kiana-lsp client::environment::tests::removes_inherited_injection_keys_and_refuses_explicit_overrides
        PASS [   0.011s] ( 5/32) kiana-lsp config::tests::resolves_the_nearest_marker_within_the_workspace
        PASS [   0.008s] ( 6/32) kiana-lsp jsonrpc::tests::lsp_rpc_frames_reject_oversized_and_ambiguous_headers
        PASS [   0.013s] ( 7/32) kiana-lsp jsonrpc::tests::lsp_rpc_frames_are_streamed_and_byte_counted
        PASS [   0.017s] ( 8/32) kiana-lsp discovery::tests::finds_the_installed_python_fallback_and_ignores_workspace_paths
        PASS [   0.010s] ( 9/32) kiana-lsp manager::tests::client_and_manager_are_send_and_sync
        PASS [   0.008s] (10/32) kiana-lsp normalize::tests::normalizes_call_hierarchy_and_preserves_follow_up_data
        PASS [   0.008s] (11/32) kiana-lsp normalize::tests::normalizes_definitions_references_and_implementations
        PASS [   0.009s] (12/32) kiana-lsp normalize::tests::normalizes_hover_markup_and_marked_strings
        PASS [   0.011s] (13/32) kiana-lsp normalize::tests::normalizes_document_and_workspace_symbols
        PASS [   0.008s] (14/32) kiana-lsp::lsp_rpc fake_lsp_server_entry
        PASS [   0.022s] (15/32) kiana-lsp::lsp_rpc lsp_rpc_cancel_returns_within_200ms
        PASS [   0.035s] (16/32) kiana-lsp::lsp_rpc diagnostics_and_document_lifecycle_on_a_shared_client
        PASS [   0.024s] (17/32) kiana-lsp::lsp_rpc lsp_rpc_cancel_sends_cancel_request
        PASS [   0.032s] (18/32) kiana-lsp::lsp_rpc graceful_shutdown_releases_descendant_fifo
        PASS [   0.022s] (19/32) kiana-lsp::lsp_rpc lsp_rpc_child_no_leak
        PASS [   0.022s] (20/32) kiana-lsp::lsp_rpc lsp_rpc_concurrent_requests
        PASS [   0.020s] (21/32) kiana-lsp::lsp_rpc lsp_rpc_id_pairing
        PASS [   0.029s] (22/32) kiana-lsp::lsp_rpc lsp_rpc_handshake_and_did_open
        PASS [   0.012s] (23/32) kiana-lsp::lsp_rpc lsp_rpc_missing_server_is_structured
        PASS [   0.023s] (24/32) kiana-lsp::lsp_rpc lsp_rpc_kill_9_returns_structured_error
        PASS [   0.114s] (25/32) kiana-lsp::lsp_rpc lsp_rpc_startup_timeout
        PASS [   0.118s] (26/32) kiana-lsp::lsp_rpc lsp_rpc_shutdown_timeout_reaps_child
        PASS [   0.122s] (27/32) kiana-lsp::lsp_rpc lsp_rpc_timeout
        PASS [   0.139s] (28/32) kiana-lsp::lsp_rpc lsp_rpc_restart_after_kill
        PASS [   0.026s] (29/32) kiana-lsp::lsp_rpc project_markers_use_separate_servers_with_workspace_relative_documents
        PASS [   0.017s] (30/32) kiana-lsp::lsp_rpc shutdown_all_interrupts_an_incomplete_startup
        PASS [   0.024s] (31/32) kiana-lsp::lsp_rpc shutdown_all_runs_servers_in_parallel
        PASS [   0.431s] (32/32) kiana-lsp::lsp_rpc manager_retries_startup_timeouts_after_backoff
────────────
     Summary [   0.651s] 32 tests run: 32 passed, 1 skipped
```

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1883, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1883)
Architecture checks: PASS (2/2)
```

## 定向架构统计

同一检查器单独扫描本 crate 的 12 个生产源码文件。新增文件的生产代码最多 380 行，本 crate 的最长生产函数为 77 行。`client.rs` 为 659 个生产行，低于 699 行基线。

```text
[PASS] kiana-lsp ratchet (scanned_files=12)
[PASS] kiana-lsp serde (scanned_files=12)
production lines / longest function / inline test lines
crates/kiana-lsp/src/client/diagnostics.rs 210 30 0
crates/kiana-lsp/src/client/documents.rs 380 69 29
crates/kiana-lsp/src/client/environment.rs 48 16 32
crates/kiana-lsp/src/client/process.rs 172 34 0
crates/kiana-lsp/src/client.rs 659 77 0
crates/kiana-lsp/src/config.rs 237 34 72
crates/kiana-lsp/src/discovery.rs 200 28 90
crates/kiana-lsp/src/jsonrpc.rs 97 32 44
crates/kiana-lsp/src/lib.rs 76 6 0
crates/kiana-lsp/src/manager/compatibility.rs 22 8 0
crates/kiana-lsp/src/manager.rs 428 32 12
crates/kiana-lsp/src/normalize.rs 366 27 170
```

## 补充验证

### `KIANA_LSP_E2E=1 cargo nextest run -p kiana-lsp --run-ignored only --test-threads 4`

退出码 `0`。

```text
Finished `test` profile [unoptimized] target(s) in 0.38s
────────────
 Nextest run ID 0b6e42be-b864-4aee-b50e-3f6eb2901a53 with nextest profile: default
    Starting 1 test across 3 binaries (32 tests skipped)
        PASS [   0.834s] (1/1) kiana-lsp::rust_analyzer rust_analyzer_go_to_definition
────────────
     Summary [   0.836s] 1 test run: 1 passed, 32 skipped
```

### `cargo check -p kiana-tools --all-targets`

退出码 `0`。

```text
Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.56s
```

常规 Nextest 跳过需要外部程序的测试。上面的专项运行使用 Linux 上已安装的 `rust-analyzer 1.99.1`，验证 PATH 发现、定义跳转、优雅退出和成功回收。专项初次运行出现一次 5 秒关闭超时，此后直接运行三次均通过，Nextest 复验也通过。本次真实语言服务器验证覆盖 Rust。

首轮常规测试还暴露了沙箱中 SIGCHLD 唤醒未被 Tokio 监控收到的问题。Linux 改以 pidfd 就绪触发回收，并保留信号与定时检查作为回退。套接字绑定也受限，回归测试改为验证进程组退出后释放 FIFO 写描述符。最终常规测试全部通过。

## 变更范围

实施改动位于 `crates/kiana-lsp` 与本报告。根 `Cargo.toml`、根 `Cargo.lock` 的 SHA-256 在任务前后相同。仓库检查使用只读 Git 命令。
