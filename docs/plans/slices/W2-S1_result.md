# W2-S1 实施与验收结果

## 实施结果

- `registry.rs:401` 改用 `kiana_json::js_string::js_quote(&key)` 为 section key 加引号。运行仓库 Phase 0 检查器并将范围限制在 `crates/kiana-durable/src/`，共扫描 102 个 Rust 文件，生产代码中 `serde_json::to_string` 和 `serde_json::to_string_pretty` 的违规数为 0。任务书指定的文本搜索命中 7 行，其中 3 处为测试调用，4 行为注释。
- 将 6,209 行的 `harness/scheduler.rs` 拆成 `harness/scheduler/` 下的 18 个文件。原有 23 个公开及 crate 内根路径的可见性保持一致。入口保留原有调度器文档，各文件增加两行简体中文职责说明。新增内容为模块声明、导入和重导出、模块文档以及跨子模块引用所需的可见性和签名排版。原有函数体逐字节保留。
- `kiana-durable` 及根目录的 214 个非本切片拥有的文件在拆分前后通过 SHA-256 核对，包括已有本地改动的生产文件、测试、Cargo 清单和锁文件。Git 操作均为只读。

## 验收结论

任务书指定的 7 条命令均已执行。全目标编译通过，Nextest 涵盖 5 个测试二进制，235 项全部通过，跳过 0 项。Rustfmt 差异数为 0，另直接执行未加管道的 `rustfmt --check` 确认退出码为 0。

严格 Clippy 将两个范围外文件中的 7 条已有文档缩进警告作为错误报告。核对确认 `harness/telemetry.rs` 和 `tools/edit.rs` 与 Git 基线一致。任务书指定的普通 Clippy 回退通过，本切片改动产生 0 条警告。共享盘恢复空间后，Nextest 和 Clippy 使用任务书的原配置完成重跑。

## 子模块行数

以下为 `wc -l` 实测行数，包含文件头文档及导入。所有文件均在 600 行以内，最长为 `runtime.rs`。此次拆分没有引入新函数。

| 文件 | 行数 | 职责 |
| --- | ---: | --- |
| `api.rs` | 199 | 宿主回调、调用绑定、构造参数及公开结果 |
| `availability.rs` | 522 | 停泊、阻塞、唤醒及调度快照 |
| `control.rs` | 298 | 任务及会话取消、任务结算等待 |
| `definitions.rs` | 383 | 任务定义擦除、匹配和迁移 |
| `errors.rs` | 69 | 调用结束错误和宿主 panic 转换 |
| `invocation.rs` | 185 | 预留调用的创建、启动及结束 |
| `lifecycle.rs` | 286 | 打开、恢复和关闭调度器 |
| `mod.rs` | 575 | 模块入口、公开路径、共享状态及依赖 |
| `observe.rs` | 367 | 提交观察、空闲结算及上下文过期 |
| `ownership.rs` | 545 | 所有权索引的载入、维护及回收 |
| `phase.rs` | 530 | 阶段执行、取消处理器及遥测 |
| `reconcile.rs` | 304 | 级联取消、快速失败及终态结算 |
| `records.rs` | 256 | 记录类型、状态转换及字段提取 |
| `reserve.rs` | 395 | 调度请求和任务预留 |
| `runtime.rs` | 599 | 阶段处理器使用的任务运行时 |
| `runtime_resources.rs` | 300 | 事务门控、文档访问及扩展钩子 |
| `transition.rs` | 386 | 状态提交和等待依赖校验 |
| `traversal.rs` | 423 | 所有权遍历及事务内暂存记录 |
| 合计 | 6,622 | |

## 已有本地改动保留核对

拆分前先执行 `git diff -- crates/kiana-durable/src/harness/scheduler.rs`，确认相对 Git 基线已有 21 行新增和 4 行删除。以当时磁盘上的文件为搬移输入，其 SHA-256 为 `5436bdf5f2da15889526fb8061908941d3a4194669123b4985b97a592f48576f`。

| 原有修复 | 拆分后的核对位置 |
| --- | --- |
| 为每次 phase handler 建立单独的 `phase_active` 标志，引入 `PhaseGuard`，并在下一次 step 决策前显式释放 guard | `phase.rs` 的 `TaskScheduler::run` |
| 初始化运行时的阶段标志，访问运行时前检查调用及阶段状态，`TaskRuntime::owned` 返回运行时克隆 | `runtime.rs` 的 `SchedulerRuntime::new`、`ensure_live` 和 `TaskRuntime::owned` |
| 事务入队前检查阶段状态，将标志传给适配器，事务执行时再次检查 | `runtime_resources.rs` 的 `SchedulerRuntime::gated` 和 `GatedChange::run` |

独立核对确认 212 处函数体逐字节相同、230 项声明和 894 行原有注释全部保留，23 个根模块公开及 crate 内路径的可见性一致。另逐项核对 255 组文档注释和属性，确认其所属声明及相对顺序一致。函数签名仅加入必要的 `pub(super)` 并按格式要求换行。拆分前后的三处阶段有效性检查数量一致。

## 验收命令原始输出

Cargo 命令使用任务书指定的增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 扫描 Serde 调用

```bash
rg -n "serde_json::to_string" crates/kiana-durable/src/ || echo "CLEAN: zero hits"
```

命令退出码为 `0`。

```text
crates/kiana-durable/src/types.rs:378:/// `serde_json::to_string` 的数字格式与 JS 不同（例如 `1e21`），所以 storage 后端与任何
crates/kiana-durable/src/types.rs:379:/// 落盘/上线路径必须走这个函数，而不是直接 `serde_json::to_string`。
crates/kiana-durable/src/types.rs:2942:    /// 用 `kiana_json::js_object::stringify` 而非 `serde_json::to_string`，数字格式才与
crates/kiana-durable/src/harness/prompt.rs:1039:            serde_json::to_string(&persisted).unwrap(),
crates/kiana-durable/src/harness/inbox.rs:838:        let json = serde_json::to_string(&item).unwrap();
crates/kiana-durable/src/harness/inbox.rs:848:        let json = serde_json::to_string(&item).unwrap();
crates/kiana-durable/src/harness/events.rs:262:/// `serde_json::to_string` 还是先 `to_value`，都得到同一份文本。
```

### 2. 统计子模块行数

