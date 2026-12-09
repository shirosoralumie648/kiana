# W14-S4 验收报告

`kiana-telemetry` 的直方图线协议、三信号出站隐私、重试、内存限容及 W3C 校验修复均已实施。改动范围为 `crates/kiana-telemetry` 和本报告。根 `Cargo.toml` 与 `Cargo.lock` 的 SHA-256 在验收前后相同。[任务文件](W14-S4_task.md)

## 实施与回归覆盖

| 审计项 | 实施与验证 |
| --- | --- |
| TEL-001 / TEL-004 指定字段 | `HistogramDataPoint` 的 tag 4 使用 `fixed64`，tag 6 使用 packed `fixed64`，tag 7 使用 packed `double`。单个有限观测值同时用于 tag 11/12 的 `min`/`max`。转换保留 `StoredSpan` 的 links 及关联属性。OTLP Span/Link 模型支持提供 flags 后按 `fixed32` 编码，现有 `StoredSpan` 和 `StoredSpanLink` 没有 flags 来源，转换时该字段缺省。3 项手写解码测试逐字段验证 tag、wire type、小端字节、64 位大计数、显式零值和缺省字段。 |
| TEL-002 | traces、metrics、logs 均在编码前复用敏感键、厂商凭据、URL 内嵌凭据、内联键值和本地路径脱敏，覆盖资源属性以及 span 事件和 link 属性。默认擦除本地路径，`KIANA_OTLP_REDACT_LOCAL_PATHS=false` 可单独关闭路径擦除。日志先按 `ContentCapture` 门禁决定是否保留正文，开启时先脱敏再按 Unicode 字符截断，结构化正文保留合法结构，截断统一写入布尔 `truncated=true`。日志关联 ID 和时间戳在出站前校验。所有自定义请求头均设置 sensitive。2 项无网络隐私单测覆盖门禁、截断标记、字段校验和路径开关。 |
| TEL-003 | HTTP 429/502/503/504 可重试，HTTP 500 直接失败。支持秒数和 HTTP-date 形式的 `Retry-After`。从 gRPC 初始头或 trailers 读取状态，`UNAVAILABLE` 和 `DEADLINE_EXCEEDED` 等瞬态错误可重试，`RESOURCE_EXHAUSTED` 仅在提供有效 `RetryInfo` 时重试。每批最多尝试 3 次，普通退避以 25 ms、50 ms 为基数并加随机抖动。连续 gRPC 节流提示递增等待，超过 60 秒的等待结束本批重试。最终失败计入 `ExportFailed`。计数快照在其指标发送成功后扣减，失败会保留快照，合成指标本身不再生成额外的失败计数。 |
| TEL-005 | 无导出器时每种信号最多保留 2,048 条。指标、日志淘汰最早记录。Span 优先淘汰最早的已结算或已取消记录，活动父 span 可以继续使用。达到上限且全部为活动 span 时，新回调仍执行，遥测句柄使用无记录模式。绑定导出器后，取消的 span 立即移除并计入 `Cancelled`。4 项回归测试覆盖三信号限容、取消洪峰、活动槽位释放和已绑定导出器的取消路径。 |
| TEL-006 | `traceparent` 的 version 和 flags 严格接受两位小写 hex，拒绝 `+1`。高版本解析后按支持的版本 `00` 出站，并保留其已知 sampled 位。`tracestate` 接受合法 `tenant@vendor` 键和可打印 ASCII 值中的内部空格，校验键、值和条目上限及重复键。提供 `AlwaysOn`、`AlwaysOff`、`TraceIdRatioBased`、`ParentBased` 和根、子上下文的显式采样入口。比例采样避开 UUID v4 固定位，父级采样器继承 sampled 位。 |

规范依据为 [OTLP 规范](https://opentelemetry.io/docs/specs/otlp/)、[OTLP 指标 Protobuf](https://github.com/open-telemetry/opentelemetry-proto/blob/main/opentelemetry/proto/metrics/v1/metrics.proto)、[OTLP Trace Protobuf](https://github.com/open-telemetry/opentelemetry-proto/blob/main/opentelemetry/proto/trace/v1/trace.proto)、[W3C Trace Context](https://www.w3.org/TR/trace-context/)、[OpenTelemetry Trace SDK](https://opentelemetry.io/docs/specs/otel/trace/sdk/) 和 [RFC 9562](https://www.rfc-editor.org/rfc/rfc9562.html#section-5.4)。

本切片提供显式采样 API。审计中更广的环境变量采样接线、全局 carrier 注册表、每 span 集合上限以及指标聚合和 exemplars 仍属于后续工作。

## 验收命令与实际输出

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 必跑命令 | 退出码 | 最终结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-telemetry -- --check` | 0 | 标准输出和标准错误均为空。 |
| `cargo check -p kiana-telemetry --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 21.87s`` |
| `cargo clippy -p kiana-telemetry --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.54s`` |
| `cargo nextest run -p kiana-telemetry --test-threads 4` | 100 | `207 tests run: 193 passed, 14 failed, 0 skipped`。14 项均在绑定本地 TCP 端口时收到 `EPERM`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | `Architecture checks: PASS (2/2)`。架构和 Serde 检查各扫描 1,883 个文件。 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | `WASM portability checks: PASS (strict-all)`。检查的 7 个 crate 均为 `blockers=0`，其中包括 `kiana-telemetry`。该命令是依赖静态检查，本次验收的 Cargo 编译使用宿主目标。 |

### 架构与 Serde 检查实际输出

```text
[PASS] ratchet (scanned_files=1883, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1883)
Architecture checks: PASS (2/2)
```

### WASM 静态检查实际输出

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[PASS] kiana-ai (enforced, blockers=0)
[PASS] kiana-agent-core (enforced, blockers=0)
[PASS] kiana-compaction (enforced, blockers=0)
[PASS] kiana-session-core (enforced, blockers=0)
[PASS] kiana-sdk (enforced, blockers=0)
WASM portability checks: PASS (strict-all)
```

### Nextest 原命令的实际摘要

```text
Nextest run ID 403a4cce-48f6-4c37-aa37-a63ccb967fc7 with nextest profile: default
Starting 207 tests across 28 binaries
Summary [   1.402s] 207 tests run: 193 passed, 14 failed, 0 skipped
error: test run failed
```

失败分布为库单测 1 项、`otlp_export` 5 项、`otlp_failure` 5 项、`otlp_privacy` 2 项、`queue_bounds` 1 项。14 项均在套接字绑定处退出，同一环境下独立绑定 `127.0.0.1:0` 得到 `loopback TCP bind failed with errno 1: Operation not permitted`。追加 `--no-fail-fast` 复跑结果相同，run ID 为 `94bd32c6-bc4e-45a0-aae8-ab3d623a510c`。采集器端到端验证仍受回环端口权限阻塞。

本轮已实际通过 3 项 Protobuf wire-level 测试、4 项内存限容测试、2 项无网络出站隐私测试、5 项重试单测、2 项采样器单测，以及合成丢弃指标不会放大失败计数的回归测试。完整命令输出保存在 `/tmp/w14-s4-acceptance.z2yy1l/accept-*.log`。
