# Slice W14-S7: `kiana-memory` — 修复 CJK 0% 召回 P0 (`MEM-001`) + **Momento (`2606.00832`)** 易变性锚点 `[STALE]` + 同步/整合/截断修复 (`MEM-002~006`)

## 背景与范围
- 负责 crate：`crates/kiana-memory`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持纯 Rust 以通过 `x86_64-pc-windows-msvc` 交叉检查！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-memory.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§2.10 论文 `2606.00832` Momento）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`MEM-001` [P0]：彻底修复 800ms 必然超时回退与纯中文/CJK 查询 0% 召回**
   - 将 `DEFAULT_PROVIDER_TIMEOUT_MS` 从 `800` 提升至 `2_500`（并保持可配置）；
   - 重构 `recall.rs` 中的 `heuristic_select`：淘汰 `!ch.is_ascii_alphanumeric()`，改为 Unicode 字母数字分词 + CJK 字符/2-gram 切词 + 轻量 BM25 评分（覆盖 `name` + `description` + `body` 正文！），去掉 `terms.is_empty()` 对中文查询的误阻断；
   - 新增中英文混合与纯中文召回集成测试，确保中文查询召回率从 0% 恢复至 100% 命中相关条目！
2. **`MEM-003` + 论文 `2606.00832` (Momento)：双时态元数据与易变性状态锚点 `[STALE]` 再验证门控**
   - 向后兼容扩展 `MemoryEntry` frontmatter v2（完全兼容读取既有 v1 7 字段条目！）：新增可选字段 `created_at_ms`、`updated_at_ms`、`valid_from_ms`、`valid_until_ms`、`superseded_by`、`volatility: MemoryVolatility::{Static, Volatile}`（默认 `Static`）与 `state_anchors: Option<MemoryStateAnchors>`（含 `git_head: Option<String>`、`file_sha256s: BTreeMap<String, String>`、`verify_tool: Option<String>`）；
   - 在召回渲染/校验路径提供确定性 `check_state_anchors(entry, current_git_head, current_file_shas)`：一旦发现锚定 commit 或文件哈希漂移，强制在召回输出标注 `[STALE: anchored state changed — re-verify via <tool>]` 并标记 `requires_reverification = true`！
3. **`MEM-002`/`004`/`005`/`006` [P1]：修复同步 CJK 误杀、审计闭环、毒丸隔离与截断警告丢失**
   - 收紧 `sync_layers.rs` 的 `contains_local_path` 正则，不再误杀含 `/` 的普通中文描述（仅匹配真实本机绝对路径特征如 `/Users/`、`/home/`、`/etc/`、`C:\`、`\\server\` 等）；
   - 修复 `store/index.rs::load_snapshot()` 不再丢弃 `parsed.warnings`，且 `truncated` 准确反映 `!parsed.warnings.is_empty() || rendered.dropped > 0`；单坏文件不锁死全库；
   - 在 `extract/` 中将单调全局 watermark 细化隔离毒丸错误（首次错误不 `break` 阻塞整批其他会话），并把 `memory_summary.md` 纳入 `MemorySnapshot`（解决 `MEM-006` 每轮重复烧 token）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-memory -- --check
cargo check -p kiana-memory --all-targets
cargo check -p kiana-memory --target x86_64-pc-windows-msvc
cargo clippy -p kiana-memory --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-memory --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S7_result.md`。
