# 上下文窗口管理与压缩

> 审计对象：`/home/ctyun/code/kiana`（只读审计，未运行 cargo/build/test）。
> 参照列基于 2026-11-25 可查到的 Claude Code / Codex 官方文档与公开行为；未公开或不确定处标注「参照细节待确认」，不臆造。

## 现状

Kiana 的上下文窗口管理已经是一条**完整可用、局部超越两个参照实现**的链路：阈值自动压缩（`context_tokens + reserveTokens > contextWindow`）在每次请求准备时判定，溢出时还有一次 compact-and-retry；手动 `/compact [instructions]`、RPC `compact`、扩展 `ctx.compact` 三个入口都通到同一条 `Core::compact` 事务路径；摘要有结构化模板（Objective/Details/Completed/Active/Blocked/Next/Files）、增量更新提示、split-turn 识别与多轮合并；工具结果侧有旧结果剪枝（保护 40k token、最小节省 20k）、50k 聚合预算（全文落 artifact、用 `context_edit` 改投影）和单次输出 2000 行 / 50 KiB 截断；压缩后按 work 作用域注入文件/技能/计划恢复上下文并刷新 memory；提交是事务化的（HistorySnapshot 哈希校验 + CommitTransaction），失败时历史逐字节不变并可回退到确定性 no-LLM 摘要（仅手动路径）。成熟度的真实短板在**用户可控性与可观测性**，而不是压缩能力本身：所有阈值、保留量、预算都只能手改全局 `settings.json`，没有 `/context`、没有绝对/百分比阈值、没有窗口覆盖、没有按模型开关，默认值出错时静默回退；PTL 重试规划器、ContextReport/ContextShadow 只存在于库内未接线；自动压缩路径没有确定性回退也没有 condensation；print 模式没有手动压缩；1M 窗口只有目录数据没有开关。关键证据：`crates/kiana-compaction/src/compaction.rs`、`crates/kiana-session/src/agent_session/compaction.rs`、`crates/kiana-session/src/agent_session/request.rs`、`crates/kiana-compaction/src/pruning.rs`、`crates/kiana-compaction/src/recovery.rs`、`crates/kiana-config/src/settings/compaction.rs`。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 阈值自动压缩（reserve 触发） | 有（接近窗口上限自动压缩） | 有（`model_auto_compact_token_limit`） | ✅完整 | `kiana-compaction/src/compaction.rs:1037 should_compact`；`agent_session/compaction.rs check_compaction / run_auto_compaction`；`request.rs:79 exceeds_compaction_threshold` | P0 | S | 保持；把触发口径暴露成配置（见阈值/百分比行） |
| 手动压缩 `/compact [instructions]` | 有，可带自定义指令 | 有 `/compact` | ✅完整 | `kiana-interactive/src/interactive_mode/commands/mod.rs:1096`（解析）、`:1196`（入队）；`agent_session/run.rs:760-1092 Core::compact` | P0 | S | 保持；补 print 模式入口 |
| 压缩原因模型（Manual/Threshold/Overflow） | 有对应触发来源 | 有 | ✅完整 | `kiana-ext-api/src/events.rs:445-453 CompactionReason` | P1 | S | 增加 Idle 变体支撑空闲压缩 |
| 溢出恢复（compact-and-retry 一次） | 有（上下文超限后自动压缩重试） | 有（溢出触发 auto-compact） | 🟡部分 | `request.rs:201-248 ensure_request_fits_context`（precheck 失败→`run_auto_compaction(Overflow)`→重检）；`agent_session/compaction.rs explicit_overflow/context_overflow/recoverable_length`；仅一次 `overflow_recovery_attempted` | P1 | M | 已有一次重试；把 `ptl.rs` 的多轮规划接入主循环可补足 PTL 场景 |
| PTL（prompt-too-long）重试规划接线 | 有自动重试 | 有自动重试 | ❌缺失（库内未用） | `kiana-compaction/src/ptl.rs:130 plan_ptl_retries`，仅 `tests/pipeline.rs:317` 引用 | P1 | M | 在 agent loop 的 provider 错误路径调用规划器，按 `MAX_PTL_RETRIES=3` 收敛 |
| 压缩总开关 | 有（设置/环境变量） | 有 | ✅完整 | `kiana-config/src/settings/mod.rs:2166 get_compaction_enabled`、`:2188 set_compaction_enabled`；`settings_selector.rs:1828/2419` autocompact 项 | P1 | S | 保持；补 `/autocompact` 命令与项目级写入 |
| 按模型压缩开关 | 参照细节待确认 | 有（按模型配置天然生效） | 🟡部分 | `kiana-config/src/settings/compaction.rs` 解析顺序 modelOverrides→compaction→defaults，但 `enabled` 不参与 modelOverrides | P2 | S | 允许 `compaction.modelOverrides["provider/id"].enabled` |
| 可配置触发阈值（绝对 token / 百分比） | 有（百分比覆盖；环境变量名参照细节待确认） | 有（绝对 token 上限） | ❌缺失 | `should_compact` 仅 `reserveTokens` 间接调节；settings schema 无 threshold 键（`kiana-config/src/settings/schema.rs:602-653`） | P1 | M | 增加 `compaction.thresholdTokens` / `compaction.thresholdPercent`，取与 reserve 公式的最小值 |
| 上下文窗口覆盖 / 长上下文变体 | 有（模型名 `[1m]` 变体） | 有（`model_context_window`） | ❌缺失 | `kiana-config/src/models/resolver.rs:3671/3741` 只在注释里把 `[1m]` 当括号 id 示例；无变体解析 | P1 | M | `compaction.contextWindowOverride` + 模型 id `[1m]` 后缀解析成 1_000_000 |
| 压缩去重/失败冷却门 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `kiana-compaction/src/gate.rs`（`DEFAULT_COOLDOWN=5min`，Proceed/NoOpCached/Cooldown/Disabled，Succeeded/NoOp/Failed） | P2 | S | 冷却时长与连续失败上限可配置 |
| 压缩取消/中止 | 有（Esc 取消） | 参照细节待确认 | ✅完整 | `agent_session/mod.rs:3684 abort_compaction`；`status_indicator.rs:719-769` 三种标签均提示取消键 | P1 | S | 保持 |
| 结构化摘要模板 | 有（内置摘要提示） | 有（内置摘要） | ✅完整 | `kiana-compaction/src/structured_summary.rs:43 STRUCTURED_SUMMARY_INSTRUCTIONS` | P1 | S | 保持；支持用户覆盖（见自定义指令行） |
| 增量更新摘要（带上次摘要） | 有（保留 prior summary） | 参照细节待确认 | ✅完整 | `kiana-compaction/src/compaction.rs:1646 UPDATE_SUMMARIZATION_PROMPT` | P2 | S | 保持 |
| split-turn 摘要 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `pipeline.rs:282 compact_with_structured_template`（`**Turn Context (split turn):**`）；`compaction.rs:1688 TURN_PREFIX_SUMMARIZATION_PROMPT` | P2 | S | 保持 |
| 多轮摘要合并 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `structured_summary.rs:246 merge_prior_summaries`（`---` 分隔、容忍解析失败） | P2 | S | 保持 |
| 摘要请求禁用 prompt cache | 参照细节待确认 | 参照细节待确认 | ✅完整 | `compaction.rs:1867-1875 complete_summarization`（`cache_retention=Some(CacheRetention::None)`） | P2 | S | 保持 |
| 摘要失败确定性回退（no-LLM） | 参照细节待确认 | 参照细节待确认 | 🟡部分（仅手动压缩） | `kiana-compaction/src/fallback.rs build_fallback_result`；`run.rs` 手动路径 `FallbackConfig::default()`；自动路径无回退（`compaction.rs run_auto_compaction`） | P1 | S | 自动路径失败时也尝试 fallback；回退阈值可配置 |
| 压缩后文件/技能/计划恢复注入 | 有（最近文件恢复） | 参照细节待确认 | ✅完整 | `kiana-compaction/src/recovery.rs:42 RecoveryBudget`（5 文件/5k 字符/50k 总/技能 5k+25k）；`request.rs:123-173 attach_recovery_context` | P1 | S | 恢复预算暴露为配置；修正 `request.rs:323` 陈旧注释（实现是 user 消息） |
| 压缩后 memory 刷新 | 参照细节待确认 | 无 | ✅完整 | `tool_loadout.rs:351-365 refresh_memory_after_compaction`（after_compaction + reset_recall + 重建系统提示） | P2 | S | 保持 |
| 事务化压缩提交 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `agent_session/compaction.rs` HistorySnapshot 哈希校验 + CommitTransaction + context_edit/compaction 条目；失败历史不变 | P1 | M | 保持；对外暴露提交失败原因 |
| 压缩失败可继续性 | 有（失败不破坏历史） | 参照细节待确认 | ✅完整 | `agent_session/compaction.rs:653-661`（失败→CompactionEnd + `session_compact_failed` + gate Failed）；溢出重试失败有明确提示文案 | P1 | S | 保持 |
| 旧工具结果剪枝 | 有（microcompact，未公开，参照细节待确认） | 参照细节待确认 | ✅完整 | `kiana-compaction/src/pruning.rs:43-51`（保护 40k、最小节省 20k、最小剪 50）；保护 SkillRead/ArtifactRead/PlanRead/skill、保留错误结果 | P1 | S | 阈值与保护名单可配置 |
| 聚合 tool-result 预算 | 参照细节待确认 | 参照细节待确认 | 🟡部分（50k 硬编码） | `agent_session/plan_artifacts.rs:196-249 enforce_aggregate_tool_result_budget`（`50_000` 字面量） | P1 | S | 改为 `compaction.toolResults.aggregateBudgetTokens` |
| 单次工具输出截断 | 有（Bash 输出上限） | 有 | ✅完整 | `kiana-tools/src/truncate.rs DEFAULT_MAX_LINES=2000 / DEFAULT_MAX_BYTES=50KiB`；`output_accumulator.rs` 滚动尾部 | P1 | S | 上限可配置（按工具或全局） |
| 大输出落盘 / artifact 引用 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `run.rs record_bash_result`（`exclude_from_context` + `full_output_path`）；`plan_artifacts.rs` artifact_store + 占位符带 `artifact:` 路径 | P2 | S | 保持 |
| 图像摄取时 resize | 有 | 参照细节待确认 | ✅完整 | `kiana-core/src/image_process.rs normalize_tool_result_images`；`tool_policy.rs:871-884` 用 `input_limits.images.resize` + `get_image_auto_resize()` | P2 | S | 保持 |
| 每请求图像数量/字节上限执行 | 参照细节待确认 | 参照细节待确认 | ❌缺失（仅数据） | `kiana-ai/src/types.rs ModelImageInputLimits` 注释明示"适配器不会据此裁剪内容" | P2 | M | 超限时按最旧优先丢弃图像并留占位说明 |
| token 估算（chars/token + usage 锚点） | 有 | 有 | ✅完整 | `kiana-ai/src/utils/estimate.rs:75 CHARS_PER_TOKEN=3.5`、`:79 ESTIMATED_IMAGE_CHARS=4800`、`calculate_context_tokens`；context_edit/压缩后锚点失效 | P1 | S | 保持；估算误差在 `/context` 中标注 |
| 上下文使用率查询（API/RPC） | 有 | 有（TUI 剩余百分比） | 🟡部分 | `core_model.rs:295-344 get_context_usage_inner`：压缩后无带 usage 的 assistant 时返回 `tokens:null, percent:null` | P1 | S | 无锚点时回退估算（已有 `estimate_projected_context_tokens`）而不是 null |
| `/context` 可视化 | 有（分类占比） | 有 TUI 指示 | ❌缺失 | grep 无 `/context`；`context_report` 仅库内公开（`agent_session/mod.rs:3648-3669`） | P1 | M | 新增 `/context`，渲染 ContextReport 的分段与阈值线 |
| 段级上下文报告/影子 | 有（/context 分类） | 参照细节待确认 | ⚪stub（库内可用，未接线） | `kiana-session/src/context_shadow.rs:49-51 is_enforced()==false`；`context_report`/`context_shadow` 无 UI/RPC/命令调用方 | P2 | M | 接线到 `/context` 与遥测 |
| compaction 设置键 | 有 | 有 | ✅完整 | `kiana-config/src/settings/compaction.rs`（modelOverrides→compaction→defaults，非负安全整数校验）；`defaults.rs:182+`（enabled=true/reserve=16384/keepRecent=20000） | P1 | S | 补 UI/RPC 与文档 |
| branchSummary 设置 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `branchSummary.reserveTokens=16384`、`skipPrompt=false`；`commands/session.rs:479+ show_tree_selector` 读取 skip_prompt | P2 | S | 保持 |
| 缓存保留策略（None/Short/Long） | 有（自动 5m/1h） | 有 | ✅完整 | `kiana-ai/src/api/anthropic_messages.rs:450-461 resolve_cache_retention`（显式>env `KIANA_CACHE_RETENTION=long`>Short）；`:476-493` ttl=1h 需 `supports_long_cache_retention` | P1 | S | 保持 |
| 缓存 TTL / 禁用 prompt caching 配置 | 有（1h 开启、禁用类环境变量，参照细节待确认） | 参照细节待确认 | ❌缺失 | 无 `promptCacheTtl` / disable 设置键；除 `KIANA_CACHE_RETENTION` 外无缓存控制入口 | P2 | S | 增加 `cache.promptTtl`（5m/1h）与 `cache.disabled` |
| 缓存预热（cacheWarming） | 无 | 无 | 🟡部分（仅全局、无按模型） | `settings/mod.rs:2397-2415 get/set_cache_warming_mode`（off/streaming/idle，全局写）；`commands/session.rs` 展示 Mode/Status/成本 | P2 | M | 按模型/按 provider 配置；预热预算上限 |
| 自定义压缩指令（持久配置） | `/compact` 指令 + CLAUDE.md 段（参照细节待确认） | 参照细节待确认 | ❌缺失（仅调用时文本） | `commands/mod.rs:1096-1103` 仅传本次文本；无 `customInstructionsFile` 类设置键 | P1 | S | `compaction.customInstructionsFile`（项目级可覆盖），与 `/compact` 文本合并 |
| PreCompact / PostCompact hooks | 有（matcher manual/auto） | 参照细节待确认 | ✅完整 | `hooks.rs:261-273 pre_compact_hook`（trigger+instructions）、`:275-290 post_compact_hook`；`additionalContext` 包 `<hook-context>` | P1 | S | 保持；文档化 deny/continue 语义 |
| SessionStart 的 compact 来源 | 有（source=compact） | 无 | ❌缺失 | `kiana-ext-api/src/events.rs:416-428 SessionStartReason` 仅 Startup/Reload/New/Resume/Fork | P2 | S | 增加 `Compact` 变体并在压缩成功后触发 |
| 扩展 API 压缩与事件 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `kiana-extensions/src/runner/context.rs:241-243 get_context_usage/compact`；事件 `session_before_compact`（可 cancel/自定义压缩）、`session_compact`、`session_compact_failed` | P1 | S | 保持 |
| RPC 压缩接口 | 有 | 有 | ✅完整 | `rpc_mode.rs:1684-1699 compact`、`:1701-1706 set_auto_compaction`、`:2106-2118 get_state.autoCompactionEnabled`、`:1735 get_session_stats`；无 context report 方法 | P1 | S | 增加 `get_context_report` / 阈值读写方法 |
| Print 模式手动压缩 | `-p` 下自动压缩生效 | `exec` 下自动压缩生效 | ❌缺失 | `print_mode.rs`（1367 行）grep `compact` 无命中；仅 core 内自动压缩仍生效 | P1 | S | 增加一次性参数（如 `--compact-before-run`）或消息内指令 |
| TUI 压缩状态与取消 | 有状态提示 | 有 | ✅完整 | `status_indicator.rs:719-769 CompactionStatusIndicator`（三种标签+取消键）、`:817+ BranchSummaryStatusIndicator` | P1 | S | 保持 |
| `/autocompact` 命令 | 有（参照细节待确认） | 参照细节待确认 | ❌缺失 | 仅设置面板项 `settings_selector.rs:1828-1831`、回调 `:2419`；无斜杠命令 | P2 | S | 新增 `/autocompact [on/off/N%]`，写入与 `/settings` 同一路径 |
| 压缩遥测 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `agent_session/compaction.rs record_compaction({trigger, duration_ms, input_tokens, output_tokens, outcome})`；手动路径 trigger=manual | P2 | S | 保持；补溢出重试次数与 PTL 事件 |
| Work 作用域压缩 | 无（无 Work 抽象） | 无 | ✅完整 | `agent_session/compaction.rs run_auto_compaction` work scope 解析 + `WorkContextCheckpoint`；`request.rs:123-173` 按 work_id/work_uid 匹配恢复上下文 | P1 | M | 保持，并作为差异化能力文档化 |
| 压缩后冷凝观察（condensation） | 参照细节待确认 | 参照细节待确认 | 🟡部分（仅手动路径） | `run.rs` 手动路径：`observe_condensation(baseline, …, 2.5s/90s)` + `AgentSessionEvent::Condensation` + `last_condensation`；自动路径无调用 | P2 | M | 自动路径复用同一观察流程；事件接入 `/session` 或状态栏 |
| 1M 长上下文支持 | 有（`[1m]` 模型变体） | 参照细节待确认 | 🟡部分（仅目录数据） | `kiana-ai/data/anthropic.json`：17 模型中 11 个 contextWindow=1000000/maxTokens=128000；无开关、无覆盖、无变体解析 | P1 | M | 目录数据 + 窗口覆盖 + `[1m]` 变体解析 + `/model` 标记 |
| 会话 token/cost 汇总展示 | `/cost` `/usage` | `/status` | ✅完整 | `core_model.rs:346-413 get_session_stats_inner`（含 cache read/write）；`commands/session.rs:118-330 handle_session_command`（Input/Cached hit rate/Uncached/Output/Total/Cost/缓存重新计费） | P2 | S | 保持；补压缩前后对比 |
| 摘要提示词版本化/快照测试 | — | — | ✅完整 | `compaction.rs:1566/1646/1688` 三个提示词常量 + 字节长度测试 | P2 | S | 保持；用户覆盖提示词时做模板校验 |

