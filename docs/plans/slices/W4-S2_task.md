# W4-S2 任务书：`kiana-memory` 落地 CLOUD-W6 四层记忆分类、共享策略矩阵与版本化同步信封

## 目标
本切片独占 `crates/kiana-memory`（零新增 Cargo 依赖！），落地 CLOUD-W6 四层经验记忆跨设备同步核心（确保换设备后经验记忆与对话仍在，同时本机环境相关记忆严格隔离、由用户自主选择共享范围与权限）：
1. 新增 `crates/kiana-memory/src/sync_layers.rs`（≤ 450 行，每个函数 ≤ 120 行，严禁 `serde_json::to_string`，统一用 `kiana_json`），在 `crates/kiana-memory/src/lib.rs` 导出 `pub mod sync_layers;`：
   - **`MemoryLayer`**：`UserGlobal`（跨设备个人经验记忆）、`ProjectShared`（按项目白名单共享）、`DeviceLocal`（本机环境/路径/硬件相关记忆，**永不上传云端**）、`EphemeralSession`（临时登录内存态，**永不落盘也永不上传**）；
   - **`MemorySharingPolicy`**（默认 fail-closed：`allow_user_global_sync: false`、`allowed_project_ids: BTreeSet<String>`、`allow_device_local_sync` 恒为只读不可开启、`ephemeral_session` 恒为禁止落盘/同步），提供 `can_sync_outbound(&self, layer, project_id)` 与 `can_persist_local(layer)`；
   - **`MemorySyncEnvelope` & `SyncMergeOutcome`**：携带 `entry_id`、`layer`、`project_id`、`device_id`、`revision: u64`、`updated_at_ms: u64`、`content_sha256: String`、`tombstone: bool` 与 `payload: Option<String>`；提供 `build_outbound_batch(&entries, &policy, device_id)`（自动过滤 `DeviceLocal`/`EphemeralSession` 与未授权项目，拒绝泄露任何含本机绝对路径未显式标记的条目）与 `merge_inbound_envelope(local, incoming)`（严格基于 `revision` CAS + `content_sha256` 幂等去重 + 冲突显式返回 `Conflict { local_rev, incoming_rev }` 不静默丢数据！）；
   - 规范 JSON 导出方法统一走 `kiana_json::js_object::stringify`；
2. 新建集成测试 `crates/kiana-memory/tests/sync_layers.rs` 完整覆盖 4 层分类矩阵、`DeviceLocal`/`EphemeralSession` 绝对不可外发/不可落盘、项目白名单隔离、CAS 合并与冲突检测、tombstone 删除同步与 `kiana_json` 规范序列化。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-memory/src/lib.rs`（仅新增 `pub mod sync_layers;`）
- NEW `crates/kiana-memory/src/sync_layers.rs`
- NEW `crates/kiana-memory/tests/sync_layers.rs`
- NEW `docs/plans/slices/W4-S2_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **严禁触碰已有本地改动的文件**：`Cargo.toml`、`Cargo.lock`、`src/{entry,extract,lock,recall,service,store}.rs`、`tests/lock_timeout.rs` 严禁修改！
3. **平衡档红线与 JSON 约束**：新生产文件 ≤ 600 行、新函数 ≤ 120 行、零 `serde_json::to_string`。
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W4-S2_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-memory/src/sync_layers.rs
rg -n "serde_json::to_string" crates/kiana-memory/src/ || echo "CLEAN: zero hits"
cargo fmt --check -p kiana-memory
cargo check -p kiana-memory --all-targets
cargo clippy -p kiana-memory --no-deps -- -D warnings
cargo nextest run -p kiana-memory --test-threads 4
git status --short -- crates/kiana-memory/
```

完成后将中文结果报告写入 `docs/plans/slices/W4-S2_result.md`。
