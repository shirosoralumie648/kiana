# W1-S8 任务书：纯结构拆解 `crates/kiana-codemode/src/runtime/vm.rs`（2,988 行 → 目录模块）

## 目标
对 `crates/kiana-codemode/src/runtime/vm.rs`（2,988 行）进行**纯结构移动重构**，将其拆分为职责清晰的目录模块 `crates/kiana-codemode/src/runtime/vm/{mod,...}.rs`，目标每个新子模块生产代码尽量 ≤ 600 行（且把长 `start_vm` 拆出合理的私有辅助子模块或按职责分段拆块，同时绝对不改变任何外部行为、时序或错误文案！），零逻辑改动、零公开 API 破坏、零新增 warning。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE（转目录模块后移除原单文件）`crates/kiana-codemode/src/runtime/vm.rs`
- NEW `crates/kiana-codemode/src/runtime/vm/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W1-S8_result.md`

## 硬约束（逐条严格遵守）
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **完整保留该文件已有的未提交修复**：`crates/kiana-codemode/src/runtime/vm.rs` 当前在工作树中已有未提交修复！动手前先运行 `git diff -- crates/kiana-codemode/src/runtime/vm.rs` 仔细确认已有修改内容，切分时基于磁盘当前文件原样搬移，100% 保留已有修复逻辑！
3. **严禁触碰 `crates/kiana-codemode/src/runtime/vm*` 之外的任何文件**：`crates/kiana-codemode/src/runtime/mod.rs` 已有 `pub mod vm;` 无需改动；`execution.rs`、`wasm.rs`、`tests/`、`Cargo.toml` 均不得改动（其中多个文件有已有本地修改）。
4. **纯结构移动，零语义改动**：
   - 不改任何业务逻辑、协议帧格式、错误文案、日志格式、WASM/QuickJS 初始化顺序或属性；
   - 允许的改动：(a) 新增 `mod`/`use`/`pub use`/`pub(crate) use` 声明；(b) 每个新子模块顶部 2–4 行简体中文 `//!` 模块文档；(c) 因跨子模块访问所需的 `pub(super)`；(d) 若 `start_vm`（当前约 2,400 行）内部包含多个清晰的独立闭包/宿主函数注册块/状态结构，可将其拆为语义等价的私有子模块辅助函数（逐语句等价移动，不改控制流与错误处理）。
5. **100% 保持外部公开路径兼容**：`kiana_codemode::runtime::vm::{StartVmOptions, VmSession, StartVmError, start_vm}` 及所有 `pub`/`pub(crate)` 项在 `mod.rs` 原样重导出！
6. **禁止运行 `cargo fmt` 修改文件**：只允许 `cargo fmt --check`，手工对齐新增/改动行。
7. **统一增量编译环境**（严禁改用 `CARGO_INCREMENTAL=0`，严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S8_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-codemode/src/runtime/vm/*.rs
cargo check -p kiana-codemode --all-targets
cargo check -p kiana-codemode --all-features --all-targets
cargo clippy -p kiana-codemode --no-deps -- -D warnings
cargo nextest run -p kiana-codemode --test-threads 4
rustfmt --edition 2024 --check crates/kiana-codemode/src/runtime/vm/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-codemode/src/runtime/
```
（注：如 `kiana-codemode::sandbox` 出现 `CLAUDE.md` 记录的高负载已知时序 flake `exposes_globals_as_top_level_functions_without_recording_them_as_calls`，单独重跑 1 次确认即可。）

完成后将中文结果报告（含子模块行数表、重导出清单、已有本地修复保留核对、验证输出）写入 `docs/plans/slices/W1-S8_result.md`。
