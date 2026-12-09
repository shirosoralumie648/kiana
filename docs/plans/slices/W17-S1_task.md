# Slice `W17-S1`: `kiana-export` P0 XSS/模板破坏修复 + 密钥脱敏与多格式基础

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-export/**` 与结果报告 `docs/plans/slices/W17-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作（`commit/checkout/reset/stash/clean`）；禁止在生产/wire 路径使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`（统一使用 `kiana-json`）。
- **依赖前置**：`kiana-theme`（`W16-S7`）、`kiana-core`（`W15-S6`）、`kiana-session-core`（`W16-S2`）均已完成；可先阅读 `reports/crate-gap-audit/kiana-export.md`。

## 2. 核心整改清单（P0 全清 + 高 ROI P1）
1. **`EXP-001` [P0 Security] 主题导出色 `<style>` 逃逸 XSS & CSP / Referrer / DOM 净化**：
   - 在 `crates/kiana-export/src/index/theme.rs` 与 `html.rs` 对所有写入 CSS 的颜色值实施严格白名单校验：仅允许合法 `#RGB`/`#RGBA`/`#RRGGBB`/`#RRGGBBAA`、`rgb(...)`/`rgba(...)`/`hsl(...)`/`hsla(...)`/`oklch(...)` 纯安全字符集，严禁 `;`、`{`、`}`、`<`、`>`、`"`、`'`、`\`、`url(`、`expression(`、`@import`；非法值强制回退安全派生色。
   - 在 `crates/kiana-export/src/assets/template.html` 增加 `<meta name="referrer" content="no-referrer">` 与严格 CSP（`default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none';`）。
   - 在 `crates/kiana-export/src/assets/template.js` 为所有生成 `<a>` 强制附带 `target="_blank" rel="noopener noreferrer"`，对 `javascript:`/`vbscript:`/`data:text/html` 链接协议消毒，对 `renderedTools` 与 Markdown HTML 输出实施轻量 DOM 净化白名单（剥离 `<script>`/`<iframe>`/`<object>`/`<embed>`/`<style>` 及 `on*` 事件属性，仅放行安全 ANSI `<div class="ansi-line">` 与受限 inline `style`）。
2. **`EXP-002` [P0 Correctness] 移除 `js_replace_first` 的 JS `$` 元字符替换破坏**：
   - 彻底移除 `js_replace_first` 对 `$$`/`$&`/`$`/`$'` 的元字符解释逻辑，改为纯字面量单遍模板分段拼接（按固定占位符切分并依次写入 `String`/`BufWriter`，杜绝二次占位符替换与 `highlight.min.js` 中 `$&` / `\\$$` 规则被破坏）。
   - 对所有内联 `<script>` 内容安全转义 `</script`（大小写不敏感，如替换为 `<\/script`）以及 `<!--`，防止会话数据或资产闭合 `<script>` 标签。
   - 同步更新 `crates/kiana-export/tests/assets.rs` 与 `tests/export_html_golden.rs` 至修正后的 Kiana Native 正确基线。
3. **`EXP-003` [P1 Security] 导出密钥脱敏与敏感元数据裁剪**：
   - 在 `ExportOptions` 中新增 `redact: RedactPolicy`（`Off` / `Secrets` / `FullSanitize`，默认保持向后兼容或提供显式构造函数，同时提供 `include_system_prompt: bool` / `include_tools: bool` / `strip_images: bool`，全部带 `Default` 兼容现有调用方）。
   - 实现 `SessionData` 深度脱敏遍历（复用 `kiana-core` 或本 crate 统一脱敏规则：覆盖 PEM 私钥、`sk-*`/`ghp_*`/`AKIA*`/`Bearer ...`/密码键值，以及 `FullSanitize` 下的 `header.cwd` 家目录路径脱敏）。
4. **`EXP-005` [P1 Functionality] Markdown / 纯文本导出基础 + 只读 `export_from_file`**：
   - 新增无损 `export_to_markdown` / `ExportFormat::{Html, Markdown, PlainText}` 公共 API（保持现有 `export_to_html` / `export_from_file` 签名向后兼容），并确保离线 `export_from_file` 绝不改写原会话 `.jsonl` 文件。

## 3. 测试与验收（全部必须通过）
- 补充安全红队单测：
  1. 恶意颜色值 `red;}</style><script>alert(1)</script>`、`url(https://evil.example)` 被严格拦截回退，输出 HTML 中不含未转义注入片段；
  2. 会话消息包含 `</script><img src=x onerror=alert(1)>`、`{{CSS}}` 字面量及 `$$` / `$&` 时导出 HTML 完整保真且不破坏脚本/不二次替换；
  3. `template.html` 必含 `no-referrer` 与 CSP；`RedactPolicy::Secrets` 正确脱敏 API Key/Bearer/PEM；`export_from_file` 保持源文件 mtime/内容零改写。
- 架构与代码规范：遵守 `.config/arch-ratchet.json` 行数/函数长度上限；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-export -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-export --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-export --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W17-S1_result.md`。
