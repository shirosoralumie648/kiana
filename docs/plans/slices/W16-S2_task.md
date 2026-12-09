# Slice W16-S2: `kiana-session-core` — 清零 3 项 P0 (`SC-01/02/03`) + 扫描与 `perfect-caching` 归因 (`SC-04` + `2609.26779`)

## 背景与范围
- 负责 crate：`crates/kiana-session-core`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持 100% 满足 `check_wasm_portability.py --strict-all` 0 blockers！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-session-core.md`（重点 `SC-01`~`05`）与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§2.1 `perfect-caching` 归因指标）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`SC-01` [P0]：修复 `repair_request_view` 按 `tool_call_id` 误删全部重复 `tool_result` 导致发包 400**
   - 核查 `repair_request_view`：遇到同一 `tool_call_id` 出现重复 `tool_result` 时保留合法对应的一条（如首个/匹配对应 assistant turn 的结果）而非把全部重复项一并删除导致发包缺少 `tool_result` 触发 400 硬错！
2. **`SC-02` [P0]：在全部 `parentId` 链遍历热路径补齐环检测防 OOM/死循环**
   - 在 `build_session_path`、`get_branch`、`get_branch_json`、`last_prompt_tokens` 全部引入 `HashSet<&str>` 环检测并收敛到共享迭代 helper（遇环立即 `break`）；
   - 在 `doctor.rs::diagnose_session_file` 补充 `parentId` 环检测与诊断报告，新增自环与双节点互环回归测试！
3. **`SC-03` [P0]：修复并发写入保护三处断裂**
   - 移除 `ensure_writer_lease` 对已有 `file_identity` 的清空，并在 `file_identity` 为 `None` 且磁盘文件已存在时强制执行 `adopt_entries_from_disk`；
   - 修复 `HistorySnapshot` 分支切换检测与跨进程写锁清理（复用 `kiana-core` 的标准 `File::try_lock()` 语义），补充多句柄并发追加防丢条目测试！
4. **`SC-04` + 论文 `2609.26779` `perfect-caching` 归因指标**：
   - 修复 `listing_info.rs` `LineReader` 每次 8 KiB 读后从 0 重扫的 O(N²) 退化，并对超大文件头尾有界扫描；
   - 在 `src/cache_stats.rs` 增加 `perfect-caching` 费用归因拆分（`cache_read_tokens` / `re_prefill_tokens` / `output_tokens` 及缓存命中率指标）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-session-core -- --check
cargo check -p kiana-session-core --all-targets
cargo clippy -p kiana-session-core --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-session-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S2_result.md`。