## 用户现在怎么配置

现状：**没有专门的上下文/压缩配置文档，也没有可视化编辑入口**；能改的分散在设置文件、环境变量、斜杠命令、RPC、扩展 API、hooks 六类入口，其中数值型阈值只能手改 JSON，且写入路径只落全局层。

### 1. 配置文件

| 路径 | 作用域 | 说明 |
|---|---|---|
| `~/.kiana/agent/settings.json`（目录可用环境变量 `KIANA_CODING_AGENT_DIR` 重定向） | 全局 | 压缩相关设置的唯一可写入层 |
| `<project>/.kiana/settings.json` | 项目 | 读取时参与分层合并；无 UI 写入路径 |
| `<project>/.kiana/settings.local.json` | 本地 | 同上（`kiana-config/src/settings/layers.rs` 定义 User/Project/Local/Managed/System/Enterprise 层） |

可用键（`kiana-config/src/settings/schema.rs:602-653`、`compaction.rs`、`defaults.rs:182+`）：

```json
{
  "compaction": {
    "enabled": true,
    "reserveTokens": 16384,
    "keepRecentTokens": 20000,
    "modelOverrides": {
      "anthropic/claude-sonnet-5-5": { "reserveTokens": 12000, "keepRecentTokens": 30000 }
    }
  },
  "branchSummary": { "reserveTokens": 16384, "skipPrompt": false },
  "cacheWarming": "streaming"
}
```

