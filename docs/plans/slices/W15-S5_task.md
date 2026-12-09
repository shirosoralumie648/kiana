# Slice W15-S5: `kiana-durable` — 清零 2 项 P0 (`DUR-001/002`) + 统一标准库 `File::try_lock()` 与日志压缩/SQLite 非阻塞 (`DUR-004`)

## 背景与范围
- 负责 crate：`crates/kiana-durable`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-durable.md`（重点 `DUR-001/002/004`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`DUR-001` [P0]：为 `JsonlStorage` 补齐跨平台文件锁、目录 fsync 与主日志快照压缩**
   - 在 `JsonlStorage::open()` 内置基于 Rust 1.97 标准库 `std::fs::File::try_lock()` 的跨平台目录排他写锁（含非阻塞有界重试），并用 `tokio::sync::Mutex` 串行化 `commit()` 临界区；
   - 文件 rename/新建后显式 fsync 父目录；
   - 提供 `compact()` 主日志快照压缩（原子生成折叠后的 checkpoint 并替换截断历史），修复坏尾行容错恢复而不是直接损坏整库。
2. **`DUR-002` [P0]：修复 `JsonRecordStore`（生产 cron 底座）跨平台锁、阻塞与 CAS 归零 Bug**
   - 用 `std::fs::File::try_lock()` + 有界退避超时（不阻塞 `LocalSet`）替换 Unix-only `unsafe libc::flock`，同时保护 Unix 与 Windows；
   - 严格校验 `record_path` 防止路径穿越，写入后 fsync 父目录并清理孤儿 `.tmp-*`；
   - 修复 `compare_and_swap`：明确区分“不存在时创建”与“基于已知版本更新”，坏版本绝不静默归零覆写；确保 `list_unlocked` 按稳定排序返回！
3. **`DUR-004` [P1]：解除 `SqliteStorage` 同步阻塞异步线程**
   - 在 `sqlite-node` 下复用 `kiana-chord` (`W15-S2`) 已提供的异步后台 SQLite 线程与只读 WAL 事务接口（`read_transaction` / `read_transaction_typed`，特别是迁移 `storage/sqlite/storage.rs` 的只读文档物化调用），区分只读快照事务与写事务，确保不阻塞异步主循环且单调 `next_id` 不回退。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-durable -- --check
cargo check -p kiana-durable --all-targets
cargo clippy -p kiana-durable --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-durable --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W15-S5_result.md`。
