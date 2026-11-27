# 可观测、用量、诊断与分发

## 现状

这条子系统的底层机制已经成形，但用户入口和运行生命周期还很薄。遥测基于自研 OTel 栈：生产路径会为 `invoke_agent`、`kiana.session.turn`、`chat <model>`、`execute_tool <tool>`、`kiana.session.compaction` 建 span（`crates/kiana-session/src/agent_session/agent_events.rs:297-373`、`crates/kiana-agent-core/src/session_telemetry.rs:367/623/770/830`），`names.rs` 定义 14 个指标但只有 7 个真正落点（API 延迟/token/成本、工具调用、压缩），日志只有每次 API 调用一条 `chat {model}`；OTLP 导出器仅由 `OTEL_EXPORTER_OTLP_(TRACES_)ENDPOINT` 触发（`crates/kiana-session/src/agent_session/core_init.rs:275-290`、`crates/kiana-telemetry/src/otel/exporter.rs:154-189`），且只在会话 teardown/dispose 时 flush 一次（`crates/kiana-session/src/agent_session_runtime.rs:567/1187`）。用量面：footer 与 `/session` 已能给出 token、缓存命中率、cache waste、"Cache Re-billed"、按 provider/model 的成本明细（`crates/kiana-interactive/src/components/footer.rs:691-742`、`crates/kiana-interactive/src/interactive_mode/commands/session.rs:118-130/304-311`），预算上限（turns/tokens/cost/wall-clock）执行链完整（`crates/kiana-agent-core/src/budget.rs:121/408/454-480/640`），但 CLI flag 未进 `--help`、`settings.budget` 也不是 schema 键。诊断面：`kiana doctor`（11 项只读检查）、`crashes.json` 崩溃日志、`KIANA_LOG` 滚动日志、`/debug` 快照、TUI 超宽行崩溃转储、带脱敏和离线 zip 回退的 `/bug` 均已就绪（`crates/kiana-coding-agent/src/doctor.rs:1210`、`crates/kiana-resources/src/crash_log.rs:137`、`crates/kiana-config/src/logging.rs:371`、`crates/kiana-interactive/src/interactive_mode/commands/misc.rs:368-433`、`crates/kiana-tui/src/main_screen.rs:877-894`、`crates/kiana-interactive/src/bug_report.rs:149`），缺 `/doctor`、`/status` 与配置来源自省。分发面：GitHub Releases 矩阵产出 4 个目标 + SHA256SUMS，但只支持手动安装、未签名/未公证，`kiana update --self` 只对 npm 托管布局生效（`crates/kiana-coding-agent/src/package_manager_cli.rs:905`、`docs/release/release-process.md` §7），`enableAnalytics` 只有 trackingId 没有上报路径，evals 框架完整但只有 2 个 smoke 任务且不在 CI。总体成熟度：不阻塞"今天能用"，但离"可运维、可分发、可观测"的产品形态还差一层用户入口、周期导出与发布闭环；按"没有它就不算可用的编码 agent"的严格口径，本子系统没有 P0，最关键的缺口集中在 P1。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 遥测：总开关与配置入口 | `CLAUDE_CODE_ENABLE_TELEMETRY=1` 显式开启，其余 `OTEL_*` 决定 exporter/端点/隐私 | `config.toml` + 环境变量，`[otel]` 段与 exporter 可选（OTLP HTTP/JSON、gRPC、Statsig、None） | 🟡 部分：仅当 `OTEL_EXPORTER_OTLP_(TRACES_)ENDPOINT` 存在才启用 OTLP，否则保持内存模式；settings.json 无 telemetry 键；`--help` 不列 OTEL 变量 | `crates/kiana-session/src/agent_session/core_init.rs:275-290`；`crates/kiana-telemetry/src/otel/exporter.rs:154-189`；`crates/kiana-config/src/settings/schema.rs:863-864` | P1 | S | settings.json 增 `telemetry` 段（enabled/export/resource/contentCapture），映射为 `OtlpConfig`；env 覆盖优先；补显式总开关与 `--help` 说明 |
| 遥测：trace/span 覆盖 | traces 为 beta（`CLAUDE_CODE_ENHANCED_TELEMETRY_BETA=1`），覆盖请求与工具调用链 | codex-otel 产出 span，支持 `[otel.span_attributes]`/tracestate | 🟡 部分：生产有 `invoke_agent`、`kiana.session.turn`、`chat <model>`、`execute_tool <tool>`、`kiana.session.compaction`；无 hook/SSE/startup 子 span，父链只到 turn | `crates/kiana-session/src/agent_session/agent_events.rs:297-373`；`crates/kiana-agent-core/src/session_telemetry.rs:367`（begin_agent_run）、`623`（record_api_call）、`770`（record_tool_call）、`830`（record_compaction） | P1 | M | 为 hook、SSE 首包、startup 阶段补 span；统一 `gen_ai.*` 语义；打通子 agent 的父子关系 |
| 遥测：指标导出与覆盖 | 8 个指标（session.count、lines_of_code、pull_request、commit、cost.usage、token.usage、code_edit_tool.decision、active_time.total），exporter 支持 otlp/prometheus/console/none | OTLP metrics，delta temporality 默认（可用 `OTEL_EXPORTER_OTLP_METRICS_TEMPORALITY_PREFERENCE` 改 cumulative） | 🟡 部分：定义 14 个指标，生产只发 API 延迟/token/成本、tool calls/延迟、compaction 计数/延迟；TURN_TTFT/TTFM、SESSION_TURNS、SSE_EVENTS、HOOK_*、STARTUP_PHASE 无生产调用者 | `crates/kiana-telemetry/src/names.rs:16-52`；`crates/kiana-agent-core/src/session_telemetry.rs:581-621`（record_turn 仅测试调用）、`727-762`；`agent_events.rs:345/373` | P1 | M | 在已接线的 TurnStart/TurnEnd 补 SESSION_TURNS/TTFT/TTFM；hook/startup 埋点；指标清单进文档并与 GenAI 语义对齐 |
| 遥测：日志/事件导出 | 事件含 user_prompt、assistant_response、tool_result、tool_decision、api_request、api_error、api_refusal、api_request_body、api_response_body | `otel.log_user_prompt`、`otel.log_agent_responses`（默认 false） | 🟡 部分：每次 API 调用一条 INFO `chat {model}`（带 provider/model/duration），内存缓冲上限 1024 条，随 teardown 导出；无 prompt/response/tool_result/api_error 事件 | `crates/kiana-agent-core/src/session_telemetry.rs:507`（record_log 上限）、`628-645`（唯一生产日志点）；`agent_events.rs:345` | P1 | M | 增结构化事件（api_request/api_error/tool_result/decision），与内容捕获开关绑定；补单条上限 |
| 遥测：内容捕获与隐私 | `OTEL_LOG_USER_PROMPTS`/`ASSISTANT_RESPONSES`/`TOOL_DETAILS`/`TOOL_CONTENT`/`RAW_API_BODIES` + `CLAUDE_CODE_OTEL_CONTENT_MAX_LENGTH=61440` | `otel.log_user_prompt`、`otel.log_agent_responses`（默认 false） | ⚪ stub：会解析 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT`，但 `set_content_attributes` 无生产调用者，开关当前不产生任何内容属性 | `crates/kiana-telemetry/src/capture.rs:17`；`crates/kiana-agent-core/src/session_telemetry.rs:942-968`；全仓仅测试引用 `ContentCapture` | P1 | S | 在 record_api_call 与工具执行处调用 `set_content_attributes`；分项开关 + maxLength；默认关闭并写入隐私文档 |
| 遥测：导出器协议/分信号端点/超时 | `OTEL_EXPORTER_OTLP_PROTOCOL` 支持 grpc/http/json/http/protobuf；通用与按 signal 的 endpoint/headers；导出间隔可配 | OTLP HTTP（Json/Binary）与 gRPC；可配 temporality | 🟡 部分：支持 http/protobuf、http/json、gRPC(h2c)；但只有一个 endpoint，`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` 会覆盖所有 signal；timeout 固定 5000ms；无 `*_METRICS_ENDPOINT`/`*_LOGS_ENDPOINT`/按 signal headers | `crates/kiana-telemetry/src/otel/exporter.rs:49-70/91-112/154-189`（代码注释自认限制） | P1 | M | `OtlpConfig` 改为 per-signal；补标准 `OTEL_EXPORTER_OTLP_{TRACES,METRICS,LOGS}_*`、timeout/interval；gRPC 端到端测试 |
| 遥测：资源属性 | `OTEL_RESOURCE_ATTRIBUTES`、service.name/version 等 | resource 属性可配（细节参照细节待确认） | 🟡 部分：仅 service.name、telemetry.sdk.name、telemetry.sdk.language；无 service.version/os/host，也不读 `OTEL_RESOURCE_ATTRIBUTES` | `crates/kiana-telemetry/src/otel/convert.rs:168-185` | P1 | S | 补 service.version（编译期版本）、os.type/host.name；合并 `OTEL_RESOURCE_ATTRIBUTES` 与 settings.resourceAttributes |
| 遥测：导出生命周期（周期导出/崩溃安全） | `OTEL_METRIC_EXPORT_INTERVAL=60000`、`OTEL_LOGS_EXPORT_INTERVAL=5000`、`OTEL_TRACES_EXPORT_INTERVAL=5000` | 周期导出 + `SessionTelemetry::shutdown_metrics()` | 🟡 部分：全部在内存累积，仅 `teardown_current`/`dispose` 各 flush 一次；长会话没有周期可见性，进程崩溃丢全部遥测 | `crates/kiana-session/src/agent_session_runtime.rs:567/1187`；`crates/kiana-session/src/agent_session/mod.rs:1589-1591`；`crates/kiana-agent-core/src/session_telemetry.rs:991` | P1 | M | 定时 flush（traces/logs 5s、metrics 60s，可配）+ 退出兜底；buffer 上限与背压 |
| 遥测：本地 metrics/Prometheus 端点 | `OTEL_METRICS_EXPORTER=prometheus` | 无 Prometheus（OTLP/Statsig） | ❌ 缺失：daemon 只有 `/healthz` 与 `/events`，无 `/metrics` | `crates/kiana-rpc-print/src/daemon.rs`（仅 healthz 未鉴权） | P2 | M | 配置开启时在 daemon 暴露 `/metrics`，默认仅 loopback，可加 token |
| 用量：Token 统计 | `/usage`（别名 `/cost`、`/stats`）与 `claude_code.token.usage` 指标 | `/status` 显示 token usage | ✅ 完整：footer ↑/↓/R/W、`/session`、SessionStatsTokens（input/output/cache_read/cache_write/total） | `crates/kiana-interactive/src/components/footer.rs:691-704`；`crates/kiana-session/src/agent_session/types.rs:563-613`；`crates/kiana-session/src/agent_session/mod.rs:4780` | P2 | S | 以同一数据源提供 `/usage`；补机器可读输出 |
| 用量：成本统计 | `/cost` 显示会话成本；`claude_code.cost.usage` 指标 | `/usage` 偏账号额度；会话成本参照细节待确认 | ✅ 完整：会话总成本；canonical 定价可用时重算，`cost_source` 进遥测 | `crates/kiana-session/src/agent_session/agent_events.rs:336-360`；`crates/kiana-session-core/src/usage_totals.rs:61-158` | P2 | S | 在 `/status` 与 footer 暴露；与预算联动展示剩余额度 |
| 用量：按 provider/model 成本明细 | 仅会话聚合（细节参照细节待确认） | 参照细节待确认 | ✅ 完整：`get_usage_cost_breakdown`，`/session` 按 provider/id 分行 | `crates/kiana-session-core/src/usage_totals.rs:283`；`crates/kiana-interactive/src/interactive_mode/commands/session.rs:118-130` | P2 | S | 保持，纳入 `/usage` 摘要 |
| 用量：缓存经济性 | 仅 token.usage 中的 cache 维度 | `/status` 显示 cached tokens（参照细节待确认） | ✅ 完整（独有深度）：命中率、cache waste、refresh 成本、Cache Re-billed、cache warming 状态 | `crates/kiana-session-core/src/cache_stats.rs:113/536`；`crates/kiana-session/src/agent_session/mod.rs:1654`；`session.rs:124-130/304-311` | P2 | S | 保持，作为状态栏可选项与 `/usage` 要点 |
| 用量：上下文占用 | 状态栏显示 context 使用（细节参照细节待确认） | `/status` 显示上下文/token（参照细节待确认） | ✅ 完整：footer 显示百分比与窗口大小，>70/>90 变色 | `crates/kiana-interactive/src/components/footer.rs:735-742` | P2 | S | 保持 |
| 用量：/usage、/cost、/stats 命令 | 三者均存在（别名关系） | `/usage` 查看账号用量或使用重置额 | ❌ 缺失：25 个内置斜杠命令中无 usage/cost/stats；最接近的是 `/session` | `crates/kiana-core/src/slash_commands.rs`（25 项）；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:889-1123`；`session.rs:118` | P1 | S | `/usage` 别名到 `/session` 摘要，`/cost` 仅成本，`/stats` 会话统计；文本与 JSON 两种输出 |
| 用量：/status 会话状态 | `/status` 显示版本/模型/账号/连通性 | `/status` 显示会话配置与 token usage | ❌ 缺失：状态散落在 footer（模型）、`--version`、`kiana auth check` | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:889-1123`；`crates/kiana-coding-agent/src/cli/args.rs:736-960` | P1 | S | 新增 `/status`：版本、模型、provider、base URL、认证、会话、budget、遥测状态 |
| 用量：/insights 使用洞察 | `/insights` 生成 HTML 使用报告 | 无对应命令 | ❌ 缺失 | `crates/kiana-core/src/slash_commands.rs`；`commands/mod.rs:889-1123` | P2 | L | 基于 session 文件生成离线 HTML 报告（token/成本/cache/工具分布） |
| 用量：账号额度/速率限制 | `/usage` 显示 plan 用量限制 | `/usage` 查看账号用量或使用额度重置 | ❌ 缺失：仅错误分类 `RateLimit` 与 retry-after 解析，无额度面板 | `crates/kiana-ai/src/request_policy/classification.rs`；`crates/kiana-ai/src/api/openai_codex_responses.rs:301-338` | P2 | M | provider 侧额度查询适配器；无 API 时至少展示最近限流事件 |
| 用量：状态栏可配置 | `/statusline` 与 settings 的 statusLine | 固定 TUI 状态信息（无 `/statusline`） | 🟡 部分：footer 固定展示模型/上下文/token/cache，无配置项 | `crates/kiana-interactive/src/components/footer.rs:651-742` | P2 | M | `statusline.segments` 配置 + `/statusline` 预览 |
| 用量：预算/上限执行 | 无内置预算硬上限 | 无内置预算硬上限（限额在账号侧） | ✅ 完整（独有）：max_turns/max_tokens/max_cost_usd/max_wall_clock_ms，告警注入 + CostCapped 强制收尾 | `crates/kiana-agent-core/src/budget.rs:121/287/408/454-480/640`；`crates/kiana-agent-core/src/agent_loop.rs:669` | P2 | M | 公开为正式特性，写入 `/status` 与文档 |
| 用量：预算配置入口 | 不适用 | 不适用 | 🟡 部分：CLI 解析 6 个 flag 但 `--help` 不列；`settings.budget` 不在 schema，靠 extra 同时接受 maxTurns/max_turns，非法值静默忽略 | `crates/kiana-coding-agent/src/cli/args.rs:173-184/434-463/736-960`；`crates/kiana-session/src/agent_session_services.rs:589-621`；`crates/kiana-config/src/settings/schema.rs:772/863-864` | P1 | S | `budget`/`loopGuard` 进 schema（保留 camelCase，snake 走兼容迁移）；补 `--help`；非法值给诊断 |
| 用量：Run 级汇总/覆盖率 | 不适用 | 不适用 | 🟡 部分：`AgentRunSummary`/`AgentRunCoverage`/`aggregate_agent_run_coverage` 已实现，但仅测试消费，未进入 UI/遥测 | `crates/kiana-agent-core/src/run_collector.rs:238-282/985`；`crates/kiana-session/tests/precheck_cost_wiring.rs:96`；`crates/kiana-session/tests/cross_crate_wiring.rs:215-218` | P2 | M | 会话结束输出 run summary（成本/覆盖率），并作为 `kiana.run.*` span 属性 |
| 用量：机器可读用量输出 | `--output-format json` 带 usage/cost（细节参照细节待确认） | `--json` 事件流 | ✅ 完整：`--mode json` 的 message_update 投影 usage；RPC `get_session_stats` | `crates/kiana-rpc-print/src/json_event.rs`；`crates/kiana-rpc-print/src/rpc_mode.rs:1735`；`crates/kiana-rpc-print/src/rpc_client.rs:893` | P2 | S | 保持；在 `/usage --json` 复用同一 schema |
| 诊断：doctor CLI | `/doctor`（内置 skill，诊断并给出修复） | 无 doctor，有 `/debug-config` | ✅ 完整：11 项只读检查（version/terminal/settings global+project/models/auth/session dir/disk/sandbox/crashes/logging） | `crates/kiana-coding-agent/src/doctor.rs:1210-1327` | P2 | M | 增 `--json`、退出码分级、修复建议；覆盖更多层与遥测状态 |
| 诊断：/doctor 斜杠命令 | 有 | 无 | ❌ 缺失 | `crates/kiana-core/src/slash_commands.rs`；`commands/mod.rs:889-1123` | P1 | S | 面板复用 `collect_checks`，支持复制报告 |
| 诊断：崩溃日志 | 崩溃上报细节参照细节待确认 | 崩溃处理细节参照细节待确认 | ✅ 完整：`crashes.json` 最多 5 条/7 天，panic hook 写入，启动提示并由 `/bug` 自动附带 | `crates/kiana-resources/src/crash_log.rs:59-62/137/517/566`；`crates/kiana-interactive/src/interactive_mode/lifecycle.rs:413/676-681`；`interactive_mode.rs:3469-3474` | P2 | S | 保持 |
| 诊断：滚动日志 | `/debug` 与调试日志（位置参照细节待确认） | 日志文件/RUST_LOG（参照细节待确认） | ✅ 完整：`KIANA_LOG`（off/error/warn/info/debug/trace，默认 info），8 MiB × 5 轮转，打开失败静默降级 | `crates/kiana-config/src/logging.rs:52-62/123-124/371`；`crates/kiana-coding-agent/src/app.rs:257-263` | P2 | S | 保持；设置里暴露 level 与大小 |
| 诊断：/debug 渲染快照 | `/debug` | 无对应 | ✅ 完整：写 `<agentDir>/kiana-debug.log`（时间、终端尺寸、行数、每行可见宽度、消息 JSONL） | `crates/kiana-interactive/src/interactive_mode/commands/misc.rs:368-433`；`commands/mod.rs:1123` | P2 | S | 保持 |
| 诊断：TUI 崩溃转储/重绘日志 | 不适用 | 不适用 | ✅ 完整（独有）：超宽行写 `kiana-tui-crash.log` 后 panic；`KIANA_TUI_DEBUG_REDRAW=1` 写重绘日志 | `crates/kiana-tui/src/main_screen.rs:827/877-894` | P2 | S | 保持 |
| 诊断：/bug 与反馈 | `/bug`、`/feedback`，同意后上报；本地归档 `~/.claude/feedback-bundles` | `/feedback` 发送日志或保存 ZIP | ✅ 完整：`/bug` 先确认同意、可选生成摘要，再脱敏上传，失败回退导出 zip，自动附带崩溃记录；无 `/feedback` 别名、无本地归档目录 | `crates/kiana-interactive/src/bug_report.rs:137-160/603-609`；`crates/kiana-resources/src/bug_report.rs:112-144/2387`；`commands/mod.rs:963` | P2 | M | 补 `/feedback` 别名与本地归档；上传端点可配 |
| 诊断：配置来源自省 | `/status` 显示配置来源（enterprise/managed/user/project） | `/debug-config` | ❌ 缺失：无展示生效配置/层来源的命令；doctor 只查 global+project 文件存在性 | `crates/kiana-config/src/settings/layers.rs:66-101/150-178`；`doctor.rs:1210` | P1 | M | `kiana config show --origins` 与 `/status` 展示层/来源/指纹 |
| 诊断：认证检查 | `/status` 连通性、`/login` | 登录流程（参照细节待确认） | ✅ 完整：`kiana auth check --json`（ready/not_ready/invalid，退出码 0/1/2）、`print-api-key`、`print-bearer-token` | `crates/kiana-coding-agent/src/cli/auth_check.rs:61-76/164/313-349`；`cli/auth_command.rs:106-127` | P2 | S | 修掉 `AuthCheckJson::to_json` 直接 `serde_json::to_string`（`auth_check.rs:347-349`），改走 kiana-json |
| 诊断：诊断数据脱敏 | 隐私开关 + 上报同意 | `log_agent_responses=false` 默认 | ✅ 完整：敏感键/URL 脱敏、trackingId 剥离、崩溃记录随包 | `crates/kiana-resources/src/bug_report.rs:112-144/280/587/627-633` | P2 | S | 保持；脱敏规则可测试化 |
| 分发：Release 产物与校验 | 官方安装脚本/包管理器，自动更新（细节参照细节待确认） | npm/Homebrew（参照细节待确认） | 🟡 部分：4 target 矩阵 + SHA256SUMS；workflow 从未真实运行、无测试，包内无 CHANGELOG/package.json | `.github/workflows/release.yml:176-201`；`docs/release/release-process.md` | P1 | M | 先在真实 tag 演练；上传 SBOM/attestation；包内带 CHANGELOG 与包元数据 |
| 分发：签名/公证 | 官方产物签名（细节参照细节待确认） | 参照细节待确认 | ❌ 缺失：文档明确 macOS 未签名/未公证 | `docs/guide/getting-started.md:108` | P1 | L | macOS codesign+notarize、Windows Authenticode、detached minisign/GPG |
| 分发：安装方式 | 安装脚本/npm/brew/winget（细节参照细节待确认） | npm/Homebrew（参照细节待确认） | ❌ 缺失：仅 GitHub Releases 手动下载 + 自行配置 PATH | `docs/guide/getting-started.md` | P1 | M | install.sh/install.ps1、Homebrew tap、npm 包装；下载即校验 SHA256 |
| 分发：自动更新 | 默认自动更新（可关，细节参照细节待确认） | 升级/通知机制（参照细节待确认） | 🟡 部分：`kiana update --self` 仅支持 npm 托管布局，需 `KIANA_INSTALLER_API_BASE` 或 `KIANA_API_BASE_URL`；与 release 二进制不兼容 | `crates/kiana-coding-agent/src/package_manager_cli.rs:226-238/905`；`docs/release/release-process.md` §7:100-132 | P1 | L | release 二进制自更新（下载→校验→原子替换→回滚）；manifest 端点 |
| 分发：版本检查与更新提示 | 启动检查并提示 | 启动检查/提示（参照细节待确认） | 🟡 部分：有 Update Available 通知，但需 `KIANA_API_BASE_URL`；`KIANA_SKIP_VERSION_CHECK` 任意非空（含 "0"）都跳过 | `crates/kiana-interactive/src/interactive_mode.rs:3365-3372/3565`；`crates/kiana-core/src/changelog.rs:978-995`；`render.rs:1466` | P2 | S | 默认指向官方 manifest；统一布尔真值语义 |
| 分发：更新日志/版本选择 | `/release-notes` 可选版本 | changelog 参照细节待确认 | 🟡 部分：`/changelog` 读 `<packageDir>/CHANGELOG.md`，仓库不产出该文件，常见 "No changelog entries found."；无版本选择 | `crates/kiana-interactive/src/interactive_mode/commands/misc.rs:71`；`crates/kiana-core/src/config.rs:1300-1306` | P2 | S | 发布包内置 CHANGELOG.md；`/release-notes` 支持版本选择与链接 |
| 分发：安装遥测 | 由统一 telemetry 承担 | Statsig/OTel | 🟡 部分：仅首装或 CHANGELOG 有新条目时上报；仓库无 CHANGELOG.md，升级基本不上报；`KIANA_TELEMETRY` 已定义即覆盖 settings | `crates/kiana-interactive/src/interactive_mode.rs:3610-3673`；`crates/kiana-config/src/defaults.rs:143-159`；`changelog.rs:408` | P2 | S | 用本地版本戳而非 CHANGELOG 触发；上报字段与开关写入文档 |
| 分发：匿名使用分析 | 遥测/分析有明确开关与隐私文档 | Statsig 遥测（参照细节待确认） | ⚪ stub：`enableAnalytics` + 持久化 trackingId，无发送路径；首次向导默认"共享" | `crates/kiana-config/src/settings/mod.rs:2653-2697`；`crates/kiana-interactive/src/components/first_time_setup.rs:192-197`；`docs/guide/telemetry-and-offline.md` 自认 | P2 | M | 要么实现最小事件管线（含同意管理），要么移除设置并在向导说明"不采集" |
| 分发：离线模式 | 离线模式参照细节待确认 | 离线模式参照细节待确认 | 🟡 部分：`--offline`/`KIANA_OFFLINE` 设置环境并跳过版本检查；但 `args.offline` 是死字段（行为靠 argv 扫描），离线不关闭 OTLP，各处真值语义不一 | `crates/kiana-coding-agent/src/app.rs:245-253`；`crates/kiana-coding-agent/src/cli/args.rs:230`；`docs/guide/telemetry-and-offline.md` | P1 | S | 统一 offline 判定并贯通：关 OTLP/安装遥测/更新检查；`--offline` 进入正式解析 |
| 分发：发布门禁 | 不适用 | 不适用 | ❌ 缺失：release workflow 只构建打包，不跑测试；gate-check 无 eval job | `.github/workflows/release.yml`；`.github/workflows/gate-check.yml` | P1 | M | 发布前复用 gate-check + smoke evals；tag 触发集成测试 |
| 分发：Evals 评测 | 内部评测未公开 | 参照细节待确认 | 🟡 部分：Docker docs-gain A/B + native smoke 双轨框架完整（artifact 协议、pass@k、cost、指纹续跑），但只有 2 个 smoke 任务、不在 CI、无基线阈值 | `crates/kiana-evals/src/cli.rs:643`；`crates/kiana-evals/src/native.rs`；`crates/kiana-evals/evals/smoke.eval.ts` | P2 | M | 扩充 smoke 任务；CI 跑 native；设回归阈值与报告归档 |

## 用户现在怎么配置

### 1. 设置文件与相关字段

配置按九层解析，优先级从低到高（`crates/kiana-config/src/settings/layers.rs:66-101`）：

| 层 | 路径 | 备注 |
| --- | --- | --- |
| Builtin | 内置默认值 | 从不预填 |
| System | `/etc/kiana/settings.json`（Windows `%ProgramData%\kiana\settings.json`） | 只参与权限/hooks 的分层合并 |
| Managed | `/etc/kiana/managed-settings.json` | 管理员下发，严格诊断 |
| Enterprise | `/etc/kiana/enterprise-settings.json` | 企业策略 |
| User | `~/.kiana/agent/settings.json` | `KIANA_CODING_AGENT_DIR` 可改目录 |
| Project | `<cwd>/.kiana/settings.json` | 项目受信才读 |
| Local | `<cwd>/.kiana/settings.local.json` | 个人本机覆盖 |
| CliFlag / Session | 命令行与当前会话 | 仅个别键 |

与本子系统相关的用户可见字段：

| 字段 | 默认 | 作用 |
| --- | --- | --- |
| `enableInstallTelemetry` | `true`（`crates/kiana-config/src/settings/defaults.rs:208`） | 首装/新版本安装遥测 |
| `enableAnalytics` | `false`（`defaults.rs:209`） | 匿名分析（当前无发送路径），`/settings` 面板与首次向导可改（`crates/kiana-interactive/src/components/settings_selector.rs:2359-2362`） |
| `trackingId` | 首次开启分析时生成并持久化（`crates/kiana-config/src/settings/mod.rs:2682-2697`） | 安装遥测/分析标识 |
| `showCacheMissNotices` | `false`（`defaults.rs:204`） | 缓存未命中提示 |
| `quietStartup` | 默认关闭 | 启动噪音控制 |
| `budget` / `loopGuard` | 无 schema 默认 | 以原始键存放，由会话读取（`crates/kiana-session/src/agent_session_services.rs:589-621`），同时接受 camelCase 与 snake_case |

注意：schema 中没有 `telemetry`、`statusline`、`updates`、`diagnostics` 段（`crates/kiana-config/src/settings/schema.rs` 仅 59 个类型化键，与遥测有关的只有 `enableInstallTelemetry`/`enableAnalytics`）；类型化 getter 走 `SettingsManager` 的 Global+Project 合并，管理员三层不参与这些键。

### 2. 环境变量

| 变量 | 语义 | 证据 |
| --- | --- | --- |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | 通用 OTLP 端点；存在即启用导出器 | `crates/kiana-telemetry/src/otel/exporter.rs:154-189` |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` | 优先于通用端点，且会覆盖 traces/metrics/logs 全部 signal | 同上（代码注释自认） |
| `OTEL_EXPORTER_OTLP_PROTOCOL` | `grpc`/`http`/`http/protobuf`/`http/json` | `exporter.rs:49-70` |
| `OTEL_EXPORTER_OTLP_HEADERS` | 逗号分隔的 `k=v` 请求头 | `exporter.rs:170-182` |
| `OTEL_SERVICE_NAME` | service.name，默认 `kiana` | `exporter.rs:166-169` |
| `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` | 内容捕获开关；当前解析但无实际效果 | `crates/kiana-telemetry/src/capture.rs:17`；`session_telemetry.rs:942` |
| `KIANA_TELEMETRY` | 已定义即完全覆盖 settings（空串=关）；仅 `1`/`true`/`yes` 为真，不 trim | `crates/kiana-config/src/defaults.rs:127-159` |
| `KIANA_OFFLINE` | 任意非空即离线；设置 `KIANA_SKIP_VERSION_CHECK=1` 等 | `crates/kiana-coding-agent/src/app.rs:245-253`；`changelog.rs:852-857` |
| `KIANA_SKIP_VERSION_CHECK` | 任意非空（含 `0`）即跳过版本检查 | `crates/kiana-core/src/changelog.rs:978-995` |
| `KIANA_LOG` | `off/none/silent`、`error`、`warn/warning`、`info`、`debug`、`trace`；非法值回落 info | `crates/kiana-config/src/logging.rs:123-124` |
| `KIANA_CODING_AGENT_DIR` | agent 目录（settings、logs、crashes 等） | `crates/kiana-core/src/config.rs:178` |
| `KIANA_API_BASE_URL` | 安装遥测/版本检查/分享等 API base；未设置则版本检查返回空 | `crates/kiana-core/src/config.rs:1580`；`changelog.rs:863` |
| `KIANA_INSTALLER_API_BASE` | 自更新 manifest 端点 | `crates/kiana-coding-agent/src/package_manager_cli.rs:226-238` |
| `KIANA_FIRST_RUN` | 仅精确 `off` 关闭首次设置向导 | `crates/kiana-coding-agent/src/cli/startup_ui.rs` |
| `KIANA_TUI_DEBUG_REDRAW` | 仅精确 `1` 开启 TUI 重绘日志 | `crates/kiana-tui/src/main_screen.rs:827` |