要点与坑：
- 解析优先级 `modelOverrides["provider/id"]` → `compaction.<field>` → 默认值；模型键精确匹配、不支持 glob；`enabled` **不参与**按模型覆盖。
- 值必须是**非负安全整数**；解析失败时 `agent_session/request.rs:96-108 compaction_settings` **静默回退** `CompactionSettings::default()`，用户不会收到任何提示。
- `CompactionSettings` 无 `thresholdTokens`、`thresholdPercent`、`contextWindowOverride`、`customInstructions`、`idle` 字段；触发只由 `reserveTokens` 间接调节。
- `cacheWarming` 只有 `off|streaming|idle` 三档、全局唯一，无按模型/预算配置。
- 写入侧：`set_compaction_enabled`（`settings/mod.rs:2188-2198`）走 `mutate_global_nested_and_save("compaction","enabled",…)`；`get/set_cache_warming_mode`（`:2397-2415`）同样全局。**没有任何 setter 能改 `reserveTokens` / `keepRecentTokens` / `modelOverrides`。**

### 2. 环境变量

- `KIANA_CODING_AGENT_DIR`：设置目录根。
- `KIANA_CACHE_RETENTION=long`：把默认缓存保留从 Short 提为 Long（`anthropic_messages.rs:450-461`），前提是该模型声明 `supportsLongCacheRetention`，否则仍降级 ephemeral。
- 没有百分比覆盖类环境变量，也没有禁用 prompt caching 的环境变量。

