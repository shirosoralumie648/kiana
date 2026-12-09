# Slice W15-S2: `kiana-chord` — 清零 3 项 P0 (`CHORD-001/002/003`) + Delta 热路径优化与 SQLite 错误码 (`CHORD-005/007`)

## 背景与范围
- 负责 crate：`crates/kiana-chord`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-chord.md`（重点 `CHORD-001/002/003/005/007`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`CHORD-001` [P0 · 解除 LocalSet 5s 同步冻结]：将 SQLite 驱动异步 I/O 迁离事件循环主线程**
   - 核查 `src/sqlite/node.rs`（`sqlite-node` feature 下）：将同步磁盘 I/O 与 `busy_timeout` 事务卸载到专用后台阻塞线程 / `tokio::task::spawn_blocking`，消除单连接同步锁阻塞异步主线程与 Mutex 中毒崩溃，支持只读 WAL 事务不误占 `BEGIN IMMEDIATE` 写锁！
2. **`CHORD-002` [P0 · 防栈溢出与 ReDoS]：Schema 校验与规范化环检测与深度上限**
   - 核查 `src/schema/validation/composition.rs` 与 `default_from_ctx` / `clean_from_ctx`：引入显式递归深度上限（`MAX_SCHEMA_DEPTH = 64`）与 `(schema_ptr, instance_path)` 环检测，遇循环 `$ref`/`$recursiveRef`/`$dynamicRef` 返回结构化校验错误而非栈溢出崩溃；常规正则优先走线性时间 `regex::Regex` 防回溯 ReDoS！
3. **`CHORD-003` [P0 · 防取消丢失竞态]：修复 `AbortSignal::any` TOCTOU 竞态与 `abort()` 写序**
   - 核查 `src/context/index.rs`：将 `SignalInner` 的 `(aborted, reason, callbacks)` 合并到同一短临界区 `Mutex<SignalState>`：`abort()` 锁内写入 reason、取出 callbacks 后再置快速原子位并 `token.cancel()`；`on_abort()` 锁内检查是否已中止，若已中止立即触发回调且不再入队，彻底根除 `AbortSignal::any` 取消信号永久丢失！
4. **`CHORD-005`/`007` [P1]：Delta 流式文本零拷贝优化与 SQLite 结构化错误码**
   - `src/delta/diff.rs`：`emit_string` 使用 `after.strip_prefix(before)` 零分配快路径，`Op::Append` 就地 `push_str`，`Op::Permute` 用 `std::mem::take` 消除双克隆；
   - `SqliteError` 保留结构化错误分类并支持超出 `2^53` 的安全 `i64` 往返测试（保持向后兼容既有测试）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-chord -- --check
cargo check -p kiana-chord --all-targets
cargo check -p kiana-chord --features sqlite-node --all-targets
cargo clippy -p kiana-chord --lib --no-deps -- -D warnings
cargo clippy -p kiana-chord --features sqlite-node --lib --no-deps -- -D warnings
cargo nextest run -p kiana-chord --test-threads 4
cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W15-S2_result.md`。
