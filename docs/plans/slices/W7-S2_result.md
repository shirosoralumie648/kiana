# W7-S2 结构拆分与验收结果

2026-12-02，北京时间。基于任务开始时磁盘上的 `crates/kiana-extensions/src/loader/mod.rs` 拆分，包含其既有未提交改动。

## 实施结果

- `loader/mod.rs` 从 **9,458 行缩至 258 行**。现有模块声明和对外导出继续由该文件提供，实现迁入 33 个私有同级模块，覆盖运行时、API 注册事务、宿主对象、事件与回调、工具与渲染、Provider、项目授权、安装和加载。原有 `js_host.rs`、`wasm.rs` 及其他同级模块保留原路径。
- 两组内联测试迁至 `loader/tests/`。测试模块名、编译条件和 7 个原有用例均保留，测试体逐项比对一致。
- 所有新建生产模块均不超过 600 行。最长文件是 `api_entry.rs`（581 行），最长生产函数为 113 行。行数使用仓库架构脚本的 Rust 词法扫描计算，纯测试文件单独计量。
- 核对了磁盘基线中的 80 项公开或 crate 内声明，其中 72 项迁移声明保留原再导出路径和可见性。24 个 trait 实现的签名及实现体逐一匹配。原有 804 处 Rust 字面量均保留，注释正文逐词核对一致，部分文档链接补全了目标路径。
- 超长函数只抽出私有实现。宿主对象的 28 项属性注册保持原有顺序，各 `host.set` 调用逐项匹配。日志保留原级别、文案、执行顺序和 `kiana_extensions::loader` 过滤目标。运行时快照的 29 个字段保持原求值顺序。回调仍按所属 JS 上下文解析引擎，事件活值仍按来源上下文过滤，既有 runner 实例隔离和稳定 JSON 序列化逻辑均保留。
- 本次源码编辑限于 `crates/kiana-extensions/src/loader/`，未写入其他 crate、`src/ui/` 或 Cargo 清单与锁文件。未执行 Git 写操作，未引入依赖。对本次新建及修改的 36 个 Rust 文件扫描，指定禁用的四类 Serde 序列化调用为 0。

## 验收环境

Rust `1.99.1`、cargo-nextest `0.9.151`、Node `v26.12.1`，Linux x86_64。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 任务规定的六条验收命令

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-extensions -- --check` | 0 | 标准输出及错误输出均为空 |
| `cargo check -p kiana-extensions --all-targets` | 0 | 所有目标类型检查通过 |
| `cargo clippy -p kiana-extensions --lib -- -D warnings` | 101 | 依赖 `kiana-ai` 和 `kiana-sandbox` 报错 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-extensions --no-deps` | 101 | `src/ui/` 有 5 条文档链接诊断 |
| `cargo nextest run -p kiana-extensions --lib --test-threads 4` | 0 | 68 项全部通过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 全仓范围有违规，W7-S2 文件零诊断 |

### 编译和库单测的输出摘录

```text
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 37s
```

```text
        PASS [   0.022s] (23/68) kiana-extensions loader::live_event_owner_tests::live_event_value_is_private_to_its_originating_context
        PASS [   0.018s] (33/68) kiana-extensions loader::regression_tests::extension_errors_use_the_installed_reporter
        PASS [   0.023s] (34/68) kiana-extensions loader::regression_tests::context_handler_in_place_mutation_is_read_back
        PASS [   0.036s] (35/68) kiana-extensions loader::regression_tests::route_request_keeps_signal_and_undefined_optionals
        PASS [   0.032s] (36/68) kiana-extensions loader::regression_tests::stream_simple_errors_emit_a_terminal_event_and_resolve_result
        PASS [   0.039s] (37/68) kiana-extensions loader::regression_tests::stream_simple_pumps_js_events_into_the_rust_stream
        PASS [   0.031s] (38/68) kiana-extensions loader::regression_tests::tool_signal_and_on_update_are_bridged
     Summary [   0.608s] 68 tests run: 68 passed, 0 skipped
```

### 严格 Clippy 的诊断

```text
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:279:9
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:344:5
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:568:5
error: could not compile `kiana-ai` (build script) due to 3 previous errors
error: this `if` statement can be collapsed
   --> crates/kiana-sandbox/src/spawn.rs:146:21
error: could not compile `kiana-sandbox` (lib) due to 1 previous error
```

补跑 `cargo clippy -p kiana-extensions --lib -- --no-deps -D warnings`，退出码为 101。目标 crate 已进入检查，4 条诊断均位于 `loader/` 之外。

```text
error: empty line after doc comment
   --> crates/kiana-extensions/src/lib.rs:790:9
error: initializer for `thread_local` value can be made `const`
    --> crates/kiana-extensions/src/ui/mod.rs:6815:58
error: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-extensions/src/virtual_modules.rs:2262:24
error: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-extensions/src/virtual_modules.rs:2263:24
error: could not compile `kiana-extensions` (lib) due to 4 previous errors
```