### 3. 斜杠命令与 TUI

- `/compact [自定义指令]`：`commands/mod.rs:1096-1103`；指令文本随压缩请求发送；扩展命令不经压缩队列，普通文本经 `queue_compaction_message(text, Steer)`（`:1196-1208`）。
- `/session`：`commands/session.rs:118-330`，展示 Session Info、Messages、Tokens（Input 含 cache、Cached hit rate、Uncached、Output、Total）、Cache Warming（Mode/Status/miss penalty/refresh cost）、Cost（按模型、Cache Re-billed）。
- `/tree`：分支切换，`branchSummary.skipPrompt` 决定是否弹提示。
- `/settings` 面板 → `Auto-compact` 开关（`settings_selector.rs:1828-1831`，回调 `:2419` → `interactive_mode/commands/settings.rs:475-483 on_auto_compact_change` → `session().set_auto_compaction_enabled`）。**没有 `/autocompact`、`/context`、`/usage`、`/cost` 命令。**
- 压缩进行中：`CompactionStatusIndicator`（`status_indicator.rs:719-769`）显示 "Compacting context..." / "Auto-compacting..." / "Context overflow detected, Auto-compacting..."，按提示键取消。

### 4. RPC 与扩展

- RPC：`compact`（`rpc_mode.rs:1684`，truthy `customInstructions`）、`set_auto_compaction`（`:1701`）、`get_state.autoCompactionEnabled`（`:2106`）、`get_session_stats`（`:1735`）。无 `get_context_report`、无阈值读写方法。
- 扩展：`ctx.get_context_usage()`、`ctx.compact(options)`（`kiana-extensions/src/runner/context.rs:241-243`）；事件 `session_before_compact`（可 cancel 或提供自定义压缩）、`session_compact`、`session_compact_failed`。
- hooks：`PreCompact` / `PostCompact`，带 `trigger`（manual/auto）与 `custom_instructions`；PreCompact deny 阻断手动压缩、跳过自动压缩，`additionalContext` 以 `<hook-context>` 追加进压缩指令；PostCompact `continue=false` 中止本轮 run（`hooks.rs:261-290`）。

