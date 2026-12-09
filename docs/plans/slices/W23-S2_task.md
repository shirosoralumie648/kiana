# Slice `W23-S2`: `kiana-memory` Stage 2 全量闭环（`Balanced` 默认开启、四层防毒记忆与 `EnvCapabilityCard`、28 天 TTL 衰减、自助管理/`/dream`/Claude Code 迁移 · `MEM-01/03/04/05/09/10/11`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-memory/**` 与结果报告 `docs/plans/slices/W23-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 `x86_64-pc-windows-msvc` 交叉编译检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-memory.md`、`docs/adr/ADR-W12.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §6.4 & §15.4 `kiana-memory` 行。

## 2. 核心整改清单（`MEM-01/03/04/05/09/10/11` 全清，实现 `kiana-memory` 11/11 项全量闭环）
1. **`MEM-01` [Must-Have] `Balanced` 预设默认就绪（告别双重默认关闭的隐形功能）**：
   - 提供清晰的 `MemoryPreset`（`Off` / `Balanced` / `Strict` / `Manual`），并让可信工作区推荐/默认配置采用 `Balanced`（启用记忆读写、检索与静默写入回执胶囊，不再要求用户手动同时翻开两个隐蔽开关）；保留非信任工作区 fail-closed（默认只读或禁自动抽取）与一键关闭能力。
2. **`MEM-03` & `MEM-04` [Must-Have] 完整自助管理闭环 + 透明召回回执与写入胶囊**：
   - 提供干净的一等库级 API：`remember()`、`forget()`、`search()`、`clear()`、`dismiss_recalled(id)`（本轮忽略）以及宽容解析手改 Markdown 文件（支持修复缺失非关键 frontmatter 字段而非直接“损坏拒写”）；
   - 召回结果返回结构化 `RecallReceipt`（包含命中的记忆 ID、标题、层域、相关度与防重复灌入去重集合，支持 UI 渲染折叠徽标），写入返回零打扰 `WriteReceiptCapsule`（记录新写/更新条目与一键撤销 ID）及可选 `PendingApproval` 审核队列。
3. **`MEM-05` & `MEM-09` [Must-Have / Should-Have] 四层防毒分域 + 状态锚点 + 28 天 TTL 衰减 + `EnvCapabilityCard`**：
   - 严格区分四层域（与 `ADR-W12` 和 `kiana-cloud/worker/src/memory_sync_guard.ts` 完全对齐）：
     - `UserGlobal`（按 `user_id` 同步）
     - `ProjectShared`（按 `repo_fingerprint` 同步，**存于项目外独立元数据根目录而非污染 `.kiana/memory` Git 工作区**，跨多 Worktree 自动共享！）
     - `DeviceLocal`（绑定 `device_id`，**在 `sync_engine` 出站通道协议级无条件硬拒绝原件上云**，仅允许导出脱敏只读 **`EnvCapabilityCard`** 投影！）
     - `EphemeralSession`（纯内存、永不落盘、永不上云）
   - 补齐 v2 引用索引与 JIT 状态锚点（`file_path` + `commit_sha`/`symbol_or_line_hash`）前台写入与一键纠偏；实现 **28 天自动 TTL 衰减**（未复验条目降权/标记 `[STALE]`，复验后刷新权重）。
4. **`MEM-10` & `MEM-11` [Should/Nice-to-Have] `/dream` 记忆整理归并 + Claude Code `memdir` 迁移 + 记忆体检**：
   - 提供可手动触发的 `dream_consolidate()` 记忆归并整理（去重、合并冲突、清理过期 `[STALE]` 候选并生成变更摘要）；
   - 提供 Claude Code `memdir` 目录导入器（兼容 Claude Code `MEMORY.md` 与主题 `.md` 文件）、便携导出与 `doctor()` 记忆体检报告。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-memory -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-memory --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-memory --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-memory --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
