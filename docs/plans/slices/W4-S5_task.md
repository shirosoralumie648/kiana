# W4-S5 任务书：`kiana-env` 纯结构拆解 `main.rs`（1,149 行）

## 目标
继 Wave 3 成功将 `kiana-env` 的 `watch.rs` 和 `pty.rs` 全部拆至 600 行以内并通过 Windows 交叉编译后，本切片对 `crates/kiana-env/src/main.rs`（1,149 行）做**纯结构移动重构**：抽出分发/命令处理子模块（例如 `crates/kiana-env/src/dispatch.rs` / `crates/kiana-env/src/session_loop.rs` / `crates/kiana-env/src/main_tests.rs`），使 `main.rs` 与所有新生产子模块 ≤ 600 行，100% 保留该文件当前工作树已有的未提交修复、跨平台 `#[cfg(unix)]`/`#[cfg(windows)]` 块与全部协议行为！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-env/src/main.rs`
- NEW `crates/kiana-env/src/<new_submod>.rs`（严禁覆盖任何已有文件！）
- NEW `docs/plans/slices/W4-S5_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **100% 保留已有本地改动**：先 `git diff -- crates/kiana-env/src/main.rs` 确认已有修改，100% 保留；严禁触碰 `watch/`、`pty/`、`exec.rs`、`output.rs`、`sys/`、`Cargo.toml`、`Cargo.lock`！
3. **纯结构移动**：零逻辑改动、零 warning、保持 Unix & Windows 条件编译完整。
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W4-S5_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-env/src/*.rs
cargo fmt --check -p kiana-env
cargo check -p kiana-env --all-targets
cargo check -p kiana-env --target x86_64-pc-windows-msvc
cargo clippy -p kiana-env --no-deps -- -D warnings || cargo clippy -p kiana-env --no-deps
cargo nextest run -p kiana-env --test-threads 4 -E 'not test(skips_what_git_ignores_only_in_work_trees) and not test(read_pipe_stops_at_the_end_of_the_pipe) and not test(4096)'
git status --short -- crates/kiana-env/src/
```

完成后将中文结果报告写入 `docs/plans/slices/W4-S5_result.md`。
