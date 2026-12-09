# W9-S1 验收结果

任务指定的 7 条验收命令在最终版本均退出 0。扩展运行的 18 个既有 Bedrock 集成测试目标中，81 个用例通过，35 个因沙箱拒绝模拟服务器绑定本地端口而失败，1 个 AWS 实网用例按既有规则跳过。

## 实施结果

- [build.rs](../../../crates/kiana-ai/build.rs) 的三处既有 JSON 序列化调用分别添加了 `#[allow(clippy::disallowed_methods, reason = "build.rs only depends on serde_json in [build-dependencies]")]`，豁免范围为单条语句或仅含该调用的表达式块。用同一组构建依赖和同一份 vendored 数据执行修改前后的构建脚本，`cmp` 退出 0。两份 `model_catalog.json` 均为 985,027 字节，SHA-256 为 `cb432ab33c750041daec9831936dde5f4622a6e143677dc9f07d0a7a35d4213c`。
- 从磁盘上的 5,222 行版本拆分出 [Bedrock 目录模块](../../../crates/kiana-ai/src/api/bedrock_converse_stream/mod.rs)，由 `mod.rs` 按原路径导出全部 57 个入口级公开名称。原模块的公开方法随所属类型迁移。职责划分包括选项和客户端配置、请求构造、模型能力、凭据链和 STS、SigV4、EventStream、流状态机、错误与重试。原内联用例迁入 [tests.rs](../../../crates/kiana-ai/src/api/bedrock_converse_stream/tests.rs)，并调整了两个 golden fixture 引用的相对路径。
- 以拆分前的磁盘版本逐项对照，核对了已有的 SigV4 重复请求头最后一次写入生效逻辑、重复 `X-Amz-Date` 回归断言和 EventStream 解码逻辑。五个超长函数沿原分支抽取了消息转换、Claude 思考配置、推理增量、重试及流读取、profile Web Identity 凭据逻辑。保留了首帧预读、响应回调、事件处理与终止的先后顺序。原注释随代码迁移，并更新了受目录拆分影响的文档链接。
- 使用架构脚本的 Rust 函数计数逻辑复核 18 个生产模块文件。最大文件为 `stream_items.rs` 的 548 行，最长生产函数为 `profile.rs` 中的 `resolve_profile_credentials`，共 116 行。纯测试文件 `tests.rs` 共 190 行。拆分目录中 `serde_json::to_string` 的匹配数为 0。
- 首次按原样执行集成测试命令时，Cargo 报 ``error: no test target named `bedrock_converse_stream` in `kiana-ai` package``，退出 101。新增 [bedrock_converse_stream.rs 集成测试](../../../crates/kiana-ai/tests/bedrock_converse_stream.rs) 作为 Cargo 自动发现的目标。该用例注入内存 HTTP 响应，验证收到合法停止帧后正常发出 `Done(Stop)`，随后释放带取消信号的响应体。新增目标后，原命令运行了 1 个 Bedrock 回归用例及 9 个上游网关用例，全部通过。
- 本次修改范围为 `crates/kiana-ai` 和本报告。工作区现有 Cargo 清单与锁文件的差异在任务前后校验一致。Git 操作用于读取状态和差异。

## 指定验收命令

各轮执行均使用任务指定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际输出摘要 |
| --- | --- | --- |
| `cargo fmt -p kiana-ai -- --check` | 0 | 标准输出和标准错误均为空，格式一致 |
| `cargo check -p kiana-ai --all-targets` | 0 | `Checking kiana-ai v0.1.0`，``Finished `dev` profile [unoptimized + debuginfo] target(s) in 30.80s`` |
| `cargo clippy -p kiana-ai --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 42.56s``，零警告 |
| `cargo nextest run -p kiana-ai --lib bedrock --test-threads 4` | 0 | `7 tests run: 7 passed, 555 skipped`，555 项由 `bedrock` 名称过滤器排除 |
| `cargo nextest run -p kiana-ai --test bedrock_converse_stream --test upstream_gateway --test-threads 4` | 0 | `10 tests run: 10 passed, 0 skipped`，包含响应体释放顺序回归测试 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | ratchet 与 serde 各扫描 1,776 个源文件，`Architecture checks: PASS (2/2)` |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7 个受检查 crate 均为 `blockers=0`，`WASM portability checks: PASS (strict-all)` |

## 既有 Bedrock 集成测试的扩展结果

补跑了工作区中其余 18 个 `bedrock_*.rs` 集成测试目标，使用相同环境变量和 `--test-threads 4`。Nextest 退出 100，实际汇总为 `116 tests run: 81 passed, 35 failed, 1 skipped`。

35 条失败日志均记录 `Failed to bind an OS port for a mock server.` 和 `PermissionDenied, message: "Operation not permitted"`。独立尝试创建 IPv4 回环监听套接字也收到 `[Errno 1] Operation not permitted`。受此限制，本轮未能通过本地模拟 HTTP 服务验证以下用例。

| 测试目标 | 本地端口绑定失败数 |
| --- | ---: |
| `bedrock_http_error_shapes` | 10 |
| `bedrock_credential_chain` | 8 |
| `bedrock_retry` | 8 |
| `bedrock_stream_errors` | 7 |
| `bedrock_request_body` | 1 |
| `bedrock_response_headers` | 1 |

`bedrock_models::makes_a_simple_request_with_every_model` 依照既有 `#[ignore]` 跳过，标记原因为 `needs BEDROCK_EXTENSIVE_MODEL_TEST + AWS credentials`。

补充运行 `cargo doc -p kiana-ai --no-deps`，退出 0。Rustdoc 报告了 3 条工作区其他模块的链接警告，分别位于 `event_stream.rs`、`request_policy/cache.rs` 和 `request_policy/declarative.rs`。拆分后的 Bedrock 模块没有 Rustdoc 诊断。
