# W7-P10 `kiana-env` 文件系统模块拆分结果

在 Linux x86_64 上完成验收。Rust 为 1.99.1，Nextest 为 0.9.151。任务书指定的 6 条验收命令最终均退出 0。Linux 全目标检查和 Windows MSVC 交叉编译均没有警告。

## 实施结果

原 `crates/kiana-env/src/fs.rs` 共 797 行，现由目录模块 [fs/mod.rs](../../../crates/kiana-env/src/fs/mod.rs) 和按职责拆分的子模块承接。调用方仍通过原有 `fs::*` 路径访问 15 个函数和 `Outcome<T>`。

| 生产文件 | 职责 | 文件行数 | 最长函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块入口、返回类型和公开重导出 | 54 | — |
| `metadata.rs` | 元数据、路径解析与目录条目 | 93 | 27 |
| `paths.rs` | 目录创建、临时目录、重命名和删除 | 140 | 45 |
| `reader.rs` | 打开读取句柄、定位读和顺序读 | 85 | 17 |
| `writer.rs` | 写入、截断和同步 | 77 | 21 |

- 与拆分前逐项比对了 16 个生产函数的签名与函数体。15 个公开函数的签名一致，私有写入辅助函数使用 `pub(super)` 供迁移后的 Linux 单测访问。生产函数体的调用、分支与错误字符串逐字一致，Unix 和 Windows 继续使用原有平台实现。
- 15 个原单元测试全部移入 [fs/tests.rs](../../../crates/kiana-env/src/fs/tests.rs)，断言及各测试的 `cfg` 条件逐字一致。生产文件最多 140 行，最长函数 `mkdir_recursive` 为 45 行。纯测试文件共 390 行。
- 初次执行指定的 `--test fs` 命令时，Cargo 报告目标不存在并退出 101。新增 [tests/fs.rs](../../../crates/kiana-env/tests/fs.rs) 作为 Cargo 自动发现的集成测试目标，复用现有 daemon 测试夹具。黑盒用例覆盖写入并创建父目录、重命名后旧路径的完整错误字段、句柄元数据和跨文件末尾的二进制定位读。既有 `protocol` 测试文件保留。
- 初轮编译发现 `mkdir_recursive` 重导出的未使用警告。写入子模块现在通过原 `fs` 路径引用该函数，最终两项必需编译检查的输出均无警告。
- 写入范围为 `kiana-env` 的文件系统模块、同 crate 的集成测试和本报告。Cargo 清单及锁文件在验收前后通过 SHA-256 比对。未执行 Git 写操作，也未新增依赖或调用任务书禁止的 JSON 序列化接口。

## 指定验收命令和实际输出

全部命令均从仓库根目录执行，并使用以下环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 格式检查

```bash
cargo fmt -p kiana-env -- --check
```

退出码 `0`。标准输出和标准错误均为空。

### 2. Linux 全目标检查

```bash
cargo check -p kiana-env --all-targets
```

退出码 `0`。零警告。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.95s
```

### 3. Windows MSVC 交叉检查

```bash
cargo check -p kiana-env --target x86_64-pc-windows-msvc
```

退出码 `0`。零警告。

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.59s
```

### 4. 二进制单元测试

```bash
cargo nextest run -p kiana-env --bin kiana-env fs --test-threads 4
```

退出码 `0`。匹配的 16 项全部通过，其中 15 项属于 `fs::tests`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `test` profile [unoptimized] target(s) in 7.56s
────────────
 Nextest run ID a6c96204-12ba-49ee-90bb-c759b8bf722e with nextest profile: default
    Starting 16 tests across 1 binary (88 tests skipped)
        PASS [   0.010s] ( 1/16) kiana-env::bin/kiana-env decode::tests::drops_only_a_leading_mark_and_never_sniffs_utf16
        PASS [   0.011s] ( 2/16) kiana-env::bin/kiana-env fs::tests::info_names_the_file_and_a_root_has_no_name
        PASS [   0.011s] ( 3/16) kiana-env::bin/kiana-env fs::tests::dir_entry_carries_raw_bytes_of_a_name_that_is_not_utf8
        PASS [   0.012s] ( 4/16) kiana-env::bin/kiana-env fs::tests::dir_entry_reports_lstat_failures_and_raw_names
        PASS [   0.010s] ( 5/16) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_returns_the_original_error_at_the_root
        PASS [   0.011s] ( 6/16) kiana-env::bin/kiana-env fs::tests::lstat_and_realpath_name_their_syscalls
        PASS [   0.010s] ( 7/16) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_accepts_directories_and_refuses_files
        PASS [   0.010s] ( 8/16) kiana-env::bin/kiana-env fs::tests::mkdtemp_appends_the_template_to_the_reported_path
        PASS [   0.010s] ( 9/16) kiana-env::bin/kiana-env fs::tests::rename_names_both_paths
        PASS [   0.013s] (10/16) kiana-env::bin/kiana-env fs::tests::open_reader_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.013s] (11/16) kiana-env::bin/kiana-env fs::tests::open_reader_rejects_directories_and_irregular_files
        PASS [   0.013s] (12/16) kiana-env::bin/kiana-env fs::tests::pread_stops_at_the_end_and_read_makes_one_call
        PASS [   0.009s] (13/16) kiana-env::bin/kiana-env fs::tests::rm_follows_node
        PASS [   0.008s] (14/16) kiana-env::bin/kiana-env fs::tests::truncate_errors_name_ftruncate
        PASS [   0.010s] (15/16) kiana-env::bin/kiana-env fs::tests::write_creates_parents_and_reports_the_failing_syscall
        PASS [   0.028s] (16/16) kiana-env::bin/kiana-env fs::tests::truncate_and_fsync_never_create_a_file
