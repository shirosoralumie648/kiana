# W2-S6 任务书：`kiana-sdk` 落地云端/多端协议契约（UpstreamQuotaGateway · 设备身份 · 零残留临时会话 · 四层同步 · Mesh 远控与 E2EE 信封）

## 目标
在轻量无重依赖的 `crates/kiana-sdk` 中落地 CLOUD-W5 / W5.5 / W6 的纯可移植协议契约与状态机（**严禁引入任何新 Cargo 依赖，严禁破坏 `kiana-sdk` 禁止依赖 `kiana-coding-agent`/`kiana-session`/`kiana-ai`/`kiana-tools` 的架构边界！**），为云端 Worker、桌面端、移动端与 `kiana connect` 远控提供单一真源 Rust 契约：
1. **`crates/kiana-sdk/src/gateway.rs`（`new-api` / `sub2api` 上游配额中转契约）**：
   - 定义 `UpstreamGatewayKind::{NewApi, Sub2Api, OpenAiCompatible}`、`UpstreamGatewayConfig`（base_url、api_key_ref、channel_group、timeout_ms、fallback_endpoints）、`QuotaSnapshot`（remaining_quota、used_quota、currency_unit、rate_limit_rpm、checked_at_ms）、`GatewayRouteDecision` 与 `UpstreamGatewayRouter`（确定性主备故障切换、冷却熔断、基于 `kiana-json` 的请求头与查询 payload 构造）；
2. **`crates/kiana-sdk/src/identity.rs`（账号设备身份与零残留临时登录契约）**：
   - 定义 `LoginMode::{PersistentDevice, EphemeralGuest}`、`DeviceKeyRecord`（device_id、public_key_ed25519_hex、platform、enrolled_at_ms、revoked）、`EphemeralSessionPolicy`（`zero_disk_writes: true`、`ram_only_tokens: true`、`require_step_up_for_remote_write: true`、`ttl_secs`、过期/退出清理判定）、`StepUpApprovalChallenge`（移动端确认远控写操作挑战与一次性 nonce 校验，防重放）；
3. **`crates/kiana-sdk/src/sync.rs`（四层记忆/双层配置共享策略与同步信封）**：
   - 定义 `MemoryLayer::{UserGlobal, ProjectShared, DeviceLocal, EphemeralSession}`、`ConfigLayer::{PortableProfile, MachineLocal}`、`SharingPolicy`（默认 fail-closed：`DeviceLocal` 与 `EphemeralSession` 永不上传云端；`ProjectShared` 按显式白名单/信任范围共享）、`SyncEnvelope<T>`（单调 `revision`、device_id、content_hash、tombstone 与 CAS 冲突检测 `merge_revision`）；
4. **`crates/kiana-sdk/src/mesh.rs`（免 SSH 出站 WSS 远控帧、本地策略天花板与可选 E2EE 信封）**：
   - 定义 `MeshFrame`（`DeviceHello`、`Heartbeat`、`TaskDispatch`、`ApprovalChallenge`、`ApprovalDecision`、`StreamChunk`、`TaskTerminal`、`EncryptedPayload`）、`LocalPolicyCeiling`（本地设备强制裁剪远端权限/工作区路径/写工具上限，远端永不能越过本地策略天花板！）、`E2eeEnvelope`（算法标识 `x25519-chacha20poly1305-v1`、ephemeral_pub_b64、nonce_b64、ciphertext_b64、aad_seq 单调序号防重放校验）；
   - 所有序列化导出方法严格使用 `kiana_json::js_object::stringify`（零 `serde_json::to_string`！）；
5. 在 `crates/kiana-sdk/src/lib.rs` 导出上述 4 个新模块，并新建 `crates/kiana-sdk/tests/cloud_mesh_contracts.rs` 编写全面的确定性集成测试（覆盖主备熔断切换、零残留策略阻断写盘、Step-up 防重放、四层记忆防本地泄露、本地策略天花板强裁剪、E2EE 序号防重放与 `kiana-json` 规范编码）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-sdk/src/lib.rs`
- NEW `crates/kiana-sdk/src/gateway.rs`
- NEW `crates/kiana-sdk/src/identity.rs`
- NEW `crates/kiana-sdk/src/sync.rs`
- NEW `crates/kiana-sdk/src/mesh.rs`
- NEW `crates/kiana-sdk/tests/cloud_mesh_contracts.rs`
- NEW `docs/plans/slices/W2-S6_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **严禁触碰已有本地改动的文件**：`crates/kiana-sdk/{Cargo.toml,src/{process,query}.rs,tests/client.rs,tests/fixtures/fake-kiana.sh}` 与 `Cargo.lock` 严禁修改！
3. **平衡档体积红线**：每个新生产文件 ≤ 600 行，每个新函数 ≤ 120 行，内联测试 ≤ 150 行（把主要测试放 `tests/cloud_mesh_contracts.rs`！）。
4. **严禁出现 `serde_json::to_string` / `serde_json::to_string_pretty`**（统一用 `kiana_json`）。
5. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
6. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S6_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-sdk/src/*.rs
rg -n "serde_json::to_string" crates/kiana-sdk/src/ || echo "CLEAN: zero hits"
cargo fmt --check -p kiana-sdk
cargo check -p kiana-sdk --all-targets
cargo clippy -p kiana-sdk --no-deps -- -D warnings
cargo nextest run -p kiana-sdk --test-threads 4
git status --short -- crates/kiana-sdk/
```

完成后将中文结果报告写入 `docs/plans/slices/W2-S6_result.md`。
