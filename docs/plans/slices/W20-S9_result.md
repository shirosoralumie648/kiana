# W20-S9 结果报告

`kiana-headless-protocol` 的 PM-04 至 PM-07 已完成。四条指定验收命令最终均返回 `0`，nextest 39 项通过。补充下游测试中，10 项 JSONL 兼容性测试通过，两项仍断言本次修复前的行为。

## 整改结果

- **PM-04 · Schema 描述**。24 个 `StreamEvent` 和 3 个 `AssistantStreamEvent` 的已知变体各自导出独立的英文说明。`EventContext` 只在字段上提供说明，展平时保留事件本身的描述。补齐事件、结果、权限和初始化握手的核心字段说明，并更新黄金 Schema 快照。回归测试逐项验证 27 个事件变体及其字段。 [Schema 回归测试](../../../crates/kiana-headless-protocol/tests/protocol_schema.rs) · [黄金快照](../../../crates/kiana-headless-protocol/tests/snapshots/protocol_schema__protocol_schema_snapshot.snap)
- **PM-05 · 外部审批**。`{"behavior":"allow"}` 可直接解析。省略 `updatedInput`、传 `null` 或 `{}` 都沿用原工具参数，非空对象仍替换参数。Schema 将该字段标为可选且默认 `null`，旧载荷和规范序列化均有回归测试。 [权限审批实现](../../../crates/kiana-headless-protocol/src/permission.rs) · [协议回归测试](../../../crates/kiana-headless-protocol/tests/control_stream_protocol.rs)
- **PM-06 · 错误定位与脱敏**。输入、控制、审批和结果校验报告字段路径、数组索引及预期类型，例如 `message.content[0].text` 和 `permission_denials[0].reason`。JSON 语法错误报告行列、错误类别和输入字节数。结构预览最多 160 字符，所有键和值均脱敏，包括 `api_key`、`token`、`secret` 和 `authorization`。测试覆盖超过 140 KB 的畸形输入、转义键、嵌套值、未闭合字符串及错误调试输出。 [流式输入实现](../../../crates/kiana-headless-protocol/src/stream_input.rs) · [控制流回归测试](../../../crates/kiana-headless-protocol/tests/control_stream_protocol.rs) · [结果回归测试](../../../crates/kiana-headless-protocol/tests/result_protocol.rs)
- **PM-07 · 分帧上限**。`push_bytes` 返回 `LineReadBatch`，其中 `errors` 显式携带 `LineTooLong { max_line_bytes }`，迭代与索引仍提供成功行。每条超限帧报错一次，读取器在下一条帧恢复。需要按帧顺序消费成功行和错误时，可使用 `push_bytes_checked` 或 `push_str_checked`。`pump_jsonl_with_limit` 接受自定义字节上限或 `InitializeResponse.max_line_bytes`，`pump_jsonl` 的默认上限为 8 MiB。测试覆盖协商值、超默认值的显式配置、跨块恢复、UTF-8、CRLF 和无尾随 LF。 [分帧实现](../../../crates/kiana-headless-protocol/src/jsonl.rs) · [分帧回归测试](../../../crates/kiana-headless-protocol/tests/jsonl_roundtrip.rs)

## 指定验收命令

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-headless-protocol -- --check` | 0 | 格式检查通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-headless-protocol --all-targets -- -D warnings` | 0 | Clippy 严格检查通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-headless-protocol --test-threads 4` | 0 | 39 项通过，0 项跳过。运行 ID `c00365f0-feb2-47b1-9d33-ca5ddcbb9538` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 最终复跑的 ratchet 和 Serde 均通过，共扫描 2121 个源码文件 |

## 下游补充验证

在 `kiana-rpc-print` 中额外执行 12 项定向测试，退出码 `100`。10 项 JSONL 兼容测试全部通过。两项失败均来自本切片范围外的旧断言，运行 ID `260fd297-d24e-4afd-8259-6e3e5826a02f`。

- 流式输入测试期望 stderr 回显原始 `no JSON`。实际输出了行列号和脱敏预览。 [旧断言](../../../crates/kiana-rpc-print/tests/headless_result_and_stream.rs#L1075)
- MCP 审批测试期望省略 `updatedInput` 时返回错误。实际返回 `Allow { updated_input: None, … }`。 [旧断言](../../../crates/kiana-rpc-print/tests/stdio_control.rs#L369)

本次写入范围为 `crates/kiana-headless-protocol/` 内的源码、测试和快照，以及本报告。工作区清单、锁文件及本 crate 清单的 SHA-256 校验结果前后一致。本次 Git 操作用于读取状态和检查差异。
