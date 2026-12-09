# Slice W7-S3: `kiana-extensions` — `src/ui/mod.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-extensions` 的 `src/ui/` 目录（**严禁修改任何其他 crate、`src/loader/` 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-extensions/src/ui/mod.rs` 当前存在既有未提交本地改动（`M crates/kiana-extensions/src/ui/mod.rs`），**必须基于磁盘上当前最新内容拆分，100% 保留全部既有修改、语义与注释，严禁回退或丢失**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务：纯结构拆分 `crates/kiana-extensions/src/ui/mod.rs`（8,589 行 → 同级子模块）
- 将 `crates/kiana-extensions/src/ui/mod.rs` 拆分为 `crates/kiana-extensions/src/ui/` 下的清晰同级子模块（保留现有 `adapter.rs` 与所有既有路径）；将内联 `#[cfg(test)] mod tests` 提取到 `crates/kiana-extensions/src/ui/tests.rs`（或 `tests/` 纯测试模块）。
- 严格遵守架构红线：
  - `ui/mod.rs` 与所有新建生产子模块均 ≤ **600 行**（不含纯测试文件），所有新增/拆分后的生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_extensions::ui::*` 与 `kiana_extensions::*` 全部公开与 `pub(crate)` API、类型、trait impl、UI 渲染行为不变；
  - 所有新建/修改文件零 `rustfmt` 差异、零 `clippy` 警告、零 `cargo doc` 断链警告。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-extensions -- --check
cargo check -p kiana-extensions --all-targets
cargo clippy -p kiana-extensions --lib -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-extensions --no-deps
cargo nextest run -p kiana-extensions --test extension_ui_context --test render --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-S3_result.md`。
