# Slice W16-S3: `kiana-compaction` — 清零 3 项 P0 (`CMP-01/02/03`) + **CliffCompaction (`2609.26779`)** + 思维链签名续接 (`forgecode`) + 恢复/注入/Work 隔离修复 (`CMP-04/07/08/09`)

## 背景与范围
- 负责 crate：`crates/kiana-compaction`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持 100% 纯 Rust WASM 可移植 0 blockers！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-compaction.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§8 `forgecode`、§2.1 论文 `2609.26779` CliffCompaction）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`CMP-01` [P0]：接线 `ptl.rs` / `run_compaction_pipeline` / `check_split_turn_pairing` 并消除超窗摘要死锁**
   - 在 `compaction/summary.rs::generate_summary_with_usage` 与 `pipeline.rs::generate_structured_summary` 实现多窗口预算折叠（`summary_input_budget = floor(window * 0.8) - output_reserve`，单条超长消息截断）+ context overflow 减半重试；
   - 真正接线 `ptl.rs` 头部组截断与 `check_split_turn_pairing`（禁止在 `tool_call` 与其 `tool_result` 间切断！）。
2. **`CMP-02` [P0]：修复 `prune_tool_outputs` 忽视 `ContextEdit`/压缩边界、抹除摘要证据与 `ArtifactRead` 保护失效**
   - 让 `prune_tool_outputs` 感知既有 `SessionEntry::ContextEdit` 替换与最新 `compaction` 边界，跳过已替换条目、不覆写 artifact 路径、修复 `ArtifactRead` 保护匹配协议；确保不在摘要前提前销毁待摘要证据！
3. **`CMP-03` [P0]：修复结构化摘要与回退压缩静默数据损坏**
   - `StructuredSummary::parse` 解析前剥离尾部 `<read-files>`/`<modified-files>` 并显式识别 `---` + `**Turn Context (split turn):**` 分界；
   - 修复 `merge_structured` 累积幻影任务与 `build_fallback_result` 丢弃 `previous_summary` 的数据丢失 Bug！
4. **论文 `2609.26779` `CliffCompaction` + `forgecode` 思维链签名迁移（新增 `src/cliff.rs` ≤ 340 行，导出自 `lib.rs`）**：
   - 实现 `CompactionMode::{Summarization, Cliff}` 与 `cliff_compact(...)`：
     - 仅在预算阈值 $B$ 触发（中间严格 append-only 保 KV-Cache）；
     - 零 LLM 调用，直接丢弃旧压缩块 $C_{t-1}$（杜绝摘要套摘要漂移）；
     - 保留 `<= 500` 字符短工具输出，大输出裁剪并保留**可精确重放的工具调用签名**（工具名、路径、关键参数，按同文件/资源去重保留最后一次有效操作）；思考块截断至 `<= 300` 字符；原样保留 System Prompt + 首条任务 + 最近 $K$ 轮；
     - 提取被压缩段中**最后一条**带 `reasoning_details`/thinking signature 的记录并迁移注入首个幸存 Assistant 消息，防止推理链签名断裂报错！
5. **`CMP-04`/`07`/`08`/`09` [P1]：KV-Cache 护栏、恢复选新取旧修复、XML 逃逸与 Work 作用域隔离**
   - 修复 `recovery.rs` `.iter().find(...)` 选旧弃新 Bug，严格取选中的最新快照；
   - 对 `<conversation>`/`<previous-summary>`/`<post-compaction-recovery>`/`<read-files>`/`<modified-files>` 实施大小写不敏感边界标签转义（防间接提示注入 Delimiter Breakout！）；
   - 修复 `preparation.rs::prepare_compaction_scoped` 先调用 `recovered_path_entries` 并在过滤 `entries` 后显式重建 `messages`（杜绝跨 Work 泄漏！）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-compaction -- --check
cargo check -p kiana-compaction --all-targets
cargo clippy -p kiana-compaction --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-compaction --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S3_result.md`。
