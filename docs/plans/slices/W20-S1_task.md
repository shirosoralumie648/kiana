# Slice `W20-S1`: `kiana-json` PRD Stage 0 全部 Must-Have + Quick-Win（`KJ-PM-01..06`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-json/**` 与结果报告 `docs/plans/slices/W20-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；保持 **WASM 严格可移植（`check_wasm_portability.py` 0 blockers）**；不破坏既有 JS 语义保真（`format_js_number`、`sort_js_keys`、现有黄金兼容测试 100% 通过！）。
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-json.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-json` 行。

## 2. 核心整改清单（`KJ-PM-01..06` 全清）
1. **`KJ-PM-01` [Must-Have] 结构化诊断错误（精确行列号 + 片段 + 脱敏分级）**：
   - 新增面向配置/CLI 用户的结构化解析诊断类型（如 `JsonDiagnostic` / `format_user_error(&self, redact: bool)`），附精确 `1-based line:col`、出错行摘录与 `^` 指示符、可选密钥脱敏模式（不泄露原始 token/secret 值），同时保留既有 `JsSyntaxError` 向后兼容契约。
2. **`KJ-PM-02` [Must-Have] 增强 LLM 畸形输出容错修复主链**：
   - 在宽容修复通道（如 `repair_llm_json` / 增强 `repair` 管线）中支持剥离 Markdown 代码围栏（```` ```json ... ``` ````）、处理 JSON5 注释/单引号/未引号键、Python 字面量（`True`/`False`/`None`）以及尾逗号修复，并保证对合法 JSON 零副作用。
3. **`KJ-PM-03` [Must-Have] 完整原生 64 位整数解析/流式/Pretty 通路**：
   - 补齐支持完整 `i64`/`u64` 精度（突破 IEEE-754 53 位截断）的原生严格解析、流式解析与 Pretty 序列化通路（如 `parse_native` / `stringify_native_pretty` / 扩展 `native` 模块），确保持久化大整数 ID（如 Snowflake/64 位时间戳）往返零失真。
4. **`KJ-PM-04` [Quick-Win] 零配置 UTF-8 BOM（`\u{FEFF}`）剥离与可视化提示**：
   - 在配置/宽容解析入口（并可提供 `strip_utf8_bom` 公共辅助）统一剥离前导 `\u{FEFF}`；严格 JS 解析遇前导 BOM 时给出明确可读提示（而非晦涩异常）。
5. **`KJ-PM-05` [Quick-Win] 修复失败坐标映射与 `partial::parse` 空输入根因**：
   - 修复路径失败时将错误行列号映射回**原始输入坐标**（而非修复后文本坐标）；修正 `partial::parse` 空输入报 `" is empty"` 并保留内层根因诊断。
6. **`KJ-PM-06` [Quick-Win] DX 摩擦清零**：
   - `stringify_pretty` 扩展支持自定义缩进（含 Tab `\t` 缩进，如 `stringify_pretty_with_indent`）；修正 `repair` 返回真实 `Option`（不可修复返回 `None` 或提供 `try_repair -> Option<String>` 保持旧调用兼容）；在根部公开导出 `is_array_index`；加固 `to_radix_string` 对非法 radix（`<2` 或 `>36`）返回错误/安全降级而不 panic。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖 `KJ-PM-01..06`（含 Markdown 围栏/Python 字面量/JSON5、64 位大整数往返、UTF-8 BOM、Tab 缩进、非法 radix 不 panic、行列号定位与脱敏）。
- 严格遵守 `.config/arch-ratchet.json`（优先独立紧凑子模块）与零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-json -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-json --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-json --test-threads 4
  python3 scripts/check_wasm_portability.py --strict-all
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S1_result.md`。
