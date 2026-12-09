# W23-S3 kiana-mcp 实施与验收报告

本次在中断后留下的工作树上继续实施，复核并补齐 MCP-PM-01/02/03/07/08/09/10 的库级能力。MCP-PM-04/05/06 延续 W20-S6 的实现，本次全量回归覆盖请求头和诊断、OAuth 回调页和端口池、默认客户端标识与超时边界。库级 10 项闭环，五条验收命令均通过。 [W23-S3 任务](W23-S3_task.md) · [W20-S6 验收](W20-S6_result.md) · [MCP 产品评审](../../../reports/crate-pm-audit/kiana-mcp.md) · [主 PRD](../../specs/KIANA_MASTER_PRD_v2.md)

## 实施与回归覆盖

| 追踪项 | 实施与回归覆盖 |
| --- | --- |
| MCP-PM-01 | 默认连接器先用 Streamable HTTP，仅在初始握手收到表明传输不受支持的 HTTP 响应时探测旧版 SSE。旧版模式通过 GET 接收 `endpoint`，校验 POST 地址同源，以 `2024-11-05` 完成握手并从 SSE 接收答复。GET 和 POST 共用 OAuth。回环测试覆盖直接连接、回退、严格模式提示、跨源拒绝和 401 刷新，并验证 OAuth 刷新错误不会触发回退。 |
| MCP-PM-02 | 提供类型化 Elicitation 表单与 URL 模式、Sampling、Tasks 调用与状态、资源订阅和通知、日志级别和通知、参数补全。互动处理器与能力声明同步注册，任务关联元数据随答复返回。测试覆盖表单校验、能力门控、任务查询、取消和结果、日志及资源通知。 |
| MCP-PM-03 | OAuth 令牌交换识别可恢复的非标 400/401 错误。存储写入串行化，单次写失败后可继续写入。RFC 7009 先尝试吊销刷新令牌，再吊销访问令牌，并尝试清理本地凭据。重定向默认同源，OAuth 元数据 GET 可显式允许指定的公共 HTTPS 源。测试覆盖非标错误自愈、写入和读取恢复、吊销失败后的清理及重定向规则。 |
| MCP-PM-07 | stdio 异常退出结果与连接诊断保留退出码、信号和有界的 stderr 尾部。跨读取和尾部淘汰按 UTF-8 字符边界处理。stdout 杂音错误指引服务方将日志写到 stderr。测试覆盖 CJK 崩溃日志、分片字符和 stdout 污染。 |
| MCP-PM-08 | 带会话 ID 的 HTTP 404 触发共享重握手。已发送的幂等请求可重试一次，有副作用的工具调用由调用方决定是否重试。新请求等待重握手，就绪后再发送。启动、普通请求、工具与任务结果默认预算分别为 60、30、120 秒，可单独配置，保留工具进度续期。回环测试覆盖并发读取共用恢复、持续 404 断路和超时分层。 |
| MCP-PM-09 | `to_llm_content` 保留资源链接的描述和展示元数据。带注解的转换入口保留类型化 `annotations`，默认过滤仅面向用户的内容。结构化结果回退仅用于原始内容块为空的情况。stdio 保留任务指定的 8 MiB 默认上限，超限时提示缩小输出、压缩或调高 `max_message_bytes`。能从有界前缀确认请求 ID 时立即结算错误。测试覆盖默认上限、超限后的下一帧和注解筛选。 |
| MCP-PM-10 | 支持手动粘贴 OAuth 回调 URL，可与回环监听并行等待。校验回调地址、固定查询参数和状态，拒绝歧义参数，诊断隐藏敏感值。动态 roots 自动声明变更通知能力，`notify_roots_list_changed()` 可发送通知。`diagnostics()` 提供协议、传输、在途请求、重连和最近错误快照。 |

## 架构 Ratchet

沿用仓库基线。提取了 OAuth challenge 和 wire 解析、模型内容元数据、HTTP 发送和 SSE 类型，以及通用传输测试。`kiana-mcp` 的 82 个生产 Rust 文件经同一检查器验证，ratchet 与 Serde 违规均为 0。

| 原超限文件（相对 `crates/kiana-mcp/src`） | 指标 | 修复前 / 上限 | 修复后 / 上限 |
| --- | --- | ---: | ---: |
| `oauth/discovery.rs` | 生产代码行 | 1109 / 1106 | 938 / 1106 |
| `oauth/types.rs` | 生产代码行 | 992 / 981 | 696 / 981 |
| `protocol_types/llm.rs` | 生产代码行 | 735 / 600 | 503 / 600 |
| `transports/streamable_http/http.rs` | 最长函数行 | 123 / 120 | 68 / 120 |
| `transports/streamable_http/mod.rs` | 生产代码行 | 650 / 600 | 596 / 600 |
| `transports.rs` | 内联测试行 | 274 / 273 | 100 / 273 |

## 验收结果

Cargo 命令使用 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2`。构建命令加 `--locked` 以保持锁文件。

| 验收命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-mcp -- --check` | 0 | 通过 |
| `cargo clippy --locked -p kiana-mcp --all-targets -- -D warnings` | 0 | 全目标通过 |
| `cargo nextest run --locked -p kiana-mcp --test-threads 4 --status-level fail --final-status-level fail` | 0 | 14 个测试二进制，503 项全部通过，0 跳过，包含真实回环 TCP |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓 Ratchet 和 Serde 通过 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 全仓通过，新增违规 0 项 |

Nextest 运行 ID 为 `8a648416-d3e5-4f66-859a-16130002a131`。使用 Linux 本机回环和 Node.js v26.12.1 运行完整测试集。

本次写入范围为 `crates/kiana-mcp/**` 和本报告。已核对 Cargo 清单、锁文件与架构基线的校验和。Git 命令仅用于只读检查。
