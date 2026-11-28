# WP06-S2 结果报告

## 1. 改动摘要

基线为 `f18f38683cb237fbc8a0d4bbaf0c8013d43f14b3`（WP06-S1）。

| 文件 | 改动 |
| --- | --- |
| `crates/kiana-hooks/src/config.rs` | command 新增 `if_condition`、`once`、`status_message`、`async_rewake`，并解析 Prompt handler。宽松入口逐条诊断并跳过非法项，严格入口返回首个配置错误。超时在转换为 `Duration` 前校验秒数上限。 |
| `crates/kiana-hooks/src/error.rs` | 新增 `HookConfigError`，携带完整字段路径、稳定代码和英文消息。 |
| `crates/kiana-hooks/src/if_condition.rs` | 解析工具名与内容，处理括号转义和工具别名，实现 Bash／PowerShell 前缀与通配匹配。三项内存单测覆盖转义、通配和 PowerShell 命令输入。 |
| `crates/kiana-hooks/src/prompt.rs` | 定义 `PromptHookConfig` 和 30 秒默认超时。 |
| `crates/kiana-hooks/src/runner.rs` | 未受信来源的诊断使用 `hook_config_untrusted_source`，保留原消息。Prompt 分支追加一条跳过警告。 |
| `crates/kiana-hooks/src/lib.rs` | 接入配置模块和公开类型，补充 v2 配置文档。 |
| `crates/kiana-hooks/Cargo.toml` | 添加工作区 `kiana-permissions` 依赖，为 S3 预留。 |
| `Cargo.lock` | 在 `kiana-hooks` 的依赖列表增加 `kiana-permissions` 一行。 |
| `crates/kiana-hooks/tests/hooks_config_v2.rs` | 新增 8 个验收用例与 3 个补充用例，覆盖内存配置解析、注册与条件匹配。 |
| `docs/plans/slices/WP06-S2_result.md` | 记录验收、验证结果和遗留事项。 |

## 2. AC06、AC07、AC08 对照

| 验收项 | 用例 | 结论 |
| --- | --- | --- |
| AC06 | `valid_if_compiles` | 通过。Bash 名称归一化，`git commit:*` 匹配完整命令和带参数命令，拒绝 `git commitx`。 |
| AC06 | `invalid_if_is_disabled_with_diagnostic` | 通过。无效 `if` 产生 1 条带代码、路径和事件的诊断。注册表只收到有效 handler。 |
| AC06 | `if_on_unsupported_event_is_diagnostic` | 通过。`SessionStart` 的 `if` 产生 1 条 `hook_config_invalid_if` 诊断，注册表为空。 |
| AC07 | `once_status_message_async_rewake_parse` | 通过。字段默认值正确，`asyncRewake: true` 隐含 `is_async = true`。 |
| AC07 | `wrong_types_are_typed_errors_with_field_path` | 通过。三个字段类型错误均给出同一严格错误与宽松诊断代码和路径，错误显示包含完整路径。 |
| AC08 | `prompt_handler_requires_prompt` | 通过。读取模板及默认值，拒绝缺失、空、纯空白和非字符串模板。 |
| AC08 | `prompt_handler_timeout_bounds` | 通过。拒绝非数字及越界超时，包括 `1e100`，接受 60 秒和 500 毫秒。 |
| AC08 | `prompt_handler_model_optional` | 通过。支持缺省和字符串 `model`，拒绝数字并定位到 `model` 字段。 |
| 补充 | `http_if_is_ignored` | 通过。HTTP 忽略 `if`、`once`、`statusMessage`，共 0 条诊断。 |
| 补充 | `strict_and_lenient_agree_on_valid_config` | 通过。混合配置的两个入口给出相同的事件与组计数。 |
| 补充 | `if_condition_parsing_table` | 通过。覆盖大小写、别名、MCP 名称、转义、通配及具体解析错误。 |

## 3. 验证命令与结果

