# Slice W7-S4: `kiana-interactive` — `LocalTimer` 抽离 + `easter-egg` feature 门控 + 清零全仓最后 2 处 `serde_json::to_string` + `interactive_mode.rs` 拆分

## 背景与范围
- 负责 crate：`crates/kiana-interactive`（**严禁修改任何其他 crate 或顶层 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-interactive` 中有多个既有未提交修改（含 `Cargo.toml`、`components/easter_egg_3d.rs`、`interactive_mode.rs` 等），**必须基于磁盘上当前最新内容修改/拆分，100% 保留既有修改，严禁回退**！
- **严禁**新增外部 Cargo 依赖或改动 `Cargo.lock`；仅允许在 `crates/kiana-interactive/Cargo.toml` 增加可选 feature `easter-egg = []`（不加入 `default`）。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的 4 项具体任务

### 任务 1：将 `LocalTimer` 从 `components/easter_egg_3d.rs` 抽离到独立模块 `components/local_timer.rs`
- 创建 `crates/kiana-interactive/src/components/local_timer.rs`（≤ 150 行），承载 `LocalTimer` 及其构造/trait impl（原定义位于 `components/easter_egg_3d.rs`）。
- 在 `crates/kiana-interactive/src/components/mod.rs` 声明 `pub mod local_timer;`。
- 将 `components/armin.rs`、`interactive_mode/extension_ui/mod.rs` 及 `components/status_indicator.rs`（如有引用）中对 `easter_egg_3d::LocalTimer` 的引用改为 `crate::components::local_timer::LocalTimer`（同时在 `components::easter_egg_3d` 中 `pub use super::local_timer::LocalTimer;` 保持绝对向后兼容）。

### 任务 2：将 3,733 行 3D 彩蛋引擎门控到可选 feature `easter-egg`（默认关闭）
- 在 `crates/kiana-interactive/Cargo.toml` 添加：
  ```toml
  [features]
  default = []
  easter-egg = []
  ```
- 将原有 3,733 行的 3D 渲染引擎实现放进 `#[cfg(feature = "easter-egg")]`（例如把 `components/easter_egg_3d.rs` 转为轻薄入口模块 `components/easter_egg_3d.rs` 或 `components/easter_egg_3d/mod.rs`，在 `#[cfg(feature = "easter-egg")]` 下编译完整 3D 实现，在 `#[cfg(not(feature = "easter-egg"))]` 下提供零开销回退 stub）。
- **关键兼容要求（确保 `tests/public_api.rs` 和 `/arminsayshi` 2D 退化在默认 build 下 100% 编译并通过！）**：
  - 在 `#[cfg(not(feature = "easter-egg"))]` 分支，保留稳定公开符号：`LocalTimer`（重导出自 `local_timer`）、`EasterEgg3d`、`EasterEgg3dAnimation`（最小 stub）、`play_armin_3d(&mut InteractiveRenderer) -> bool`（返回 `false`，让 `/arminsayshi` 自动优雅降级到 2D `ArminComponent`）、`play_kiana_logo_3d(&mut InteractiveRenderer) -> bool`（返回 `false`）、`play_easter_egg_3d(...)`（异步空操作）；
  - 仅 3D 引擎专测 `crates/kiana-interactive/tests/easter_egg_3d.rs` 顶部加 `#![cfg(feature = "easter-egg")]`；
  - 补充 1 个默认特性测试（验证默认关闭 `easter-egg` 时 `play_armin_3d` / `play_kiana_logo_3d` 返回 `false` 且 `LocalTimer` 独立可用）。
- 验证 **默认构建** 与 **`--features easter-egg` 构建** 两者均 100% 编译通过且测试全绿！

### 任务 3：替换全仓最后 2 处 `serde_json::to_string` 违规（让 `--check-serde` 100% 全绿！）
1. `crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495`：
   - 将 `fn json_stringify(value: &str) -> String` 改为直接调用 `kiana_json::js_string::js_quote(value)`（对 `&str` 行为与 `JSON.stringify` / `serde_json::to_string` 一致，且永不失败无需 `unwrap_or_else`）。
2. `crates/kiana-interactive/src/render_core/approval.rs:1249`：
   - 将 `summarize_args` 中的 `serde_json::to_string(&redacted)` 替换为 `kiana_json::js_object::stringify(&redacted)`（保持 500 字符截断逻辑完全不变）。
- 验证 `python3 scripts/check_architecture.py --check-serde` 返回 **`[PASS] serde`（全仓 0 违规）**！

### 任务 4：纯结构拆分 `crates/kiana-interactive/src/interactive_mode.rs`（4,917 行 → `interactive_mode/` 子模块）
- 注意 `crates/kiana-interactive/src/interactive_mode/` 目录已存在若干子模块（`commands/`、`extension_ui/`、`lifecycle.rs`、`workbench_runtime.rs` 等）。
- 将 `crates/kiana-interactive/src/interactive_mode.rs`（4,917 行）的职责拆出到 `crates/kiana-interactive/src/interactive_mode/` 下的新同级子模块（保留 `interactive_mode.rs` 作为薄模块入口 ≤ 600 行，或者转为 `interactive_mode/mod.rs` — 推荐保留 `interactive_mode.rs` 作为 Rust 2018+ 目录入口文件以尽量减少既有子模块路径抖动，并确保 `interactive_mode.rs` 本身 ≤ **600 行**！），内联 `#[cfg(test)] mod tests` 移至纯测试子模块 `interactive_mode/tests.rs`。
- 严格遵守架构红线：
  - `interactive_mode.rs` 与所有新建生产子模块均 ≤ **600 行**，所有新建/拆分后的生产函数 ≤ **120 行**；
  - 100% 保留 `kiana_interactive::interactive_mode::*` 及 `kiana_interactive::*` 全部公开和 `pub(crate)` API、行为、键盘事件与工作台渲染逻辑不变；
  - 零 `rustfmt` 差异，零新增 `clippy` / `rustdoc` 警告。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-interactive -- --check
cargo check -p kiana-interactive --all-targets
cargo check -p kiana-interactive --features easter-egg --all-targets
cargo nextest run -p kiana-interactive --test public_api --test interactive_mode_workbench --test interactive_mode_extension_ui --test-threads 4
cargo nextest run -p kiana-interactive --features easter-egg --test easter_egg_3d --test public_api --test-threads 4
cargo nextest run -p kiana-interactive --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
git diff Cargo.lock
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-S4_result.md`。
