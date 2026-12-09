# 全仓注释审计清单

本清单扫描 Rust 注释、Markdown 文档与 Cargo 注释中与 TypeScript 参照实现相关的表述，用于清理“TS 保真”这一已过时的前提。

- 扫描文件：5268
- 命中行：37273
- 完整逐行清单：[`scan.csv`](scan.csv)
- 可直接处理：A 类 [`scan-A.csv`](scan-A.csv)、D 类 [`scan-D.csv`](scan-D.csv)

## 分类口径

| 类别 | 含义 | 建议动作 |
|---|---|---|
| A | 把“与 TS 一致/逐字一致/保真”当作硬约束 | 改写为当前设计约束，或删除；不要再用 TS 作为理由 |
| B | 提到 TS 的行为/格式/顺序，但主要是功能说明 | 随对应代码替换时更新；保留可验证的技术原因 |
| C | 仅记录 TS 出处 | 保留，降级为“历史来源（非约束）” |
| D | 有“必须一致/逐字”等强约束，但没有明确提到 TS | 人工判断是否仍有独立技术原因 |

## 总量

| 类别 | 行数 |
|---|---:|
| A | 229 |
| B | 20629 |
| C | 15527 |
| D | 888 |

| 区域 | 行数 |
|---|---:|
| crates | 21300 |
| spec | 9718 |
| docs | 3923 |
| root | 2332 |

## A 类：按 crate

| crate | A 类行数 |
|---|---:|
| `kiana-ui-kit` | 2 |
| `kiana-mcp` | 1 |
| `kiana-session` | 1 |

## A 类：按文件（前 30）

| 文件 | A 类行数 |
|---|---:|
| `docs/research/reference-matrix.md` | 94 |
| `spec/ca-tools-compaction-export.md` | 9 |
| `reports/architecture-audit/02-module-maturity-matrix.md` | 8 |
| `reports/architecture-audit/06-prioritized-roadmap.md` | 7 |
| `spec/durable-harness.md` | 6 |
| `spec/ca-interactive-mode.md` | 5 |
| `spec/ai-api-other.md` | 4 |
| `spec/ai-core.md` | 4 |
| `spec/ca-interactive-components.md` | 4 |
| `spec/ca-resources.md` | 4 |
| `docs/plans/plan/WP13-headless-sdk.md` | 3 |
| `spec/ca-session.md` | 3 |
| `spec/chord-rest.md` | 3 |
| `spec/design-extension-runtime.md` | 3 |
| `spec/tui-core.md` | 3 |
| `Kiana_Work_对话记录.md` | 2 |
| `docs/ARCHITECTURE_OVERVIEW.md` | 2 |
| `docs/COMMENT_STYLE.md` | 2 |
| `docs/EXECUTION_FLOW.md` | 2 |
| `docs/implementation/kiana-v1/ARCHITECTURE-ADR.md` | 2 |
| `reports/crate-gap-audit/kiana-export.md` | 2 |
| `reports/crate-gap-audit/kiana-tools.md` | 2 |
| `spec/GAPS.md` | 2 |
| `spec/ai-api-anthropic-openai.md` | 2 |
| `spec/ai-auth.md` | 2 |
| `spec/ca-rpc-print.md` | 2 |
| `spec/chord-core.md` | 2 |
| `spec/design-extension-runtime-risk-first.md` | 2 |
| `spec/durable-rest.md` | 2 |
| `spec/env-evals-durable-testing.md` | 2 |

## 建议清理批次

1. **中央文档与规范**：`ARCHITECTURE.md`、`README.md`、`docs/START_HERE.md`、`docs/EXECUTION_FLOW.md`、`spec/*.md`。先把“行为完全一致”改成“历史移植目标，已废弃”。
2. **正在改的 crate**：`kiana-permissions`、`kiana-sandbox`、`kiana-session`、`kiana-tools`、`kiana-compaction`。随权限/沙箱/工具替换一起清理。
3. **高密度 crate**：A 类行数最多的 crate 分批处理；每批只改注释，不夹带代码改动，便于 review。
4. **测试与黄金文件**：`tests/`、`benches/` 里的 TS 断言先保留；等对应行为真正替换时，再改测试名和快照。
5. **历史来源**：C 类不删；统一标为“来源（历史，非约束）”，必要时迁移到 `docs/PROVENANCE.md`。