`--help` 的环境变量小节只列了 `KIANA_API_BASE_URL`/`KIANA_INSTALLER_API_BASE`/`KIANA_PACKAGE_DIR`/`KIANA_OFFLINE`/`KIANA_TELEMETRY`/`KIANA_SHARE_VIEWER_URL`（`crates/kiana-coding-agent/src/cli/args.rs:925-930`），OTEL_* 与 `KIANA_LOG` 完全不在帮助里。

### 3. CLI

```bash
kiana doctor                              # 11 项只读检查；仅支持 --help
kiana auth check --provider <p> [--model <m>] [--json] [--credentials] [--no-refresh]
kiana auth print-api-key | print-bearer-token
kiana update [source|self|kiana]          # --self 仅 npm 托管布局，需要 install API base
kiana config [-l|--local] [-a|--approve] [-na|--no-approve]   # 配置 TUI（扩展/资源启用状态）
kiana --mode json|rpc ...                 # json 事件含 usage；rpc 有 get_session_stats
kiana --offline ...                       # 解析但为死字段，行为由 argv 扫描实现
```

预算 flag 会被解析但不出现在帮助中：`--max-turns`、`--max-tokens`、`--max-cost-usd`、`--max-wall-clock-ms`、`--no-loop-guard`、`--loop-guard-stop`（`crates/kiana-coding-agent/src/cli/args.rs:173-184/434-463`，帮助模板 `736-960` 未列）。

