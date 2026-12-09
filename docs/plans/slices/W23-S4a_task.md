# Slice `W23-S4a`: `kiana-chord` Stage 2 全量闭环（Schema 报错内联建议、`WireError` 保真、字节预算背压、结构化 Key Diff、`OutputBuffer` 去 CSI 与 `find_work_by_file` · `CHORD-PM-01/02/03/04/08/09/10`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-chord/**` 与结果报告 `docs/plans/slices/W23-S4a_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-chord.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-chord` 行。

## 2. 核心整改清单（`CHORD-PM-01..04, 08..10` 全清，实现 `kiana-chord` 10/10 全量闭环）
1. **`CHORD-PM-01` [Must-Have] Schema 校验报错内联修复建议与优先级排序**：
   - 在 Schema 校验诊断中优先报告核心缺失必填/类型不匹配错误（不让 `additionalProperties` 噪音挤占前 3 条配额），并对未知键提供近似拼写建议（`Did you mean ...?`）及修复提示。
2. **`CHORD-PM-02` [Must-Have] 跨链路 `WireError` 保留 `ChordError.details` 与错误链**：
   - 修复跨链路 `WireError` 编解码静默丢弃结构化 `details` 与错误链的问题，并停止误剥普通错误消息的前缀。
3. **`CHORD-PM-03` [Must-Have] 慢消费者降级（`PendingOps`）字节预算背压与可观测状态**：
   - 为 `PendingOps` 引入显式有界字节预算与降级统计/事件回调，避免单条超大 payload 绕过条数上限导致内存暴涨或黑盒丢消息。
4. **`CHORD-PM-04` [Must-Have] 改善 Rust 开发者心智模型**：
   - 消除 `~kind` 隐形陷阱（补齐清晰类型辅助与构造器）、文档化与厘清上下文边界，收拢或标清纯历史空壳 API。
5. **`CHORD-PM-08/09/10` [Should/Nice-to-Have] 结构化 Key Diff、`OutputBuffer` 完整去 CSI + Head/Tail 保留、`find_work_by_file` 与便捷工具**：
   - 升级数组 `delta/diff` 支持按稳定主键字段（如 `id`/`key`）识别项更新而非对独立 JSON 对象一律退化为整段 `Splice`；
   - 修复 `OutputBuffer` 消毒只删 `ESC`/`\r` 却遗留 `[31m` 残影的缺陷（完整剥离 ANSI CSI/OSC 转义序列），支持 Head+Tail 双端保留；
   - 提供轻量的文件级 Work 倒排索引辅助结构 **`FileWorkIndex` / `find_work_by_file`**（便于上层 O(1) 反查某文件关联的活跃/历史 Work），补齐 `context::with_timeout` 与协议帧单行日志摘要辅助。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-chord -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-chord --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-chord --features sqlite-node --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-chord --test-threads 4
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
