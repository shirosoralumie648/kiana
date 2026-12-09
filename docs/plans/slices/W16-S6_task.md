# Slice W16-S6: `kiana-desktop-core` — 清零 2 项 P0 (`DC-01` Ed25519 自更新验签 + `DC-02` `HostLink` 自毁管道) + 离线状态机与队列加固 (`DC-03/04/05/07`)

## 背景与范围
- 负责 crate：`crates/kiana-desktop-core`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；`ed25519-dalek = "=3.0.0"` 已预置在本 crate 依赖中）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-desktop-core.md`（重点 `DC-01`~`07`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`DC-01` [P0 · 真实 Ed25519 密码学验签自更新]**：
   - 在 `src/update_policy.rs` 基于 `ed25519-dalek` 实现具体的 `Ed25519SignatureVerifier`（支持多公钥 `key_id` 轮换集合、严格校验签名与公钥长度、防降级/防篡改）；
   - 扩展 `UpdateManifest` 与 `signing_bytes()` 绑定 `target_triple`、`component` 与 `key_id`（保留向后兼容反序列化），允许含空格的合法本地路径，增加原子 staging 与回滚保护，补齐完整 Ed25519 签验与篡改拒绝测试！
2. **`DC-02` [P0 · 修复 `HostLink` 两处自毁传输 Bug]**：
   - 解除单请求取消与共享写管道的耦合：`write_frames` 仅在写帧开始前检查 `frame.cancel.is_cancelled()`（跳过未发出帧）；一旦开始 `write_all`/`flush`，只响应链路级取消，确保单帧写入原子完成绝不撕裂共享管道；
   - 改造事件背压策略：增大事件缓冲并在队列满时合并/发射合成 `Overflow` 通知而非直接 kill 宿主进程（彻底杜绝 64 条满队列 SIGKILL `kiana-host`！）。
3. **`DC-03`/`04`/`05`/`07` [P1]：修复重连退避重置、状态机脑裂、深链校验与 Step-Up 队列上限**
   - `sidecar.rs`：稳定运行后重置退避计数，避免累计第 4 次断连永久失活；
   - `protocol.rs`：`ForegroundStateEngine::receive` / `receive_line` 在 `self.resync_required && !is_snapshot`（且非心跳）时严格返回 `Ok(ReplayEffect::Ignored)` 不再污染 `self.replay`；
   - `deep_link.rs`：移除硬编码 `LinkResolution::Valid` 的绕过路径，严格校验 `kiana://` 合法动作与参数；
   - `mesh_bridge.rs`：为 `DesktopStepUpQueue` 增加 `max_pending` / `max_ttl` 上限与 `list_pending()`/`peek()`/`cancel_by_task()`，并对 `DesktopMeshConfig::reconnect_delay` 加入有界随机抖动。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-desktop-core -- --check
cargo check -p kiana-desktop-core --all-targets
cargo clippy -p kiana-desktop-core --all-targets --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-desktop-core --no-deps
cargo nextest run -p kiana-desktop-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S6_result.md`。
