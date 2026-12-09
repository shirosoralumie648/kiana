# W20-S10 执行结果

已实现 `kiana-telemetry` 的 `PM-04`、`PM-05` 和 `PM-06`。按任务书和 PRD §10.4、§15.4 的遥测条目验收。[任务书](W20-S10_task.md) · [产品审计](../../../reports/crate-pm-audit/kiana-telemetry.md) · [主 PRD](../../specs/KIANA_MASTER_PRD_v2.md)

## 实现与覆盖

- **PM-04**　OTLP 配置诊断显示脱敏后的非法值、实际生效的环境变量或配置键，以及合法协议或期望格式。协议列出 `http/protobuf`、`http/json`、`grpc` 及兼容别名。请求头诊断显示配置来源和头名，CA 证书诊断注明环境变量和 PEM 格式。HTTP 失败保留最多 200 个 Unicode 字符的脱敏响应摘要，`401/403` 提示检查鉴权头，OTLP/HTTP `404` 提示检查对应的 `/v1/{signal}` 路径。gRPC 失败显示标准状态名和解码、脱敏后的 `grpc-message`，并按情况提示检查鉴权、端口或服务路径。测试覆盖配置优先级、凭据脱敏、HTTP 响应截断和 gRPC 标头及尾部状态。[配置解析](../../../crates/kiana-telemetry/src/otel/settings.rs) · [导出诊断](../../../crates/kiana-telemetry/src/otel/exporter/diagnostics.rs)
- **PM-05**　五个布尔环境开关共用真值表，去除首尾空白并忽略大小写。`1`、`true`、`yes`、`on` 为真，`0`、`false`、`no`、`off`、空串为假。`KIANA_TELEMETRY=false` 阻止三类 OTLP 信号导出，`KIANA_OFFLINE=0` 不触发离线，`OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=1` 启用内容捕获。无法识别的值按开关处理，关闭遥测和内容捕获，不主动触发离线或 SDK 禁用，并保留路径脱敏。测试覆盖真值矩阵、兼容环境入口、关闭后零请求和内容捕获优先级。[布尔解析](../../../crates/kiana-telemetry/src/env.rs) · [导出开关测试](../../../crates/kiana-telemetry/tests/offline.rs)
- **PM-06**　路径脱敏保留 `/help`、`/compact`、`/plan`、常见 API 路由及周围报错文本。Unix、Windows、UNC、`file://` 和百分号编码的本机路径继续脱敏。裸路径只有在后续词有路径或文件名特征时才跨空格匹配，带引号的路径可包含空格。某信号成功导出后清除其活跃错误，`last_export_error()` 仍可显示其他信号尚未恢复的最近错误。空批次不清理错误。测试覆盖路径、命令、信号隔离和 HTTP 失败后恢复。[路径回归](../../../crates/kiana-telemetry/tests/privacy_pipelines.rs) · [HTTP 恢复回归](../../../crates/kiana-telemetry/tests/otlp_failure.rs)

为满足严格 Clippy 检查，同 crate 的 protobuf 测试改用 `as_chunks::<8>()` 读取固定 8 字节分组，移除两处测试参数的多余借用，并将内存边界与指标测试的字符串序列化迁到 `kiana-json`。实现与测试写入范围限于 `crates/kiana-telemetry/**`，并核对根清单、锁文件和该 crate 清单的前后哈希一致。Git 仅用于只读核对。生产序列化继续使用 `kiana-json`。

## 验收命令和退出码

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-telemetry -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-telemetry --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-telemetry --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 验收项 | 退出码 | 结果 |
| --- | ---: | --- |
| Cargo fmt | `0` | 格式检查通过 |
| Cargo Clippy | `0` | 所有目标通过 `-D warnings` |
| Cargo nextest 全量 | `100` | 共 223 项，208 项通过，15 项因沙箱回环 TCP 权限受限失败 |
| WASM strict-all | `0` | `kiana-telemetry` 和其余受检 crate 均为 0 blockers |
| 全仓架构检查 | `0` | 扫描 2,122 个 Rust 源文件，ratchet 与 Serde 均通过 |
| Cargo nextest 过滤复跑 | `0` | 208 项全部通过，精确排除 15 项回环 TCP 测试 |

过滤复跑在原 nextest 命令上追加 `-E`，将下列 15 个完整测试名分别写为 `test(=完整测试名)`，以 `|` 合并并用 `not (...)` 排除。脱敏、配置来源、开关及按信号清理错误的无网络测试均通过。

## 回环 TCP 受限用例

沙箱在创建或绑定回环 TCP 套接字时返回 `EPERM`（`Operation not permitted`）。下列 15 项在测试传输前即被阻断，需由主控在允许回环 TCP 的宿主机复跑。过滤表达式仅按下列完整测试名排除测试。

- `kiana-telemetry` 单元测试（1 项）
  - `otel::exporter::tests::unreachable_exporter_returns_an_error_without_panicking`
- `otlp_export`（5 项）
  - `a_complete_session_exports_one_root_and_chat_tool_children`
  - `direct_export_applies_capture_policy_and_scrubs_error_messages`
  - `logs_and_metrics_are_exported_to_their_own_paths`
  - `shutdown_flushes_buffered_spans`
  - `unreachable_exporter_does_not_block_the_agent_path`
- `otlp_failure`（6 项）
  - `failed_drop_metric_export_preserves_counters_until_delivery`
  - `http_diagnostics_are_redacted_and_success_clears_last_export_error`
  - `retryable_errors_have_bounded_exponential_backoff`
  - `throttled_request_observes_retry_after_and_can_recover`
  - `timeout_is_configurable`
  - `traces_500_does_not_block_others`
- `otlp_privacy`（2 项）
  - `all_three_signals_scrub_secrets_and_paths_at_export`
  - `captured_log_bodies_are_redacted_before_unicode_truncation`
- `queue_bounds`（1 项）
  - `drop_counter_exported`
