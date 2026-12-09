# W2-S6 验收结果

已在 `kiana-sdk` 导出四个云端与多端协议模块。七条指定验收命令均以退出码 0 完成。Nextest 通过 25 项，跳过 0 项，其中本切片新增的 17 项集成测试全部通过。

## 实现

- 网关支持三种上游类型，提供配置、配额快照、Bearer 请求头和查询 JSON。路由按主站和备用站配置顺序选择端点，对故障端点单独冷却。冷却期满后按原优先级恢复，全部熔断时返回最早可重试时刻。[gateway.rs](../../../crates/kiana-sdk/src/gateway.rs)
- 设备身份提供 Ed25519 公钥记录和登录模式。访客默认有效期为 1 小时，策略禁止写盘，令牌仅驻内存，退出或到期时要求清理。远控写入的二次确认绑定移动端设备、操作和一次性 nonce，签名内容还绑定任务与同意或拒绝决定。[identity.rs](../../../crates/kiana-sdk/src/identity.rs)
- 四层记忆和双层配置默认关闭云上传。用户全局记忆与便携配置须显式开启才能同步到当前账号的私有空间，项目记忆须同时命中项目和信任范围白名单。设备本地记忆、临时会话记忆和本机配置始终禁止上传。同步信封用 CAS 比较已保存修订号，允许跳过中间版本，拒绝旧修订和同号修订，并保留删除墓碑。[sync.rs](../../../crates/kiana-sdk/src/sync.rs)
- Mesh 定义八类出站 WSS 帧。设备按本地策略裁剪请求权限、已解析的工作区路径和写工具。E2EE 使用 `x25519-chacha20poly1305-v1` 信封，同一对端、密钥和方向只接受严格递增的已认证序号。[mesh.rs](../../../crates/kiana-sdk/src/mesh.rs)
- 集成测试覆盖网关主备冷却、访客持久化限制、Step-up 防重放、共享隔离和 CAS 墓碑、Mesh 权限裁剪、八类帧往返、E2EE 序号防重放及规范 JSON 字节。[cloud_mesh_contracts.rs](../../../crates/kiana-sdk/tests/cloud_mesh_contracts.rs)

验收使用确定性协议夹具。真实 HTTP、WSS、设备验签、AEAD、会话清理和任务沙箱由协议宿主执行。

## 约束检查

| 新生产文件 | 总行数 | 最长函数行数 | 内联测试行数 |
| --- | ---: | ---: | ---: |
| `gateway.rs` | 259 | 28 | 0 |
| `identity.rs` | 334 | 31 | 0 |
| `mesh.rs` | 381 | 58 | 0 |
| `sync.rs` | 213 | 20 | 0 |

集成测试最长函数为 88 行。协议 JSON 导出均使用 `kiana_json::js_object::stringify`。Cargo 清单未新增依赖，锁定依赖图中没有任务禁止的架构依赖。任务开始和结束时，`Cargo.lock`、SDK 清单及四个受保护的 SDK 文件的 SHA-256 校验和一致。`git diff --check -- crates/kiana-sdk/` 通过。

## 验收命令及原始输出

以下代码块保留命令的标准输出和标准错误。格式检查退出码为 0，输出为空。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `wc -l crates/kiana-sdk/src/*.rs`

退出码 0。

```text
  141 crates/kiana-sdk/src/client.rs
   48 crates/kiana-sdk/src/error.rs
  259 crates/kiana-sdk/src/gateway.rs
  334 crates/kiana-sdk/src/identity.rs
   39 crates/kiana-sdk/src/lib.rs
  381 crates/kiana-sdk/src/mesh.rs
  128 crates/kiana-sdk/src/permission.rs
  528 crates/kiana-sdk/src/process.rs
   61 crates/kiana-sdk/src/query.rs
  213 crates/kiana-sdk/src/sync.rs
 2132 总计
```

### 2. `rg -n "serde_json::to_string" crates/kiana-sdk/src/ || echo "CLEAN: zero hits"`

退出码 0。

```text
CLEAN: zero hits
```

### 3. `cargo fmt --check -p kiana-sdk`

退出码 0。

```text
```

### 4. `cargo check -p kiana-sdk --all-targets`

退出码 0。

```text
    Blocking waiting for file lock on build directory
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 35s
```

### 5. `cargo clippy -p kiana-sdk --no-deps -- -D warnings`

退出码 0。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
    Checking kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
    Checking kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 32s
