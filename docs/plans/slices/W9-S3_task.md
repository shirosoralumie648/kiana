# Slice W9-S3: `kiana-tui` — 清零 Clippy `-D warnings` + `src/tui.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-tui`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-tui/src/tui.rs` 与 `crates/kiana-tui/src/terminal.rs` 存在既有未提交本地改动，**必须基于磁盘当前最新内容修改与拆分，100% 保留全部既有修复与注释，严禁回退或丢失**！
- **严禁**新增外部 Cargo 依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的 2 项具体任务

### 任务 1：清零 `kiana-tui` 全部 `--lib` Clippy `-D warnings` 告警（6 处）
- 修复 `crates/kiana-tui/src/components/editor/paste_store.rs`（3 处 `chunks_exact` → `as_chunks`）、`src/tui.rs`（2 处 `type_complexity` 用清晰 type alias）、`src/terminal.rs`（1 处）及 `kiana-tui --lib` 下可能存在的全部 Clippy 告警，使 `cargo clippy -p kiana-tui --lib --no-deps -- -D warnings` 退出码 0（零警告）！

### 任务 2：纯结构拆分 `crates/kiana-tui/src/tui.rs`（4,736 行 → 子模块目录）
- 将 `crates/kiana-tui/src/tui.rs` 转为目录模块 `crates/kiana-tui/src/tui/`（删除旧单文件 `src/tui.rs`，创建 `src/tui/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 移至 `src/tui/tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_tui::tui::*` 与 `kiana_tui::*` 公开及 `pub(crate)` API、差量渲染与键盘事件分发语义完全不变；
  - 零 `rustfmt` 差异、零 `rustdoc` 断链警告、零 Clippy 告警。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-tui -- --check
cargo check -p kiana-tui --all-targets
cargo clippy -p kiana-tui --lib --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-tui --no-deps
cargo nextest run -p kiana-tui --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W9-S3_result.md`。
