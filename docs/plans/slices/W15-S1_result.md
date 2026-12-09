# W15-S1 验收报告

实施日期为 2026-12-03（北京时间）。已完整阅读切片任务和两份权威审计，并对照本地 Crush、Forgecode 及 AKV 论文原文核实预算公式、推理历史处理和缓存操作顺序。实现、测试及黄金样本的改动均位于 `crates/kiana-ai`。根 `Cargo.toml`、`Cargo.lock` 和架构基线文件的实施前后 SHA-256 一致。全程只执行了只读 Git 命令。

## 实施结果

| 任务 | 结果与验证依据 |
| --- | --- |
| **KAI-01 缓存断点** | Anthropic Messages、OpenRouter 的 Anthropic 兼容路径和 Bedrock 在适配器层拥有断点放置权。原有 payload 回调仍能处理请求，任务局部作用域使会话回调调用通用断点策略时跳过重复注入。通用兜底将已有断点计入预算，识别 `tool_result` 并保留已有 `ttl` 和 `scope`。Anthropic 继续校验回调处理后的总断点数。库内测试通过注入的 HTTP 传输捕获 API Key 和 OAuth 的多轮工具请求，验证最多 4 个断点、`ttl: "1h"` 和显式关闭缓存。OpenRouter 的回归也验证了工具定义仅保留一处断点。 |
| **KAI-02 平台兼容性** | OAuth 回调改用 `tokio::net::lookup_host`，只向第一个解析地址绑定。常见监听和文件错误走稳定的 `std::io::ErrorKind`。当前稳定工具链上的 `ErrorKind::FilesystemLoop` 仍会报 `E0658`，所以在 Unix 分支保留 `ELOOP` 映射。`libc` 依赖限制在 Unix，CLI 在 Windows 上独立检查重定向 stdin 的数据与 EOF。Bedrock 凭据进程按平台使用 Unix shell 或 Windows `cmd.exe`，并支持 `USERPROFILE`。Vertex ADC 支持 Windows `APPDATA` 默认路径。 |
| **KAI-03 Codex** | JWT 认证兼容标准 Base64 和无补位的 Base64URL。SSE 识别跨 HTTP 分块的 CRLF 帧以及混合换行，保留 EOF 最后一帧处理。SSE 对 400、401、403、404、422 在首个响应后结束，即使正文含暂时性错误关键词。 |
| **KAI-05 Bedrock 与 Google 重试** | Bedrock 优先使用调用方的 `max_retries`，否则沿用 AWS 定义的尝试次数。退避通过 `tokio::select!` 响应取消令牌，应用服务端等待提示之前检查调用方的延迟上限。Google 在请求失败后识别暂时性断连，按 `Retry-After` 和调用方的等待上限决定退避，并支持取消。 |
| **KAI-06 共享客户端与凭据缓存** | `http::reqwest_client::default_reqwest_client()` 提供进程共享连接池，覆盖原来的逐请求构造路径和已有的局部默认连接池，显式注入的传输继续生效。修改默认读超时后按新配置惰性重建共享池。`ExpiringTokenCache<K, V>` 合并同一来源的并发刷新，按实际过期时间管理 Bedrock 临时凭据和 Vertex ADC 令牌，提前 120 秒刷新。没有已知有效期的结果只用于当前解析。 |
| **CacheWarmer、SortTools、ReasoningNormalizer、AKV** | `cache_engineering.rs` 提供 16 个输出 token、每次运行最多 3 次的预热策略，手动 Extended Thinking 采用 `前缀 token 数 ≥ 5 × (budget + 1)`。请求阶段对工具声明按名称稳定排序，同时保留增量工具事件的位置。推理清理保留当前模型连续尾部的有效推理，保持可见文本及工具调用与结果的配对。AKV 的 `AkvCacheOpLog` 使用零基索引，可经 `kiana_json` 输出确定性 JSON。测试覆盖同名工具稳定排序、多批工具合并排序、切换模型后清理、预热临界值和 AKV JSON 往返。预热定时调度由现有上层负责，AKV 验收范围为数据结构和序列化。 |

`cache_engineering.rs` 共 239 行，架构检查计 122 行生产代码。此次新增源码文件中，架构检查计入的最长生产函数为 63 行。黄金请求样本仅调整受 SortTools 影响的工具数组顺序，保留其他请求字节的比对。

## 指定验收命令

Cargo 命令统一使用任务指定的增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 最终输出 |
| --- | ---: | --- |
| `cargo fmt -p kiana-ai -- --check` | 0 | 无输出。 |
| `cargo check -p kiana-ai --all-targets` | 0 | `Checking kiana-ai v0.1.0`，``Finished `dev` profile [unoptimized + debuginfo]``。 |
| `cargo clippy -p kiana-ai --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.27s``。 |
| `cargo nextest run -p kiana-ai --lib --test-threads 4` | 100 | `Summary [   2.557s] 581 tests run: 551 passed, 30 failed, 0 skipped`。30 项均在绑定本机端口时收到 `PermissionDenied: Operation not permitted`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | `[PASS] ratchet (scanned_files=1902, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)`，`[PASS] serde (scanned_files=1902)`，`Architecture checks: PASS (2/2)` |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7 个受检查 crate 均为 `blockers=0`，包括 `kiana-ai`。末行为 `WASM portability checks: PASS (strict-all)`。 |

## 补充验证与环境限制

- 定向库测试退出 0，`23 tests run: 23 passed, 558 skipped`，涵盖本切片的断点、重试、凭据缓存、客户端复用、SSE、缓存工程及三份请求黄金样本。
- 运行 10 个定向集成测试目标，退出 100，摘要为 `Summary [   2.484s] 142 tests run: 95 passed, 47 failed, 0 skipped`。Codex 的分块 CRLF、无补位 Base64URL、终态状态码单次请求和 HTTP 日期退避，以及 OAuth 启动期间取消，均通过。47 项失败都由本机端口绑定返回的 `EPERM` 引起，其中 OAuth 监听错误用例把该错误以稳定报文输出。
- Windows 全目标交叉检查 `cargo check -p kiana-ai --all-targets --target x86_64-pc-windows-msvc` 退出 101。当前机器装有 Rust 的 MSVC 目标标准库，`zstd-sys` 和 `aws-lc-sys` 的构建脚本调用了宿主 GNU C 编译器并失败，输出包含 `GNU compiler is not supported for this target`。新增的 Windows stdin 模块另用该 Windows 目标执行 `rustc --emit=metadata`，退出 0。整个 crate 的 Windows 编译和 Windows 运行态仍待验证。
- TCP 回环探针 `socket.bind(('127.0.0.1', 0))` 在同一环境返回 `[Errno 1] Operation not permitted`。依赖本地端口的测试受此限制。