```

### 6. `cargo nextest run -p kiana-sdk --test-threads 4`

退出码 0。

```text
    Blocking waiting for file lock on build directory
   Compiling futures-channel v0.3.34
   Compiling futures-macro v0.3.34
   Compiling slab v0.4.12
   Compiling kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
   Compiling futures-util v0.3.34
   Compiling futures-executor v0.3.34
   Compiling futures v0.3.34
   Compiling kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `test` profile [unoptimized] target(s) in 1m 50s
────────────
 Nextest run ID 63fcea8f-ae84-487c-a338-29535d231d57 with nextest profile: default
    Starting 25 tests across 3 binaries
        PASS [   0.013s] ( 1/25) kiana-sdk::client sdk_child_killed
        PASS [   0.013s] ( 2/25) kiana-sdk::client dropped_query_does_not_consume_the_next_turn
        PASS [   0.018s] ( 3/25) kiana-sdk::client sdk_permission_callback
        PASS [   0.015s] ( 4/25) kiana-sdk::client sdk_permission_cancel
        PASS [   0.015s] ( 5/25) kiana-sdk::client sdk_query_events_errors
        PASS [   0.017s] ( 6/25) kiana-sdk::client sdk_structured_multi_turn
        PASS [   0.009s] ( 7/25) kiana-sdk::cloud_mesh_contracts cloud_upload_requires_local_opt_in_and_the_exact_project_scope
        PASS [   0.009s] ( 8/25) kiana-sdk::cloud_mesh_contracts e2ee_accepts_only_advancing_authenticated_sequences
        PASS [   0.019s] ( 9/25) kiana-sdk::client stderr_tail_preserves_the_end_and_reports_truncation
        PASS [   0.012s] (10/25) kiana-sdk::cloud_mesh_contracts device_record_requires_current_enrollment_and_well_formed_key
        PASS [   0.009s] (11/25) kiana-sdk::cloud_mesh_contracts gateway_fails_over_in_order_and_reopens_at_exact_deadline
        PASS [   0.011s] (12/25) kiana-sdk::cloud_mesh_contracts gateway_cooldown_does_not_reopen_early_at_the_clock_limit
        PASS [   0.018s] (13/25) kiana-sdk::cloud_mesh_contracts e2ee_json_fixes_algorithm_and_rejects_nonportable_sequence
        PASS [   0.009s] (14/25) kiana-sdk::cloud_mesh_contracts gateway_headers_payload_and_quota_use_canonical_json
        PASS [   0.012s] (15/25) kiana-sdk::cloud_mesh_contracts gateway_rejects_duplicate_endpoints_and_unsafe_request_values
        PASS [   0.008s] (16/25) kiana-sdk::cloud_mesh_contracts mesh_clips_permissions_paths_and_tools_to_receiving_device_policy
        PASS [   0.013s] (17/25) kiana-sdk::cloud_mesh_contracts guest_blocks_persistence_and_requires_cleanup_at_expiry_or_exit
        PASS [   0.008s] (18/25) kiana-sdk::cloud_mesh_contracts mesh_drops_path_permissions_when_no_safe_match_exists
        PASS [   0.010s] (19/25) kiana-sdk::cloud_mesh_contracts mesh_frames_encode_all_eight_variants_and_round_trip
        PASS [   0.009s] (20/25) kiana-sdk::cloud_mesh_contracts step_up_is_bound_to_device_action_and_nonce_and_consumed_once
        PASS [   0.013s] (21/25) kiana-sdk::cloud_mesh_contracts step_up_expiration_is_terminal_after_the_deadline
        PASS [   0.009s] (22/25) kiana-sdk::cloud_mesh_contracts sync_cas_reports_conflicts_and_keeps_tombstone_revision
        PASS [   0.008s] (23/25) kiana-sdk::cloud_mesh_contracts sync_encoding_preserves_js_order_precision_and_live_nulls
        PASS [   0.012s] (24/25) kiana-sdk::cloud_mesh_contracts sync_merge_and_encoding_reject_malformed_envelopes
        PASS [   7.021s] (25/25) kiana-sdk::client sdk_interrupt_close
────────────
     Summary [   7.022s] 25 tests run: 25 passed, 0 skipped
```

### 7. `git status --short -- crates/kiana-sdk/`

退出码 0。

```text
 M crates/kiana-sdk/src/lib.rs
 M crates/kiana-sdk/src/process.rs
 M crates/kiana-sdk/src/query.rs
 M crates/kiana-sdk/tests/client.rs
 M crates/kiana-sdk/tests/fixtures/fake-kiana.sh
?? crates/kiana-sdk/src/gateway.rs
?? crates/kiana-sdk/src/identity.rs
?? crates/kiana-sdk/src/mesh.rs
?? crates/kiana-sdk/src/sync.rs
?? crates/kiana-sdk/tests/cloud_mesh_contracts.rs
```