### 5. 现有问题

1. **不可发现**：阈值/保留量/预算全部隐藏在手写 JSON 里，无文档、无 UI、无 `/autocompact`；用户只能通过 `/session` 事后看 token。
2. **分散且命名不统一**：`compaction.reserveTokens`、`compaction.keepRecentTokens`、`branchSummary.reserveTokens`、`cacheWarming` 四处概念相近（都是"预留/保留/预热"），无统一前缀（如 `cache.*`）。
3. **无校验反馈**：非法值静默回落默认值（`request.rs compaction_settings`），压缩因此"看起来没生效"。
4. **写入作用域单一**：所有 setter 只写全局文件，项目级/本地级只能手改；团队无法在仓库里固化压缩策略。
5. **不可覆盖**：无按模型 `enabled`、无绝对/百分比阈值、无窗口覆盖，1M 模型只能靠目录数据自动生效。
6. **可观测性缺口**：无 `/context`；压缩后无 usage 锚点时 `get_context_usage` 返回 `tokens:null/percent:null`；ContextReport 不对外。
7. **硬编码预算**：聚合 50_000、剪枝 40_000/20_000/50、恢复 5 文件/5k/50k、5 分钟冷却，均不可配。
8. **入口缺口**：print 模式无手动压缩；无 SessionStart(compact) hook 来源；PTL 多轮重试、自动路径 fallback/condensation 未接线。

