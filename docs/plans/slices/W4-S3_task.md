# W4-S3 任务书：`kiana-tui` 纯结构拆解 `components/editor/mod.rs`（5,442 行）

## 目标
继 Wave 1 成功将 `kiana-tui/src/alt_screen.rs`（5,113 行）拆至最长 599 行后，本切片对 `kiana-tui` 仅存的最大逻辑巨石 `crates/kiana-tui/src/components/editor/mod.rs`（5,442 行，工作树无本地修改）执行**纯结构移动重构**，将其拆分为职责清晰的兄弟子模块（置于 `crates/kiana-tui/src/components/editor/` 下，避免覆盖任何既有文件！），目标每个新生产子模块 ≤ 600 行（独立单测拆入 `tests.rs`），零逻辑改动、零公开路径破坏、零新增 warning！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-tui/src/components/editor/mod.rs`
- NEW `crates/kiana-tui/src/components/editor/<new_submod>.rs`（严禁覆盖该目录下已有的其他文件！）
- NEW `docs/plans/slices/W4-S3_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **严禁触碰 `crates/kiana-tui/src/components/editor/mod.rs` 以外的任何已有文件**（尤其是 `alt_screen/`、`main_screen.rs`、`terminal.rs`、`tui.rs`、`tests/`、`benches/`、`Cargo.toml`！）。
3. **纯结构移动**：仅允许 `mod`/`use`/`pub use`/`pub(crate) use`、每文件顶部 2–4 行简体中文 `//!` 模块文档、最小 `pub(super)`。所有 `kiana_tui::components::editor::*` 与 crate 根重导出路径 100% 保持兼容！
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check` / `rustfmt --edition 2024 --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W4-S3_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-tui/src/components/editor/*.rs
cargo check -p kiana-tui --all-targets
cargo clippy -p kiana-tui --no-deps -- -D warnings || cargo clippy -p kiana-tui --no-deps
cargo nextest run -p kiana-tui --test editor --test editor_history_keybindings --test editor_paste --test paste_store --test word_navigation --lib --test-threads 4
rustfmt --edition 2024 --check crates/kiana-tui/src/components/editor/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-tui/src/components/editor/
```

完成后将中文结果报告写入 `docs/plans/slices/W4-S3_result.md`。
