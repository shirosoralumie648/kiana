# W7-S5 实施与验收结果

## RPC 结构拆分

- 将原 3,912 行的 `src/rpc_mode.rs` 拆成目录模块。模块根保留 `rpc_mode::*` 的公开入口和既有重导出。会话宿主、运行循环、UI、审批和 wire 投影分开，服务端再按命令、扩展、传输和关停拆分。原内联测试移到 `tests.rs`，保留原测试路径。
- 共 17 个生产文件，最大文件为 `ui.rs`（472 行），最长生产函数为 `command_context_actions`（112 行）。原 37 个 RPC 命令名全部保留。用仓库 Rust 词法规则对照了原文件，190 个原有函数体去除格式差异后相同，另外 3 个分别涉及命令分派提取、扩展绑定提取和类型路径缩写。全部原字符串字面量保留。
- 修复当前 `daemon.rs` 中两条已有的 rustdoc 模块内链接，供整个 crate 的严格文档验收。

## Mesh 中继适配

- `mesh_client.rs` 提供桥接状态机和本机准入，wire、路径策略和 WebSocket 传输放在相邻的私有子模块。设备使用已有的 Rustls 配置与短期设备 Bearer 凭证主动发起 WSS。明文必须显式开启且目标为指定回环地址，明文连接固定到本机 IP。URL 内嵌 userinfo 一律拒绝。
- 对齐当前 Worker `mesh_hub.ts` 的设备握手、心跳、派发、取消、流式结果和终态帧，沿用 SDK 的 E2EE 信封及签名审批字段。帧经 `kiana_json::js_object::stringify` 编码，并检查 Worker 的 64 KiB 帧限制和跨 JavaScript 的精确整数范围。
- 默认只读、根目录白名单为空、禁止写入、执行和联网。相对路径仅在配置了唯一根目录时解析。路径逐段核查，拦截 `..`、根外路径和指向根外的符号链接。允许创建的目标也要在对应的根目录内规范化。接收方会把准入所用的路径和权限随标准 RPC 或 WP21 请求交给宿主。
- 对执行、联网、访客写入和策略配置的写入触发本机 Step-up。挑战绑定原任务、规范路径及一次性 nonce，批准前重新裁决。密文等到宿主认证并解密后再裁决，任务取消会使待处理密文失效。访客的设备凭据持久化调用在存储回调执行前就被拒绝。
- 本切片交付连接、帧处理和请求转换接口。设备身份配置、可信审批输入、端点密钥与 AEAD 验证、执行时沙箱及结果回传由接入宿主负责。Worker 的远程访客审批走其 HTTP 接口，本机 Step-up 走可信本地入口。SDK 签名审批帧可编解码，来自中继的帧不能直接作为本机批准。

`mesh_client.rs` 为 430 行。三个私有子模块都在 450 行以内，最长生产函数为 68 行。新增测试集中在 `tests/mesh_client.rs`。所改源文件扫描未发现任务书禁止的四类 `serde_json` 输出调用。两份 Cargo 文件的 SHA-256 与开始时一致。所有改动限于 `kiana-rpc-print` 和本报告，未执行 git 写操作。

## 验收命令

以下命令均使用任务书指定的环境，原始命令的退出状态和关键输出记录于下节。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-rpc-print -- --check
cargo check -p kiana-rpc-print --all-targets
cargo clippy -p kiana-rpc-print --lib --test mesh_client -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-rpc-print --no-deps
cargo nextest run -p kiana-rpc-print --test mesh_client --test rpc_ui_parity --test protocol_v3_leases_and_cas --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

## 验收输出

| 验收项 | 退出码 | 实际输出与说明 |
| --- | ---: | --- |
| Cargo fmt | 0 | 标准输出为空，无格式差异 |
| Cargo check | 0 | 最终复跑输出 `Checking kiana-rpc-print v0.1.0` 和 `Finished dev profile [unoptimized + debuginfo] target(s) in 3m 24s` |
| 严格 Clippy | 101 | `kiana-ai/build.rs` 第 279、344、568 行触发 `disallowed_methods`，`kiana-sandbox/src/spawn.rs:146` 触发 `collapsible_if`。复跑还报告 `kiana-tui` 中 3 处 `chunks_exact_to_as_chunks` 和 3 处 `type_complexity`。这些路径均在本切片授权范围外 |
| 严格 rustdoc | 0 | `Generated /data/cargo-target/doc/kiana_rpc_print/index.html`，无警告 |
| 指定 nextest | 100 | `90 tests run: 86 passed, 4 failed, 0 skipped`。Mesh 13/13，RPC UI 18/18，v3 leases/CAS 5/5，库测试 50/54 |
| 架构检查 | 1 | 首次输出 `Architecture checks: PASS (2/2)`。最终复跑输出 `[PASS] serde (scanned_files=1699)` 和 `Architecture checks: FAIL (1/2)`，唯一 ratchet 违规为范围外的 `crates/kiana-interactive/src/components/armin.rs: prod_lines 1075 exceeds limit 1074` |

指定 nextest 的四个失败全部来自已有 daemon 测试，在调用 `TcpListener::bind` 时返回 `Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。

- `daemon::tests::auth_token_is_required_and_accepts_header_or_query`
- `daemon::tests::sse_replays_durable_events_and_emits_connected`
- `daemon::tests::health_and_latest_page_are_served_over_real_http`
- `daemon::tests::websocket_handshake_and_since_replay_work`

在同一沙箱中，独立 Python 探针创建 TCP socket 也返回 `PermissionError: [Errno 1] Operation not permitted`。库测试全绿条件因此未达到，这四项由任务指定的 Gate 7B 宿主机全量复跑确认。此次只用协议夹具和本机临时目录验证 Mesh，未对部署的 Worker 建立真实连接。

## 补充验证

- `cargo clippy -p kiana-rpc-print --no-deps --lib --test mesh_client -- -D warnings` 退出 0，输出 `Checking kiana-rpc-print v0.1.0` 和 `Finished dev profile [unoptimized + debuginfo] target(s) in 5m 37s`。
- 排除上述 4 个 socket 用例后，联合运行 `--lib`、`mesh_client`、`rpc_dispatch_parity`、`rpc_signal_parity`、`signal_exit_codes`、`export_surface`，退出 0，输出 `145 tests run: 145 passed, 10 skipped`。10 个跳过项由过滤的 4 个 socket 用例和 `signal_exit_codes` 中 6 个已有 `#[ignore]` 用例组成。
- `git diff --check` 退出 0，两份 Cargo 文件的 SHA-256 均校验通过。
