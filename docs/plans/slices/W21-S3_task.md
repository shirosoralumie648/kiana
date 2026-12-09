# Slice `W21-S3`: `kiana-ext-api` PRD Stage 0 Quick-Win 清零（`GAP-05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-ext-api/**` 与结果报告 `docs/plans/slices/W21-S3_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-ext-api.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.3 & §15.4 `kiana-ext-api` 行。

## 2. 核心整改清单（`GAP-05/06/07`）
1. **`GAP-05` [Quick-Win] 默认审批卡尊重 `dangerous: true` 且单作用域不重复弹窗**：
   - 当审批请求标记 `dangerous: true` 时，默认焦点落在安全取消/拒绝选项而非 `Allow once`；仅单个可选作用域时免除多余二级选择弹窗。
2. **`GAP-06` [Quick-Win] 区分超时与用户拒绝，升级契约解析报错**：
   - 将等待 UI 确认超时的错误与用户显式拒绝拆分为独立可区分原因；优化契约解析报错文案附带修复提示。
3. **`GAP-07` [Quick-Win] 统一 `timeout` 毫秒语义说明并提供 `ToolDefinition` 最小构造器/Builder**：
   - 明确并统一超时单位（补 `timeout_ms` 友好命名/文档校验，避免 ms 与 s 混用踩坑）；为 20 字段 `ToolDefinition` 提供人体工学最小构造器/Builder 降低扩展作者样板代码。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-ext-api -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-ext-api --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-ext-api --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
