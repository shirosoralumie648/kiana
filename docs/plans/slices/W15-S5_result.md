# W15-S5 实施与验收报告

DUR-001、DUR-002 和 DUR-004 已按切片实施。规定的 5 条验收命令全部通过，库测试通过 190 项，另有 66 项 JSONL 与 SQLite 集成测试通过。

## 实施结果

- **DUR-001（P0）** 为 `JsonlStorage::open` 增加目录锁。该入口在本机存储目录持有 `.jsonl-writer.lock`，通过标准库 `File::try_lock()` 和最长 2 秒的异步退避协调不同进程。`commit`、`compact` 和 `close` 共用 `tokio::sync::Mutex`。本机提交开始写入后，即使调用方丢弃等待结果的 future，后台任务也持有锁并完成提交。首次创建日志、替换文件和建目录后同步相应的父目录。默认开启文件 `fsync`。 [打开与锁](../../../crates/kiana-durable/src/storage/jsonl/storage.rs) · [提交](../../../crates/kiana-durable/src/storage/jsonl/storage/backend.rs) · [恢复](../../../crates/kiana-durable/src/storage/jsonl/storage/disk.rs)
- **DUR-001（P0）** 的 `compact(&dyn Context)` 先落盘并原子替换 `main.jsonl`，再回收旧 sidecar。Checkpoint 折叠已被取代的任务更新、空历史批次和已回收的仅当前态文档修订，保留条目与 fork 的原始序号、可回溯文档的修订、提交去重状态及 ID 和提交序号。恢复会截断损坏或未确认的尾部，刷盘后可继续追加。日志中段损坏、已确认数据缺失或无法识别的记录格式会显式报错。 [Checkpoint](../../../crates/kiana-durable/src/storage/jsonl/storage/checkpoint.rs) · [集成测试](../../../crates/kiana-durable/tests/jsonl_storage.rs)
- **DUR-002（P0）** 让 `JsonRecordStore` 使用标准库文件锁。路径校验检查集合名和记录 ID，并拒绝路径分隔符、设备名、符号链接及 Windows 重解析点。写入先同步临时文件，再原子替换并同步父目录。集合准备阶段清理孤立的 `.tmp-*`，后续写入也会清理固定暂存文件。`list` 按 ID 稳定排序。`create_if_absent` 以版本 1 创建缺失记录，CAS 仅更新已存在且版本匹配的记录。更新目标不存在时返回 `false`。存量版本损坏或递增溢出时返回错误，保留原记录。有效 `u64` 版本可完整往返。 [记录库](../../../crates/kiana-durable/src/harness/record_store.rs) · [回归测试](../../../crates/kiana-durable/src/harness/record_store/tests.rs)
- **DUR-004（P1）** 在 durable 的 `sqlite` 特性下复用 `kiana-chord/sqlite-node` 后台 SQLite 线程。文档元数据和修订在同一个 `read_transaction_typed` WAL 只读快照上物化，事务写入继续由写连接执行。`mint_id` 在写事务中持久推进全局 `next_id`，不同句柄和重开都接续该序列。本地观测值取最大值，乱序结算时保持单调。旧的自定义 SQLite 适配器兼容原事务接口。 [SQLite 后端](../../../crates/kiana-durable/src/storage/sqlite/storage.rs) · [WAL 与 ID 测试](../../../crates/kiana-durable/tests/sqlite_storage.rs) · [适配器测试](../../../crates/kiana-durable/tests/sqlite_facade.rs)

## 兼容性与验证范围

- 已有 JSONL 普通日志可继续读取。写过 checkpoint 的目录需要支持该记录格式的版本。压缩由调用方显式触发，保留可回溯历史以及仅当前态文档最后一个 base 之后的增量。目录级文件锁和同步用于本机 Node 文件系统。自定义虚拟文件系统继续通过其 `FileSystem` 实现执行 I/O，由实例内互斥协调。
- 生产 cron 仍通过其同步 trait 调用记录库。同一线程执行同步磁盘 I/O 时，锁竞争立即返回 `WouldBlock`。异步调用方使用 `new_async` 与 `run_blocking` 可把 I/O 和有界退避都交给后台线程。回归测试覆盖 `LocalSet` 在真实锁竞争期间的响应，以及独立进程间的排他。
- Linux 上执行了编译与运行测试。Windows 分支通过 `x86_64-pc-windows-msvc` 的共享文件模块元数据编译，Windows 文件系统运行行为未实测。该分支尝试同步父目录句柄，并以 `MOVEFILE_WRITE_THROUGH` 请求落盘文件替换。 [Microsoft MoveFileExW 文档](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)
- 代码变更限于 `crates/kiana-durable`。根 `Cargo.toml`、`Cargo.lock` 和 `.config/arch-ratchet.json` 的 SHA-256 前后相同，Git 仅用于只读检查。`kiana-durable` 的 152 个源文件通过 Ratchet 和 Serde 检查。新增生产文件最多 397 行，新增生产文件内的单个函数最多 71 行。

## 规定验收命令与实际输出

Rust 工具链为 `rustc 1.99.1`。所有 Cargo 命令使用任务指定的环境。以下为实际退出码和输出中的结果行，完整日志位于 [最终验收日志](/data/w15-s5-validation.wDiBgf/final) 和 [补充验收日志](/data/w15-s5-validation.wDiBgf)。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

```text
$ cargo fmt -p kiana-durable -- --check
Exit code 0
```

```text
$ cargo check -p kiana-durable --all-targets
Exit code 0
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.10s
```

```text
$ cargo clippy -p kiana-durable --lib --bins --no-deps -- -D warnings
Exit code 0
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 10s
```

```text
$ cargo nextest run -p kiana-durable --lib --test-threads 4
Exit code 0
    Finished `test` profile [unoptimized] target(s) in 19.27s
 Nextest run ID fbbc6612-e4a1-498e-bab6-c71298d292c9 with nextest profile: default
    Starting 190 tests across 1 binary
     Summary [   0.967s] 190 tests run: 190 passed, 0 skipped
```

```text
$ python3 scripts/check_architecture.py --check-ratchet --check-serde
Exit code 0
[PASS] ratchet (scanned_files=1914, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1914)
Architecture checks: PASS (2/2)
```

## SQLite 特性与后端集成验收

集成测试覆盖 JSONL 的两套共享一致性用例，以及 SQLite WAL 读写并发、繁忙写锁期间的 `LocalSet` 响应、跨句柄和重开的 ID 分配与乱序结算。

```text
$ cargo check -p kiana-durable --all-targets --features sqlite
Exit code 0
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 18.02s
```

```text
$ cargo clippy -p kiana-durable --lib --bins --no-deps --features sqlite -- -D warnings
Exit code 0
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 10s
```

```text
$ cargo nextest run -p kiana-durable --features sqlite --test jsonl_storage --test sqlite_storage --test sqlite_facade --test sqlite_migrations --test-threads 4
Exit code 0
    Finished `test` profile [unoptimized] target(s) in 2.58s
 Nextest run ID 67ca6c52-671c-4012-a752-783678378a0a with nextest profile: default
    Starting 66 tests across 4 binaries
     Summary [   9.236s] 66 tests run: 66 passed, 0 skipped
```