────────────
     Summary [   0.063s] 16 tests run: 16 passed, 88 skipped
```

### 5. 文件系统集成测试

```bash
cargo nextest run -p kiana-env --test fs --test-threads 4
```

退出码 `0`。1 项通过。

```text
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `test` profile [unoptimized] target(s) in 0.54s
────────────
 Nextest run ID 61079174-dfd9-4605-b6d3-4febaae4bbbc with nextest profile: default
    Starting 1 test across 1 binary
        PASS [   0.016s] (1/1) kiana-env::fs a_file_written_in_new_parents_can_be_renamed_and_read_by_handle
────────────
     Summary [   0.017s] 1 test run: 1 passed, 0 skipped
```

### 6. 架构棘轮检查

```bash
python3 scripts/check_architecture.py --check-ratchet
```

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1664, baseline_entries=526, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

## 补充验证

### 既有协议集成测试

```bash
cargo nextest run -p kiana-env --test protocol --test-threads 4
```

退出码 `0`。29 项通过。

```text
    Blocking waiting for file lock on build directory
    Finished `test` profile [unoptimized] target(s) in 26.93s
────────────
 Nextest run ID c11dd4b3-30c6-4104-9d91-29e519b7795e with nextest profile: default
    Starting 29 tests across 1 binary
        PASS [   0.016s] ( 1/29) kiana-env::protocol a_frame_with_no_json_is_the_same_as_an_empty_object
        PASS [   0.017s] ( 2/29) kiana-env::protocol a_failed_chunk_write_poisons_the_handle
        PASS [   0.017s] ( 3/29) kiana-env::protocol answers_requests_concurrently_and_in_any_order
        PASS [   0.026s] ( 4/29) kiana-env::protocol cancelling_a_list_files_request_stops_it
        PASS [   0.043s] ( 5/29) kiana-env::protocol a_result_with_a_large_payload_keeps_its_bytes
        PASS [   0.014s] ( 6/29) kiana-env::protocol close_of_an_unknown_handle_succeeds
        PASS [   0.026s] ( 7/29) kiana-env::protocol frame_length_limits_end_the_connection
        PASS [   0.059s] ( 8/29) kiana-env::protocol cancelling_a_scan_lines_request_stops_it
        PASS [   0.015s] ( 9/29) kiana-env::protocol handles_of_the_kind_mismatch_report_ebadf
        PASS [   0.014s] (10/29) kiana-env::protocol handshake_then_hello_reports_the_machine
        PASS [   0.016s] (11/29) kiana-env::protocol ignores_unsolicited_cancels_and_other_frame_types
        PASS [   0.016s] (12/29) kiana-env::protocol json_length_beyond_the_frame_ends_the_connection
        PASS [   0.022s] (13/29) kiana-env::protocol list_files_lists_the_tree
        PASS [   0.017s] (14/29) kiana-env::protocol lstat_reports_info_and_missing_paths
        PASS [   0.014s] (15/29) kiana-env::protocol mkdtemp_creates_a_random_directory
        PASS [   0.017s] (16/29) kiana-env::protocol mkdir_recursive_and_rm_follow_node
        PASS [   0.014s] (17/29) kiana-env::protocol open_in_read_mode_opens_any_file_like_node
        PASS [   0.017s] (18/29) kiana-env::protocol open_reads_regular_files_and_refuses_others
        PASS [   0.015s] (19/29) kiana-env::protocol open_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.017s] (20/29) kiana-env::protocol opendir_and_readdir_page_entries
        PASS [   0.014s] (21/29) kiana-env::protocol readdir_reports_names_that_are_not_utf8_like_node
        PASS [   0.014s] (22/29) kiana-env::protocol realpath_resolves_links
        PASS [   0.015s] (23/29) kiana-env::protocol rejects_unknown_and_malformed_operations
        PASS [   0.018s] (24/29) kiana-env::protocol scan_lines_measures_the_selection
        PASS [   0.026s] (25/29) kiana-env::protocol truncate_fsync_and_rename_behave_like_node
        PASS [   0.017s] (26/29) kiana-env::protocol write_creates_parents_and_can_keep_a_handle
        PASS [   0.987s] (27/29) kiana-env::protocol refuses_more_than_4096_open_handles
        PASS [   5.016s] (28/29) kiana-env::protocol a_ping_frame_is_sent_every_five_seconds
        PASS [  30.015s] (29/29) kiana-env::protocol exits_after_thirty_seconds_without_stdin_bytes
────────────
     Summary [  30.061s] 29 tests run: 29 passed, 0 skipped
```

### 新增集成测试的 Windows MSVC 交叉检查

```bash
cargo check -p kiana-env --test fs --target x86_64-pc-windows-msvc
```

退出码 `0`。零警告。Windows 验证范围为交叉编译，运行测试在 Linux 完成。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 44.32s
```

### 补齐 `fs` 集成测试目标前的输出

原命令退出码为 `101`。

```text
error: no test target named `fs` in `kiana-env` package

help: a target with a similar name exists: `cli`
error: command `/home/ctyun/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo '--color=auto' test --no-run '--message-format=json-render-diagnostics' '--package=kiana-env' '--test=fs'` exited with code 101
```