## 建议的配置形态

沿用现有 `settings.json` 分层格式，只扩展 `compaction` / `cache` 两个对象，不发明新格式；所有新增键默认值与当前硬编码一致，保证零行为变化。

```json
{
  "compaction": {
    "enabled": true,
    "reserveTokens": 16384,
    "keepRecentTokens": 20000,

    "thresholdTokens": null,
    "thresholdPercent": 0.9,

    "contextWindowOverride": {
      "default": null,
      "modelOverrides": { "anthropic/claude-sonnet-5-5": 1000000 }
    },

    "customInstructionsFile": ".kiana/compact-instructions.md",

    "idle": { "enabled": false, "afterMinutes": 30, "minTokens": 50000 },

    "toolResults": {
      "aggregateBudgetTokens": 50000,
      "pruneProtectTokens": 40000,
      "pruneMinSavingsTokens": 20000
    },
    "recovery": { "maxFiles": 5, "fileChars": 5000, "totalChars": 50000 },

    "gate": { "cooldownSeconds": 300, "maxConsecutiveFailures": 3 },

    "modelOverrides": {
      "anthropic/claude-sonnet-5-5": { "enabled": true, "reserveTokens": 12000 }
    }
  },

  "branchSummary": { "reserveTokens": 16384, "skipPrompt": false },

  "cache": {
    "retention": "short",
    "promptTtl": "5m",
    "disabled": false,
    "warming": { "mode": "streaming", "maxTokensPerRefresh": 0 }
  }
}
```

