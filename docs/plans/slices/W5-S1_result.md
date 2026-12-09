# W5-S1 实施与验收报告

W5-S1 的四项代码变更已完成，任务指定的八条命令均已执行。严格 WASM 门禁达到 7/7。Linux 全目标检查、格式检查及纯内存测试通过。严格 Clippy 遇到既有构建脚本诊断，整仓架构门禁仍有其他 crate 的既有违规，Windows 交叉检查停在原生依赖构建阶段。

## 实施结果

- `tests/stream.rs` 的工具结果直接调用 `kiana_json::js_num::format_js_number`。DAG 检查输出中已没有 `crates/kiana-ai/tests/stream.rs`。
- `Cargo.toml` 将既有 `libc` 声明及其注释移至 `cfg(not(target_arch = "wasm32"))` 目标依赖。严格 WASM 门禁验证了七个核心 crate 的依赖声明，本次未运行实际 WASM 编译。
- `api/upstream_gateway.rs` 提供三种上游的协议路径、HTTPS 与显式回环 HTTP 校验、Bearer 校验、凭据脱敏、请求构建及配额解析。端点按 `(priority, 原始配置索引)` 选择。可重试状态使当前端点进入冷却，`401` 和 `403` 返回鉴权终止，成功可清除冷却。调用方提供毫秒时钟、对应端点的凭据和 HTTP 传输。请求体用 `kiana_json::js_object::stringify` 编码，配额解析支持 New API 的用户额度上限及 Sub2API 的原生余额字段。网关模块共 400 行，按仓库门禁口径最长函数为 53 行。
- `utils/validation.rs` 从 6,054 行单文件拆为 `utils/validation/` 下的 20 个生产文件和独立的 `tests.rs`。最长生产文件 `hostnames.rs` 为 586 行，最长函数为 87 行。词元对照覆盖全部 232 个原有命名函数及 43 个类型、常量和静态项，并核验 16 个公开及 `pub(crate)` 名称的原路径与可见性。基线没有内联测试模块，新增两项纯内存单元测试覆盖嵌套校验上下文和独立子 schema 的 `$ref` 诊断，原有集成测试也已重跑。
- 实施前已有改动的八个 `kiana-ai` 文件逐一通过 SHA-256 复核。顶层 `Cargo.lock` 与实施前副本逐字节一致，`kiana-ai` 未新增外部 Cargo 依赖。

## 指定验收命令

Cargo 命令使用任务要求的增量编译参数。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `cargo fmt -p kiana-ai -- --check`

通过。无输出。

退出码 `0`。

### 2. `cargo check -p kiana-ai --all-targets`

通过。Linux 全目标零警告。

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 16.11s
```

### 3. `cargo clippy -p kiana-ai --lib --tests -- -D warnings`

失败。实施前的检查已在 `build.rs` 第 279、344、568 行复现相同的 `serde_json::to_string` 禁用诊断。构建脚本的依赖声明受任务的清单修改限制。

退出码 `101`。

```text
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:279:9
    |
279 |         serde_json::to_string(&Value::Object(document)).expect("catalog document is serializable");
    |         ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods
    = note: `-D clippy::disallowed-methods` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::disallowed_methods)]`

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:344:5
    |
344 |     serde_json::to_string(&value).expect("structure is serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:568:5
    |
568 |     serde_json::to_string(value).expect("strings are serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: could not compile `kiana-ai` (build script) due to 3 previous errors
warning: build failed, waiting for other jobs to finish...
```

### 4. `cargo nextest run -p kiana-ai --test upstream_gateway --test stream --test anthropic_prefix_cache_breakpoints --test-threads 4`

通过。网关测试 9/9，Anthropic 缓存断点测试 6/6，`stream` 的 48 项实时 API 测试按既有 `#[ignore]` 跳过。

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Finished `test` profile [unoptimized] target(s) in 16.77s
────────────
 Nextest run ID b143df9a-7dd9-4deb-935e-209a3b32c782 with nextest profile: default
    Starting 15 tests across 3 binaries (48 tests skipped)
        PASS [   0.017s] ( 1/15) kiana-ai::anthropic_prefix_cache_breakpoints keeps_one_marker_for_single_and_short_conversations
        PASS [   0.019s] ( 2/15) kiana-ai::anthropic_prefix_cache_breakpoints keeps_the_previous_user_text_anchor_as_more_rounds_arrive
        PASS [   0.020s] ( 3/15) kiana-ai::anthropic_prefix_cache_breakpoints keeps_the_previous_tool_result_anchor_as_more_rounds_arrive
        PASS [   0.029s] ( 4/15) kiana-ai::anthropic_prefix_cache_breakpoints budgets_all_request_breakpoints_and_propagates_retention
        PASS [   0.009s] ( 5/15) kiana-ai::upstream_gateway chat_request_uses_kiana_json_and_keeps_transport_values_out_of_debug
        PASS [   0.015s] ( 6/15) kiana-ai::anthropic_prefix_cache_breakpoints leaves_an_assistant_tail_without_message_markers
        PASS [   0.014s] ( 7/15) kiana-ai::anthropic_prefix_cache_breakpoints validates_the_breakpoint_budget_after_a_payload_override
        PASS [   0.008s] ( 8/15) kiana-ai::upstream_gateway configured_failover_statuses_only_open_cooldown_for_retryable_failures
        PASS [   0.008s] ( 9/15) kiana-ai::upstream_gateway cooldown_handles_out_of_order_reports_and_the_clock_limit
        PASS [   0.011s] (10/15) kiana-ai::upstream_gateway endpoint_allows_https_and_only_explicit_http_development_hosts
        PASS [   0.011s] (11/15) kiana-ai::upstream_gateway credentials_are_validated_and_redacted_in_debug_and_display
        PASS [   0.009s] (12/15) kiana-ai::upstream_gateway gateway_paths_match_the_protocols
        PASS [   0.009s] (13/15) kiana-ai::upstream_gateway malformed_and_rejected_quota_responses_return_sanitized_errors
        PASS [   0.011s] (14/15) kiana-ai::upstream_gateway new_api_quota_normalizes_available_usage_and_unlimited
        PASS [   0.011s] (15/15) kiana-ai::upstream_gateway sub2api_quota_accepts_normalized_and_native_usage_shapes