### 4. 斜杠命令

| 命令 | 现状 |
| --- | --- |
| `/session` | 用量主入口：token 明细、缓存命中率、cache warming、按 provider/model 成本、Cache Re-billed（`commands/session.rs:118-130/304-311`） |
| `/debug` | 写 `<agentDir>/kiana-debug.log` 帧快照（`commands/misc.rs:368-433`） |
| `/bug` | 脱敏上报/离线 zip，自动附带崩溃记录（`bug_report.rs:149-160`） |
| `/changelog` | 读 `<packageDir>/CHANGELOG.md`，无版本选择（`commands/misc.rs:71`） |
| `/settings` | 含 install-telemetry 与 analytics-consent 两行（`settings_selector.rs:2357-2362`） |
| 缺失 | `/usage`、`/cost`、`/stats`、`/status`、`/doctor`、`/insights`、`/release-notes`、`/statusline` |

### 5. 落盘位置

| 内容 | 路径 |
| --- | --- |
| 设置 | `~/.kiana/agent/settings.json`（`KIANA_CODING_AGENT_DIR` 可改） |
| 运行日志 | `<agentDir>/logs/kiana.log`，8 MiB × 5 轮转，默认 info（`crates/kiana-config/src/logging.rs:52-62/132-135`） |
| 崩溃记录 | `<agentDir>/crashes.json`，最多 5 条/7 天（`crates/kiana-resources/src/crash_log.rs:59-62/137`） |
| 调试快照 | `<agentDir>/kiana-debug.log`（`/debug`） |
| TUI 诊断 | `kiana-tui-debug.log` / `kiana-tui-crash.log`（日志目录或临时目录） |
| 遥测 | 内存累积，仅在会话 teardown/dispose 时发给 OTLP endpoint |

