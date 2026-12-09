# Slice W16-S9: `kiana-ui-kit` — 清零 2 项 P0 (`UIKIT-001` OSC 8/控制符注入 + `UIKIT-002` Myers Diff 熔断) + 消除全局 THEME panic 与修复 Unified Diff (`UIKIT-003/005`)

## 背景与范围
- 负责 crate：`crates/kiana-ui-kit`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-ui-kit.md`（重点 `UIKIT-001/002/003/005`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`UIKIT-001` [P0 · 封堵终端控制序列与 OSC 8 超链接逃逸注入]**：
   - 修复 `src/auth_url.rs`（`AuthUrlComponent::new` / `set_hint`）：严格校验外部 `url` 仅允许 `http://`/`https://`、禁止任意 C0/C1 控制字符（含 `\x1b`/`\x07`/`\x9b`/`\r`/`\n`）与 BiDi 字符、限制 URL 长度上限，展示文本同步经 `kiana_tui::sanitizer::sanitize_single_line` 清洗；非法 URL 拒绝发射 OSC 8 并以清洗后纯文本展示；
   - 在 `render_diff` / `render_diff_page` 入口对外部输入文本强制清洗终端控制序列，杜绝恶意文件内容向终端注入逃逸码！新增红队逃逸测试！
2. **`UIKIT-002` [P0 · 为词级 Myers Diff 增加严格规模熔断防 UI 冻结/OOM]**：
   - 在 `src/diff.rs` 为词级行内 diff（`render_intra_line_diff` / `diff_words`）增加严格护栏上限（如 `MAX_INTRA_LINE_BYTES = 8 * 1024`、`MAX_INTRA_LINE_TOKENS = 512`、`MAX_EDIT_DISTANCE = 256` 及总行数/总字节熔断）：超限时自动优雅退化为整行着色，彻底消除单线程 UI 冻结/OOM！补充超大压缩 JS 单行（100 KiB）毫秒级完成回归测试！
3. **`UIKIT-003`/`005` [P1]：消除 7 处全局 `THEME` 未初始化 `expect` panic + 修复 Unified Diff 全灰失色 Bug**：
   - 提供零 panic 主题解析辅助（全局未初始化时回退内置默认无色/默认 `Theme`），消除全部 `expect("theme must be initialized ...")`；
   - 修复 `render_diff_page` `default_style` 条件误绕过 Unified Diff 解析导致标准 patch 全灰失色的 Bug！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-ui-kit -- --check
cargo check -p kiana-ui-kit --all-targets
cargo clippy -p kiana-ui-kit --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-ui-kit --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S9_result.md`。
