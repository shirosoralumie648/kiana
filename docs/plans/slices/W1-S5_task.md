# W1-S5 任务书：替换 `kiana-memory` 禁用 `serde_json::to_string` 并全 Crate 审计

## 目标
消除 `kiana-memory` 生产代码中违规使用的 `serde_json::to_string`（违反 `CLAUDE.md` 硬约束 #3），并审计整个 `crates/kiana-memory/src/` 确保零残留，补充确定性序列化回归测试。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-memory/src/entry.rs`
- （仅若审计发现 `crates/kiana-memory/src/` 其他未在工作树被改动的生产文件也有非测试 `serde_json::to_string` 才改；先核实清单！）
- NEW `docs/plans/slices/W1-S5_result.md`

## 硬约束
- **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
- **绝对保留工作树已有本地改动**：`crates/kiana-memory/{Cargo.toml,src/{extract,lock,recall,service,store}.rs,tests/lock_timeout.rs}` 当前已有未提交修改，严禁回退或随意修改！
- **依赖零变化**：`kiana-memory` 已依赖 `kiana-json`，严禁修改 `Cargo.toml` / `Cargo.lock`。
- **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
- **统一增量编译环境**（严禁改用 `CARGO_INCREMENTAL=0`）：
  ```bash
  export CARGO_INCREMENTAL=1
  export RUSTC_WRAPPER=
  export CARGO_TARGET_DIR=/data/cargo-target
  export CARGO_BUILD_JOBS=4
  ```

## 现状事实与精确改法（已核对）
1. `crates/kiana-memory/src/entry.rs:657-659`：
   ```rust
   fn json_string(value: &str) -> String {
       serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
   }
   ```
   - 核实 `crates/kiana-json/src/js_string.rs` 的 `js_quote`（或 `kiana_json::js_string::js_quote`）输出格式：包含双引号、完整转义控制字符/反斜杠/双引号/lone surrogate，与 JSON 字符串字面量完全兼容且确定性无 panic。
   - 将 `json_string(value: &str)` 改为委托 `kiana_json::js_string::js_quote(value)`（并检查 `entry.rs` 顶部 import，无多余 unused import）。
2. 全 crate 静态审计：
   - 运行 `rg -n "serde_json::to_string" crates/kiana-memory/src/` 核查是否存在任何其他非测试区 `serde_json::to_string` / `serde_json::to_string_pretty`（若有且位于非冲突文件，一并替换为 `kiana_json` 对应 API；若位于已有未提交修改文件，保留已有改动做最小单行替换并说明）。
3. 回归测试：
   - 在 `entry.rs` 既有 `#[cfg(test)] mod tests` 中补充 1 条简洁单测（确保 `entry.rs` 内联测试不超过 150 行红线，否则放入 `crates/kiana-memory/tests/write_contract.rs` 或 `index_and_validation.rs` 之前先检查 `entry.rs` 当前内联测试行数——当前 `entry.rs` 仅 726 行，测试区仅 65 行，空间充足！），覆盖普通字符串、引号、反斜杠、换行、控制字符与 Unicode 往返解析一致。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S5_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

rg -n "serde_json::to_string" crates/kiana-memory/src/ || echo "CLEAN: zero hits"
cargo fmt --check -p kiana-memory
cargo check -p kiana-memory --all-targets
cargo clippy -p kiana-memory --no-deps -- -D warnings
cargo nextest run -p kiana-memory --test-threads 4
git diff --stat -- crates/kiana-memory/src/entry.rs
```

完成后将中文结果报告写入 `docs/plans/slices/W1-S5_result.md`。