### 6. 现存问题

1. 遥测配置只能靠环境变量，settings.json 无入口，`--help` 不列 OTEL 变量；`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` 会意外覆盖 metrics/logs 端点，timeout 固定 5s（`exporter.rs:154-189`）。
2. 内容捕获开关是空转：`capture.rs:17` 解析了环境变量，但 `set_content_attributes`（`session_telemetry.rs:942`）没有任何生产调用者，用户以为开了抓取实际没有。
3. 遥测只在 teardown flush，进程崩溃或长会话中途看不到数据；无周期导出（`agent_session_runtime.rs:567/1187`）。
4. 指标定义 14 个、实际只发 7 个；`record_turn`（含 TTFT/TTFM/SESSION_TURNS）无生产调用者（`session_telemetry.rs:581-621`）。
5. 预算 CLI flag 不进 `--help`；`settings.budget`/`loopGuard` 不在 schema，双命名、非法值静默忽略（`agent_session_services.rs:589-621`；`schema.rs` 无该键）。
6. `--offline` 是死字段（`args.rs:230`），行为由 `app.rs:245-253` 扫描原始 argv 实现；离线不会关闭 OTLP 导出；`KIANA_SKIP_VERSION_CHECK=0` 仍会跳过版本检查（`changelog.rs:991-997`）。
7. `KIANA_TELEMETRY` 的"已定义即覆盖"语义与帮助文案不完全一致，且不 trim（`defaults.rs:127-159`；`args.rs:925-930`）。
8. `enableAnalytics` 无发送路径，但首次向导默认"共享匿名使用数据"（`first_time_setup.rs:192-197`）；文档也承认没有上传路径（`docs/guide/telemetry-and-offline.md`）。
9. 安装遥测与 `/changelog` 都依赖 `<packageDir>/CHANGELOG.md`，仓库不产出该文件，导致升级基本不上报、`/changelog` 常为空（`interactive_mode.rs:3610-3673`；`commands/misc.rs:71`）。
10. 版本检查只有配置 `KIANA_API_BASE_URL` 才工作（`changelog.rs:863`），默认用户看不到更新提示。
11. `AuthCheckJson::to_json` 直接调用 `serde_json::to_string`，违反 kiana-json 字节稳定约定（`auth_check.rs:347-349`）。
12. `kiana doctor` 只有 `--help`，无 JSON 输出，无法脚本化（`doctor.rs:1309`）。