语义建议：
- **阈值**：三者都配时取最先生效者（`thresholdTokens` > `thresholdPercent × window` > `window - reserveTokens`），换算后仍受 `reserveTokens` 下限保护；`thresholdPercent` 直接对齐用户对 Claude Code 百分比的心理模型。
- **窗口覆盖**：优先 `modelOverrides["provider/id"]`，其次模型 id 的 `[1m]` 后缀（解析为 1_000_000），最后目录数据；`/model` 列表对 1M 标记加注。
- **自定义指令**：文件内容作为摘要提示词的 "Additional focus"（与现有 `generate_structured_summary` 的 instructions 拼接点一致），`/compact <text>` 仍可临时追加；项目级 `.kiana/settings.json` 可覆盖 `customInstructionsFile`，团队可入库。
- **idle**：仅在无进行中 run、距上次活动超过 `afterMinutes`、且当前 token ≥ `minTokens` 时触发；`CompactionReason::Idle`，与阈值/溢出共用同一事务路径。
- **缓存**：`cache.*` 收敛现有 `cacheWarming` 与 `KIANA_CACHE_RETENTION`（env 作为最高优先覆盖，保持兼容）；`promptTtl: "1h"` 要求模型 `supportsLongCacheRetention`，否则降级并告警。
- **写入作用域**：设置面板/`/autocompact` 保留现有"写全局"默认，另加 `--scope project|local`（或面板内作用域选择）；现有全局文件迁移不改键名，读侧继续分层合并。
- **校验**：新增键统一走 `schema.rs` 的非负安全整数/枚举校验；非法值在 `/session` 与设置面板给出显式警告，不再静默回落。
- **命令补齐**：`/context` 渲染 ContextReport（工具/提示词/轮次上下文/分段占比 + 阈值线），`/autocompact [on|off|N%]` 直接写 `compaction.enabled` 或 `thresholdPercent`，`/compact` 保持。

## Kiana 独有能力

- **Work 作用域压缩**：压缩绑定 work_id/work_uid，恢复上下文按 Work 作用域过滤并写 `WorkContextCheckpoint`（`agent_session/compaction.rs`、`request.rs:123-173`）。Claude Code/Codex 没有 Work 抽象，无法把"压缩后恢复什么"限定在具体工作单元。
- **context_edit 投影模型**：压缩与 50k 预算只改投影、不改原始历史，分支上可回溯；配合 `ContextEditReplacement` 与 artifact 占位符（`plan_artifacts.rs:196-249`），同一 artifact 路径在压缩后仍可解析。
- **确定性 no-LLM 回退**：摘要失败时生成严格更小的结构化摘要，同一输入字节级稳定、历史不变（`kiana-compaction/src/fallback.rs`），比"压缩失败就报错"更接近可交付。
- **压缩去重/冷却门**：no-op 哈希缓存 + 5 分钟失败冷却（`gate.rs`），避免同一历史反复触发失败压缩。
- **事务化提交 + 历史快照哈希校验**：压缩要么整体提交，要么历史逐字节不变，可安全重试。
- **结构化摘要合并且容忍解析失败**：`merge_prior_summaries` 用 `---` 分隔增量合并，跨多次压缩保留任务目标/文件清单/阻塞项。
- **per-model 压缩覆盖**：`compaction.modelOverrides` 已支持按 `provider/id` 覆盖保留量（只需补 `enabled` 与阈值）。
- **压缩暂停提示词缓存**：摘要请求强制 `CacheRetention::None`（`compaction.rs:1867-1875`），避免污染主对话缓存计费。
