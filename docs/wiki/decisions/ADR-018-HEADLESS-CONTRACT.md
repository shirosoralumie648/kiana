# ADR-018 无头 CLI 与 SDK 契约

- 状态：Accepted（Stage B 裁定，2026-11-29）
- 范围：WP13 的结果线格式、退出码、工具边界和 Rust SDK

## 1. 固定结果格式

`json` 和 `stream-json` 输出共用 [`kiana-protocol::ResultObject`](../../../crates/kiana-protocol/src/result.rs)。
结果先按所列顺序写出 11 个固定键。

```text
type, subtype, is_error, result, session_id, num_turns, total_cost_usd,
usage, stop_reason, permission_denials, structured_output
```

结果有预算数据且类型为 `error_budget` 时，先追加 `budget`。随后按
`error_code`、`error_category`、`exit_code`、`duration_ms`、`query_id` 的顺序追加已设置的诊断字段。
这五个字段未设置时省略。后续扩展只能在末尾追加可选字段。
结果、控制消息和 SDK 的线协议 JSON 统一经 `kiana-json` 序列化。

## 2. JSON 模式的退出码

`--mode json` 保留会话头和事件流，并在每条处理完成的提示后追加 `result`。WP13 接受一项
不兼容变更。旧版在模型报错而 prompt 正常返回时仍退出 `0`。按新契约，JSON 输出正常结束时
读取最后一条已写出的 `result.is_error`，为 `true` 时退出 `1`，为 `false` 时退出 `0`。
流式输入无用户消息时正常退出 `0`。启动、输入协议和输出文件错误分别独立报告并退出 `1`。

## 3. 工具可见性与会话持久化

`host_only_tool_names` 将外部 MCP 审批工具排除在模型可见工具之外。宿主通过
`execute_tool_for_host` 调用该工具处理权限引擎返回的 `Ask`。

`StructuredOutput` 是随 `--json-schema` 启用的保留合成工具。启用时模型可调用它提交
结构化结果，常规工具允许或排除列表不影响其注册。`--json-schema` 只存在于运行时配置，恢复时
由调用方重新提供。会话文件沿用 v3，旧会话可继续读取，回滚无需数据迁移。

## 4. 子进程与依赖边界

`kiana-protocol` 持有结果、控制、权限和 JSONL 契约，内部依赖仅有 `kiana-json`。
`kiana-sdk` 通过标准输入输出驱动 `kiana` 子进程，内部依赖仅有 `kiana-protocol`
和 `kiana-json`。两个 crate 的依赖闭包均不包含 `kiana-coding-agent`、`kiana-session`、
`kiana-ai` 或 `kiana-tools`。第三方依赖复用 workspace pin，发布策略均为 `publish = false`。
独立版本与发布策略留待 Gate B / WP21 协议冻结后评估。

[无头模式与 Rust SDK](../user/headless.md) · [验证矩阵](../12-validation.md)