## 建议的配置形态

在现有 `settings.json` 层级上扩展，不新造格式；所有标准 `OTEL_*` 环境变量保持最高优先级，settings 作为可提交、可下发的默认值。

```json
{
  "enableInstallTelemetry": true,
  "enableAnalytics": false,
  "telemetry": {
    "enabled": true,
    "serviceName": "kiana",
    "resourceAttributes": {
      "deployment.environment": "dev",
      "service.version": "auto"
    },
    "export": {
      "endpoint": "https://otel.example.com:4318",
      "protocol": "http/protobuf",
      "headers": { "Authorization": "Bearer <token>" },
      "timeoutMs": 5000,
      "signals": {
        "traces": { "enabled": true, "intervalMs": 5000 },
        "metrics": { "enabled": true, "intervalMs": 60000, "temporality": "delta" },
        "logs": { "enabled": true, "intervalMs": 5000 }
      }
    },
    "contentCapture": {
      "userPrompts": false,
      "assistantResponses": false,
      "toolDetails": false,
      "toolContent": false,
      "rawApiBodies": false,
      "maxLength": 61440
    }
  },
  "budget": {
    "enabled": true,
    "maxTurns": 80,
    "maxTokens": 2000000,
    "maxCostUsd": 5.0,
    "maxWallClockMs": 3600000,
    "warnRatios": [0.8, 0.9]
  },
  "statusline": {
    "segments": ["model", "context", "tokens", "cost", "cacheHitRate"],
    "refreshMs": 1000
  },
  "updates": {
    "channel": "stable",
    "autoCheck": true,
    "notify": true,
    "selfUpdate": "auto"
  },
  "diagnostics": {
    "logLevel": "info",
    "logMaxBytes": 8388608,
    "logMaxFiles": 5,
    "crashLog": true
  }
}
```

