# WP06-S3 结果报告

## 1. 改动摘要

基线为 `7127db2bf9d9861d20ad78936e040280285f57a1`（WP06-S2）。

| 文件 | 改动 |
| --- | --- |
| `crates/kiana-hooks/src/config.rs` | 为 `HookHandlerConfig` 增加 `if_condition()`、`once()` 与 `status_message()`。HTTP 访问器返回缺省值。 |
| `crates/kiana-hooks/src/if_condition.rs` | 增加带根匹配入口。Bash 和 PowerShell 的 `:*` 规则要求单条简单命令。Edit 和 Write 使用路径 glob，优先读取 `file_path`，缺省时读取 `path`。其它工具的内容条件返回 `false`。新增两项单测。 |
| `crates/kiana-hooks/src/runner.rs` | 按事件、组级 matcher 与 `if` 过滤注册项，沿用来源优先级和同来源声明顺序。事件循环结束后统一记录本轮返回 `Success` 或 `AsyncStarted` 的 `once` 索引。同步运行记录与异步启动、完成审计均携带状态文案。 |
| `crates/kiana-hooks/src/audit.rs` | 为 `HookAuditRecord` 增加 `status_message`。 |
| `crates/kiana-hooks/tests/hooks_if.rs` | 新增 6 项 AC19 用例。 |
| `crates/kiana-hooks/tests/hooks_once.rs` | 新增 3 项 AC20 用例及 1 项 `statusMessage` 数据通路用例。 |
| `docs/plans/slices/WP06-S3_result.md` | 记录本切片的验收和验证结果。 |

## 2. AC19、AC20 与 `statusMessage` 对照

| 验收项 | 用例 | 结论 |
| --- | --- | --- |
| AC19 | `if_bash_git_commit_matches_only_commit` | 通过。匹配 `git commit` 和带参数的提交命令，拒绝其它命令、相似前缀及复合命令。 |
| AC19 | `if_and_matcher_are_anded` | 通过。分别验证只有组级 matcher 命中、只有 `if` 命中时均跳过 hook。 |
| AC19 | `if_edit_path_glob` | 通过。覆盖嵌套目录、相对路径、`file_path` 和 `path`，并验证规则外路径及缺失路径。 |
| AC19 | `if_tool_name_only` | 通过。仅指定的 MCP 工具触发 hook。 |
| AC19 | `if_absent_matches_all` | 通过。Read、Write 和 Bash 均触发无 `if` 的 hook。 |
| AC19 | `unknown_tool_content_condition_is_false` | 通过。未知工具条件报解析错误。缺失路径、工具名不符和 Read 内容条件均跳过匹配。 |
| AC20 | `once_success_removes_hook` | 通过。首次运行成功，第二次跳过，注册数仍为 1。 |
| AC20 | `once_failure_keeps_hook` | 通过。退出码 2 在两次运行中均得到 `Blocked`。 |
| AC20 | `once_is_not_persisted` | 通过。已消费的 hook 在从同一配置新建的 runner 中可再次运行。 |
| `statusMessage` | `status_message_reaches_run_and_audit_records` | 通过。配置文案和缺省值均传到运行记录与审计记录。 |

## 3. 验证命令与结果

Cargo 使用 `RUSTC_WRAPPER=`、`CARGO_TARGET_DIR=/data/cargo-target` 和 `CARGO_NET_OFFLINE=true`。测试使用临时 `KIANA_CODING_AGENT_DIR`，快照更新关闭。

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `cargo check -p kiana-hooks` | 101 → 0 | 首次输出 ``error[E0603]: module `shell` is private``。改用 crate 根的公开导出后重试成功，输出 ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.61s``。 |
| `cargo nextest run -p kiana-hooks -E 'binary(hooks_if)'` | 0 | `Summary [   0.060s] 6 tests run: 6 passed, 0 skipped` |
| `cargo nextest run -p kiana-hooks -E 'binary(hooks_once)'` | 0 | `Summary [   0.070s] 4 tests run: 4 passed, 0 skipped` |
| `cargo nextest run -p kiana-hooks` | 100 | `Summary [   1.111s] 95 tests run: 88 passed, 7 failed, 0 skipped` |
| `cargo check -p kiana-session -p kiana-interactive -p kiana-coding-agent` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 30.54s`` |
| `cargo nextest run -p kiana-config -p kiana-session` | 100 | `Summary [ 186.890s] 1988 tests run: 1960 passed (1 slow), 28 failed, 6 skipped` |
| `cargo test --doc -p kiana-hooks` | 0 | `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| `cargo clippy -p kiana-hooks --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 35.03s`` |
| `cargo clippy -p kiana-hooks` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 36.95s``。依赖 crate 有 lint 警告。 |
| `cargo fmt --check -p kiana-hooks` | 0 | 输出为空。 |
| `git status --short` | 0 | 共 70 条工作树状态。本切片的 7 条见下方。 |
| `git diff --stat` | 0 | `14 files changed, 397 insertions(+), 103 deletions(-)`，含 10 项既有文档改动。三个新文件由 `git status --short` 列出。 |
| `git diff Cargo.lock` | 0 | 输出为空，见第 4 节。 |
| `git diff --check` | 0 | 输出为空。 |

hooks 全量通过的 88 项包含 35 项单测、23 项 `hooks_integration`、3 项 `hooks_event_matrix`、6 项 `hooks_input_v2`、11 项 `hooks_config_v2` 和 10 项本切片集成测试。7 项失败均在 `http_hooks` 测试二进制中，沙箱拒绝绑定 mock 端口，与 S2 同样情况。[WP06-S2 结果报告](WP06-S2_result.md)

