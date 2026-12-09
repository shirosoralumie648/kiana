# W24-S1 实施与验收报告

本切片实现了 `kiana-headless-protocol` 的导出、事件、控制帧和结果契约。实现按 W24-S1 任务书的退出码定义执行，产品范围对照了 crate 审计和主 PRD §10.4、§15.4 的对应条目。代码改动限于 `crates/kiana-headless-protocol/`。

## 协议交付

| 条目 | 实现与验证 |
| --- | --- |
| PM-01 | `export_versioned_schema()` 导出确定性的 Draft 2020-12 Schema，Schema 版本为 `1`，线协议版本为 `1.0`，可分别验证 stdin 与 stdout 帧。`export_typescript_types()` 从同一 Schema 生成独立声明，提供已知事件联合类型。保留原有 `export_protocol_schema()` 入口。JSON Schema 和 TypeScript 均有快照回归。 |
| PM-02 | 补齐运行时会话事件、助手流生命周期事件及取消请求帧。48 行 JSONL 夹具覆盖源码中 33 个会话事件和 12 个助手事件，包含现有运行时投影黄金样例。未知事件保留原始 JSON，已知标签的畸形帧及数字标签会被拒绝。`system_init` 可附带会话元数据。`ControlRequest::initialize_response` 和 `ControlCancelRequest::acknowledge` 生成保留原请求 ID 的响应，协商失败可携带结构化诊断。 |
| PM-03 | `ResultObject` 尾部追加可选 `error_code`、`error_category`、`exit_code`、`duration_ms`。缺省或 `null` 读为无值，无值在写出时省略。旧成功与预算黄金帧维持逐字节兼容，新增鉴权失败黄金帧。`CiExitCode` 提供数值转换和结构化错误、旧终态的映射。没有足够失败原因的旧记录返回无映射。 |
| PM-08 | 维持现有线格式的字段拼写。接受审批结果的 `updated_input`、`updated_permissions`、`toolUseId`、`tool_use_id` 等兼容别名，规范字段优先。事件上下文及用户输入也识别相应的驼峰别名。测试验证信封字段归一化不会改写业务载荷中的同名字段。 |
| PM-09 | 成功结果的 `structured_output` 可往返读写顶层数组，包括空数组、嵌套数组和混合元素。结果 Schema 同步接受对象、数组或 `null`。失败结果的写出仍将结构化输出置空。 |
| PM-10 | 新增 `parse_stream_input_frame()`，可保留 `query_id`、有序文本和图片块以及结构化控制失败详情。事件上下文和结果可表示同一 `query_id`。旧版纯文本解析入口继续工作。畸形版本、事件预设及图片字段的诊断只返回定位和预期类型等必要信息，测试验证秘密值与图片数据不会出现在错误中。 |
| PM-11 | 初始化可协商 `full`、`compact`、`result_only` 三种事件预设。`InitializeResponse::includes_event()` 合并预设与显式事件过滤，并保留初始化、控制和结果帧。 |

PM-04 至 PM-07 的既有回归也纳入本次验收，覆盖事件字段说明、无需替换参数的审批、畸形输入脱敏，以及协商帧上限与超长帧恢复。

`CiExitCode` 映射为 `0` 成功、`2` 参数／配置／输入协议错误、`3` 鉴权或凭证错误、`4` 权限／策略／沙箱拦截、`5` 预算／轮次／超时／限流耗尽、`130` 用户或信号中断。

## 宿主集成状态

- Schema 和 TS 的库接口可供宿主调用。CLI 命令注册、初始化响应的实际发射、取消确认回写、事件过滤应用、图片递交与跨轮关联仍需宿主接线。当前 `kiana-rpc-print` 已能将入站取消帧分派给权限控制器。权限拒绝记录的工具调用归因、授权更新生效和长驻会话动态设置也仍待宿主实现。
- 现有 CLI 已允许描述数组的 Schema 对象通过启动预检。会话层仍以对象型工具参数直接校验用户 Schema，顶层数组的参数包装和解包属于 `kiana-session`。因此本切片覆盖了数组结果的协议读写与校验，尚未贯通实际 `--json-schema` 执行。
- 进程退出码仍由 `kiana-rpc-print` 产出。新增字段保持旧 JSON 的读写兼容，宿主中两处 `ResultObject` Rust 字面量需要同步补齐。使用现有 `panel_result` 构造代码与本次产物进行独立编译，确认报错 `E0063`。以上宿主文件均在任务限定的可修改范围之外。

## 验收命令

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-headless-protocol -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-headless-protocol --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-headless-protocol --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```

| 验收项 | 最终结果 |
| --- | --- |
| Cargo fmt | 退出 `0`。 |
| Cargo Clippy | 退出 `0`，包含所有目标并启用 `-D warnings`。 |
| Cargo Nextest | 退出 `0`，7 个测试二进制共 54 项通过，0 项跳过。 |
| 全仓架构与 Serde | 最终复验退出 `1`，Serde 通过。Ratchet 报告了两个范围外文件。`crates/kiana-agent-core/src/budget.rs` 的生产代码为 `684` 行，上限 `658`，内联测试为 `104` 行，上限 `0`。`crates/kiana-agent-core/src/loop_guard.rs` 的生产代码为 `1354` 行，上限 `1332`。 |
| CPO 红线 | 退出 `0`，新增违规 0 项。 |

任务书的五条命令均已执行。最终全绿取决于上述范围外的 ratchet 违规，11/11 端到端闭环还需完成宿主集成。