### 严格 Rustdoc 的诊断

```text
error: public documentation for `adapter` links to private item `ActiveCtxGuard`
  --> crates/kiana-extensions/src/ui/adapter.rs:19:9
error: public documentation for `adapter` links to private item `ActiveCtxGuard`
  --> crates/kiana-extensions/src/ui/adapter.rs:41:37
error: public documentation for `adapter` links to private item `ActiveCtxGuard::enter`
  --> crates/kiana-extensions/src/ui/adapter.rs:69:7
error: public documentation for `with_engine_js` links to private item `ActiveCtxGuard`
   --> crates/kiana-extensions/src/ui/adapter.rs:332:45
error: unresolved link to `Tui`
    --> crates/kiana-extensions/src/ui/mod.rs:3569:46
error: could not document `kiana-extensions`
```

### 全仓架构检查

拆分前的基线输出如下。

```text
[PASS] ratchet (scanned_files=1523, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] serde (scanned_files=1523)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/2)
```

最终全仓复验的规模检查通过，仍报告同样两处 Serde 违规。期间一次检查另报出 `kiana-memory/src/store/mod.rs` 的内联测试行数超限，该诊断未在最终复验中出现。

```text
[PASS] ratchet (scanned_files=1610, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] serde (scanned_files=1610)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/2)
```

## 集成测试

补跑 `cargo nextest run -p kiana-extensions --tests --test-threads 4`，退出码为 100。该次运行包含库单测和集成测试。

```text
     Summary [  65.146s] 865 tests run: 854 passed, 11 failed, 0 skipped
        FAIL [   0.414s] (346/865) kiana-extensions::extension_context model_registry_streams_events_and_the_final_result_to_js
        FAIL [   0.093s] (686/865) kiana-extensions::node_shims fetch_reads_text_and_json_from_a_local_server
        FAIL [   0.091s] (695/865) kiana-extensions::node_shims http_connect_upgrades_the_socket_to_a_tunnel
        FAIL [   0.084s] (696/865) kiana-extensions::node_shims http_server_answers_request_with_body_and_headers
        FAIL [  10.102s] (697/865) kiana-extensions::node_shims head_requests_have_no_body_on_both_sides
        FAIL [  10.092s] (698/865) kiana-extensions::node_shims http_header_joining_connection_and_client_defaults
        FAIL [  10.087s] (701/865) kiana-extensions::node_shims http_zero_length_messages_complete_and_proxy_roundtrip
        FAIL [   0.100s] (702/865) kiana-extensions::node_shims net_connection_error_matches_node_shape
        FAIL [   0.102s] (703/865) kiana-extensions::node_shims net_server_and_client_echo_over_real_tcp
        FAIL [  15.103s] (732/865) kiana-extensions::node_shims fetch_body_init_content_type_clone_and_data_urls
        FAIL [  10.097s] (822/865) kiana-extensions::node_shims net_socket_lifecycle_and_error_shape
```

以上有 10 个 `node_shims` 用例需要创建或连接回环 TCP socket。沙箱探针直接创建 TCP socket 时返回 `PermissionError: [Errno 1] Operation not permitted`。部分用例直接收到 `listen EPERM` 或 `connect EPERM`，其余从相同的回环操作等到超时。

```text
      left: "Error: listen EPERM: operation not permitted 127.0.0.1:0"
      left: "connect EPERM: operation not permitted 127.0.0.1:1"
```

模型流用例在默认代理目录中单独复跑仍然失败，事件数组实际为 `["error"]`，期望为 `["start","text_start","text_delta","text_end","done"]`。将 `KIANA_CODING_AGENT_DIR` 指向空的临时目录后，该用例通过。它使用 Rust 测试 Provider 直接注册到模型注册表，调用路径经过 runner 的上下文桥与模型运行时。默认目录下的具体初始化错误没有出现在测试日志中。

```text
test model_registry_streams_events_and_the_final_result_to_js ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 42 filtered out; finished in 0.49s
```

隔离复跑将 `KIANA_CODING_AGENT_DIR` 指向新建的临时目录，并在 `cargo nextest run -p kiana-extensions --tests --test-threads 4` 上用 `-E` 排除上面列出的 10 个 socket 用例。退出码为 0，**68 项库单测和 787 项非 socket 集成测试全部通过**。

```text
        PASS [   0.501s] (346/855) kiana-extensions::extension_context model_registry_streams_events_and_the_final_result_to_js
     Summary [  52.933s] 855 tests run: 855 passed, 10 skipped
```

## WebAssembly 特性补验

`cargo check -p kiana-extensions --features webassembly --lib` 退出码为 0。带 WebAssembly 特性时，现有 `wasm.rs` 对原 loader 回调路径的引用通过类型检查。

```text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 14s
```

