# W7-P8 Streamable HTTP 纯结构拆分结果

2026 年 12 月 2 日在仓库工作区完成拆分。五条指定验收命令均退出 0，12 个目标单元测试全部通过。严格 rustdoc 构建通过，拆分目录的 Clippy 诊断为 0。

## 变更与保留核验

已将原 2,270 行的 `crates/kiana-mcp/src/transports/streamable_http.rs` 替换为目录模块。架构脚本对函数按声明至闭合花括号计行，表中物理行数包含注释及空行。

| 文件 | 物理行数 | 最长生产函数 | 职责 |
| --- | ---: | ---: | --- |
| [mod.rs](../../../crates/kiana-mcp/src/transports/streamable_http/mod.rs) | 510 | 23 | 模块文档、公开类型和常量、共享状态及传输 trait 入口 |
| [http.rs](../../../crates/kiana-mcp/src/transports/streamable_http/http.rs) | 481 | 104 | POST 与 DELETE，鉴权重试、请求头、会话捕获和响应分类 |
| [sse.rs](../../../crates/kiana-mcp/src/transports/streamable_http/sse.rs) | 237 | 43 | SSE 字段、逐块解析、字节上限、EOF 冲刷和取消 |
| [streams.rs](../../../crates/kiana-mcp/src/transports/streamable_http/streams.rs) | 452 | 97 | 请求响应流和服务端 GET 流、恢复游标、退避及错误派发 |
| [utf8.rs](../../../crates/kiana-mcp/src/transports/streamable_http/utf8.rs) | 204 | 51 | 流式 UTF-8 解码、跨块字节及 BOM 处理 |
| [tests.rs](../../../crates/kiana-mcp/src/transports/streamable_http/tests.rs) | 445 | 纯测试 | 原有 12 个内联单元测试 |

- 以磁盘上未提交的版本为基准，原文件 SHA-256 为 `3cdabd9e3a8cd4cf056fc0cfeb4c64309232d6563855ed0832d9fbd2e79e695d`。原有 `Debug` 脱敏改动已保留，请求头只记录 `header_count`。
- 将迁移后的代码按原顺序重组，还原模块边界引入的导入、内部可见性、Rustdoc 链接写法及测试夹具相对路径后，对两份源码运行 rustfmt，结果逐字节相同。三处 `include_str!` 引用解析到与原实现相同的夹具文件。HTTP 与 SSE 函数、重连次序、会话头处理及注释均通过该比对。
- `kiana_mcp::transports::streamable_http` 保留 17 个模块级公开条目，`consume_sse_stream` 由父模块原名再导出。包根保留原有五个再导出，公开签名由全目标编译及 `api_surface` 测试核验。原模块无 `pub(crate)` 声明，子模块交叉调用的可见性限于父模块及其子模块。
- 工作区写入范围为本次拆分和本报告。根 `Cargo.toml`、`Cargo.lock`、`crates/kiana-mcp/Cargo.toml` 及该 crate 其余 Rust 文件通过了拆分前后的 SHA-256 校验。Git 操作均为只读。未添加依赖，拆分目录中的任务禁用序列化函数匹配数为 0。

## 指定验收命令与实际输出

在仓库根目录使用以下环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 格式检查

```bash
cargo fmt -p kiana-mcp -- --check
```

退出码 0，标准输出和标准错误均为空。

### 2. 全目标编译

```bash
cargo check -p kiana-mcp --all-targets
```

退出码 0。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 29.82s
```

### 3. 严格 Rustdoc 构建

```bash
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-mcp --no-deps
```

退出码 0，断链警告为 0。

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.42s
   Generated /data/cargo-target/doc/kiana_mcp/index.html
```

### 4. Streamable HTTP 单元测试

```bash
cargo nextest run -p kiana-mcp --lib streamable_http --test-threads 4
```

