# Slice `W21-S6`: `kiana-tools` PRD Stage 0 Quick-Win 清零（`PM-04/05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-tools/**` 与结果报告 `docs/plans/slices/W21-S6_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-tools.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §6.5 & §15.4 `kiana-tools` 行。

## 2. 核心整改清单（`PM-04/05/06/07`）
1. **`PM-04` [Quick-Win] `edit` 补真实 `replaceAll` 去幽灵报错 + `read` 开行号保续读脚注**：
   - 为 `edit` 工具真实接入 `replace_all`（兼容 `replaceAll` 别名）参数并修正多处匹配错误提示（不再引用不存在的幽灵选项或误导模型幻觉调用）；
   - 修复 `read` 开启行号后丢失截断续读脚注（`offset`/`limit` 续读指引）的缺陷。
2. **`PM-05` [Quick-Win] Jupyter Notebook 分离图表与文本字符预算**：
   - 修复含 base64 图片/图表的 Notebook 单元格因图片编码占用字节导致正文文本被 10,000 字符上限整体误杀的问题（将图像附件与文本预算独立计量）。
3. **`PM-06` [Quick-Win] 升级 `lsp`/`notebook_edit`/`apply_patch`/`edit` 终端渲染卡片**：
   - 统一这些高频工具的渲染卡片配色、折叠/展开摘要与长 Diff 有界防刷屏排版（同时顺带兼容 `kiana-lsp` W20-S7/W22-S3 提供的结构化空态与 `disabled` 配置透传）。
4. **`PM-07` [Quick-Win] 清除 Node 底层堆栈味报错 + `ENOENT` 相似文件名 `Did you mean?` 纠错**：
   - 替换 Node 味路径报错，文件不存在时扫描同目录提供 1–3 个最接近文件名候选与跨平台可读提示。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-tools -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-tools --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-tools --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
