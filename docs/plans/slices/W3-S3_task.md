# W3-S3 任务书：`kiana-env-client` 消除重复 `format_js_number` + 纯结构拆解 `ssh.rs`（2,992 行）

## 目标
本切片独占 `crates/kiana-env-client`，完成两件事：
1. **消除重复 `fn format_js_number`（Phase 0 `--check-dag` 门禁清零 #1）**：
   - `crates/kiana-env-client/Cargo.toml` 第 18 行已经依赖 `kiana-json`！
   - 核实 `kiana_json::js_num::to_radix_string(value, 10)` 与 `crates/kiana-env-client/src/lib.rs:225` 所需的 JS `String(number)` 语义（`NaN`→`"NaN"`、`±Infinity`、`-0.0`→`"0"`、`1e21`/`1e-7`）100% 逐字节等价；
   - 删除 `crates/kiana-env-client/src/lib.rs` 中重复定义的 `fn format_js_number` 与其私有 `decompose_number` 辅助（确保本 crate 内不再出现 `fn format_js_number` 定义！），改由薄封装函数（例如 `pub(crate) fn js_number_string(value: f64) -> String { kiana_json::js_num::to_radix_string(value, 10) }`）调用 `kiana-json`，并同步更新调用点与既有单测 `format_js_number_matches_javascript_string_conversion` 验证逐字节一致！
   - **完整保留 `crates/kiana-env-client/src/lib.rs` 当前工作树已有的未提交修改**！
2. **纯结构拆解 `crates/kiana-env-client/src/ssh.rs`（2,992 行 → 目录模块）**：
   - 将 `ssh.rs` 纯结构拆分为职责清晰的目录模块 `crates/kiana-env-client/src/ssh/{mod,...}.rs`，目标每个新生产子模块 ≤ 600 行（测试拆入 `tests.rs`），零逻辑改动、零公开路径破坏、零新增 warning；
   - **100% 保留 `ssh.rs` 当前工作树已有的未提交修复**！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-env-client/src/lib.rs`（及 crate 内直接调用旧 `format_js_number` 的内部文件，先 grep 确认调用点清单！）
- DELETE（转目录模块后移除原单文件）`crates/kiana-env-client/src/ssh.rs`
- NEW `crates/kiana-env-client/src/ssh/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W3-S3_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **严禁修改 `Cargo.toml` / `Cargo.lock`**（保留 `ryu` 依赖暂不动以免动 `Cargo.lock`），100% 保留 `lib.rs`、`connection.rs`、`ssh.rs` 当前工作树已有本地改动！
3. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
4. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S3_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

rg -n "fn format_js_number\b" crates/kiana-env-client/ || echo "CLEAN: zero hits"
wc -l crates/kiana-env-client/src/ssh/*.rs
cargo fmt --check -p kiana-env-client
cargo check -p kiana-env-client --all-targets
cargo clippy -p kiana-env-client --no-deps -- -D warnings || cargo clippy -p kiana-env-client --no-deps
cargo nextest run -p kiana-env-client --lib --test-threads 4
git status --short -- crates/kiana-env-client/
```

完成后将中文结果报告写入 `docs/plans/slices/W3-S3_result.md`。