退出码 0。12 个目标用例全部通过，225 个其他单元用例由过滤条件跳过。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `test` profile [unoptimized] target(s) in 43.07s
────────────
 Nextest run ID a58eec73-52bd-410a-b841-2c1eefa11712 with nextest profile: default
    Starting 12 tests across 1 binary (225 tests skipped)
        PASS [   0.014s] ( 1/12) kiana-mcp transports::streamable_http::tests::invalid_urls_are_type_errors_with_the_node_message
        PASS [   0.015s] ( 2/12) kiana-mcp transports::streamable_http::tests::describe_http_failure_truncates_at_utf16_boundaries
        PASS [   0.017s] ( 3/12) kiana-mcp transports::streamable_http::tests::content_type_uses_javascript_trim_and_lowercase
        PASS [   0.017s] ( 4/12) kiana-mcp transports::streamable_http::tests::needs_authorization_matches_the_insufficient_scope_challenge
        PASS [   0.016s] ( 5/12) kiana-mcp transports::streamable_http::tests::node_timeout_clamps_delays
        PASS [   0.014s] ( 6/12) kiana-mcp transports::streamable_http::tests::retry_field_accepts_only_ascii_digits
        PASS [   0.019s] ( 7/12) kiana-mcp transports::streamable_http::tests::needs_authorization_uses_javascript_whitespace_for_the_challenge_boundary
        PASS [   0.011s] ( 8/12) kiana-mcp transports::streamable_http::tests::utf8_decoder_matches_text_decoder
        PASS [   0.012s] ( 9/12) kiana-mcp transports::streamable_http::tests::transport_constants_match_the_typescript_source
        PASS [   0.010s] (10/12) kiana-mcp transports::streamable_http::tests::utf8_decoder_matches_text_decoder_on_generated_vectors
        PASS [   0.035s] (11/12) kiana-mcp transports::streamable_http::tests::reconnect_delay_follows_the_typescript_formula
        PASS [   0.014s] (12/12) kiana-mcp transports::streamable_http::tests::utf8_decoder_matches_the_node_chunk_and_bom_rules
────────────
     Summary [   0.059s] 12 tests run: 12 passed, 225 skipped
```

### 5. 架构 ratchet

```bash
python3 scripts/check_architecture.py --check-ratchet
```

退出码 0。

```text
[PASS] ratchet (scanned_files=1653, baseline_entries=526, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

## 补充验收

`cargo clippy -p kiana-mcp --all-targets --no-deps --message-format=json` 退出 0。按诊断的源位置、子诊断及宏展开源位置检查，拆分目录为 0 条诊断。crate 其他文件有 6 条警告，其中 `tests/content.rs` 的 `clippy::disallowed_methods` 2 条，`src/auth_provider.rs` 的 `clippy::cloned_ref_to_slice_refs` 4 条。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 13.96s
```

`cargo nextest run -p kiana-mcp --test api_surface --test-threads 4` 退出 0。

```text
     Summary [   0.022s] 6 tests run: 6 passed, 0 skipped
```

另对 `streamable_http` 集成测试目标选跑了 5 个无需绑定本机 TCP 的用例，退出 0。覆盖 SSE 分块与 CRLF、无空行时的事件超限、参考向量、BOM 和注入式 fetch 的 401 读体错误处理。

```bash
cargo nextest run -p kiana-mcp --test streamable_http --test-threads 4 \
  -E 'test(/^(parses_chunked_crlf_events_comments_ids_and_multiline_data|rejects_events_whose_data_lines_exceed_the_limit_without_a_blank_line|a_failed_401_body_read_becomes_an_empty_unauthorized_context_body|matches_the_typescript_reference_on_sse_vectors|consume_sse_stream_matches_the_node_text_decoder_on_bom_vectors)$/)'
```

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `test` profile [unoptimized] target(s) in 36.42s
────────────
 Nextest run ID 82ae0752-d083-4cca-91b0-66e43aa29fbf with nextest profile: default
    Starting 5 tests across 1 binary (25 tests skipped)
        PASS [   0.016s] (1/5) kiana-mcp::streamable_http a_failed_401_body_read_becomes_an_empty_unauthorized_context_body
        PASS [   0.018s] (2/5) kiana-mcp::streamable_http matches_the_typescript_reference_on_sse_vectors
        PASS [   0.019s] (3/5) kiana-mcp::streamable_http consume_sse_stream_matches_the_node_text_decoder_on_bom_vectors
        PASS [   0.021s] (4/5) kiana-mcp::streamable_http parses_chunked_crlf_events_comments_ids_and_multiline_data
        PASS [   0.014s] (5/5) kiana-mcp::streamable_http rejects_events_whose_data_lines_exceed_the_limit_without_a_blank_line
────────────
     Summary [   0.035s] 5 tests run: 5 passed, 25 skipped
```

题定 12 个单元用例均无需绑定 TCP。本次补充集成验证通过过滤跳过 25 个使用本机监听的用例，这部分留待宿主机运行。
