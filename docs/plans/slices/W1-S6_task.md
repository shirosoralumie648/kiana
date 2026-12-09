# W1-S6 任务书：纯结构拆解 `crates/kiana-tui/src/alt_screen.rs`（5,113 行 → 目录模块）

## 目标
参照本仓库已成功的 `agent_session.rs` 目录模块纯移动拆解实践（`docs/plans/scratch/common_rules.md`），对当前全仓 `kiana-tui` 最大的逻辑巨石文件 `crates/kiana-tui/src/alt_screen.rs`（5,113 行，工作树无本地修改）做一次**纯结构移动重构**，将其拆分为职责清晰、内聚度高的目录模块 `crates/kiana-tui/src/alt_screen/{mod,...}.rs`，目标每个子模块生产代码尽量 ≤ 600 行（若单个天然聚合的大函数/强耦合 impl 略超 600 行，保持语义完整优先，绝不为凑行数拆碎函数逻辑，但绝不留 >1,000 行的新子模块！）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE（转目录模块后移除原单文件）`crates/kiana-tui/src/alt_screen.rs`
- NEW `crates/kiana-tui/src/alt_screen/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W1-S6_result.md`

## 硬约束（逐条严格遵守）
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`（使用文件系统操作或 `/tmp` 下 Python 脚本切分，不要在仓库里留下临时脚本！）。
2. **严禁触碰 `crates/kiana-tui/src/alt_screen*` 之外的任何文件**：`crates/kiana-tui/src/lib.rs` 已有 `pub mod alt_screen;` 无需改动；`main_screen.rs`、`terminal.rs`、`tui.rs`、`tests/`、`benches/`、`Cargo.toml` 均不得改动（其中多个文件有已有未提交修改，严禁触碰！）。
3. **纯结构移动，零语义改动**：
   - 不改任何业务逻辑、算法、名称、字符串常量、错误文案、注释文字、属性或语句顺序；
   - 允许的改动仅限：(a) 新增 `mod`/`use`/`pub use`/`pub(crate) use` 声明；(b) 每个新子模块顶部的 2–4 行简体中文 `//!` 模块文档（说明本文件放什么、被谁使用）；(c) 因跨子模块访问必须添加的 `pub(super)` 可见性修饰（绝不把私有项升级为 `pub` 或 `pub(crate)`，原来就是 `pub`/`pub(crate)` 的保持原样）。
4. **100% 保持外部公开路径兼容**：所有 `kiana_tui::alt_screen::*` 和 `crate::alt_screen::*` 的 `pub` / `pub(crate)` 路径必须在 `mod.rs` 通过精准 `pub use` / `pub(crate) use` 保持完全一致！
5. **禁止运行 `cargo fmt` 修改文件**：只能 `cargo fmt --check`；新增/改动的 `use`/`mod`/`pub(super)` 行手工按 rustfmt 100 列风格对齐。
6. **切分方法建议**：文件 5,113 行，不要一次性把整文件全量硬塞进编辑工具；先用只读 Python 扫描全部顶层分节注释、`struct`/`enum`/`impl`/`fn` 锚点与行号，在 `/tmp/` 写切分脚本按锚点精确切块，再用增量 `cargo check -p kiana-tui --all-targets` 逐个补齐 `use` 与 `pub(super)`，最后删除 `/tmp/` 临时脚本。
7. **统一增量编译环境**（严禁改用 `CARGO_INCREMENTAL=0`，严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 推荐拆解方向（先扫实际源码锚点后再定最终边界）
基于源码结构预览，可自然拆为约 8–10 个高内聚子模块（具体边界以源码实际锚点为准）：
- `mod.rs`：顶层 `//!` 文档、子模块声明、`pub use` 重导出、`TuiAltScreen` 结构体与精简入口；
- `types.rs`：公开选项/结果类型（`CopySelectionResult`、`CopySelectionDispatch`、`CopySelectionStatus`、`TuiAltScreenOptions` 等）及内部数据结构（`SelectionPoint`/`SelectionRange`/`MouseTarget`/`ActiveSearch`/`DispatchOutcome` 等）；
- `state.rs`：`AltState` 结构体及其 `impl AltState`；
- `proxies.rs`：`SharedProxy`、`DocumentComponent`、`ComponentIdentity`、`AltScreenHooks` 等适配层；
- `selection.rs`：文本选区、拖拽与剪贴板复制逻辑；
- `search.rs`：交互式搜索、高亮与跳转逻辑；
- `mouse.rs`：SGR 鼠标事件、滚轮、滚动条拖拽、点击目标分发；
- `render.rs`：视口渲染、行切片、Kitty 图片缓存、差异绘制与重绘决策；
- `traits.rs`：`impl Component` / `impl Tui` / `impl ViewportTui for TuiAltScreen`；
- `tests.rs`（若原文件有内联 `#[cfg(test)]` 块，单独抽出到 `tests.rs` 并由 `mod.rs` 用 `#[cfg(test)] mod tests;` 挂载）。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S6_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-tui/src/alt_screen/*.rs
cargo check -p kiana-tui --all-targets
cargo clippy -p kiana-tui --no-deps -- -D warnings
cargo nextest run -p kiana-tui --test tui_alt_screen --test tui_render --test tui_shrink --test mouse_components --test wheel_scroll --test overlay_non_capturing --test-threads 4
cargo nextest run -p kiana-tui --lib --test-threads 4
rustfmt --edition 2024 --check crates/kiana-tui/src/alt_screen/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-tui/src/
```

完成后将中文结果报告（含子模块行数表、重导出清单、新增 `pub(super)` 摘要、验证输出）写入 `docs/plans/slices/W1-S6_result.md`。
