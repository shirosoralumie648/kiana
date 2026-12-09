# W3-S5 任务书：`kiana-env` 纯结构拆解 `watch.rs`（1,287 行）与 `pty.rs`（1,109 行）

## 目标
本切片独占 `crates/kiana-env`，对 `kiana-env`（远端执行与云容器守护进程二进制）最大的两个超千行文件做**纯结构移动重构**：
1. 将 `crates/kiana-env/src/watch.rs`（1,287 行）拆分为目录模块 `crates/kiana-env/src/watch/{mod,...}.rs`（每个新生产子模块 ≤ 600 行，独立单测拆入 `tests.rs`）；
2. 将 `crates/kiana-env/src/pty.rs`（1,109 行）拆分为目录模块 `crates/kiana-env/src/pty/{mod,...}.rs`（每个新生产子模块 ≤ 600 行，独立单测拆入 `tests.rs`）；
3. 零逻辑改动、零公开/内部路径破坏、零新增 warning，并完整保留两文件原有平台 `#[cfg(unix)]`/`#[cfg(windows)]` 条件编译块！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE `crates/kiana-env/src/watch.rs` → NEW `crates/kiana-env/src/watch/*.rs`
- DELETE `crates/kiana-env/src/pty.rs` → NEW `crates/kiana-env/src/pty/*.rs`
- NEW `docs/plans/slices/W3-S5_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **保留 `kiana-env` 其他所有文件与 `Cargo.toml`/`Cargo.lock` 零改动**；先确认 `git diff -- crates/kiana-env/src/{watch,pty}.rs` 如有本地未提交修复则 100% 保留。
3. **纯结构移动**：仅允许 `mod`/`use`/`pub use`/`pub(crate) use`、顶部 2–4 行简体中文 `//!` 文档、最小 `pub(super)`。特别注意不要弄丢任何 `#[cfg(unix)]` / `#[cfg(windows)]` 条件属性！
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S5_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-env/src/watch/*.rs crates/kiana-env/src/pty/*.rs
cargo fmt --check -p kiana-env
cargo check -p kiana-env --all-targets
cargo clippy -p kiana-env --no-deps -- -D warnings || cargo clippy -p kiana-env --no-deps
cargo nextest run -p kiana-env --test-threads 4
git status --short -- crates/kiana-env/
```

完成后将中文结果报告写入 `docs/plans/slices/W3-S5_result.md`。
