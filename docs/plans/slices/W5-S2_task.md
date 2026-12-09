# Slice W5-S2: `kiana-chord` — `src/schema.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-chord`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。工作区包含既有未提交改动（含 W1-S4 清理后的 `crates/kiana-chord/src/lib.rs`、`index.rs`、`delta/mod.rs` 等），**严禁破坏或回退**。
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务：纯结构拆分 `crates/kiana-chord/src/schema.rs`（5,749 行 → 子模块目录）
- 将 `crates/kiana-chord/src/schema.rs` 转为目录模块 `crates/kiana-chord/src/schema/`（删除旧单文件 `src/schema.rs`，创建 `src/schema/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 拆分到 `src/schema/tests.rs` 或多个按主题划分的测试子模块）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含 `tests.rs`），每个生产函数 ≤ **120 行**（若原文件存在 >120 行函数，在不改变任何语义、错误文案与解析顺序的前提下提取私有 helper）；
  - 100% 保持 `kiana_chord::schema::*` 对外公开与 `pub(crate)` API、类型、trait impl、序列化行为、错误消息、rustdoc 链接完全不变；
  - 同时兼容默认 features 与 `--features sqlite-node`；
  - 所有新建/修改文件零 `rustfmt` 差异、零 `clippy` 警告、零 `cargo doc` 断链警告。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-chord -- --check
cargo check -p kiana-chord --all-targets
cargo check -p kiana-chord --features sqlite-node --all-targets
cargo clippy -p kiana-chord --all-targets -- -D warnings
cargo doc -p kiana-chord --no-deps
cargo nextest run -p kiana-chord --test-threads 4
cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```
（检查 `cargo doc` 需设置 `RUSTDOCFLAGS="-D warnings"` 确认 0 断链警告。）

完成后将详细的中文结果报告写入 `docs/plans/slices/W5-S2_result.md`。
