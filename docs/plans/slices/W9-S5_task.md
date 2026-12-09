# Slice W9-S5: `kiana-memory` — 四层记忆后台同步引擎与冲突解决（`src/sync_engine.rs`）

## 背景与范围
- 负责 crate：`crates/kiana-memory`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；零新增外部依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；统一走 `kiana_json`。

## 必须完成的任务：新增四层记忆跨设备后台同步引擎 `crates/kiana-memory/src/sync_engine.rs`
- 在 Wave 4 已交付的 `crates/kiana-memory/src/sync_layers.rs`（`MemoryLayer`、`MemorySharingPolicy`、`MemorySyncEnvelope`、路径/密文泄漏拦截）与 `store/` 基础上，构建真实的跨设备同步协调与冲突解决引擎：
  - 在 `crates/kiana-memory/src/lib.rs` 按字母序导出 `pub mod sync_engine;`。
  - 新文件 `crates/kiana-memory/src/sync_engine.rs`（严格 ≤ **450 行**，单函数 ≤ **90 行**，0 `serde_json::to_string`，测试放 `crates/kiana-memory/tests/sync_engine.rs`）：
    - `SyncRuntimeMode::{Online, Offline, EphemeralReadOnly}`：在 `Offline`（对齐 `KIANA_OFFLINE=1`）下绝对零出站调用；在 `EphemeralReadOnly` 下禁止向远端写回、只允许按共享策略拉取只读视图或生成待审提议；
    - `MemorySyncTransport`（同步或轻量 `async_trait` 可插拔传输 trait：`fetch_envelopes(scope, since_revision)`、`push_envelope(envelope)`，附带确定性内存测试实现 `InMemorySyncRelay`，不耦合特定 HTTP 客户端以保持零新依赖与高可测性）；
    - `PendingProposal` & `ProposalQueue`：当来访端策略为 `ProposeOnly`（如他人电脑临时登录产生的经验记忆）时，绝不直接写入 `Account`/`Project` 正文，而是落入待审提议队列，支持主设备 `approve_proposal(id)` / `reject_proposal(id)`；
    - `SyncConflict` & `ConflictResolution::{KeepLocal, KeepRemote, MergePreferNewer}`：检测同 `entry_id` 并发修改的 CAS revision 分叉与 tombstone（已遗忘条目不可被旧同步包复活！）；
    - `MemorySyncEngine`：提供 `plan_outbound(...)`（强过滤：`Device` 与 `Ephemeral` 层永不出站、强执行 `sync_layers` 路径与密钥防泄漏守卫）、`sync_once(...)`（执行 pull → conflict/tombstone 合并 → push CAS，返回结构化 `SyncCycleReport`，支持用 `kiana_json::js_object::stringify` 输出审计 JSON）。
  - 新增集成测试 `crates/kiana-memory/tests/sync_engine.rs`（覆盖：`Device`/`Ephemeral` 零出站、路径/密钥泄漏阻断、`Offline` 模式 0 传输调用、双设备 `Account` 层增量同步、已遗忘 tombstone 不被旧包复活、CAS 冲突检测与解决、`ProposeOnly` 提议队列主设备批准/拒绝闭环）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-memory -- --check
cargo check -p kiana-memory --all-targets
cargo check -p kiana-memory --target x86_64-pc-windows-msvc
cargo clippy -p kiana-memory --all-targets --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-memory --no-deps
cargo nextest run -p kiana-memory --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W9-S5_result.md`。