```text
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
```

- `cross_origin_redirect_strips_all_configured_headers`
- `http_hook_timeout_is_reported_and_does_not_block`
- `loopback_http_hook_is_allowed_and_json_output_applies`
- `non_success_status_is_a_warning_only`
- `plain_text_http_body_is_rejected`
- `redirect_to_cloud_metadata_is_rejected`
- `url_allowlist_blocks_non_matching_hosts`

下游回归的 28 个失败标识与 S1 逐项相同，S2 报告记录的是同一集合。`kiana-config` 的 21 项均产生了前述 mock 端口绑定错误。`kiana-session` 的 `hooks_wiring` 用例全部通过。慢用例 `concurrent_setters_are_never_dropped_from_the_write_queue` 在 177.332 秒时通过。[WP06-S1 结果报告](WP06-S1_result.md) [WP06-S2 结果报告](WP06-S2_result.md)

```text
kiana-config::model_catalog_protocol::negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api
kiana-config::radius::does_not_fetch_or_make_radius_models_available_without_configured_auth
kiana-config::radius::does_not_refresh_catalogs_over_the_network_by_default
kiana-config::radius::fetches_and_stores_the_catalog_for_configured_radius_auth
kiana-config::radius::supports_custom_radius_gateways_from_models_json
kiana-config::remote_catalog_provider::applies_catalog_with_us_slash_date_last_modified
kiana-config::remote_catalog_provider::applies_catalog_with_utc_and_colon_offset_last_modified
kiana-config::remote_catalog_provider::applies_catalog_with_zoneless_last_modified_as_local_time
kiana-config::remote_catalog_provider::drops_a_stale_etag_when_the_overlay_becomes_unavailable
kiana-config::remote_catalog_provider::empty_etag_is_not_forwarded
kiana-config::remote_catalog_provider::keeps_partial_catalog_entries_in_the_overlay_and_store
kiana-config::remote_catalog_provider::keeps_the_etag_and_overlay_after_a_transient_failure
kiana-config::remote_catalog_provider::keeps_the_saved_list_and_saves_nothing_when_personalization_fails
kiana-config::remote_catalog_provider::newer_request_bypasses_a_stalled_older_request_without_stale_publication
kiana-config::remote_catalog_provider::overlays_image_and_classifier_models_and_drops_unknown_types
kiana-config::remote_catalog_provider::parses_date_only_and_zoneless_last_modified
kiana-config::remote_catalog_provider::parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl
kiana-config::remote_catalog_provider::prefers_the_newer_of_generated_and_remote_catalogs
kiana-config::remote_catalog_provider::restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty
kiana-config::remote_catalog_provider::revalidates_with_etag_and_keeps_the_overlay_on_304
kiana-config::remote_catalog_provider::treats_unimplemented_routes_as_an_unavailable_overlay
```

| `kiana-session` 失败用例 | 关键输出 |
| --- | --- |
| `agent_session_bash_persistence::executes_bash_commands_and_records_the_result` | `assertion failed: result.output.contains("hello")` |
| `continuity_wiring::bash_background_returns_task_id_and_delivers_terminal_notification` | `Command exited with code 1`，任务状态为 `failed`，期望 `completed`。 |
| `porting_e2e::workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable` | `the shell must report why the write failed` |
| `sdk_session_manager::derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted` | `canonical pwd: Os { code: 2, kind: NotFound, message: "No such file or directory" }` |
| `sdk_session_manager::exposes_current_session_state_to_the_builtin_bash_tool` | `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted` |
| `security_baseline::default_shell_runs_in_the_workspace_sandbox` | `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted` |
| `telemetry_wiring::flush_exports_traces_logs_and_metrics` | `bind collector: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }` |

`git status --short` 的本切片条目如下。既有验收测试和依赖清单与 HEAD 一致，`crates/` 下无 `.snap.new`。

```text
 M crates/kiana-hooks/src/audit.rs
 M crates/kiana-hooks/src/config.rs
 M crates/kiana-hooks/src/if_condition.rs
 M crates/kiana-hooks/src/runner.rs
?? crates/kiana-hooks/tests/hooks_if.rs
?? crates/kiana-hooks/tests/hooks_once.rs
?? docs/plans/slices/WP06-S3_result.md
```

## 4. `git diff Cargo.lock` 实际内容

```diff
```

实测输出长度为 0 字节。

## 5. 遗留与风险

- HTTP 及下游环境相关失败仍需在允许绑定本地测试端口和运行 Bubblewrap 的环境复核，详见第 3 节。
- `once` 按审计结果枚举消费。`Warning` 结果保留 hook。若命令退出码为 0，记录带有警告文本且审计结果仍为 `Success`，则该 hook 会被消费。
- `AsyncStarted` 对应后台任务派发。若后台进程随后启动失败、超时或以退出码 2 结束，完成审计记录对应结果，已消费索引仍保留。
- 重叠的事件调用可能读取同一份轮前消费状态，各自执行一次相同的 hook。每个事件内部仍串行执行并在轮末提交消费索引。
- HookStarted/HookFinished 会话事件留到 S4，Prompt 执行留到 S9。

## 6. 与任务书不一致之处

- `kiana_permissions::shell` 是私有模块，代码通过 crate 根导入 `ShellAnalysis` 与 `ShellKind`。
- 为落实无根入口的契约，`IfCondition::matches` 对 Edit 和 Write 内容条件提前返回 `false`，包括 `//` 主机绝对路径规则。带根入口仍支持 `//` 规则。
- 任务书提到的 7 项 HTTP 用例实际位于 `tests/http_hooks.rs`。环境限制及相关验证输出见第 3 节。
