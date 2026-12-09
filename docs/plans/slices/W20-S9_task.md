# Slice `W20-S9`: `kiana-headless-protocol` PRD Stage 0 Schema 清洗与审批/帧限修复（`PM-04/05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-headless-protocol/**` 与结果报告 `docs/plans/slices/W20-S9_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-headless-protocol.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.4 & §15.4 `kiana-headless-protocol` 行。

## 2. 核心整改清单（`PM-04/05/06/07` 全清）
1. **`PM-04` [Quick-Win] 清理 27 个被 `EventContext` 覆盖的 Schema description 并统一文档**：
   - 修复 `schemars` 派生导出中 `EventContext` 注释污染覆盖 27 个 `StreamEvent` 变体 `description` 的缺陷，为各事件变体与核心字段补齐简洁、准确、语种一致的 Schema 文档注释，并同步更新对应的黄金 Schema 快照测试。
2. **`PM-05` [Quick-Win] 外部权限审批 `allow` 免强传空 `"updatedInput": {}`**：
   - 反序列化外部权限审批响应 `allow` 时，`updatedInput` 设为可选（`#[serde(default)]`），允许调用方直接发送 `{"behavior":"allow"}` 而不再因漏传空对象被判非法（同时完全向后兼容携带 `updatedInput` 的既有载荷）。
3. **`PM-06` [Quick-Win] 协议报错精确字段定位与脱敏截断**：
   - 改进协议解析/校验错误消息：精确定位出错字段与期望类型，严禁把超长或含潜在密钥/token 的原始 JSONL 整行倾倒到错误文本中（截断上限 ≤ 160 chars 且对 `api_key`/`token`/`secret`/`authorization` 等值脱敏）。
4. **`PM-07` [Quick-Win] `JsonlLineReader` 超限显式报错与可协商帧上限**：
   - 修复 `JsonlLineReader::push_bytes` 静默丢弃超限帧的隐患，改为显式返回结构化超限错误（包含上限字节数）；
   - 解除 `pump_jsonl` 硬编码 8 MiB 限制，提供可配置/可协商的帧上限参数（默认保持 8 MiB 向后兼容）。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖 Schema 变体描述互不被 `EventContext` 覆盖、审批 `allow` 省略 `updatedInput` 通过、超长敏感原始行被脱敏截断、`JsonlLineReader` 超限显式报错与可配置 `pump_jsonl` 上限。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-headless-protocol -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-headless-protocol --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-headless-protocol --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S9_result.md`。