环境使用 `RUSTC_WRAPPER=`、`CARGO_TARGET_DIR=/data/cargo-target` 和 `CARGO_NET_OFFLINE=true`。nextest 使用临时 agent 目录与 `INSTA_UPDATE=no`。S2 新用例只操作内存数据。全量回归按任务书运行既有测试，其中 HTTP 用例会绑定本地 mock server 端口，shell 用例会启动子进程。

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `cargo check -p kiana-hooks` | 101 → 0 | 首次检查在解析改动尚未合齐时提前启动，输出 ``cannot find function `parse_group_at` in this scope``。合齐后重试输出 ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.41s``。 |
| `cargo nextest run -p kiana-hooks -E 'binary(hooks_config_v2)'` | 0 | `Summary [   0.011s] 11 tests run: 11 passed, 0 skipped` |
| `cargo nextest run -p kiana-hooks` | 100 | `Summary [   1.106s] 83 tests run: 76 passed, 7 failed, 0 skipped`。重试 `Summary [   1.115s] 83 tests run: 76 passed, 7 failed, 0 skipped`。 |
| `cargo check -p kiana-session -p kiana-interactive -p kiana-coding-agent` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 39.58s`` |
| `cargo nextest run -p kiana-config -p kiana-session` | 100 | `Summary [ 195.688s] 1988 tests run: 1960 passed (1 slow), 28 failed, 6 skipped` |
| `cargo test --doc -p kiana-hooks` | 0 | `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| `cargo clippy -p kiana-hooks -- -D warnings` | 101 | 首次及重试均被 `kiana-telemetry` 的 4 个 `doc_lazy_continuation` 错误和 `kiana-tui` 的 1 个 `type_complexity` 错误阻断。 |
| `cargo fmt --check -p kiana-hooks` | 0 | 开工和改动后均无输出。 |
| `git status --short` | 0 | 共 70 项，含 60 项既有工作树状态和下列 10 项切片改动。 |
| `git diff --stat` | 0 | `16 files changed, 559 insertions(+), 153 deletions(-)`，含 10 项既有文档改动。4 项未跟踪的新文件由 `git status --short` 列出。 |
| `git diff Cargo.lock` | 0 | 第 4 节为完整输出。 |

全量 hooks 的 6 个既有配置单测、23 个 `hooks_integration`、3 个 `hooks_event_matrix`、6 个 `hooks_input_v2` 与 11 个 `hooks_config_v2` 用例全部通过。7 个 `http_hooks` 用例在两轮均因沙箱拒绝绑定端口失败，错误一致。

```text
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
```

失败用例为 `cross_origin_redirect_strips_all_configured_headers`、`http_hook_timeout_is_reported_and_does_not_block`、`loopback_http_hook_is_allowed_and_json_output_applies`、`non_success_status_is_a_warning_only`、`plain_text_http_body_is_rejected`、`redirect_to_cloud_metadata_is_rejected` 和 `url_allowlist_blocks_non_matching_hosts`。

下游全量回归的 28 个失败标识与 S1 的集合一致，因此执行了一轮。`kiana-config` 的 21 项均为 mock server 端口绑定失败，分布为 `model_catalog_protocol` 1 项、`radius` 4 项、`remote_catalog_provider` 16 项。`kiana-session` 的 7 项涉及遥测端口绑定、Bubblewrap 启动以及关联的 shell 输出断言。[WP06-S1 结果报告](WP06-S1_result.md)

```text
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
bind collector: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
assertion failed: result.output.contains("hello")
canonical pwd: Os { code: 2, kind: NotFound, message: "No such file or directory" }
error: test run failed
```

`kiana-session` 的失败用例如下。

- `agent_session_bash_persistence::executes_bash_commands_and_records_the_result`
- `continuity_wiring::bash_background_returns_task_id_and_delivers_terminal_notification`
- `porting_e2e::workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable`
- `sdk_session_manager::derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted`
- `sdk_session_manager::exposes_current_session_state_to_the_builtin_bash_tool`
- `security_baseline::default_shell_runs_in_the_workspace_sandbox`
- `telemetry_wiring::flush_exports_traces_logs_and_metrics`

严格 Clippy 两轮均在检查 `kiana-hooks` 前因依赖 crate 的既有 lint 终止，关键输出如下。`doc_lazy_continuation` 分别位于 `timsort.rs` 第 516 至 519 行。

```text
error: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:516:5
error: could not compile `kiana-telemetry` (lib) due to 4 previous errors
error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/tui.rs:957:36
error: could not compile `kiana-tui` (lib) due to 1 previous error
```

`git status --short` 的 S2 条目如下。`git diff --check` 通过。既有配置测试逐字匹配 HEAD，快照树中无 `.snap.new`。

```text
 M Cargo.lock
 M crates/kiana-hooks/Cargo.toml
 M crates/kiana-hooks/src/config.rs
 M crates/kiana-hooks/src/error.rs
 M crates/kiana-hooks/src/lib.rs
 M crates/kiana-hooks/src/runner.rs
?? crates/kiana-hooks/src/if_condition.rs
?? crates/kiana-hooks/src/prompt.rs
?? crates/kiana-hooks/tests/hooks_config_v2.rs
?? docs/plans/slices/WP06-S2_result.md
```

## 4. `git diff Cargo.lock` 实际内容

```diff
diff --git a/Cargo.lock b/Cargo.lock
index 071c0ca..4eee7d4 100644
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -2966,6 +2966,7 @@ version = "0.1.0"
 dependencies = [
  "insta",
  "kiana-json",
+ "kiana-permissions",
  "libc",
  "regex",
  "reqwest",
```

`git diff --numstat -- Cargo.lock` 输出 `1  0  Cargo.lock`，只有一条依赖边。

## 5. 遗留与风险

- `if` 的完整工具匹配表、runner 条件过滤和 `once` 生命周期留给 S3。状态展示与异步唤醒由后续切片接入。Prompt 执行留给 S9。
- `normalize_tool_name` 在 `if_condition` 内声明为 `pub`，crate 根的导出按任务书第 6 节列表实现。
- 完整回归需要允许绑定本地测试端口和运行 Bubblewrap 的环境。
- `kiana-permissions` 依赖边进入严格 Clippy 的检查范围后，传递依赖的现存 lint 阻断了本 crate 的静态检查。相关位置见第 3 节。

## 6. 与任务书不一致之处

实现和文件改动范围按任务书交付。未通过的验证项及其输出见第 3 节。
