# W21-S8 `kiana-builtin-extensions` 整改结果

依据 [切片任务](W21-S8_task.md)、[crate 评审](../../../reports/crate-pm-audit/kiana-builtin-extensions.md) 和 [主 PRD §15.4](../../specs/KIANA_MASTER_PRD_v2.md)，本切片完成 `PM-05`、`PM-06`、`PM-07` 和 crate 内的 CPO 红线整改。

| 条目 | 实现 |
| --- | --- |
| `PM-05` | `-l` 和 `--local` 延续共享项目配置语义。弃用提示、帮助文本及删错作用域时的命令均指向显式 `--scope`。CLI 和 `/mcp` 空态提供可复制的 HTTP 服务器添加命令。测试覆盖 W20-S6 的可执行文件缺失和无效 URL 诊断。 |
| `PM-06` | `codemode` 折叠视图置顶 `Script error:`，保留副作用未回滚警告和失败子调用的单行说明。等待沙箱槽位 300 毫秒后显示排队状态，获准执行后清除。旧会话可从错误正文恢复标题，新结果即使截断正文也会保留标题。 |
| `PM-07` | `/llama` 的 Hugging Face 搜索和仓库详情采用 `HF_ENDPOINT`，搜索页显示镜像主机名。通过三秒内的字节采样估算下载速度和 ETA，窄屏优先显示百分比，模型列表展示已有的大小、量化及休眠状态。 |
| CPO | `codemode` 和 `tool_search` 对无效参数返回可读的字段诊断。MCP CLI 和项目审批使用显式输出通道保留原有 stdout/stderr 目的地。 |

GGUF 文件由 `llama-server` 下载。若服务独立启动，给服务进程也设置 `HF_ENDPOINT`，或使用其优先级更高的 `MODEL_ENDPOINT`。[路由下载接口](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md#post-models-download-new-model) · [服务端环境变量读取逻辑](https://github.com/ggml-org/llama.cpp/blob/master/common/common.cpp#L1449-L1461)

## CPO 严格扫描

| `src/` 相对路径 | 整改前 | 整改后 |
| --- | ---: | ---: |
| `codemode/execute.rs` | 4 | 0 |
| `tool_search/tool.rs` | 2 | 0 |
| `mcp/cli.rs` | 2 | 0 |
| `mcp/index/lifecycle.rs` | 1 | 0 |
| `mcp/index/manager.rs` | 1 | 0 |
| **本 crate 合计** | **10** | **0** |

## 验收

所有 Cargo 命令均使用 `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2`。编译与测试启用 `--locked`。Nextest 取消 `NO_COLOR`，并设置 `TERM=xterm-256color` 和 `COLORTERM=truecolor`，使两个 TUI 主题测试能区分测试主题和全局主题。

| 命令 | 结果 |
| --- | --- |
| `cargo fmt -p kiana-builtin-extensions -- --check` | 通过。 |
| `cargo clippy --locked -p kiana-builtin-extensions --all-targets -- -D warnings` | 通过，零警告。 |
| `cargo nextest run --locked -p kiana-builtin-extensions --test-threads 4 --status-level fail --final-status-level fail` | 通过，370 项通过，0 失败，0 跳过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | 通过，工作区新增违规 0 处。 |
| `python3 scripts/check_cpo_redlines.py --check --strict --json` | 本 crate 0 处。严格扫描按整个工作区退出，本轮在其他 crate 报告 87 处既有违规。 |

验收期间同步了 Code Mode 工具声明夹具中的可选参数标记。MCP CLI 测试覆盖直接启动的三段式找不到可执行文件诊断，并识别 Bubblewrap 已启动但无法执行目标命令的退出诊断。一次并发运行中，四项 MCP 策略测试在 QuickJS 初始化 `<intl>` 时收到 `interrupted`。以相同配置重跑全量测试后，四项均通过。

写入范围为本 crate 的源码、测试、测试夹具与本报告。根目录和本 crate 的 `Cargo.toml`，以及工作区的 `Cargo.lock`、架构棘轮和 CPO 基线，前后哈希一致。