────────────
     Summary [   0.056s] 15 tests run: 15 passed, 48 skipped
```

### 5. `cargo nextest run -p kiana-ai --lib validation --test-threads 4`

通过。过滤器匹配的 4 项全过，其中 2 项来自拆分后的 `validation/tests.rs`。

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Finished `test` profile [unoptimized] target(s) in 42.59s
────────────
 Nextest run ID 1f6c199c-da53-4798-95a1-38d6510c4bfd with nextest profile: default
    Starting 4 tests across 1 binary (558 tests skipped)
        PASS [   0.010s] (1/4) kiana-ai api::openai_codex_responses::tests::retry_delay_validation_message
        PASS [   0.011s] (2/4) kiana-ai auth::oauth::openai_chatgpt::tests::callback_validation_messages_match
        PASS [   0.011s] (3/4) kiana-ai utils::validation::tests::failed_nested_validation_retains_the_child_evaluation_frame
        PASS [   0.011s] (4/4) kiana-ai utils::validation::tests::detached_schema_diagnostics_resolve_escaped_pointer_against_root
────────────
     Summary [   0.013s] 4 tests run: 4 passed, 558 skipped
```

### 6. `python3 scripts/check_wasm_portability.py --strict-all`

通过。7 项均为 `PASS`。

退出码 `0`。

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[PASS] kiana-ai (enforced, blockers=0)
[PASS] kiana-agent-core (enforced, blockers=0)
[PASS] kiana-compaction (enforced, blockers=0)
[PASS] kiana-session-core (enforced, blockers=0)
[PASS] kiana-sdk (enforced, blockers=0)
WASM portability checks: PASS (strict-all)
```

### 7. `python3 scripts/check_architecture.py --check-ratchet --check-serde --check-dag`

整仓检查失败。Ratchet 通过。DAG 剩余 `kiana-evals` 的 1 处违规，serde 剩余 `kiana-interactive` 的 2 处违规。`stream.rs` 已从违规输出消失。

退出码 `1`。

```text
[PASS] ratchet (scanned_files=1472, baseline_entries=539, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] dag
  crates/kiana-evals/src/report.rs:82: format_js_number must be defined only in crates/kiana-json/src/js_num.rs
[FAIL] serde (scanned_files=1472)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/3)
```

### 8. `git diff Cargo.lock`

命令退出码为 0，输出含实施前已有的 16 行新增，故任务文档中的空输出条件未达成。原始 diff 与实施前保存的输出逐字节一致，锁文件本身也与实施前副本一致。下方是原始 diff 开头，完整输出保存在 `lock.log`。

退出码 `0`。

```text
diff --git a/Cargo.lock b/Cargo.lock
index 998212c..d312064 100644
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -2546,6 +2546,7 @@ dependencies = [
  "dirs",
  "futures",
  "globset",
+ "hex",
  "indexmap",
  "insta",
```

锁文件的 SHA-256 为 `823de8e46dd4f5709c0932c936f72a78a644432e396019def96236b6ca609305`。

## 补充验收

### Windows 交叉检查

`cargo check -p kiana-ai --all-targets --target x86_64-pc-windows-msvc` 退出码 `101`。Rust 的 Windows 目标已安装，本机缺少可用的 MSVC C 交叉工具链。`zstd-sys` 和 `aws-lc-sys` 的构建脚本调用宿主 GNU C 工具后失败，未能验证该目标上的 `kiana-ai`。

```text
warning: zstd-sys@2.1.2+zstd.1.5.7: GNU compiler is not supported for this target
error: failed to run custom build command for `zstd-sys v2.1.2+zstd.1.5.7`
error: failed to run custom build command for `aws-lc-sys v0.46.0`
```

### 既有 validation 集成测试

`cargo nextest run -p kiana-ai --test validation --test-threads 4` 退出码 `0`，26 项全部通过。

```text
────────────
     Summary [   0.280s] 26 tests run: 26 passed, 0 skipped
```

### Clippy 补充诊断与代码范围

`cargo clippy -p kiana-ai --lib --tests` 退出码 `0`，本次新增和修改的 Rust 源文件无诊断。此命令保留仓库默认的 lint 设置，严格检查的退出码见上方。`git diff --check -- crates/kiana-ai` 退出码 `0`。

完整原始日志、行数检查和拆分对照记录位于 `/data/w5-s1-acceptance.u0IsnQ/`。