## A 类高优先级样本（前 40 条）

| 位置 | 摘要 |
|---|---|
| `Kiana_Work_对话记录.md:602` | # Kiana V1.1 文档审查结果 这次上传的 20 份文件表明，你已经对上一轮发现的架构问题做了一次系统性修订。**设计方向明显改善了，但目前完成的是架构裁决与整改规划，不是 V1.1 核心功能的实际交付。** 最重要的进展有三项： 1. **Pi 已正式降级为 Bootstrap 技术资产。** ADR-015 明确取消上游行为保真约束，允许 Kiana 自主重构 Agent Loop、Session 与 Context，… |
| `Kiana_Work_对话记录.md:1106` | omp 的功能面没有 Kiana 的 Rust 迁移和严格 TS 保真那么重，但 sessions、subagents、slash commands、extensions、LSP、Python 和 browser 这些面更贴近直接使用。[oh-my-pi 仓库](https://github.com/can1357/oh-my-pi) |
| `crates/kiana-mcp/tests/content.rs:288` | /// 占位字符串逐字一致。此用例关闭 MCP 元数据展示和受众筛选，以与 TS 输出比较。 |
| `crates/kiana-session/src/background/tool.rs:39` | // 只有 continuity 开启时才把 `background` 加进工具声明：基础 bash schema 必须与 TS |
| `crates/kiana-ui-kit/src/diff.rs:522` | /// `parseDiffLine` 的结果（字段名与上游实现逐字对应）。 |
| `crates/kiana-ui-kit/src/visual_truncate.rs:106` | /// `VisualLinePreviewOptions`（字段与上游接口逐字对应）。 |
| `docs/ARCHITECTURE_OVERVIEW.md:221` | 6. **Photon 用原生 `photon-rs`**：与 TS 的 wasm 构建同源，JPEG 逐字节一致、PNG 允许末位差异。 |
| `docs/ARCHITECTURE_OVERVIEW.md:249` | - 源码里的 `TS 源：...` 注释是保真溯源，不是过时信息；修改行为前先查对应 spec 与测试。 |
| `docs/COMMENT_STYLE.md:44` | 否则保留原有精确的 TS 对应关系、字节级保真说明等内容，在其上补充教学式解释。 |
| `docs/COMMENT_STYLE.md:203` | - 用“优化性能”“线程安全”“等价于 TS”作为没有依据的结论。 |
| `docs/DEBUGGING_GUIDE.md:103` | 错误文本必须与 TS 的 `error.message` 一致。若错误文本“看起来像 reqwest 的”， |
| `docs/EXECUTION_FLOW.md:209` | - 这两条路径保证“用户可以在任务中途插话”，且消息顺序与 TS 一致。 |
| `docs/EXECUTION_FLOW.md:231` | `AssistantMessageEvent`；错误文本与事件顺序必须与 TS 对齐。 |
| `docs/UNDERSTANDING_GUIDE.md:170` | - **职责**：把会话快照导出成与 TS 原版逐字节一致的单文件自包含 HTML（模板/CSS/JS 内嵌）。 |
| `docs/adr/ADR-W04.md:1` | # ADR-W04 默认安全态与历史 TS 保真迁移 |
| `docs/history/porting/fix-passes/pass-6-phases-11b-12b.md:48` | `kiana-tools` 的 bash schema 保持与 TS 黄金 fixture 逐字节一致；`background` 属性只在 |
| `docs/history/porting/plan.md:5` | > 前提：与旧 TypeScript 参照实现“行为完全一致”的要求已经作废。Kiana 可以直接换掉不好的设计，只保留还有用户价值的历史会话/配置格式。 |
| `docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:3` | > **兼容性条款处置（2026-11-11）**：本文件涉及 Pi/TS 行为保真、Session/Context 模型冻结、 |
| `docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:335` | 5. ~~行为保真优先；有意偏离 TS 的安全修复必须在本文件记录理由与测试。~~ **Superseded by ADR-015**：安全修复仍须记录理由与测试，但行为保真不再是强制约束。 |
| `docs/implementation/kiana-v1/CURRENT-BASELINE.md:66` | - 行为保真优先：改默认安全语义前先做 TS 参照实现 parity 对照并写 ADR。 |
| `docs/plans/plan/WP06-hooks.md:111` | \| `reference_project/ClaudeCode/src/utils/hooks.ts:301-328` \| 无 \| `createBaseHookInput`：session_id/transcript_path/cwd/hook_event_name/permission_mode + agent_id/agent_type \| 字段名逐字保留；Rust 用 `Option` + `skip_serializin… |
| `docs/plans/plan/WP07-project-trust.md:378` | 4. **`trust.json` 是否改为原子写（temp + rename）？** 默认否：当前 semantics 与 TS 一致，目录锁已提供并发保护；崩溃留下半文件的行为保持现状，若要改必须走版本化迁移与回滚方案。 |
| `docs/plans/plan/WP13-headless-sdk.md:103` | \| `ClaudeCode/src/cli/structuredIO.ts:330-465` \| 无 \| NDJSON 输入：空行跳过、`keep_alive`、`control_response` 解析/孤儿、未知类型忽略、`Missing request`/role/解析错误文案与 exit 1 \| 用 serde + kiana-json 重写；错误文案逐字保留；`requestId` 归一化；只接受 `user`/`con… |
| `docs/plans/plan/WP13-headless-sdk.md:106` | \| `ClaudeCode/src/cli/print.ts:4267-4330` \| 无 \| `getCanUseToolFn`：`stdio`、惰性 MCP 查找、缺工具/非 MCP 精确错误、`gracefulShutdownSync(1)` \| MCP 工具通过 `execute_tool_for_host` 调用；错误文案逐字保留；找不到时 exit 1 \| `stdio_control.rs`、`mcp_permiss… |
| `docs/plans/plan/WP13-headless-sdk.md:111` | \| `ClaudeCode/src/tools/SyntheticOutputTool/SyntheticOutputTool.ts:1-163`、`src/utils/hooks/hookHelpers.ts:70-83` \| 无 \| 工具名 `StructuredOutput`、description/prompt、schema 校验、错误 `Output does not match required schema: ...… |
| `docs/plans/plan/WP16-tools-web-media.md:123` | - 场景：文件内容 `alpha\nbeta\ngamma\n`。`read(path)` → 逐行 `1\talpha`、`2\tbeta`、`3\tgamma`（紧凑 `N\t` 格式，来自 `utils/file.ts:288-316` 的 `isCompactLinePrefixEnabled()` 分支；Kiana 固定采用紧凑格式）。`read(path, offset=2, limit=1)` → 恰为 `2\tbe… |
| `docs/plans/plan/WP18-models-auth.md:143` | \| `ClaudeCode/src/utils/fastMode.ts:38-180, 183-258, 318-336` \| 无 \| `isFastModeEnabled` / `isFastModeAvailable` / 不可用原因；模型门槛 `getFastModeModel` / `isFastModeSupportedByModel`（opus-4-6）；运行期 `active\|cooldown` + `trigger… |
| `docs/plans/slices/W20-C3_result.md:38` | 补充验证中，Hub 及其直接依赖通过独立的严格 TypeScript 检查。现有 SQLite 适配器的内存数据库冒烟测试通过，两个注册中心实例可以共享账号安装记录，并读回完全一致的载荷。额外执行完整 Worker 类型检查仍退出 `2`。使用仓库默认配置时，`self_host/**` 缺少 Node 类型定义。临时从现有本地缓存传入 Node 类型后，仍在 `self_host/server.ts` 和 `self_host/… |
| `docs/plans/slices/W7-P7_result.md:99` | `node web/build.mjs --check` 退出 0，仅输出 Node 的 `stripTypeScriptTypes` 实验特性警告。另以字节比较确认两份 CSS 按 HTML 加载顺序拼接后与原 CSS 完全一致。 |
| `docs/plans/slices/WP03-S4b_result.md:35` | - `legacy_config_routes_to_packages_with_deprecation` 覆盖两个调用名、信任开关覆盖、帮助优先与命令未命中。`usage_strings_are_verbatim` 锁定两个用法。`help_text_matches_typescript_goldens` 和 `shows_packages_help_verbatim` 校验帮助字节。原 `config.txt` 逐字保留，新增… |
| `docs/plans/slices/WP05-S2_head.md:445` | fixture 在这 4 个 path 上与 TS 参考实现有意不同，其余仍逐字节一致。 |
| `docs/plans/slices/WP05-S2_task.md:449` | fixture 在这 4 个 path 上与 TS 参考实现有意不同，其余仍逐字节一致。 |
| `docs/plans/slices/WP05-S3_head.md:573` | - extglob guard 对 bash **总是**插入（放在 source 之后），与 TS 一致；PowerShell 不插 |
| `docs/plans/slices/WP05-S3_task.md:575` | - extglob guard 对 bash **总是**插入（放在 source 之后），与 TS 一致；PowerShell 不插 |
| `docs/research/reference-matrix.md:258` | - 会话级 state_delta / temp: 状态桶：Kiana 会话文件是 TS 行为保真的 parentId 条目树，增加 state 桶会改变落盘与投影契约，破坏行为保真目标。 |
| `docs/research/reference-matrix.md:302` | - 以 stream 订阅者驱动回合（_drive_scope/_execute_turn）加异步 middleware 洋葱，会替换 Kiana 的 run_loop 状态机，破坏 TS 行为保真与单线程 LocalSet 的事件顺序契约。 |
| `docs/research/reference-matrix.md:385` | **与 Kiana 问题的契合**：部分匹配。MAF 是通用 Agent/工作流框架，不是 coding-agent 产品循环，二者在 provider 适配、单线程 LocalSet、TS 行为保真上差异大。可对照的真实问题是：工具循环安全边界（累计工具调用/时长上限与强制收尾）和会话/检查点持久化的损坏恢复语义。Kiana 已有更强的 budget/loop_guard、lease+原子写、文档级 checkpoint，因此不… |
| `docs/research/reference-matrix.md:388` | - 对照 FunctionInvocationConfiguration 的 max_function_calls/max_duration_seconds 与“超限后 tool_choice=none 强制最终文本”（_tools.py:1950、4931），检查 Kiana 单次 run 是否只有 turn 预算与单条 assistant 的 TurnToolCallLimit，缺少跨 iteration 的累计工具执行上限；… |
| `docs/research/reference-matrix.md:389` | - 对照 FileSessionStore 的损坏快照 quarantine（_sessions.py:2187；测试 test_sessions.py:1254）与 Kiana 的加载路径（损坏行静默丢弃、无 header 文件返回空，session_manager.rs:2361-2432），研究是否需要在保持 TS 行为保真的前提下引入“保留证据 + 允许重试新建”的隔离，而不是把损坏文件当成空会话。 |
| `docs/research/reference-matrix.md:393` | - 三层 middleware 管线（Agent/Chat/Function）与 Kiana 的 kiana-hooks 外部脚本扩展点重叠；Kiana 强调 TS 行为保真与事件顺序，新增进程内拦截层会改变调用/事件语义，不能整体移植。 |

## D 类样本（前 20 条）

| 位置 | 摘要 |
|---|---|
| `ARCHITECTURE.md:464` | `[kiana] Failed to load extension ...`），是用户可见的输出契约，需逐字保留；实现方式： |
| `ARCHITECTURE.md:544` | 当测试需要访问私有项时）。`describe`/`it` 的**标题逐字保留**（英文原文），因为失败报告需要与历史测试名对照。 |
| `ARCHITECTURE.md:2260` | `HttpError::message` 是用户可见契约，使用 `error.message` 的逐字文本（reqwest 的错误文本要转写， |
| `Kiana_Work_对话记录.md:190` | **有，而且你的想法与一条正在发展的研究路线高度吻合：Agentic Context Engineering（智能体驱动的上下文工程）。** 你想实现的实际上不是传统意义上的 RAG，也不是简单的上下文压缩，而是： > 为主 Agent 配备独立的 Context Manager Agent，让它根据当前任务、工作进度和历史信息，动态决定哪些信息进入上下文、哪些需要移出、哪些必须保留，并在任务切换时重建最合适的工作上下文。 目前已… |
| `Kiana_Work_对话记录.md:557` | 需要你定的两件事：行为保真这条硬约束对 v1 新增层还算不算数，以及是否授权用本机网关做真实模型测试。 |
| `Kiana_Work_对话记录.md:760` | - 新能力默认仍全关；agent_session.rs 涨到 19,076 行；根目录仍无 LICENSE；docs/START_HERE.md 和 ARCHITECTURE.md 还写着以行为保真为目标。 |
| `Kiana_Work_对话记录.md:967` | **有，而且这个方向已经有相当成熟的研究。对于 Kiana，我更推荐“每个重要步骤增量记录记忆，阶段结束时生成交接状态，接近上下文预算时再压缩，下一次推理按需检索”的混合方案。** 不建议每执行一个工具就让模型压缩全部历史；也不建议只让模型在最终输出中附上一段“下次需要记住的内容”。 这两种做法各有问题：前者会增加推理开销，并反复丢失细节；后者可能遗漏任务进行过程中产生的重要证据，也容易把模型自己声称的结果当成事实。 ## 一、相… |
| `Kiana_Work_对话记录.md:1112` | - 按“安全边界和行为保真研究价值”，Kiana 很有价值。 |
| `crates/kiana-agent-core/Cargo.toml:14` | # （差 1 ULP，会把该值变成 `0.00024375`），开启后与 JS `JSON.parse` 的位模式逐位一致。 |
| `crates/kiana-agent-core/src/agent.rs:1827` | /// 检查抛 `Agent is already processing.`，但正常路径上各入口的同步检查先抛各自逐字文本； |
| `crates/kiana-agent-core/src/loop_guard.rs:15` | //! \| [`LoopDetectorKind::ShellStagnation`] \| 同一 shell 命令且输出逐字相同 \| 2 / 4 \| |
| `crates/kiana-agent-core/src/loop_guard.rs:1023` | // 两处相同后缀足以提示。更高计数要求完整周期逐字相同。 |
| `crates/kiana-agent-core/src/types.rs:80` | /// `details`/`structuredContent`）都经过 `JSON.stringify`，落盘与上屏的字节必须一致 |
| `crates/kiana-agent-core/src/wire_keys.rs:148` | /// 分支在当前仓库不可达，本函数不会产生上述包装对象；远端 JSON 的保真（未知字段与插入序） |
| `crates/kiana-agent-core/tests/util/calculate.rs:577` | // 错误消息只要求非空，不要求与其他实现的文本逐字相同； |
| `crates/kiana-ai/Cargo.toml:40` | # 5 万个样本里约 10% 差 1-2 ulp；libm（musl/fdlibm 系）与 V8 逐位一致，才能对上测试 |
| `crates/kiana-ai/build.rs:126` | // manifest 的键集合必须与目录里的数据文件集合完全一致（多一个少一个都报错）。 |
| `crates/kiana-ai/src/api/anthropic_messages.rs:54` | //! - **字节级保真**：`build_params` 中字段的插入顺序是当前稳定契约（JSON 序列化顺序 |
| `crates/kiana-ai/src/api/azure_openai_responses.rs:571` | /// `thrown_value` 只有在快照的消息与 `error.message` 完全一致时才采用它来还原状态码与 |
| `crates/kiana-ai/src/api/bedrock_converse_stream/event_stream.rs:246` | /// 文本逐字保留（含前导换行、双空格缩进与 `{error}` 字面量），因为它会出现在 |

## 使用方式

```bash
# 只看 A 类
awk -F, 'NR==1 || $1=="A"' docs/internal/comment-audit/scan.csv
# 只看某个 crate
awk -F, 'NR==1 || $4=="kiana-tui"' docs/internal/comment-audit/scan.csv
# 只看测试
awk -F, 'NR==1 || $8=="yes"' docs/internal/comment-audit/scan.csv
```

> 注意：这是启发式扫描，不做完整 Rust 词法分析；字符串里的 `//`、URL、Markdown 代码块可能造成少量误报。A 类仍建议逐条人工确认。
