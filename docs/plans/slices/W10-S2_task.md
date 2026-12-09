# Slice W10-S2: `kiana-config` — 双层配置同步引擎（`account-settings.json` / `device-settings.json` 隔离与 CAS 合并）+ Clippy 清零

## 背景与范围
- 负责 crate：`crates/kiana-config`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；零新增外部依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-config/src/lib.rs` 存在既有本地修改，**必须基于磁盘当前内容做最小增量导出，严禁回退任何既有改动**。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；所有 JSON 序列化统一走 `kiana_json`。

## 必须完成的 2 项具体任务

### 任务 1：新增双层配置同步引擎 `crates/kiana-config/src/config_sync_engine.rs`
- 在 Wave 2 交付的 `crates/kiana-config/src/cloud_sync.rs` 之上，落地 `account-settings.json`（便携档案层，跨可信设备同步）与 `device-settings.json`（本机环境层，永不出站）的物理分层、CAS 合并与防泄漏守卫：
  - 在 `crates/kiana-config/src/lib.rs` 按字母序导出 `pub mod config_sync_engine;`。
  - 新文件 `crates/kiana-config/src/config_sync_engine.rs`（严格 ≤ **420 行**，单函数 ≤ **90 行**，0 `serde_json::to_string`，测试放 `crates/kiana-config/tests/config_sync_engine.rs`）：
    - `PortableAccountSettings`（仅允许便携字段：默认模型/主题/思考档位/遥测隐私档位/精选 MCP 开关列表等）与 `MachineLocalSettings`（本机路径/代理/工具链/远控天花板等，**明确标记 `trust.json` 永不纳入便携层、永不跨机继承**）；
    - `split_settings_layers(&Value) -> (PortableAccountSettings, MachineLocalSettings)` 与 `merge_effective_settings(portable, local) -> Value`（本机覆盖层严格优先或按字段隔离，且校验任何带绝对本机路径/凭据/trust 字段的键严禁漏入 `PortableAccountSettings`）；
    - `ConfigSyncEnvelope`（含 `revision: u64`、`base_revision: u64`、`updated_at_ms: u64`、`origin_device_id`、`payload`）+ `ConfigSyncConflict` + `merge_portable_cas(local, remote) -> Result<ConfigMergeOutcome, ConfigSyncError>`（CAS 乐观锁检测、冲突字段清单与回滚快照支持）；
    - `ConfigSyncPlan`：遵守 `offline: bool`（零出站）与 `ephemeral: bool`（零落盘、只读拉取不写回 `account-settings.json`），序列化全部走 `kiana_json::js_object::stringify`；
    - 原子写入辅助（同目录 temp + rename，保持无尾随脏状态）。
  - 新增集成测试 `crates/kiana-config/tests/config_sync_engine.rs`（覆盖分层拆分与合并、`trust.json`/凭据/绝对路径零泄漏进便携层、CAS 并发冲突与回滚、`offline` 零出站、`ephemeral` 零写盘、`kiana_json` 稳定往返）。

### 任务 2：检查并清零 `kiana-config --lib --bins` 全部 Clippy `-D warnings` 告警
- 运行 `cargo clippy -p kiana-config --lib --bins --no-deps -- -D warnings`，如存在零星既有告警（不影响公开契约/黄金测试前提下）一并清零至退出码 0！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-config -- --check
cargo check -p kiana-config --all-targets
cargo clippy -p kiana-config --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-config --test config_sync_engine --test cloud_sync_config --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W10-S2_result.md`。