落地要点：

1. `telemetry` 由 `kiana-config` 声明为类型化键（camelCase，和现有 59 键一致），映射到 `OtlpConfig` 的 per-signal 结构；`OTEL_EXPORTER_OTLP_*` 逐项覆盖对应字段，不再让 TRACES endpoint 越权覆盖全部 signal。
2. 把 `budget`/`loopGuard` 提升为正式 schema 键；保留 `maxTurns` 拼写并接受 snake_case 作为兼容输入（读时归一化，写回只用 camelCase），非法值产出 configuration diagnostic 而不是静默忽略。CLI 六个预算 flag 写入 `--help`。
3. 遥测导出生命周期：traces/logs 默认 5s、metrics 默认 60s 周期 flush，会话 dispose 与进程退出再兜底 flush；离线或 `telemetry.enabled=false` 时完全关闭导出。
4. 内容捕获按 CC 的分项语义实现（prompt/response/tool/body 各自开关 + maxLength），默认全关，并在 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=1` 时等价于打开一组默认项。
5. 命令面：新增 `/usage`（可映射到 `/session` 摘要）、`/cost`、`/stats`、`/status`、`/doctor`、`/release-notes`、`/statusline`；`kiana doctor --json`、`kiana status`、`kiana usage --json` 供脚本使用。
6. 分发：`updates.channel` 与 `updates.selfUpdate` 驱动 `kiana update --self` 的正式实现（下载 manifest → SHA256/签名校验 → 原子替换 → 失败回滚），不再限定 npm 托管布局；`/release-notes` 从包内 `CHANGELOG.md` 或 manifest 读取并支持版本选择。
7. 观测自举：`/status` 显示遥测是否开启、endpoint、上次导出时间；doctor 增加遥测/更新/分析三项检查，`--json` 输出。

## Kiana 独有能力

1. 缓存经济学最深：命中率、cache waste、refresh 成本、"Cache Re-billed"、cache warming 状态一次性可见（`crates/kiana-session-core/src/cache_stats.rs:113/536`、`commands/session.rs:118-130/304-311`），Claude Code/Codex 目前只到 token 级 cache 计数。
2. 预算硬上限：turns/tokens/cost/wall-clock 四维，带告警注入与 CostCapped 强制收尾（`crates/kiana-agent-core/src/budget.rs:121/408/454-480`）；在两者已查官方文档中未见等价的本地上限执行。
3. trace 贯通到 shell：当前 run 的 W3C `TRACEPARENT`/`TRACESTATE` 注入 bash 子进程（`crates/kiana-session/src/agent_session/builtin_tools.rs:60-64`），外部命令也能接入同一条链路；在两者已查文档中未见等价实现。
4. TUI 级诊断：超宽行崩溃转储（`kiana-tui-crash.log`）与可选重绘日志（`crates/kiana-tui/src/main_screen.rs:827/877-894`），加上 `/debug` 的逐行可见宽度快照；在两者已查文档中未见等价的渲染诊断输出。
5. run 级计量模型已就绪：`AgentRunSummary`/`AgentRunCoverage` 能按 run 聚合成本与覆盖率（`crates/kiana-agent-core/src/run_collector.rs:238-282/985`），只差用户可见出口。
6. 反馈通道可自托管：`/bug` 走可配的 radius gateway，上传失败自动退化为本地 zip，且带脱敏与崩溃附带（`crates/kiana-resources/src/bug_report.rs:2387`、`crates/kiana-interactive/src/bug_report.rs:149-160`）。
7. Evals 双轨：Docker docs-gain A/B 与 native smoke 共用 artifact 协议（`report.json`/`observations.jsonl`）与 pass@k/cost 统计（`crates/kiana-evals/src/cli.rs:643`、`native.rs`），具备做回归门禁的基础。
