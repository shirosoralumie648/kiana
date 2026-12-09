# Slice `W20-S4`: `kiana-tui` PRD Stage 0 止血与细节打磨（`TUI-PM-03/05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-tui/**` 与结果报告 `docs/plans/slices/W20-S4_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；必须保持 `--no-default-features` 与 `--target x86_64-pc-windows-msvc` 零错误零警告！
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-tui.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-tui` 行。

## 2. 核心整改清单（`TUI-PM-03/05/06/07` 全清）
1. **`TUI-PM-03` [Must-Have] 主屏单行超宽安全截断不 `panic!` + 括号粘贴超时逃生舱**：
   - 彻底消除主屏渲染单行超宽时触发 `panic!` 杀掉会话的缺陷（含清理 JS 术语报错），改为安全截断 + 写入结构化诊断日志，保持界面持续可交互；
   - 为括号粘贴（bracketed paste `ESC[200~` .. `ESC[201~`）增加超时逃生舱与硬上限，防止断流丢尾符导致输入框永久假死。
2. **`TUI-PM-05` [Quick-Win] 清除三处“露馅”细节**：
   - 修复 `[paste #1undefined]` 占位符污染；
   - 移除 `SelectList` 硬编码命令文案，改为由调用方传入/合理中性空态；
   - 修复 `Input` 鼠标点击落点偏 1 列的问题。
3. **`TUI-PM-06` [Quick-Win] 补齐人话提示与可发现性**：
   - `CancellableLoader` 默认展示 `(Esc to cancel)` 取消提示；
   - 消除搜索栏展示原始 `"Unbound"`；
   - 键位配置遇到无效/错写键名时输出结构化可读警告而非静默丢弃。
4. **`TUI-PM-07` [Quick-Win] Markdown 表格对齐与统一模糊搜索**：
   - 补齐 Markdown 表格右对齐（`---:`）与居中对齐（`:---:`）渲染（兼容 CJK 宽字符宽度）；
   - 统一 `SelectList` 与 `SettingsList` 的模糊搜索匹配与排序体验。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖超宽行安全截断、括号粘贴丢尾超时恢复、无 `[paste #1undefined]`、`Input` 点击列对齐、Markdown 表格右/居中（含中文）及模糊搜索。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-tui -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-tui --no-default-features
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-tui --target x86_64-pc-windows-msvc
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-tui --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-tui --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S4_result.md`。