```bash
wc -l crates/kiana-durable/src/harness/scheduler/*.rs
```

命令退出码为 `0`。

```text
   199 crates/kiana-durable/src/harness/scheduler/api.rs
   522 crates/kiana-durable/src/harness/scheduler/availability.rs
   298 crates/kiana-durable/src/harness/scheduler/control.rs
   383 crates/kiana-durable/src/harness/scheduler/definitions.rs
    69 crates/kiana-durable/src/harness/scheduler/errors.rs
   185 crates/kiana-durable/src/harness/scheduler/invocation.rs
   286 crates/kiana-durable/src/harness/scheduler/lifecycle.rs
   575 crates/kiana-durable/src/harness/scheduler/mod.rs
   367 crates/kiana-durable/src/harness/scheduler/observe.rs
   545 crates/kiana-durable/src/harness/scheduler/ownership.rs
   530 crates/kiana-durable/src/harness/scheduler/phase.rs
   304 crates/kiana-durable/src/harness/scheduler/reconcile.rs
   256 crates/kiana-durable/src/harness/scheduler/records.rs
   395 crates/kiana-durable/src/harness/scheduler/reserve.rs
   599 crates/kiana-durable/src/harness/scheduler/runtime.rs
   300 crates/kiana-durable/src/harness/scheduler/runtime_resources.rs
   386 crates/kiana-durable/src/harness/scheduler/transition.rs
   423 crates/kiana-durable/src/harness/scheduler/traversal.rs
  6622 总计
```

### 3. 编译全部目标

```bash
cargo check -p kiana-durable --all-targets
```

命令退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 57s
```

### 4. 检查 Clippy 警告

```bash
cargo clippy -p kiana-durable --no-deps -- -D warnings || cargo clippy -p kiana-durable --no-deps
```

命令退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
error: doc list item without indentation
  --> crates/kiana-durable/src/harness/telemetry.rs:18:5
   |
18 | //! 因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `-D clippy::doc-lazy-continuation` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::doc_lazy_continuation)]`
help: indent this line
   |
18 | //!   因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ++

error: doc list item without indentation
  --> crates/kiana-durable/src/harness/telemetry.rs:19:5
   |
19 | //! crate 的运行时被校验发现。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
19 | //!   crate 的运行时被校验发现。
   |     ++

error: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:22:5
   |
22 | //!    写入之前，磁盘内容保持不变。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items
   = note: `-D clippy::doc-overindented-list-items` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::doc_overindented_list_items)]`

error: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:24:5
   |
24 | //!    `Operation aborted`。`tests/tools.rs` 的
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

error: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:25:5
   |
25 | //!    `keeps_the_mutation_queue_locked_until_an_aborted_edit_write_settles` 依赖该行为，
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

error: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:26:5
   |
26 | //!    也依赖队列锁一直持有到写完成。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

error: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:33:5
   |
33 | //!    `firstChangedLine`。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

error: could not compile `kiana-durable` (lib) due to 7 previous errors
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
warning: doc list item without indentation
  --> crates/kiana-durable/src/harness/telemetry.rs:18:5
   |
18 | //! 因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
18 | //!   因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ++

warning: doc list item without indentation
  --> crates/kiana-durable/src/harness/telemetry.rs:19:5
   |
19 | //! crate 的运行时被校验发现。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
19 | //!   crate 的运行时被校验发现。
   |     ++

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:22:5
   |
22 | //!    写入之前，磁盘内容保持不变。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items
   = note: `#[warn(clippy::doc_overindented_list_items)]` on by default

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:24:5
   |
24 | //!    `Operation aborted`。`tests/tools.rs` 的
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:25:5
   |
25 | //!    `keeps_the_mutation_queue_locked_until_an_aborted_edit_write_settles` 依赖该行为，
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:26:5
   |
26 | //!    也依赖队列锁一直持有到写完成。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:33:5
   |
