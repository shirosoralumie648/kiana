# Slice W6-S1: `kiana-session-core` — `src/session_manager.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-session-core`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-session-core/src/session_manager.rs` 当前工作区存在既有未提交本地改动（`M crates/kiana-session-core/src/session_manager.rs`），**必须基于磁盘上当前最新内容进行拆分，100% 保留全部既有修改、语义、字段、错误处理与注释，严禁回退或丢失任何既有改动**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务：纯结构拆分 `crates/kiana-session-core/src/session_manager.rs`（7,485 行 → 子模块目录）
- 将 `crates/kiana-session-core/src/session_manager.rs` 转为目录模块 `crates/kiana-session-core/src/session_manager/`（删除旧单文件 `src/session_manager.rs`，创建 `src/session_manager/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 提取到 `src/session_manager/tests.rs` 或多个按主题拆分的 `#[cfg(test)]` 测试模块）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件），每个生产函数 ≤ **120 行**（若原文件存在 >120 行的函数，在不改变任何语义、日志/错误文案和执行顺序的前提下拆出清晰私有 helper）；
  - 100% 保持 `kiana_session_core::session_manager::*` 与 `kiana_session_core::*` 所有公开与 `pub(crate)` 签名、类型、trait impl、错误文案、JSONL 序列化格式、文件操作语义与现有测试行为不变；
  - 所有新建/修改文件零 `rustfmt` 差异、零 `clippy` 警告、零 `cargo doc` 断链警告。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-session-core -- --check
cargo check -p kiana-session-core --all-targets
cargo clippy -p kiana-session-core --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-session-core --no-deps
cargo nextest run -p kiana-session-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W6-S1_result.md`。
