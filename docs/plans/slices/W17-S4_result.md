# W17-S4 结果报告

Codemode 与 MCP 限额、确定性排序和中文检索的回归用例均通过。指定的四条验收命令已执行。全量验收仍受当前沙箱的 TCP 限制。

## 实现与回归覆盖

| 条目 | 实现与回归覆盖 |
| --- | --- |
| EXT-01 Codemode 宿主限额 | `timeout_ms` 上限为 300,000 毫秒，`max_output_tokens` 上限为 25,000，默认输出请求预算仍为 10,000 token。宿主可用 `KIANA_CODEMODE_MAX_TIMEOUT_MS` 和 `KIANA_CODEMODE_MAX_OUTPUT_TOKENS` 收紧上限。蛇形和驼峰选项都经过同一校验与夹紧。最终可见输出同时受 256 KiB 和 4,000 行限制，计入图片、提示和宿主附加的文本。每脚本最多尝试 128 次嵌套工具调用，其中最多 8 路同时执行。全局 worker 按会话轮询，容量大于 1 时单个有会话标识的会话最多占用总容量减 1 个槽位。槽位随 worker 退出释放。测试覆盖超大选项、文本和图片边界、并发排队、调用次数、取消与跨会话准入。 |
| EXT-02 MCP 元数据 | 清洗工具描述、标题、Schema 注解、服务器说明、提示元数据和工具结果文本中的双向控制符、零宽字符和 Unicode Tag。人类可见的元数据最多保留 2,048 个 Unicode 标量，超出时追加 `… [truncated]`。提示正文也经过清洗、限制和 XML 转义。RPC 名称、Schema 断言及结构化结果键保留其原始拼写，以维持协议和数据语义。测试通过内存传输覆盖握手元数据和多字节截断。 |
| EXT-02 MCP 声明与图片预算 | 单工具输入和输出 Schema 合计上限为 16 KiB。默认每服最多直接暴露 32 个工具，全部 MCP 直接声明共用 8,000 个估算 token。宿主可通过 `KIANA_MCP_MAX_DIRECT_TOOLS_PER_SERVER` 和 `KIANA_MCP_MAX_DIRECT_SCHEMA_TOKENS` 收紧。超出直接预算的工具改为 `deferred`，由 `tool_search` 发现。超大 Schema 以有界通用对象参数登记，实际参数仍转交 MCP 服务器校验。模型可见内容与脚本结构化输出各自最多保留 4 张图片，Base64 和 MIME 合计最多 1 MiB，超额附省略提示。测试分别覆盖直接声明数量、总估算预算、超大 Schema 和图片数量与字节上限。 |
| EXT-06 确定性与系统提示 | 并发建立连接后，按规范化服务器名、工具名和原名进行全序注册与预算分配。模型可见的 MCP 工具和 MCP CLI 列表按稳定顺序输出。Codemode 声明只保留固定脚本说明，可调用工具目录进入独立的系统提示段。MCP 的静态服务器段根据配置生成，远端说明的新增、更新或清除以有界、去重的消息追加。测试使用两种连接完成顺序，并检查 Codemode 描述恒定和 MCP 晚到说明前后的系统段逐字相同。 |
| EXT-04 多语言检索 | BM25 保留 Unicode 单词及 CJK 单字和相邻双字，并沿用英文大小写分词、停用词和词干规则。端到端工具执行测试验证用中文子串激活延迟暴露的 MCP 工具。 |

## 行为与边界

- 冷启动期间，只发布按名称排序后已就绪的连续前段。首轮使用已有的启动等待时限。较早的连接超过时限时，后面的直出工具会等前序连接结束再发布。Codemode 按名称明确调用尚未发布的 MCP 工具时，可以取消对其前序连接的等待。默认内置扩展顺序将 MCP 放在 Codemode 之前，以便首轮目录读取已发布的工具。
- 会话中途新增工具时，宿主的全量注册表使用保留插入序的容器，当前扩展 API 只能追加或覆盖。内置 MCP 的预算分配、模型激活声明、CLI 和 Codemode 工具列表按当前目录排序。覆盖宿主全量注册表的动态重排需要扩展 API 支持。
- 自动直出预算约束注册时自动暴露的工具。经 `tool_search` 按需激活的工具使用会话现有的激活机制。MCP 说明去重以会话为范围，切换 Work 本身不会触发同一份说明重发。缓存验证限于声明和系统提示文本的稳定性，未测量真实模型供应商的缓存命中率。

## 验收命令

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-builtin-extensions -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-builtin-extensions --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-builtin-extensions --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 检查 | 退出码 | 实际结果 |
| --- | ---: | --- |
| Cargo fmt | 0 | 通过。 |
| Cargo Clippy | 0 | 所有目标通过，零告警。验收中将测试夹具的禁用 JSON 序列化调用换成 `kiana-json`，并修正测试中一处冗余克隆。 |
| Cargo Nextest | 100 | 最终全量运行 363 项，333 项通过，30 项失败，0 项跳过。 |
| 全仓架构和序列化检查 | 0 | 两项均通过，共检查 2,010 个 Rust 源文件。另用同一检查器复核了目标 crate 的 54 个源文件。 |

## 验收差异与环境

首轮全量 Nextest 退出码为 100，329 项通过，34 项失败。其中两项发现说明去重的独立启动回调会覆盖只支持一个回调的宿主实现。已将去重状态重置合并到 MCP 原有启动回调，修复后两项配置加载用例均通过。另两项主题测试需要 ANSI 颜色，原环境为 `NO_COLOR=1` 和 `TERM=dumb`。最终重跑取消 `NO_COLOR`，设置 `TERM=xterm-256color` 与 `COLORTERM=truecolor`，两项主题测试均通过。

独立 TCP 探针返回 `EPERM`（errno 1）。最终失败的 30 个用例均记录了相同权限错误，包括 `llama_extension` 的 18 个 HTTP/SSE 用例、`mcp_connections` 的 1 个 HTTP 凭证用例，以及 `mcp_oauth_refresh` 的 11 个 HTTP/OAuth 用例。这些真实网络路径仍未验收通过。

补充验证使用 Nextest 的 `-E` 精确排除上述 30 个报 `EPERM` 的用例，退出码为 0，333 项全部通过，30 项被过滤。全部新增安全边界和排序回归均包含在通过集内。

本切片的编辑位于 `crates/kiana-builtin-extensions/**` 和本报告。根 `Cargo.toml`、`Cargo.lock` 与目标 crate 的 `Cargo.toml` 已通过执行前后的 SHA-256 比较核对。本次未执行 Git 写操作。