33 | //!    `firstChangedLine`。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: `kiana-durable` (lib) generated 7 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 13.43s
```

### 5. 执行指定测试

```bash
cargo nextest run -p kiana-durable --lib --test harness_lifecycle --test harness_events --test harness_conversations --test harness_task_graph --test-threads 4
```

命令退出码为 `0`。

```text
    Blocking waiting for file lock on artifact directory
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `test` profile [unoptimized] target(s) in 5m 26s
────────────
 Nextest run ID ec033001-c809-4995-ac69-28d42989ba90 with nextest profile: default
    Starting 235 tests across 5 binaries
        PASS [   0.011s] (  1/235) kiana-durable env::line_scan::tests::empty_selection_past_the_end
        PASS [   0.011s] (  2/235) kiana-durable env::decode::tests::starts_with_bom_checks_three_bytes
        PASS [   0.011s] (  3/235) kiana-durable env::decode::tests::drops_a_leading_bom_once
        PASS [   0.012s] (  4/235) kiana-durable env::decode::tests::stream_decoder_keeps_non_leading_bom
        PASS [   0.023s] (  5/235) kiana-durable env::line_scan::tests::rejects_invalid_ranges
        PASS [   0.028s] (  6/235) kiana-durable env::line_scan::tests::skips_a_leading_bom
        PASS [   0.029s] (  7/235) kiana-durable env::line_scan::tests::scans_simple_file
        PASS [   0.010s] (  8/235) kiana-durable env::node::node_tests::formats_io_errors_like_node
        PASS [   0.035s] (  9/235) kiana-durable env::node::node_tests::fails_rather_than_silently_losing_a_requested_spill
        PASS [   0.011s] ( 10/235) kiana-durable env::node::node_tests::formats_spawn_errors_like_node
        PASS [   0.015s] ( 11/235) kiana-durable env::node::node_tests::keeps_file_urls_that_node_rejects_as_relative_paths
        PASS [   0.011s] ( 12/235) kiana-durable env::node::node_tests::legacy_wsl_bash_paths_run_commands_over_stdin
        PASS [   0.014s] ( 13/235) kiana-durable env::node::node_tests::maps_a_flush_failure_like_node
        PASS [   0.012s] ( 14/235) kiana-durable env::node::node_tests::mkdtemp_appends_random_characters_to_the_joined_prefix
        PASS [   0.010s] ( 15/235) kiana-durable env::node::node_tests::mkdtemp_errors_report_the_candidate_path
        PASS [   0.010s] ( 16/235) kiana-durable env::node::node_tests::plain_bash_paths_use_the_argv_transport
        PASS [   0.010s] ( 17/235) kiana-durable env::node::node_tests::resolves_a_relative_cwd_against_the_process_cwd
        PASS [   0.010s] ( 18/235) kiana-durable env::node::node_tests::selects_command_transport_for_legacy_wsl_bash_paths
        PASS [   0.009s] ( 19/235) kiana-durable env::node::node_tests::tmpdir_follows_libuvs_environment_order
        PASS [   0.013s] ( 20/235) kiana-durable env::node_watch::tests::a_missing_native_watcher_switches_to_polling
        PASS [   0.009s] ( 21/235) kiana-durable env::node_watch::tests::only_create_modify_and_remove_events_match_fs_watch
        PASS [   0.011s] ( 22/235) kiana-durable env::node_watch::tests::flush_errors_use_node_messages_without_a_path_field
        PASS [   0.012s] ( 23/235) kiana-durable env::node_watch::tests::scan_errors_keep_the_failing_target_path
        PASS [   0.013s] ( 24/235) kiana-durable env::node_watch::tests::sorts_reported_paths_in_utf16_code_unit_order
        PASS [   0.011s] ( 25/235) kiana-durable env::path::posix::tests::basename_examples
        PASS [   0.010s] ( 26/235) kiana-durable env::path::posix::tests::dirname_examples
        PASS [   0.011s] ( 27/235) kiana-durable env::path::posix::tests::join_examples
        PASS [   0.014s] ( 28/235) kiana-durable env::path::posix::tests::is_absolute_examples
        PASS [   0.013s] ( 29/235) kiana-durable env::path::posix::tests::normalize_examples
        PASS [   0.014s] ( 30/235) kiana-durable env::path::win32::tests::basename_examples
        PASS [   0.054s] ( 31/235) kiana-durable env::node_watch::tests::the_driver_keeps_polling_after_the_native_watcher_is_dropped
        PASS [   0.011s] ( 32/235) kiana-durable env::path::win32::tests::dirname_examples
        PASS [   0.013s] ( 33/235) kiana-durable env::path::win32::tests::is_absolute_examples
        PASS [   0.011s] ( 34/235) kiana-durable env::path::win32::tests::join_examples
        PASS [   0.014s] ( 35/235) kiana-durable env::path::win32::tests::normalize_examples
        PASS [   0.010s] ( 36/235) kiana-durable env::path::win32::tests::relative_examples
        PASS [   0.011s] ( 37/235) kiana-durable harness::agent::tests::a_renaming_wrapper_is_reported_and_dropped
        PASS [   0.011s] ( 38/235) kiana-durable harness::agent::tests::a_wrapper_without_a_target_does_nothing
        PASS [   0.015s] ( 39/235) kiana-durable harness::agent::tests::a_throwing_wrapper_drops_its_target_and_reports_the_extension
        PASS [   0.010s] ( 40/235) kiana-durable harness::agent::tests::agent_hooks_follow_extension_order
        PASS [   0.011s] ( 41/235) kiana-durable harness::agent::tests::apply_change_sets_clears_and_ignores
        PASS [   0.010s] ( 42/235) kiana-durable harness::agent::tests::defaults_match_the_ts_constants
        PASS [   0.011s] ( 43/235) kiana-durable harness::agent::tests::extension_edits_keep_only_present_keys
        PASS [   0.101s] ( 44/235) kiana-durable env::path::golden::node_path_corpus
        PASS [   0.010s] ( 45/235) kiana-durable harness::agent::tests::instructions_are_appended_as_the_last_section
        PASS [   0.011s] ( 46/235) kiana-durable harness::agent::tests::model_tools_edit_loads_deferred_tools_in_add_order
        PASS [   0.012s] ( 47/235) kiana-durable harness::agent::tests::partial_retry_and_progress_merge_with_defaults
        PASS [   0.013s] ( 48/235) kiana-durable harness::agent::tests::restart_limit_rounds_down_and_ignores_values_below_one
        PASS [   0.010s] ( 49/235) kiana-durable harness::agent::tests::section_and_tool_extensions_name_the_last_provider_or_wrapper
        PASS [   0.015s] ( 50/235) kiana-durable harness::agent::tests::resolve_agent_defaults_to_every_installed_extension
        PASS [   0.015s] ( 51/235) kiana-durable harness::agent::tests::settings_merge_field_by_field
        PASS [   0.011s] ( 52/235) kiana-durable harness::agent::tests::the_agent_doc_is_rewindable_and_forked_as_of
        PASS [   0.013s] ( 53/235) kiana-durable harness::agent::tests::tools_list_selects_exactly_in_stored_order
        PASS [   0.013s] ( 54/235) kiana-durable harness::compaction::tests::select_cut_picks_the_first_candidate_after_the_budget
        PASS [   0.010s] ( 55/235) kiana-durable harness::compaction::tests::serialize_conversation_omits_system_and_thinking
        PASS [   0.011s] ( 56/235) kiana-durable harness::compaction::tests::select_cut_rejects_a_user_entry_whose_result_follows
        PASS [   0.009s] ( 57/235) kiana-durable harness::compaction::tests::simple_stream_options_carries_deferred_and_cache_settings
        PASS [   0.011s] ( 58/235) kiana-durable harness::compaction::tests::serialize_conversation_prints_tool_calls_with_json_arguments
        PASS [   0.010s] ( 59/235) kiana-durable harness::compaction::tests::summary_failure_names_each_kind
        PASS [   0.011s] ( 60/235) kiana-durable harness::compaction::tests::slice_end_matches_js_negative_slicing
        PASS [   0.010s] ( 61/235) kiana-durable harness::compaction::tests::summary_max_tokens_follows_the_js_math_min
        PASS [   0.010s] ( 62/235) kiana-durable harness::compaction::tests::summary_prompt_wraps_the_conversation_and_focus
        PASS [   0.011s] ( 63/235) kiana-durable harness::compaction::tests::summary_text_requires_a_clean_stop_with_text
        PASS [   0.011s] ( 64/235) kiana-durable harness::compaction::tests::truncate_keeps_the_js_character_count
        PASS [   0.009s] ( 65/235) kiana-durable harness::context::tests::a_leading_system_message_is_never_moved
        PASS [   0.013s] ( 66/235) kiana-durable harness::context::tests::a_missing_result_is_synthesized_with_the_call_identity
        PASS [   0.009s] ( 67/235) kiana-durable harness::context::tests::entries_are_typed_by_their_kind_tokens
        PASS [   0.012s] ( 68/235) kiana-durable harness::context::tests::a_missing_result_serializes_is_error_before_details
        PASS [   0.011s] ( 69/235) kiana-durable harness::context::tests::a_system_message_after_an_assistant_stays_in_place
        PASS [   0.009s] ( 70/235) kiana-durable harness::context::tests::results_belong_to_the_nearest_assistant
        PASS [   0.010s] ( 71/235) kiana-durable harness::context::tests::settle_keeps_open_when_the_last_assistant_is_first
        PASS [   0.010s] ( 72/235) kiana-durable harness::context::tests::settle_moves_everything_before_the_last_assistant
        PASS [   0.011s] ( 73/235) kiana-durable harness::context::tests::the_baseline_system_message_leads_when_only_users_precede_it
        PASS [   0.011s] ( 74/235) kiana-durable harness::context::tests::tool_results_follow_calls_in_call_order
        PASS [   0.010s] ( 75/235) kiana-durable harness::generation::tests::assistant_messages_serialize_without_undefined_members
        PASS [   0.010s] ( 76/235) kiana-durable harness::generation::tests::compaction_failures_read_like_the_ts_ones
        PASS [   0.013s] ( 77/235) kiana-durable harness::generation::tests::a_completed_outcome_needs_an_entry_id
        PASS [   0.010s] ( 78/235) kiana-durable harness::generation::tests::every_checkpoint_keeps_its_phase_tag_and_camel_case_fields
        PASS [   0.010s] ( 79/235) kiana-durable harness::generation::tests::stop_reason_names_match_the_ts_literals
        PASS [   0.012s] ( 80/235) kiana-durable harness::generation::tests::hand_over_moves_run_control_only_when_the_task_matches
        PASS [   0.011s] ( 81/235) kiana-durable harness::generation::tests::threshold_compaction_blocks_above_the_context_window
        PASS [   0.014s] ( 82/235) kiana-durable harness::generation::tests::the_task_registers_every_phase_it_commits_to
        PASS [   0.011s] ( 83/235) kiana-durable harness::generation::tests::threshold_compaction_is_off_without_a_policy_or_a_window
        PASS [   0.014s] ( 84/235) kiana-durable harness::generation::tests::threshold_compaction_needs_a_cut
        PASS [   0.015s] ( 85/235) kiana-durable harness::generation::tests::threshold_compaction_runs_in_the_background_below_the_blocking_threshold
        PASS [   0.020s] ( 86/235) kiana-durable harness::generation::tests::threshold_compaction_counts_planned_entries
        PASS [   0.014s] ( 87/235) kiana-durable harness::inbox::tests::a_head_before_the_active_range_is_stale
        PASS [   0.010s] ( 88/235) kiana-durable harness::inbox::tests::a_queued_reset_is_only_a_self_head_write
        PASS [   0.010s] ( 89/235) kiana-durable harness::inbox::tests::display_only_needs_absent_model_head_and_edits
        PASS [   0.015s] ( 90/235) kiana-durable harness::inbox::tests::items_round_trip
        PASS [   0.012s] ( 91/235) kiana-durable harness::inbox::tests::items_serialize_in_ts_key_order
        PASS [   0.011s] ( 92/235) kiana-durable harness::inbox::tests::the_doc_starts_with_an_empty_queue_and_checkpoints_when_empty
        PASS [   0.013s] ( 93/235) kiana-durable harness::inbox::tests::pick_input_entry_drops_outer_fields
        PASS [   0.011s] ( 94/235) kiana-durable harness::inbox::tests::writes_serialize_with_the_entry
        PASS [   0.015s] ( 95/235) kiana-durable harness::inbox::tests::unknown_modes_are_rejected
        PASS [   0.022s] ( 96/235) kiana-durable harness::json::tests::append_falls_back_to_the_value_when_lengths_disagree
        PASS [   0.022s] ( 97/235) kiana-durable harness::json::tests::appends_text_when_lengths_agree
        PASS [   0.013s] ( 98/235) kiana-durable harness::json::tests::arrays_grow_item_by_item_and_shrink_whole
        PASS [   0.018s] ( 99/235) kiana-durable harness::json::tests::array_strings_are_reassigned_not_appended
        PASS [   0.012s] (100/235) kiana-durable harness::json::tests::js_equality_compares_numbers_by_value
        PASS [   0.012s] (101/235) kiana-durable harness::json::tests::equal_values_are_not_rewritten
        PASS [   0.013s] (102/235) kiana-durable harness::json::tests::keep_writes_nothing
        PASS [   0.013s] (103/235) kiana-durable harness::json::tests::missing_members_are_created
        PASS [   0.011s] (104/235) kiana-durable harness::live::tests::compaction_statuses_stay_in_order_and_leave_a_failure
        PASS [   0.012s] (105/235) kiana-durable harness::json::tests::records_merge_leaf_by_leaf_and_drop_removed_keys
        PASS [   0.010s] (106/235) kiana-durable harness::live::tests::finish_slot_keeps_the_status_and_drops_progress
        PASS [   0.016s] (107/235) kiana-durable harness::json::tests::utf16_lengths_guard_the_append
        PASS [   0.010s] (108/235) kiana-durable harness::live::tests::live_state_round_trips_its_document_shape
        PASS [   0.012s] (109/235) kiana-durable harness::live::tests::live_doc_checkpoints_exactly_while_nothing_runs
        PASS [   0.010s] (110/235) kiana-durable harness::live::tests::nested_slot_summary_serializes_its_fields
        PASS [   0.012s] (111/235) kiana-durable harness::live::tests::nested_slots_are_binary_searched_in_task_order
        PASS [   0.013s] (112/235) kiana-durable harness::live::tests::nested_tool_slot_serializes_in_ts_construction_order
        PASS [   0.014s] (113/235) kiana-durable harness::live::tests::remove_nested_slots_removes_children_transitively
        PASS [   0.012s] (114/235) kiana-durable harness::live::tests::tool_slot_finds_model_and_nested_slots
        PASS [   0.014s] (115/235) kiana-durable harness::partial_changes::tests::a_non_object_argument_root_stops_tracking
        PASS [   0.015s] (116/235) kiana-durable harness::partial_changes::tests::a_text_block_is_not_tracked_as_a_tool_call
        PASS [   0.014s] (117/235) kiana-durable harness::partial_changes::tests::restore_puts_taken_changes_back_in_front
        PASS [   0.019s] (118/235) kiana-durable harness::partial_changes::tests::collects_text_deltas_and_plans_an_append
        PASS [   0.016s] (119/235) kiana-durable harness::partial_changes::tests::text_content_block_type_is_stable
        PASS [   0.012s] (120/235) kiana-durable harness::partial_changes::tests::text_end_drops_pending_text
        PASS [   0.015s] (121/235) kiana-durable harness::partial_changes::tests::tool_call_arguments_follow_the_parser_changes
        PASS [   0.017s] (122/235) kiana-durable harness::prompt::tests::a_deleted_then_readded_section_appends
        PASS [   0.015s] (123/235) kiana-durable harness::prompt::tests::a_different_order_rewrites_every_section
        PASS [   0.015s] (124/235) kiana-durable harness::prompt::tests::a_minimal_patch_never_touches_a_proto_section
        PASS [   0.015s] (125/235) kiana-durable harness::prompt::tests::an_order_change_rewrites_every_tool
        PASS [   0.015s] (126/235) kiana-durable harness::prompt::tests::an_unchanged_plan_is_empty
        PASS [   0.015s] (127/235) kiana-durable harness::prompt::tests::from_entries_patches_keep_an_own_proto_key
        PASS [   0.014s] (128/235) kiana-durable harness::prompt::tests::replay_sets_deletes_and_reappends
        PASS [   0.015s] (129/235) kiana-durable harness::prompt::tests::sections_replay_and_plan_in_js_object_key_order
        PASS [   0.013s] (130/235) kiana-durable harness::prompt::tests::the_first_plan_is_a_baseline_that_omits_retained_system_entries
        PASS [   0.013s] (131/235) kiana-durable harness::prompt::tests::tool_changes_ride_on_the_last_planned_entry
        PASS [   0.011s] (132/235) kiana-durable harness::prompt::tests::without_a_head_a_patch_only_lists_changes
        PASS [   0.017s] (133/235) kiana-durable harness::prompt::tests::tool_changes_serialize_removed_before_added
        PASS [   0.011s] (134/235) kiana-durable harness::provider::tests::a_snapshot_without_a_string_session_id_yields_none
        PASS [   0.012s] (135/235) kiana-durable harness::provider::tests::every_initial_value_is_a_fresh_identity
        PASS [   0.012s] (136/235) kiana-durable harness::provider::tests::the_doc_is_latest_initial_and_always_checkpoints
        PASS [   0.013s] (137/235) kiana-durable harness::provider::tests::provider_state_serializes_as_camel_case
        PASS [   0.011s] (138/235) kiana-durable harness::telemetry::tests::report_event_carries_the_shared_report_attributes
        PASS [   0.013s] (139/235) kiana-durable harness::telemetry::tests::schema_matches_the_ts_vocabulary
        PASS [   0.040s] (140/235) kiana-durable harness::record_store::serialization_tests::stored_record_uses_javascript_property_order
        PASS [   0.036s] (141/235) kiana-durable harness::record_store::tests::records_survive_a_new_store_instance
        PASS [   0.013s] (142/235) kiana-durable harness::tool::tests::fallback_result_names_every_terminal_status
        PASS [   0.012s] (143/235) kiana-durable harness::tool::tests::json_equal_matches_js_number_semantics
        PASS [   0.011s] (144/235) kiana-durable harness::tool::tests::nested_call_keys_follow_the_ts_rules
        PASS [   0.054s] (145/235) kiana-durable harness::record_store::tests::compare_and_swap_is_versioned_and_update_is_atomic
        PASS [   0.011s] (146/235) kiana-durable harness::tool::tests::structured_output_errors_match_the_ts_text
        PASS [   0.011s] (147/235) kiana-durable harness::tool::tests::utf16_suffix_slices_by_code_units
        PASS [   0.011s] (148/235) kiana-durable harness::usage::tests::add_usage_saturates_counter_overflow
        PASS [   0.011s] (149/235) kiana-durable harness::usage::tests::add_usage_adds_every_counter_and_only_reported_optionals
        PASS [   0.012s] (150/235) kiana-durable harness::usage::tests::add_usage_state_inserts_then_adds_per_bucket
        PASS [   0.011s] (151/235) kiana-durable harness::usage::tests::counter_keys_are_ordinary_keys
        PASS [   0.009s] (152/235) kiana-durable harness::usage::tests::json_form_keeps_unknown_keys
        PASS [   0.010s] (153/235) kiana-durable harness::usage::tests::json_form_matches_the_typed_form
        PASS [   0.013s] (154/235) kiana-durable harness::usage::tests::json_form_adds_to_a_negative_stored_counter
        PASS [   0.014s] (155/235) kiana-durable harness::util::tests::an_abort_racing_the_subscription_still_settles_the_waiter
        PASS [   0.016s] (156/235) kiana-durable harness::usage::tests::the_doc_starts_with_two_empty_buckets
        PASS [   0.013s] (157/235) kiana-durable harness::util::tests::cancellation_settles_a_pending_waiter_and_removes_it
        PASS [   0.013s] (158/235) kiana-durable harness::util::tests::an_already_aborted_context_rejects_at_once
        PASS [   0.012s] (159/235) kiana-durable harness::util::tests::resolves_every_waiter_of_a_key_once
        PASS [   0.012s] (160/235) kiana-durable harness::util::tests::rejects_all_with_the_same_message
        PASS [   0.010s] (161/235) kiana-durable search::tests::ranks_matching_documents
        PASS [   0.013s] (162/235) kiana-durable harness::util::tests::scan_all_collects_every_page_in_order
        PASS [   0.012s] (163/235) kiana-durable session::session::tests::a_replaced_watch_value_is_released
        PASS [   0.013s] (164/235) kiana-durable storage::memory::tests::address_keys_match_typescript_json_stringify
        PASS [   0.014s] (165/235) kiana-durable search::tests::tokenizer_splits_camel_case_and_stems
        PASS [   0.011s] (166/235) kiana-durable storage::memory::tests::prepare_commit_applies_an_explicit_sequence
        PASS [   0.011s] (167/235) kiana-durable storage::sqlite::migrations::tests::versions_are_contiguous_and_statement_counts_are_stable
        PASS [   0.012s] (168/235) kiana-durable storage::sqlite::migrations::tests::current_version_matches_the_last_migration
        PASS [   0.012s] (169/235) kiana-durable storage::sqlite::migrations::tests::prefix_changes_every_rendered_identifier
        PASS [   0.017s] (170/235) kiana-durable storage::memory::tests::prepare_commit_rejects_sequences_beyond_the_safe_integer_range
        PASS [   0.011s] (171/235) kiana-durable storage::sqlite::schema::tests::an_empty_prefix_is_rejected_like_the_reference
        PASS [   0.010s] (172/235) kiana-durable storage::sqlite::schema::tests::default_schema_uses_the_unprefixed_names
        PASS [   0.013s] (173/235) kiana-durable storage::sqlite::schema::tests::prefix_is_concatenated_to_every_identifier
        PASS [   0.010s] (174/235) kiana-durable storage::sqlite::schema::tests::rejects_invalid_and_reserved_prefixes_with_the_chord_messages
        PASS [   0.012s] (175/235) kiana-durable testing::env_conformance::tests::list_files_guard_keeps_other_errors_verbatim
        PASS [   0.013s] (176/235) kiana-durable testing::env_conformance::tests::list_files_guard_uses_the_typescript_message_for_unimplemented_environments
        PASS [   0.013s] (177/235) kiana-durable tools::image::tests::base64_length_matches_ceil_rule
        PASS [   0.013s] (178/235) kiana-durable tools::image::tests::base64_matches_reference_for_every_remainder
        PASS [   0.013s] (179/235) kiana-durable truncate::tests::format_size_matches_js_to_fixed
        PASS [   0.012s] (180/235) kiana-durable truncate::tests::utf8_byte_length_counts_bytes
        PASS [   0.021s] (181/235) kiana-durable::harness_conversations binds_commits_and_task_creation_to_the_conversation
        PASS [   0.021s] (182/235) kiana-durable::harness_conversations creates_independent_conversations_atomically_with_init_and_rolls_back_failures
        PASS [   0.020s] (183/235) kiana-durable::harness_conversations creates_the_root_lazily_with_its_agent_change_and_init_in_one_commit
        PASS [   0.036s] (184/235) kiana-durable::harness_conversations forks_at_a_concrete_entry_with_the_as_of_agent_and_applies_agent_and_init_overrides
        PASS [   0.026s] (185/235) kiana-durable::harness_conversations forwards_generic_session_document_apis
        PASS [   0.031s] (186/235) kiana-durable::harness_conversations gives_conversations_created_through_tx_their_documents
        PASS [   0.031s] (187/235) kiana-durable::harness_conversations keeps_root_and_conversation_identity_and_state_across_reopen
        PASS [   0.024s] (188/235) kiana-durable::harness_conversations paginates_fork_aware_history_through_deep_ancestor_caps
        PASS [   0.024s] (189/235) kiana-durable::harness_conversations reads_an_absent_agent_for_conversations_a_plain_session_created_without_writing
        PASS [   0.031s] (190/235) kiana-durable::harness_conversations replaces_whole_agent_fields_clears_them_with_null_and_leaves_undefined_fields_alone
        PASS [   0.031s] (191/235) kiana-durable::harness_conversations returns_stateless_handles_and_rejects_operations_after_close
        PASS [   0.023s] (192/235) kiana-durable::harness_events a_conversation_keeps_its_harness_alive
        PASS [   0.023s] (193/235) kiana-durable::harness_events a_snapshot_serializes_like_the_typescript_event
        PASS [   0.040s] (194/235) kiana-durable::harness_conversations runs_conversation_created_in_every_creating_commit_after_the_built_ins
        PASS [   0.040s] (195/235) kiana-durable::harness_events emits_one_exact_batch_when_a_run_ends_and_a_queued_follow_up_starts_the_next
        PASS [   0.055s] (196/235) kiana-durable::harness_events ends_a_call_that_never_runs_and_a_tool_aborted_with_its_generation
        PASS [   0.026s] (197/235) kiana-durable::harness_events ends_the_stream_with_the_harness
        PASS [   0.012s] (198/235) kiana-durable::harness_events event_timestamps_serialize_like_javascript_numbers
        PASS [   0.012s] (199/235) kiana-durable::harness_events event_usage_and_durations_serialize_like_javascript_numbers
        PASS [   0.020s] (200/235) kiana-durable::harness_events hydrates_the_attachment_snapshot
        PASS [   0.200s] (201/235) kiana-durable::harness_events delivers_each_of_100_pending_batches_in_its_own_call_in_order
        PASS [   0.028s] (202/235) kiana-durable::harness_events rejects_an_attachment_cancelled_while_it_waits_for_the_session_line
        PASS [   0.233s] (203/235) kiana-durable::harness_events applies_deltas_after_an_overflow_snapshot_that_holds_an_in_flight_partial
        PASS [   0.066s] (204/235) kiana-durable::harness_events reports_a_steer_without_run_events_a_reset_as_an_appended_entry_and_nothing_for_other_conversations
        PASS [   0.154s] (205/235) kiana-durable::harness_events replaces_undelivered_batches_with_one_snapshot_after_100_pending_batches
        PASS [   0.282s] (206/235) kiana-durable::harness_events reports_queued_submissions_inbox_changes_and_retries
        PASS [   0.038s] (207/235) kiana-durable::harness_events reports_usage_only_updates_cleared_tool_progress_tools_ending_without_entries_and_deferred_polls
        PASS [   0.243s] (208/235) kiana-durable::harness_events reports_tool_start_output_appends_and_the_result_entry
        PASS [   0.154s] (209/235) kiana-durable::harness_events starts_a_message_at_the_first_committed_partial_and_ends_it_with_the_converted_entry_on_abort
        PASS [   0.785s] (210/235) kiana-durable::harness_events rebuilds_a_sliding_tail_window_from_output_trims_and_appends
        PASS [   0.040s] (211/235) kiana-durable::harness_lifecycle completes_reads_queued_at_the_seal_and_rejects_queued_waits_and_acquisitions
        PASS [   0.030s] (212/235) kiana-durable::harness_lifecycle joins_a_hook_that_ignores_its_signal_before_closing_storage
        PASS [   0.022s] (213/235) kiana-durable::harness_lifecycle joins_a_task_handler_that_ignores_its_signal_before_closing_storage
        PASS [   0.044s] (214/235) kiana-durable::harness_lifecycle joins_a_tool_execute_that_ignores_its_signal_before_closing_storage
        PASS [   0.028s] (215/235) kiana-durable::harness_lifecycle keeps_shutting_down_after_a_cancelled_close_and_a_second_close_awaits_the_same_shutdown
        PASS [   0.021s] (216/235) kiana-durable::harness_lifecycle leaves_nothing_behind_when_a_watch_acquisition_is_cancelled_on_the_line
        PASS [   0.436s] (217/235) kiana-durable::harness_events streams_a_run_as_lifecycle_events_and_text_deltas_that_rebuild_the_answer
        PASS [   0.025s] (218/235) kiana-durable::harness_lifecycle lets_a_new_harness_open_the_same_storage_once_close_resolved
        PASS [   0.039s] (219/235) kiana-durable::harness_lifecycle never_schedules_from_a_read_only_viewer
        PASS [   0.021s] (220/235) kiana-durable::harness_lifecycle open_closes_without_a_cancelled_caller_context_and_rethrows_the_original_error
        PASS [   0.022s] (221/235) kiana-durable::harness_lifecycle rejects_conversation_and_harness_operations_once_close_begins
        PASS [   0.031s] (222/235) kiana-durable::harness_lifecycle publishes_no_frame_to_watches_from_a_commit_that_settles_during_close
        PASS [   1.043s] (223/235) kiana-durable::harness_events rebuilds_every_committed_partial_of_thinking_text_and_tool_call_arguments_from_message_changes
        PASS [   0.018s] (224/235) kiana-durable::harness_lifecycle reports_the_open_failure_once_and_rethrows_it
        PASS [   0.021s] (225/235) kiana-durable::harness_lifecycle runs_what_the_registry_holds_at_resume_after_open
        PASS [   0.021s] (226/235) kiana-durable::harness_lifecycle settles_durably_a_commit_whose_committer_was_cancelled_while_it_was_in_storage
        PASS [   0.029s] (227/235) kiana-durable::harness_task_graph ends_watches_at_close
        PASS [   0.056s] (228/235) kiana-durable::harness_lifecycle schedules_from_every_progress_call
        PASS [   0.051s] (229/235) kiana-durable::harness_task_graph builds_from_committed_tasks_shows_surviving_tasks_as_pending_after_reopen_and_marks_aborts
        PASS [   0.025s] (230/235) kiana-durable::harness_task_graph follows_committed_nodes_owner_edges_and_owned_conversations
        PASS [   0.026s] (231/235) kiana-durable::harness_task_graph lists_owned_conversations_in_id_order_whatever_order_one_commit_creates_them_in
        PASS [   0.027s] (232/235) kiana-durable::harness_task_graph marks_aborts_on_pending_tasks
        PASS [   0.020s] (233/235) kiana-durable::harness_task_graph registers_nothing_for_an_acquisition_cancelled_while_it_waits_for_the_line
        PASS [   0.027s] (234/235) kiana-durable::harness_task_graph publishes_no_revision_for_a_commit_that_changes_no_node_in_it
        PASS [   1.893s] (235/235) kiana-durable::harness_events streams_a_tool_call_partial_as_toolcall_delta_appends_at_its_argument_paths
────────────
     Summary [   3.387s] 235 tests run: 235 passed, 0 skipped
```

### 6. 统计格式差异

```bash
rustfmt --edition 2024 --check crates/kiana-durable/src/harness/registry.rs crates/kiana-durable/src/harness/scheduler/mod.rs 2>&1 | grep -c '^Diff in' || true
```

命令退出码为 `0`。

```text
0
```

### 7. 核对工作树状态

```bash
git status --short -- crates/kiana-durable/src/harness/
```

命令退出码为 `0`。

```text
 M crates/kiana-durable/src/harness/agent.rs
 M crates/kiana-durable/src/harness/compaction.rs
 M crates/kiana-durable/src/harness/generation.rs
 M crates/kiana-durable/src/harness/live.rs
 M crates/kiana-durable/src/harness/provider.rs
 M crates/kiana-durable/src/harness/record_store.rs
 M crates/kiana-durable/src/harness/registry.rs
 D crates/kiana-durable/src/harness/scheduler.rs
 M crates/kiana-durable/src/harness/submissions.rs
 M crates/kiana-durable/src/harness/tool.rs
 M crates/kiana-durable/src/harness/types.rs
 M crates/kiana-durable/src/harness/usage.rs
 M crates/kiana-durable/src/harness/view.rs
?? crates/kiana-durable/src/harness/scheduler/
```

## 共享盘空间不足时的原始输出

共享构建盘写满时，Nextest 在编译阶段退出，另一次 Clippy 在写指纹文件时退出。共享盘恢复空间后，两项均使用任务书的环境和命令重跑，结果见上。临时中间目录里的并行恢复尝试已在原配置的 Nextest 通过后终止。

### Nextest 编译阶段退出

```bash
cargo nextest run -p kiana-durable --lib --test harness_lifecycle --test harness_events --test harness_conversations --test harness_task_graph --test-threads 4
```

命令退出码为 `101`。

```text
    Blocking waiting for file lock on build directory
   Compiling tokio v1.54.1
   Compiling futures-util v0.3.34
   Compiling wasmtime-internal-core v50.0.0
   Compiling pulley-interpreter v50.0.0
   Compiling cranelift-bitset v0.137.0
   Compiling gimli v0.33.0
   Compiling cranelift-codegen-meta v0.137.0
   Compiling cranelift-entity v0.137.0
   Compiling icu_normalizer v2.4.0
   Compiling cranelift-bforest v0.137.0
   Compiling regalloc2 v0.15.2
   Compiling cranelift-codegen v0.137.0
   Compiling idna_adapter v1.2.2
   Compiling tokio-util v0.7.20
   Compiling h2 v0.4.20
   Compiling wasmparser v0.261.0
   Compiling hyper v1.12.0
   Compiling tokio-rustls v0.26.6
   Compiling idna v1.1.0
   Compiling serde_json v1.0.154
   Compiling hyper-util v0.1.21
   Compiling tower v0.5.3
   Compiling url v2.5.8
   Compiling wasmprinter v0.261.0
   Compiling async-compression v0.4.51
   Compiling object v0.40.0
   Compiling kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling tower-http v0.6.11
   Compiling hyper-rustls v0.27.10
   Compiling indexmap v2.14.2
   Compiling reqwest v0.13.5
   Compiling futures-executor v0.3.34
   Compiling futures v0.3.34
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling wasmtime-environ v50.0.0
   Compiling addr2line v0.26.1
   Compiling wasmtime-internal-jit-icache-coherence v50.0.0
   Compiling tokio-tungstenite v0.30.0
   Compiling simdutf8 v0.1.5
   Compiling encoding_rs v0.8.42
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
   Compiling cranelift-native v0.137.0
   Compiling cranelift-frontend v0.137.0
   Compiling wasmtime-internal-unwinder v50.0.0
   Compiling wasmtime-internal-cranelift v50.0.0
   Compiling wasmtime v50.0.0
   Compiling kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
error: failed to write query cache to `/data/cargo-target/debug/incremental/kiana_durable-0e3i1hnfgkxul/s-hop1vmu5b2-11qka1l-working/query-cache.bin`: No space left on device (os error 28)

error: could not compile `kiana-durable` (lib) due to 1 previous error
warning: build failed, waiting for other jobs to finish...
rustc-LLVM ERROR: IO failure on output stream: No space left on device
error: could not compile `kiana-durable` (lib test)

Caused by:
  No space left on device (os error 28)

Caused by:
  failed to parse process output: `/home/ctyun/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/rustc --crate-name kiana_durable --edition=2024 crates/kiana-durable/src/lib.rs --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat --emit=dep-info,link -C embed-bitcode=no --test --cfg 'feature="default"' --check-cfg 'cfg(docsrs,test)' --check-cfg 'cfg(feature, values("cloudflare", "default", "examples", "images", "node", "sqlite", "wasm"))' -C metadata=bdf8764cbe13a816 -C extra-filename=-e0ef6a7297b0d04d --out-dir /data/cargo-target/debug/deps -C incremental=/data/cargo-target/debug/incremental -C strip=debuginfo -L dependency=/data/cargo-target/debug/deps --extern async_trait=/data/cargo-target/debug/deps/libasync_trait-0af927de8a848d4b.so --extern dirs=/data/cargo-target/debug/deps/libdirs-66b8e66b60e082a5.rlib --extern encoding_rs=/data/cargo-target/debug/deps/libencoding_rs-3d464ebbdfa4ebfe.rlib --extern futures=/data/cargo-target/debug/deps/libfutures-b6ddf383023ed6bc.rlib --extern indexmap=/data/cargo-target/debug/deps/libindexmap-ce042e564eea3517.rlib --extern kiana_ai=/data/cargo-target/debug/deps/libkiana_ai-17877feae8f04dc8.rlib --extern kiana_chord=/data/cargo-target/debug/deps/libkiana_chord-bea6766fdb4fd428.rlib --extern kiana_codemode=/data/cargo-target/debug/deps/libkiana_codemode-d098f78700a61b1d.rlib --extern kiana_json=/data/cargo-target/debug/deps/libkiana_json-afa19343df03640d.rlib --extern kiana_telemetry=/data/cargo-target/debug/deps/libkiana_telemetry-f7067331d78727f4.rlib --extern libc=/data/cargo-target/debug/deps/liblibc-c23962370b187d47.rlib --extern notify=/data/cargo-target/debug/deps/libnotify-779de5d2ddc621a4.rlib --extern serde=/data/cargo-target/debug/deps/libserde-95ddee41e308cd19.rlib --extern serde_json=/data/cargo-target/debug/deps/libserde_json-3586da664b1d8bb3.rlib --extern sha2=/data/cargo-target/debug/deps/libsha2-17daf27511749497.rlib --extern tempfile=/data/cargo-target/debug/deps/libtempfile-a511508735997337.rlib --extern thiserror=/data/cargo-target/debug/deps/libthiserror-edc63ba09b495301.rlib --extern tokio=/data/cargo-target/debug/deps/libtokio-1dd6c588d637b452.rlib --extern tokio_util=/data/cargo-target/debug/deps/libtokio_util-460e5882b64302ef.rlib --extern unicode_normalization=/data/cargo-target/debug/deps/libunicode_normalization-4d1b3c95cd58009d.rlib --extern url=/data/cargo-target/debug/deps/liburl-1f00e306d66a0885.rlib --extern uuid=/data/cargo-target/debug/deps/libuuid-33df8a85172627a6.rlib -L native=/data/cargo-target/debug/build/zstd-sys-63b753321ba010e2/out -L native=/data/cargo-target/debug/build/aws-lc-sys-f32153ad1cfebe10/out -L native=/data/cargo-target/debug/build/wasmtime-ab9dd703fa925eda/out` (exit status: 101)
error: command `/home/ctyun/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo '--color=auto' test --no-run '--message-format=json-render-diagnostics' '--package=kiana-durable' --lib '--test=harness_lifecycle' '--test=harness_events' '--test=harness_conversations' '--test=harness_task_graph'` exited with code 101
```

### Clippy 写构建指纹时退出

```bash
cargo clippy -p kiana-durable --no-deps -- -D warnings || cargo clippy -p kiana-durable --no-deps
```

命令退出码为 `101`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
error: doc list item without indentation
  --> crates/kiana-durable/src/harness/telemetry.rs:18:5
   |
18 | //! 因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `-D clippy::doc-lazy-continuation` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::doc_lazy_continuation)]`
help: indent this line
   |
18 | //!   因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ++

error: could not compile `kiana-durable` (lib) due to 1 previous error
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
error: failed to write `/data/cargo-target/debug/.fingerprint/kiana-ai-4bde48276313f54c/invoked.timestamp`

Caused by:
  No space left on device (os error 28)
warning: build failed, waiting for other jobs to finish...
error: failed to write `/data/cargo-target/debug/.fingerprint/kiana-json-05e29bc168feee39/invoked.timestamp`

Caused by:
  No space left on device (os error 28)
```
