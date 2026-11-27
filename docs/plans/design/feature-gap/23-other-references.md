# 其他参考项目

> 调研窗口：2026-11-25。只收录有官方文档、仓库 README 或 release 可核对的条目；第三方资料单独标「待确认」，不作为需求基线。
> 「Kiana 现状」一列均为 2026-11-25 在 `/home/ctyun/code/kiana` 只读 grep／读码确认，路径相对仓库根。
> 优先级：P0＝直接阻塞桌面端或安全上线；P1＝明显提升产品力；P2＝有余力再做。工作量：S ≤ 1 人周，M ≤ 1 人月，L > 1 人月。

## 各项目一览

| 项目 | 形态 | 许可 | 最值得借鉴的 3 点 | 来源 |
|---|---|---|---|---|
| **OpenCode** | 开源编码 agent；TUI + 原生桌面（beta）+ Web（pair）+ iOS/Android + SDK，核心是「客户端-服务端分离」，所有客户端连同一个本地服务 | MIT | ① 无头 HTTP 服务 + OpenAPI 3.1 公开契约（约 178 个 operation）② 一次性配对码、远程 steer 与审批 ③ 客户端托管 MCP over WebSocket，GUI 可把本机能力借给 daemon | https://opencode.ai/docs/server/ ; https://opencode.ai/docs/config/ ; https://opencode.ai/docs/plugins/ |
| **Crush** | Go/Bubble Tea 终端 agent；`crush serve` 共享后端；支持 macOS/Linux/Windows/BSD/Android | FSL-1.1-MIT（早期版本 MIT） | ① 按 cwd 分组 workspace + SSE + 引用计数生命周期 ② 后台 subagent 团队可在运行中追加指令、换模型 ③ 权限「整条命令可证明无害才自动放行」 | https://github.com/charmbracelet/crush ; https://github.com/charmbracelet/crush/releases/tag/v0.100.0 |
| **Gemini CLI** | 终端 agent + VS Code companion + ACP 接 Zed/JetBrains；2026 已收窄到企业版 | Apache-2.0 | ① 独立 TOML 策略引擎（tier 基址 + 文件内 priority）② 影子 git checkpoint 同时覆盖文件、对话、待执行工具 ③ 沙箱多后端 + profile 分级 + 网络默认关 | https://geminicli.com/docs/reference/policy-engine ; https://geminicli.com/docs/cli/checkpointing/ ; https://geminicli.com/docs/cli/sandbox |
| **Qwen Code** | CLI + VS Code/Zed/JetBrains + 桌面 + Web + 聊天渠道 + headless + SDK + daemon | Apache-2.0 | ① Agent Teams：worktree + 单一写者 + leader 独占合并 ② Hooks 四种执行器、极大事件面、SSRF 防护 ③ Daemon + Web 的 OpenAPI／AsyncAPI 双契约，Plan 有显式 exit 工具 | https://qwenlm.github.io/qwen-code-docs/en/users/features/multi-agent-coordination/ ; https://qwenlm.github.io/qwen-code-docs/en/users/features/hooks/ ; https://qwenlm.github.io/qwen-code-docs/en/users/overview |
| **Kimi Code CLI** | CLI/TUI + 桌面 + VS Code + Zed/JetBrains（ACP）+ 本地 Web；旧 kimi-cli 已归档 | 开源；旧仓库 Apache-2.0，新 CLI 二手来源称 MIT（**待确认**） | ① 单棵 TOML 配置树（20+ 张表，显式运维参数）② 本地 Web 的 REST + WebSocket 双契约 ③ 三档权限 + 计划模式退出权只归用户 | https://www.kimi.com/code/docs/en/kimi-code-cli/configuration/config-files ; https://www.kimi.com/code/docs/en/kimi-code-cli/guides/interaction |
| **Goose** | 桌面（macOS/Linux/Windows）+ CLI + 常驻服务/ACP；Rust | Apache-2.0（2026 转 Linux 基金会 AAIF） | ① Recipes：带 JSON Schema 入参/出参、可校验重试的可移植 YAML 工作流 ② 桌面内嵌 MCP Apps，agent 可现场生成 GUI ③ 文件式记忆 + 主动压缩/超限兜底双层上下文管理 | https://goose-docs.ai/docs/guides/recipes/recipe-reference/ ; https://goose-docs.ai/docs/mcp/apps-mcp ; https://goose-docs.ai/docs/mcp/memory-mcp |
| **OpenHands** | GUI 优先：Agent Canvas（可装 PWA）+ Software Agent SDK/Agent Server + Sandbox Server | MIT | ① GUI 即控制面，执行全部服务化（本地/Docker/VM/Modal/Cloud 可切）② Workspace 多后端抽象 + 每会话容器加固 ③ Canvas extensions + Automations + conversation goals | https://docs.openhands.dev/openhands/usage/agent-canvas/architecture.md ; https://docs.openhands.dev/sdk/arch/workspace.md ; https://docs.openhands.dev/openhands/usage/agent-canvas/managing-automations.md |
| **Aider** | 终端 AI 结对编程，单 agent、以 git 为中心；无 IDE 插件、无 MCP/子代理 | Apache-2.0 | ① tree-sitter repo map + 依赖图 + token 预算 ② architect/editor 双模型分工 ③ 每次 AI 编辑自动 git commit，/undo 走 git | https://aider.chat/docs/repomap.html ; https://aider.chat/docs/usage/modes.html ; https://aider.chat/docs/git.html |
| **Cline** | VS Code + JetBrains + CLI + 桌面 beta + Hub daemon + SDK | Apache-2.0 | ① Hub-Spoke 常驻 daemon，会话跨客户端存活、可接管 ② Plan/Act 双模式 + 每模式独立模型 ③ checkpoints + Focus Chain 外部化任务清单 | https://docs.cline.bot/sdk/architecture/hub-spoke ; https://docs.cline.bot/features/plan-and-act ; https://docs.cline.bot/features/checkpoints |
| **Roo Code** | VS Code 扩展；角色化 modes + Orchestrator/Boomerang 子任务 | Apache-2.0 | ① 自定义 modes 一等公民（工具组/文件正则/模型）② Orchestrator/Boomerang 隔离子任务 ③ 规则分层 + 固定拼接顺序 | https://roocodeinc.github.io/Roo-Code/features/custom-modes ; https://roocodeinc.github.io/Roo-Code/features/boomerang-tasks ; https://roocodeinc.github.io/Roo-Code/features/custom-instructions |
| **Kilo Code** | 扩展 + CLI + Cloud + 桌面 beta + 手机/Slack | Apache-2.0（CLI 有来源称 MIT，**待确认**） | ① 跨端同会话（扩展/CLI/桌面/云/手机/Slack）② 单一 kilo.jsonc + 仓库外记忆/纠错本 ③ Agent Manager：worktree 多版本并行 + diff/PR 评审 | https://kilo.ai/docs/customize ; https://kilo.ai/docs/features/checkpoints ; https://kilo.ai/docs/automate/agent-manager |
| **Cursor** | 闭源 AI-first 编辑器 + Agents Window + Cloud Agents + CLI | 闭源商业 | ① Agents Window：local/worktree/cloud/SSH 统一工作台 ② .mdc 四种生效方式 + 嵌套 AGENTS.md ③ 沙箱 Run Modes：allowlist→sandbox→classifier + 每仓库 networkPolicy | https://cursor.com/docs/agent/agents-window ; https://cursor.com/docs/context/rules ; https://cursor.com/docs/agent/security/run-modes |
| **Zed** | 原生 Rust/GPUI 编辑器（macOS/Linux/Windows） | GPL-3.0（部分组件另有许可） | ① ACP 外部 agent：一个面板托管 Claude Code/Codex/OpenCode 等 ② Agent Panel 逐 hunk review + 队列/Steer + 并行 agents ③ OS 级沙箱（Seatbelt/bubblewrap/WSL） | https://zed.dev/docs/ai/external-agents ; https://zed.dev/docs/ai/agent-panel ; https://zed.dev/docs/ai/sandboxing |
| **Amp** | 闭源 CLI/TUI + Web + 原生桌面 + 手机 | 闭源商业 | ① threads 服务端持久、可分享、跨设备同一会话 ② orbs（远程机器）/runners（本机远程执行）③ 插件运行时扩展工具/命令/技能/UI/自定义 Agent | https://ampcode.com/docs/collaborate/thread-sharing ; https://ampcode.com/docs/cli/runners ; https://ampcode.com/docs/customize/plugins |
| **DeepSeek Harness（dsh，官方）** | CLI + 自托管 Web GUI + Electron 桌面 + TS/Python SDK + ACP；TypeScript/Node，0.2.3-alpha.2，master 2026-11-22 | MIT | ① Electron 桌面＝完整 Web + 本地 Host + 私有 IPC 凭据 + OS 分配端口 + 关窗继续跑 ② Profile × Bundle × Patch 配置即插件树（row-id patch + dump）③ 会话级 agent preset + Agent Team 共享任务 DAG + 权限 preset 双轴绑定 | https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/desktop/README.md ; https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md ; https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/permission-presets.md |

第三方 DeepSeek Harness 资料（`https://deepseekagent.io/dsh-desktop`、`https://deepseekv4pro.com/deepseek-harness`、`https://www.winapps.cc/deepseek-harness.html`）声称有任务时间线/任务树、应用内 diff、Git 仓库作插件源、IM 连接器；与官方 dsh 的关系、许可、功能均**待确认**，只可作 UI 布局参考。

## 值得 Kiana 借鉴的能力

> 「来自哪些项目」中的项目名均链到该能力对应的官方来源；某项目贡献多条能力时只链最相关的一条。Kiana 现状中的「未发现」指在仓库内按所列关键词 grep 无命中，不代表上游绝无可能。
> 一个反向校准：官方 dsh 仓库未发现内置长期记忆子系统（[dsh][dsh-memory]），而 Kiana 的 `kiana-memory` 已有索引、抽取、审计与脱敏；记忆这一维度 Kiana 领先，优先保持与打磨，不应为了「对齐参考」而降级。

### 记忆与规则

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| 记忆自动抽取与合并 | [OpenHands][oh-memory]、[Qwen][qwen-overview]、[Kilo][kilo-memory] | 后台任务两阶段抽取，`source_key` 幂等，watermark 只前进、不因失败回退，租约接管，日预算，写入前脱敏；默认关闭避免隐私意外 | 已有且更完整：`crates/kiana-memory/src/lib.rs` 的 `ExtractionJob`、`MemoryService`、`WriteBatch`；`crates/kiana-memory/src/config.rs:168-189` 的 `auto_extract = false` | P2 | S |
| 项目级记忆 + 纠错本 | [Kilo][kilo-memory]、[OpenHands][oh-memory]、[Goose][goose-memory] | 每个项目独立记忆目录且放仓库外；用户纠正单独成类；召回按项目过滤 | 已有：`crates/kiana-memory/src/recall.rs` 的 `RecallSession`；scope 为 `~/.kiana/memory` 与 `.kiana/memory`，条目类型含 `feedback`；未发现独立「纠错本」视图 | P2 | S |
| 跨生态规则文件候选 | [Zed][zed-instructions]、[Amp][amp-agentsmd]、[Cursor][cursor-rules]、[Cline][cline-plan]、[Crush][crush] | 在候选链中加入 `.cursorrules`、`.windsurfrules`、`.clinerules`、`.github/copilot-instructions.md`、`GEMINI.md`，每目录仍只取第一个 | 仅 5 个候选：`crates/kiana-resources/src/loader/context_files.rs:43` 的 `CONTEXT_FILE_CANDIDATES = [AGENTS.override.md, AGENTS.md, AGENTS.MD, CLAUDE.md, CLAUDE.MD]` | P1 | S |
| 规则条件激活 | [Cursor][cursor-rules]、[Roo][roo-rules]、[Amp][amp-agentsmd] | frontmatter 的 `globs`/`description`/`alwaysApply`，按当前文件或工具命中动态注入，而不是全量进系统提示 | 缺失：`context_files.rs` 只按目录取第一个候选，不解析 frontmatter；`crates/kiana-resources/src/loader/mod.rs` 一次性构建快照 | P1 | M |
| 深层规则按需发现 + overlay | [dsh][dsh-rules]、[Amp][amp-agentsmd]、[OpenCode][opencode-rules] | 访问更深目录时加载更近的 AGENTS.md，就近覆盖；`AGENTS.local.md` 作为追加 overlay；文件读写命中后刷新 | 部分：启动时从 cwd 向上一次加载（`context_files.rs`），有 worktree shadow 去重 `find_shadowed_context_file`；无运行中刷新、无 local overlay | P1 | M |
| 跨生态技能目录 | [dsh][dsh-skills]、[Crush][crush]、[Zed][zed-skills]、[Cursor][cursor-rules]、[Roo][roo-modes] | 扫描 `~/.agents/skills`、`~/.claude/skills`、`.agents/skills`，固定优先级，同名先到先得；只暴露索引，正文按需加载 | 部分：`crates/kiana-resources/src/skills/mod.rs` 的 `load_skills` 只扫 `<agent_dir>/skills`（user）与 `<cwd>/.kiana/skills`（project），加显式 `skill_paths`；已有 `SKILL.md`、`disable-model-invocation`、按需 `skill` 工具 | P1 | S |
| 首次运行生成 AGENTS.md | [Crush][crush]、[Cline][cline-plan] | `init` 写项目规则模板，并提示全局规则文件位置 | 未发现内建 init 生成规则：grep `init` 只命中 `crates/kiana-coding-agent/src/cli/initial_message.rs` 与 IDE `initialize` | P2 | S |
| 技能/插件市场 | [dsh][dsh-market]、[Cursor][cursor-plugins]、[Roo][roo-modes]、[Cline][cline-plan] | 可配置 index（JSON 直链或 git），默认空；agent 只读浏览、安装走审批；manifest 带 compatibility 字段 | 未发现市场：grep `marketplace` 无命中；有资源包管理器 `crates/kiana-resources/src/package/{npm.rs,git.rs,resolve.rs,settings_io.rs}` 可作安装后端 | P2 | M |

### 上下文

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| 压缩策略插件化 | [OpenHands][oh-condenser]、[Goose][goose-recipes]、[Qwen][qwen-overview]、[dsh][dsh-compaction] | 压缩后端可替换（单次 LLM／结构化／远端），按会话选择；压缩结果作为事件落盘，fork/replay 一致 | 部分：管线在 `crates/kiana-compaction/src/{compaction,pruning,pipeline,fallback,ptl,recovery,structured_summary,branch_summarization,gate}.rs`；扩展可经 `session_before_compact` 取消；策略是编译期组合，未按会话注入 | P2 | M |
| 工具结果与媒体预算配置化 | [dsh][dsh-compaction]、[OpenCode][opencode-config]、[Qwen][qwen-settings]、[Kimi][kimi-config] | 阈值、头尾保留、图片边长与字节上限进配置；超限落盘为引用，不直接塞上下文 | 部分：有 `crates/kiana-tools/src/truncate.rs` 与 `agent_session/plan_artifacts.rs` 的工具结果预算；`crates/kiana-config/src` 未发现图片预算键 | P1 | M |
| 会话级能力 preset | [dsh][dsh-preset]、[Zed][zed-profiles]、[Kilo][kilo-agents] | 同一进程内不同会话选不同工具集/提示/压缩后端；preset 在会话创建时快照，运行中可切 | 部分：有 `crates/kiana-session/src/agent_definition/`（`AgentDefinition`、frontmatter、内置 `general-purpose`）；无进程内「会话 preset」概念 | P1 | M |
| 代码库索引 / repo map | [Aider][aider-repomap]、[Roo][roo-index]、[Amp][amp-skills] | tree-sitter 抽符号 + 依赖图排序 + token 预算；或 embeddings 建向量库 | 未发现：`crates/kiana-tools/src` 只有 grep/find/ls/read；grep `tree-sitter`／`embedding`／`vector` 均未命中工具层 | P2 | L |
| 外部仓库引用（references） | [OpenCode][opencode-config]、[Amp][amp-agentsmd] | 以 repo + branch 或 path 声明只读上下文，按需拉取并标注来源 | 未发现：`crates/kiana-resources` 只处理本地规则/技能/资源包 | P2 | M |
| 上下文装配顺序契约 | [OpenCode][opencode-rules]、[dsh][dsh-rules] | 固化 system prompt → 工具/技能索引 → 规则 → 环境/日期 → 会话指令的顺序，并用快照测试锁住 | 部分：`crates/kiana-resources/src/lib.rs` 汇成可查询快照；未发现装配顺序文档或快照测试，需在 `docs/` 固化 | P1 | S |
| 后台任务结算进会话日志 | [dsh][dsh-jobs]、[Crush][crush-release] | job 注册/结算作为持久事件，SDK 可观察；父 turn 可先结束 | 已有：`crates/kiana-session/src/background/{journal.rs,tool.rs}` 的 `BackgroundTaskNotification`、`take_background_notification_messages`；bash `background=true` 走 `wrap_bash_background` | P2 | S |
| token／成本指示 | [Goose][goose-recipes]、[Cline][cline-plan]、[OpenCode][opencode-server] | usage 事件进事件流，UI 显示上下文占用与花费 | 部分：有 `TaskUsage` 与 usage 事件；TUI 的展示细节未逐一核对 | P2 | S |

### 模式与计划

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| Plan 模式与计划产物 | [Qwen][qwen-overview]、[Cline][cline-plan]、[Kimi][kimi-interaction]、[OpenCode][opencode-permissions] | 只读调研阶段；计划写固定目录/文件；用户批准后退出；退出权只归用户或宿主 | 已有：`SessionPlanState{path,content,plan_mode,approved}`（`crates/kiana-session/src/agent_session/types.rs:632-661`）、`plan_artifacts.rs:283`、plan-mode extension entry；未发现内建 `exit_plan` 工具（grep 无命中），退出靠扩展/宿主 | P1 | S |
| 每个模式独立模型 | [Cline][cline-plan]、[Roo][roo-modes]、[OpenCode][opencode-permissions] | 模式绑定模型与推理档，切模式即切模型 | 部分：`AgentDefinition` 可绑模型；plan 只是会话状态，无 plan 专属模型覆盖 | P2 | S |
| 自定义模式一等公民 | [Roo][roo-modes]、[Cursor][cursor-subagents]、[Kilo][kilo-agents]、[Kimi][kimi-agents] | Markdown + frontmatter 定义 primary/subagent、工具子集、权限、模型、步数 | 部分：`crates/kiana-session/src/agent_definition/{mod.rs,frontmatter.rs}` 支持 YAML frontmatter（含 hooks/mcpServers）与内置 agent；无独立「模式」维度与 per-mode 规则目录 | P2 | M |
| 外部化任务清单（todo/Focus Chain） | [Cline][cline-focus]、[OpenCode][opencode-server]、[dsh][dsh-team] | 模型维护 todo 状态，周期提醒，UI 显示进度；落成事件以便恢复 | 未发现 todo 工具：grep `TodoWrite`／`todo_list` 只命中 `crates/kiana-telemetry/src/names.rs` 与 Anthropic 工具名归一化 | P1 | M |
| 目标驱动长任务（goal 状态机） | [OpenHands][oh-goals]、[Kimi][kimi-interaction]、[dsh][dsh-goal] | durable phase 与进程内 activation 分离；blocked 带可路由 code；由 driver 负责续跑 | 部分：有 Work/Run 与 `WorkStore`；未发现 goal 抽象（grep `goal` 无核心实现） | P2 | L |
| 宿主级定时任务 | [dsh][dsh-schedule]、[OpenHands][oh-automations] | 定时/事件/webhook 触发会话；daily/weekly/cron/rrule 多种时间表达；投递到原会话或新会话；错过多次只补最新 | 已有且调度更细：`crates/kiana-coding-agent/src/cron/{mod,schedule,scheduler,store,runner}.rs` 的 `CronJob`、`ScheduleSpec`（duration/every/cron/at）、`CronScheduler`、`FileCronStore`；durable 账本含 lease、execution 状态机、delivery claim、version CAS；`KIANA_CRON=1` 或 settings `cron.enabled`。缺 daily/weekly/rrule 语法糖与「投递到原会话/新会话」的路由层 | P2 | S |
| 自动风险分类 | [Qwen][qwen-overview]、[Cursor][cursor-runmodes]、[Crush][crush-release] | 自动判定命令风险，低风险放行、高风险询问，可整体关闭 | 部分：`crates/kiana-permissions/src/{command.rs,shell.rs,mode.rs}` 有静态灾难命令 deny 与模式，无分类器 | P2 | L |
| Architect/editor 双模型 | [Aider][aider-modes] | 规划模型出方案，编辑模型落补丁，弱模型做杂活 | 可借两个 agent/subagent 模拟；未发现专门角色编排 | P2 | M |

### checkpoint

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| 影子 git 文件检查点 | [Gemini][gemini-checkpoint]、[Cline][cline-checkpoints]、[Roo][roo-modes]、[Kilo][kilo-checkpoints]、[Aider][aider-git] | 私有 git，不碰用户 refs/stash；记录 agent 写入账本；只回滚 agent 最后写入的文件 | 已有且更细：`crates/kiana-session/src/checkpoint/{mod.rs,ledger.rs}` 的 `CheckpointManager`、`CheckpointOutcome`、`RetentionPolicy`；恢复跳过用户手改并报告 | P2 | S |
| 文件与对话统一 rewind | [Gemini][gemini-checkpoint]、[Cline][cline-checkpoints]、[Kilo][kilo-checkpoints]、[OpenCode][opencode-server] | 同一入口回滚文件、对话、待执行工具调用；UI 可选回滚范围 | 部分：文件检查点与对话 branch/resetLeaf 是两套（`checkpoint/` 与 `agent_session` 的 branch summary）；无统一 API/UI | P1 | M |
| 每条用户消息快照 + redo | [Kilo][kilo-checkpoints]、[Cline][cline-checkpoints] | 每条用户消息前快照，可前进/后退，不只回滚 | 部分：每 turn/目录至多一次 checkpoint；无 redo | P2 | M |
| 副作用前持久化屏障 | [dsh][dsh-checkpoint] | 构造模型请求前、顶层工具产生外部副作用前、每 step 边界强制 flush；取消则不派发 | 部分：有 durable store 与 turn 事务；未发现统一的「副作用前 checkpoint」硬屏障 | P1 | M |
| 状态与仓库分离 | [Kilo][kilo-checkpoints]、[OpenCode][opencode-config] | 快照/记忆按 project 与 worktree hash 存仓库外，避免污染工作区 | 已有：检查点用私有 git 存状态目录；subagent 另有 `crates/kiana-session/src/subagent/isolation.rs` 的 worktree/CoW 隔离 | P2 | S |

### 多 agent

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| 后台 subagent 团队 + 运行中 steer/换模型 | [Crush][crush-release]、[dsh][dsh-subagent] | 子 agent 独立 Run，可追加指令、停止、换模型；报告排队为事件；父 turn 可先结束 | 部分：子 agent 已存在，但入口快照父状态、由调用方驱动模型循环（`crates/kiana-session/src/agent_session/subagent.rs`）；主会话有 `queue_user_input` steer（`agent_session/commands.rs:251`），子 agent 无 | P1 | L |
| 共享任务 DAG + revision CAS | [dsh][dsh-team]、[Qwen][qwen-multi] | 任务全量快照 + revision compare-and-set；blockedBy 无环；writeScopes 建议性告警；投影成任务板 | 部分：有 durable `WorkStore` 与 `work_graph`，`crates/kiana-session/tests/subagent_work_graph.rs` 断言 nodes/edges/roots/runnable；无 CAS/写域 | P1 | M |
| worktree/CoW 隔离与 delta 回放 | [Qwen][qwen-multi]、[Cline][cline-hub]、[Kilo][kilo-manager]、[dsh][dsh-subagent] | 子 agent 在独立 worktree/reflink 副本中改，父级按 patch 合并 | 已有且更强：`crates/kiana-session/src/subagent/isolation.rs` 的 `Shared`／`Worktree`／`CowClone`；baseline 捕获 HEAD/staged/unstaged/untracked/nested repo；`apply_delta` 回放 | P2 | S |
| 单一写者 / leader 独占合并 | [Qwen][qwen-multi] | 每个 worktree 只允许一个写者；leader 统一合并，避免并发冲突 | 部分：有隔离，未发现写者仲裁或合并策略 | P1 | L |
| 外部 agent 作为 subagent | [Qwen][qwen-subagents]、[Goose][goose-subagents]、[OpenHands][oh-acp]、[Zed][zed-acp]、[dsh][dsh-subagent] | provider seam：spawn 新会话、fork 父历史，或经 ACP 把一轮委派给另一个产品；返回结构化 outputSchema | 未发现：`crates/kiana-session/src/subagent/` 只支持内建 agent；无 ACP/外部产品接入 | P1 | L |
| 深度上限与委派工具过滤 | [dsh][dsh-subagent]、[OpenCode][opencode-permissions] | maxDepth；子 agent 不暴露委派工具，防止无限套娃 | 已有：ADR-007 的 `is_delegation_tool_name` 过滤；`current_turn_id()` 写入 `WorkRecord.parentTurnId` | P2 | S |
| 并行 agent 面板 | [Zed][zed-panel]、[Cursor][cursor-window]、[Kilo][kilo-manager]、[Amp][amp-threads] | 多线程并列展示，终端与 diff 同工作台 | 缺失：无桌面/多面板；TUI 单会话，daemon 可多会话但只读 | P1 | M |
| 子 agent 命名与目录 | [Crush][crush-release]、[dsh][dsh-subagent] | 人类可读名字、label、持久目录，UI 可发现/中断 | 部分：只有 `WorkId`/`RunId`；无 label/name 目录 | P2 | S |

### 插件/扩展

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| 插件 manifest + 兼容检查/回滚 | [OpenCode][opencode-plugins]、[Cline][cline-plan]、[Amp][amp-plugins]、[dsh][dsh-plugin-manager] | 声明 capability、版本、兼容 engines；加载失败回滚；更新检查 | 部分：有 JS 扩展宿主 `crates/kiana-extensions/src/{loader,runner,virtual_modules}.rs` 与 `kiana-resources/src/package/`；无 manifest/兼容检查/自动更新 | P1 | M |
| 桌面扩展点（面板/命令/设置） | [OpenCode][opencode-plugins]、[Goose][goose-apps]、[OpenHands][oh-extensions]、[dsh][dsh-plugin-manager] | 扩展导出 panel/command/settings 描述，宿主渲染；UI 扩展与工具扩展共用 manifest | 部分：仅 TUI，`crates/kiana-ext-api/src/ui.rs` 有 `ExtensionUIDialogOptions`、`WidgetContent`、`PermissionCardRequest`；无桌面面板 API | P1 | M |
| 插件市场/index | [dsh][dsh-market]、[Roo][roo-modes]、[Cursor][cursor-plugins] | 可配置 index，默认空；agent 只读浏览、安装审批；签名与兼容字段 | 未发现市场；有 `package/` 与 `crates/kiana-config/src/auth/` 的信任目录可复用 | P1 | M |
| 生命周期 hook + 可逆注册 | [OpenCode][opencode-plugins]、[Qwen][qwen-hooks]、[dsh][dsh-arch] | before/after tool、shell.env、消息投影；插件卸载时注册自动回卷 | 部分：`crates/kiana-hooks/src/event.rs` 有 10 个 `HookEvent`；扩展 `tool_call` 钩子；hook 先于权限（`agent_session/tool_policy.rs:9`）；卸载回卷未确认 | P2 | M |
| MCP Apps / agent 生成 GUI | [Goose][goose-apps]、[dsh][dsh-plugin-manager]、[OpenHands][oh-extensions] | MCP server 声明 UI 资源，客户端在侧栏渲染；agent 可生成临时页面 | 缺失：`crates/kiana-mcp/src/lib.rs` 只有客户端，无 UI 资源渲染 | P2 | L |
| 自我配置 skill | [Crush][crush]、[dsh][dsh-plugin-manager] | 模型产出配置 diff，dry-run + 审批 + 可回滚，写回版本化 patch | 未发现配置写工具；有 `MergedConfig::origins()`/`fingerprint()`（`crates/kiana-config/src/settings/layers.rs`、`agent_session/core_init.rs:191-242`）可生成 diff | P2 | M |
| 插件安全 | [Goose][goose-extensions]、[dsh][dsh-plugin-manager] | 安装前恶意包扫描；allowlist；默认沙箱；UI 明示权限 | 部分：`package/` 有解析/并发/git；未见恶意扫描；扩展在进程内 rquickjs 执行，默认无独立沙箱 | P1 | M |

### 沙箱

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| macOS Seatbelt | [Zed][zed-sandbox]、[Gemini][gemini-sandbox]、[Cursor][cursor-runmodes]、[dsh][dsh-sandbox] | seatbelt profile 限制文件、网络、进程 | 缺失：`crates/kiana-sandbox/src/lib.rs` 有 `SandboxType::MacosSeatbelt`，但返回 `SandboxError::Unsupported("macos-seatbelt")`（fail-closed） | P0（若首发不含 macOS 可降 P1） | M |
| Linux bwrap + Landlock | [Gemini][gemini-sandbox]、[dsh][dsh-sandbox] | bwrap 只读 `/` + 可写根 + `--unshare-net`；Landlock 兜底 | 已有：`crates/kiana-sandbox/src/{bwrap.rs,landlock.rs,execution_policy.rs}`；`KIANA_SANDBOX` 取 `auto`／`bwrap`／`landlock`／`none`，`KIANA_SANDBOX_POLICY` 三档 | P2 | S |
| 权限 preset 绑定沙箱 + 审批 | [dsh][dsh-permission]、[Gemini][gemini-policy]、[Cursor][cursor-runmodes] | 命名 preset 同时决定 sandbox mode 与 approval policy；切换写事件，可审计/回放 | 部分：`kiana-permissions` 与 `kiana-sandbox` 是两套独立开关，无命名绑定 | P1 | M |
| 统一「执行世界」抽象 | [dsh][dsh-sandbox]、[OpenHands][oh-workspace] | fs/subprocess/PTY/LSP 共享同一个根；指向远端沙箱时一起搬走 | 缺失：沙箱只管子进程，文件工具直连本地 fs；`kiana-durable::ExecutionEnv` 可作 seam | P2 | L |
| 容器/远端 workspace | [OpenHands][oh-workspace]、[Amp][amp-runners]、[Kimi][kimi-config] | Docker/VM/Modal/orbs/SSH 作为会话运行时；每会话生命周期与空闲回收 | 缺失：无容器/远端运行时；有 `kiana-env-client` 远端 env | P2 | L |
| 网络默认关 + 域 allowlist | [Gemini][gemini-sandbox]、[Cursor][cursor-runmodes]、[Kimi][kimi-config] | 沙箱默认断网，按域/命令放行；web 工具走独立策略 | 部分：bwrap `--unshare-net`；Landlock ABI 4+ 可 deny TCP；无域级 allowlist | P1 | M |
| 诚实报告 full/partial | [dsh][dsh-sandbox] | 沙箱未完全生效时明确标注，而不是当作已隔离 | 部分：`SandboxError` fail-closed；未发现 per-run full/partial 报告 | P2 | S |
| 计算机/浏览器使用 | [dsh][dsh-computer]、[Amp][amp-runners]、[Cursor][cursor-runmodes] | 独立 MCP/工具服务提供桌面或浏览器自动化，按会话归属 | 缺失：无 computer use；有 web search/fetch（`crates/kiana-coding-agent/src/web/`，含 SSRF 防护） | P2 | L |

### 协议/IDE

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| 桌面壳 + 本地 Host | [dsh][dsh-desktop] | Electron/Tauri 只做壳，UI 复用 Web；Host 绑 `127.0.0.1` 且用 OS 分配端口；凭据只进主进程内存并经私有 IPC 交给 Host；关窗隐藏、任务继续；退出前盘点活动任务与已武装日程 | 缺失：无 GUI crate/binary，`crates/` 只有 `kiana-tui`/`kiana-ui-kit`/`kiana-interactive`；bin 目标只有 `kiana`、`kiana-rpc`、`kiana-ai`、`kiana-evals`、`kiana-env` | P0 | L |
| 可写控制面（prompt/审批/取消/切模型） | [dsh][dsh-web]、[OpenCode][opencode-server]、[Cline][cline-hub] | HTTP/WebSocket 提交 prompt、回答权限、取消 Run、切模型；与事件流同一 seq | 部分：daemon 只有只读路由 `/events`、`/events/latest`、`/healthz`（`crates/kiana-rpc-print/src/daemon.rs:156-174`）；stdio RPC 有 `session.pendingApprovals`、`approveWork`、`denyWork`、`work.approvals`（`rpc_mode.rs:343-367,1390-1392`） | P0 | M |
| 本地 Web 安全模型 | [dsh][dsh-web]、[OpenCode][opencode-server] | 首次打印带一次性 token 的 URL，换取签名 cookie；另一设备配对需已登录端批准；拒绝通配地址 | 部分：`DaemonConfig::auth_token` 可选静态 token，无 cookie/配对/过期；默认 `127.0.0.1:0` | P0 | M |
| OpenAPI/AsyncAPI 机器契约 | [OpenCode][opencode-server]、[Kimi][kimi-interaction]、[Qwen][qwen-overview]、[OpenHands][oh-canvas] | REST + 事件流双契约生成客户端，进 CI 防漂移，随协议版本化 | 缺失：grep `openapi`／`asyncapi` 只命中 `kiana-ai` 的 schema 清洗；daemon 路由手写 | P0 | M |
| ACP server/client | [Gemini][gemini-acp]、[Zed][zed-acp]、[Goose][goose-subagents]、[Kimi][kimi-interaction]、[dsh][dsh-acp] | JSON-RPC 2.0 stdio 的会话/提示/权限/取消原语；既能被 IDE 调用，也能把外部 agent 当 subagent | 缺失：grep `agent_client_protocol`／`acp` 只命中任务 dump 模式，无 ACP crate | P1 | M |
| 事件按序回放 + since 游标 | [OpenCode][opencode-server] | 持久 seq；客户端带 last-seq 重连；区分 durable/volatile | 已有：`crates/kiana-rpc-print/src/event_feed.rs` 的 `SeqCursor`、`MAX_AHEAD=1024`、`DEFAULT_DURABLE_CAPACITY=4096`；REST `since` | P2 | S |
| IDE 薄客户端 | [Zed][zed-acp] | lockfile 发现端口/token；openDiff 交给 IDE；上下文更新走 MCP | 已有：`crates/kiana-coding-agent/src/ide/{lockfile.rs,protocol.rs,startup.rs}`，`~/.claude/ide/<port>.lock`、MCP Streamable HTTP、`openDiff`、loopback only | P2 | S |
| headless NDJSON + 语义退出码 | [Gemini][gemini-acp]、[Cline][cline-cli]、[Qwen][qwen-overview] | print/stream/json 三模式；stdout 只放协议帧；退出码区分错误类别 | 部分：有 print/json/stream/JSONL（`crates/kiana-rpc-print/src/{print_mode,rpc_mode,json_event,jsonl}.rs`）；退出码分类未确认 | P2 | S |
| IM/webhook 入口 | [Qwen][qwen-overview]、[Kilo][kilo-config]、[dsh][dsh-webhook] | 适配器把外部消息变成会话；无状态分发 + 可信规则 + 去重策略 | 缺失：无 IM 渠道、无 webhook（grep `webhook` 无命中） | P2 | L |
| 会话共享 | [dsh][dsh-liveshare] | 独立共享服务；view/write 分级；按会话替换受限工具集 | 缺失：daemon 多订阅者可看同一事件流，但无共享语义/权限分级 | P2 | M |

### 配置

| 能力 | 来自哪些项目 | 怎么做 | Kiana 现状（证据） | 优先级 | 工作量 |
|---|---|---|---|---|---|
| effective config dump / per-key origin | [dsh][dsh-arch]、[OpenCode][opencode-config]、[Gemini][gemini-config] | `config explain --json` 输出每个 key 的最终值与来源层；CI 快照防意外漂移 | 部分：已有 9 层 `ConfigLayerSource`（`crates/kiana-config/src/settings/layers.rs`：Builtin 0、System 10、Managed 20、Enterprise 30、User 40、Project 50、Local 60、CliFlag 70、Session 80）；`MergedConfig::origins()`/`fingerprint()` 已在 `agent_session/core_init.rs:191-242` 消费；无 CLI `--dump-config`/explain | P1 | S |
| 独立策略文件 + tier 优先级 | [Gemini][gemini-policy] | 权限规则独立 TOML；tier 基址 + 文件内 priority；deny 分层不可被项目放宽 | 部分：权限规则在 settings（`crates/kiana-permissions/src/{policy.rs,mode.rs,approval.rs}`），已有安全底线与 deny-overrides；无独立策略文件与 tier 计算 | P1 | M |
| 命名 profile/preset | [dsh][dsh-preset]、[Zed][zed-profiles]、[OpenHands][oh-profiles]、[Roo][roo-modes] | 一个名字绑定模型、工具子集、权限、沙箱、压缩；会话创建时快照 | 缺失：`kiana-config` 的分层是「按位置合并」，不是命名组合；`AgentDefinition` 只覆盖 agent | P1 | M |
| 首启向导 / doctor | [OpenHands][oh-profiles]、[Crush][crush] | 检测 provider 凭据并生成最小配置；doctor 校验并给修复建议 | 部分：有 `crates/kiana-coding-agent/src/doctor.rs` 与 `migrations.rs`；无 profile 向导 | P2 | S |
| 变量插值 | [OpenCode][opencode-config]、[Gemini][gemini-config]、[Qwen][qwen-settings]、[Kimi][kimi-config] | `${VAR}`/`${VAR:-default}`；密钥只存 env/keychain 引用，解析后的值不写回配置 | 部分：settings 未发现插值；provider key 走 env（`crates/kiana-ai/src/utils/provider_env.rs`） | P2 | S |
| 系统 keychain 存凭据 | [Goose][goose-recipes]、[OpenCode][opencode-config]、[Kimi][kimi-config]、[Cline][cline-plan] | 默认 OS keyring，文件仅回退；桌面端尤其需要 | 缺失：无 keyring（grep `keyring`／`keychain` 无命中）；`crates/kiana-config/src/auth/storage.rs` 用 `auth.json` + 文件锁 | P1 | M |
| Settings UI 即配置投影 | [dsh][dsh-web]、[OpenHands][oh-profiles] | 表单从 schema 生成；保存写回分层 patch 并发 revision 事件；不做第二套配置 | 部分：TUI 有设置面板，但多为进程内状态；无统一「表单→配置文件」投影 | P1 | M |
| 配置即插件树 | [dsh][dsh-arch] | row-id patch + overlay + dump；插件与配置同一棵树 | 不适用：Kiana 是编译期装配；可借 overlay/dump 思想，不必照搬 Cordis | P2 | L |
| 仅受管层严格 | [Gemini][gemini-config] | 用户/项目宽松诊断，system/managed/enterprise 严格拒绝 | 已有：`crates/kiana-config/src/settings/{strict.rs,schema.rs}`，仅 System/Managed/Enterprise 严格 | P2 | S |
| JSONC vs 字节稳定 JSON | [OpenCode][opencode-config]、[Kilo][kilo-config]、[Cursor][cursor-rules]、[Zed][zed-profiles] | 不引入注释；生成 `$schema` 给编辑器补全；写盘仍走字节稳定序列化 | 已定：写盘/协议 JSON 走 `kiana-json`（CLAUDE.md #3）；不支持注释 | P2 | S |

## 配置模型对比

| 项目 | 配置位置 | 格式 | 分层/覆盖 | 对 Kiana 的启示 |
|---|---|---|---|---|
| OpenCode | 项目 `opencode.json(c)` 与 `.opencode/`；全局 `~/.config/opencode/`；managed `/etc/opencode`、macOS `/Library/Application Support/opencode`、Windows `%ProgramData%\opencode` | JSONC，带 `$schema`，支持 `{env:VAR}`/`{file:path}` | 项目直接配置 → 项目 `.opencode/` → 全局 → managed；同层 `.opencode/` 覆盖直接配置；可经 MDM 下发 | 单文件多域 + schema + 插值值得借；Kiana 已按域拆文件，补 `$schema` 与 dump 即可 |
| Crush | `./.crushrc` → `./crushrc` → `~/.config/crush/crushrc`；状态在 `~/.local/share/crush/crush.json` | Bash 脚本 + 内建命令（`crush.json` 兼容旧格式） | 后加载覆盖先加载；XDG 路径可改；配置文件本身会执行 shell 代码 | 表达力最强但等同执行代码，信任成本高；Kiana 最多做受限表达式，不做脚本化配置 |
| Gemini CLI | 内置默认 → `system-defaults.json` → `~/.gemini/settings.json` → 项目 `.gemini/settings.json` → system `settings.json` → env/.env → CLI | JSON + 本地 JSON Schema；值支持 `${VAR}`/`${VAR:-DEFAULT}`；权限另有 TOML 策略文件 | 六级；系统默认值可被用户覆盖，系统强制项不可覆盖；策略按 tier 基址 + 文件内 priority | 「可覆盖的系统默认」与「不可覆盖的系统强制」要显式分开；Kiana 的 Managed/Enterprise 已接近，需补文档与测试 |
| Qwen Code | 同 Gemini 六级，根为 `~/.qwen/`、`.qwen/`；agents/skills/hooks 独立目录；模型层 `modelProviders` | JSON；凭证用 `envKey` 从环境读，不落盘 | 六级；agent 定义在 `.qwen/agents/*.md` 与 `~/.qwen/agents/*.md`；skills 在 `.qwen/skills`、`~/.qwen/skills`、`.agents/skills` | 别把所有东西塞进 settings：agent/skill/hook 应有独立目录；凭证只存引用 |
| Kimi Code CLI | `~/.kimi-code/config.toml`；`tui.toml`；全局/项目 `mcp.json`；项目 `.kimi-code/local.toml`；`KIMI_CODE_HOME` 改根 | TOML，单棵配置树（20+ 张表），snake_case；`kimi doctor` 校验；`/reload` 重载 | 单文件多表 + 附属文件 + 环境变量覆盖；项目 local 仅在 workspace 可信时加载 | 单棵 TOML 易读但难做局部覆盖；`doctor` 与显式 reload 语义值得借 |
| Goose | `~/.config/goose/config.yaml`（Windows `%APPDATA%\Block\goose\config\...`）；同级 `permission.yaml`、`secrets.yaml`、`prompts/`；项目 `.config/goose/settings.json` | YAML；密钥默认系统 keyring，`GOOSE_DISABLE_KEYRING` 才回退 `secrets.yaml` | 环境变量 > config 文件 > 默认值；项目级再覆盖；无命名 profile | 密钥与配置分离、默认 keyring 是正确方向；Kiana 应把 `auth.json` 迁 keychain |
| OpenHands | 无单一仓库配置文件；本地 backend 写 `~/.openhands/settings.json`；其余在 Agent Server 后端的 agent/LLM profile | JSON（Pydantic schema + migrations），凭据加密 | 配置绑定当前 backend；切 backend 即换整套；profile 在会话开始锁定，模型可被 agent 主动切 | 「配置绑定 backend」适合远端执行；Kiana 的 profile 也应快照进 Run，避免中途漂移 |
| Aider | 用户 home → git 仓库根 → 当前目录逐层找 `.aider.conf.yml`；`.aider.model.settings.yml`；`.env` | YAML + `.env` + `AIDER_*` 环境变量 | 后加载覆盖先加载；`--config` 时只读指定文件；按模型配置同层覆盖 | 按模型配置文件适合 Kiana 的 per-model 参数；三层顺序简单可预期 |
| Cline | 全局 `~/.cline/`（`CLINE_DIR` 可换）；项目 `.cline/`；兼容 `.clinerules/`、根 `AGENTS.md`、`.agents/skills/` | Markdown（规则/技能/agent）+ JSON（设置/MCP）+ SQLite（会话/cron）+ JS/TS（插件） | 两层协同；规则明确「工作区覆盖全局」，其余顺序未明确（**待确认**） | 目录化规则/技能比 JSON 数组更好维护；Kiana 可让规则、技能、hooks 各有目录 |
| Roo Code | 项目 `.roomodes`、`.roo/rules/`、`.roo/rules-{slug}/`、`.roo/skills/`；全局 `~/.roo/`、`custom_modes.yaml` | YAML/JSON + Markdown | 固定拼接顺序：语言偏好 → 全局 prompts → 模式 prompts → 模式规则目录 → 旧规则 → `.rooignore` → `AGENTS.md` → 通用规则 → `.roorules`；同名 mode 项目完全覆盖全局 | 固定拼接顺序应写成契约并测试；Kiana 的规则顺序目前在代码里，未文档化 |
| Kilo Code | 全局 `~/.config/kilo/kilo.jsonc`；项目 `kilo.jsonc` 或 `.kilo/kilo.jsonc`；`tui.jsonc`；记忆 `~/.local/share/kilo/memory/...`；快照 `~/.local/share/kilo/snapshot/...` | JSONC + Markdown agents/skills/rules | 内置 agents → 全局 → 项目 → `.kilo`/legacy → `KILO_CONFIG_CONTENT`；同名定义合并，用户覆盖内置；项目 MCP 覆盖全局 | 状态/记忆/快照全在仓库外，值得照抄；Kiana 已部分做到，应写进文档 |
| Cursor | 项目 `.cursor/`（rules/agents/skills/hooks/mcp/sandbox/permissions/plugins）；用户 `~/.cursor/`；团队/企业 dashboard | `.mdc` + JSON/Markdown | 规则 Team > Project > User；hooks Enterprise > Team > Project > User；`.cursor/rules` 只认 `.mdc` | 企业/团队层压在项目之上是 Kiana 没有的维度；Kiana 的 Enterprise 层可承担同样语义 |
| Zed | 用户 `~/.config/zed/settings.json`；项目 `.zed/settings.json`；`keymap.json`、`tasks.json` | JSONC | 项目覆盖用户；`agent.profiles` 是轻量命名工具集；`agent.tool_permissions` 支持正则规则 | 命名 profile 不必改层级，可作为 settings 内的一节；Kiana 可先做这个轻量版 |
| Amp | 用户 `~/.config/amp/settings.json`；工作区 `.amp/settings.json`；远程 MCP 定义在云端 scope | JSON | 工作区覆盖用户；MCP 优先级 CLI > 工作区 > 用户 > 技能自带；插件项目 > 系统 > 个人 > 工作区 | 云端 scope 不适合本地优先的 Kiana；本地 MCP 分层可借 |
| dsh（官方） | `$DSH_HOME`（默认 `~/.dsh`）下 `profiles/`、patches、skills；profile 含有序 bundle + 树外插件 + `cordis.patch.yml` | YAML（preset）+ Cordis 配置行；`dsh --profile web --dump-config` | profile 有序 bundle → profile patch → home patch → `--patch` overlay；patch 按 row id 替换整行或插入；Settings 页是配置投影，编辑写回 patch | 借三件事：effective dump、row-id overlay、Settings 投影；不搬「一切皆插件」的运行时 |
| DeepSeek Harness 社区封装（第三方） | **待确认**（仅称安装包 + 本地 Web UI） | **待确认** | **待确认** | 仅作桌面布局参考，不作配置设计依据 |

### 对 Kiana 统一配置模型的启示

1. **不要重造层级。** Kiana 已有 9 层 `ConfigLayerSource`，比上面多数项目更形式化；问题不是层不够，而是用户看不见「哪个值从哪来」。优先做 `config explain --json`（每 key 最终值 + 来源层 + 被覆盖值），并在 CI 用快照锁住；证据：`crates/kiana-config/src/settings/layers.rs`、`agent_session/core_init.rs:191-242` 已算出 origins/fingerprint，只差 CLI。
2. **在层之上加「命名 profile/preset」。** 层回答「在哪定义」，profile 回答「用哪套组合」。参考 Zed `agent.profiles` 的轻量做法与 dsh 的会话级 preset：一个名字绑定模型、工具子集、权限模式、沙箱策略、压缩后端；会话创建时快照，运行中切换写事件。
3. **配置与状态、密钥彻底分离。** Crush、Kilo、Goose 都把运行时状态、快照、记忆、密钥放在配置之外的目录；Kiana 已有 `auth.json`、`trust.json`、`models.json` 等分文件，应保持，并把密钥从 `auth.json` 迁到 OS keychain（`crates/kiana-config/src/auth/storage.rs` 目前只有文件锁）。
4. **受管层严格、用户层宽松，并写进文档。** Gemini 的 system-defaults 与 system settings 分离解决企业下发矛盾；Kiana 已在 `settings/{strict.rs,schema.rs}` 只对 System/Managed/Enterprise 严格。需要补一张用户可见的优先级表与对应测试，避免「为什么我的项目配置没生效」。
5. **策略文件可选独立。** 若企业客户需要策略即代码，可把权限规则从 settings 拆成独立 TOML/JSON，带 tier 基址 + 文件内 priority；但必须保留 Kiana 现有不变量：安全底线先判、deny 全局否决、`AllowAlways` 不能覆盖 `Deny`（`crates/kiana-permissions/src/approval.rs:11`、`policy.rs:767` 的 `session_allow`）。
6. **Settings UI 只做投影，不做第二套真相。** dsh 的表单保存写回 `cordis.patch.yml` 并发 `settings/document-updated`；Kiana 桌面端应对接同一套 `kiana-config`，保存时写回对应层的文件，带 revision 冲突检测，而不是在 GUI 进程里维护一份内存配置。
7. **坚持字节稳定 JSON，不引入 JSONC。** OpenCode/Kilo/Cursor 用 JSONC 换注释，但 Kiana 的落盘与协议 JSON 依赖 `kiana-json` 的数字格式、键序与转义（CLAUDE.md #3）。可以生成 `$schema` 给编辑器补全，不做注释；变量插值只在读取时解析，不把解析后的密钥写回。
8. **插件化配置只借诊断能力。** dsh 的「配置即插件树」与其运行时强绑定，Kiana 是编译期装配，不必照搬；但 row-id overlay 与 `--dump-config` 对排查「插件改了哪一行」很有用，可作为未来插件 manifest 的参考。

## 来源索引

[opencode-server]: https://opencode.ai/docs/server/
[opencode-config]: https://opencode.ai/docs/config/
[opencode-permissions]: https://opencode.ai/docs/permissions/
[opencode-plugins]: https://opencode.ai/docs/plugins/
[opencode-rules]: https://opencode.ai/docs/rules/
[crush]: https://github.com/charmbracelet/crush
[crush-release]: https://github.com/charmbracelet/crush/releases/tag/v0.100.0
[gemini-policy]: https://geminicli.com/docs/reference/policy-engine
[gemini-checkpoint]: https://geminicli.com/docs/cli/checkpointing/
[gemini-sandbox]: https://geminicli.com/docs/cli/sandbox
[gemini-config]: https://geminicli.com/docs/reference/configuration
[gemini-acp]: https://geminicli.com/docs/cli/acp-mode
[qwen-overview]: https://qwenlm.github.io/qwen-code-docs/en/users/overview
[qwen-multi]: https://qwenlm.github.io/qwen-code-docs/en/users/features/multi-agent-coordination/
[qwen-hooks]: https://qwenlm.github.io/qwen-code-docs/en/users/features/hooks/
[qwen-settings]: https://qwenlm.github.io/qwen-code-docs/en/users/configuration/settings/
[qwen-subagents]: https://qwenlm.github.io/qwen-code-docs/en/users/features/sub-agents
[kimi-config]: https://www.kimi.com/code/docs/en/kimi-code-cli/configuration/config-files
[kimi-interaction]: https://www.kimi.com/code/docs/en/kimi-code-cli/guides/interaction
[kimi-agents]: https://moonshotai.github.io/kimi-code/en/customization/agents.html
[goose-recipes]: https://goose-docs.ai/docs/guides/recipes/recipe-reference/
[goose-apps]: https://goose-docs.ai/docs/mcp/apps-mcp
[goose-memory]: https://goose-docs.ai/docs/mcp/memory-mcp
[goose-subagents]: https://goose-docs.ai/docs/guides/context-engineering/subagents/
[goose-extensions]: https://goose-docs.ai/docs/getting-started/using-extensions
[oh-canvas]: https://docs.openhands.dev/openhands/usage/agent-canvas/architecture.md
[oh-workspace]: https://docs.openhands.dev/sdk/arch/workspace.md
[oh-automations]: https://docs.openhands.dev/openhands/usage/agent-canvas/managing-automations.md
[oh-extensions]: https://docs.openhands.dev/openhands/usage/agent-canvas/canvas-extensions.md
[oh-condenser]: https://docs.openhands.dev/sdk/arch/condenser.md
[oh-goals]: https://docs.openhands.dev/sdk/guides/agent-server/conversation-goals.md
[oh-memory]: https://docs.openhands.dev/sdk/guides/persistent-memory
[oh-profiles]: https://docs.openhands.dev/openhands/usage/agent-canvas/agent-profiles.md
[oh-acp]: https://docs.openhands.dev/openhands/usage/agent-canvas/acp-agents.md
[aider-repomap]: https://aider.chat/docs/repomap.html
[aider-modes]: https://aider.chat/docs/usage/modes.html
[aider-git]: https://aider.chat/docs/git.html
[cline-hub]: https://docs.cline.bot/sdk/architecture/hub-spoke
[cline-plan]: https://docs.cline.bot/features/plan-and-act
[cline-checkpoints]: https://docs.cline.bot/features/checkpoints
[cline-focus]: https://docs.cline.net.cn/features/focus-chain
[cline-cli]: https://docs.cline.bot/cline-cli/overview
[roo-modes]: https://roocodeinc.github.io/Roo-Code/features/custom-modes
[roo-rules]: https://roocodeinc.github.io/Roo-Code/features/custom-instructions
[roo-index]: https://roocodeinc.github.io/Roo-Code/features/codebase-indexing
[kilo-config]: https://kilo.ai/docs/customize
[kilo-checkpoints]: https://kilo.ai/docs/features/checkpoints
[kilo-manager]: https://kilo.ai/docs/automate/agent-manager
[kilo-memory]: https://kilo.ai/docs/customize/context/memory
[kilo-agents]: https://kilo.ai/docs/customize/custom-agents
[cursor-window]: https://cursor.com/docs/agent/agents-window
[cursor-rules]: https://cursor.com/docs/context/rules
[cursor-runmodes]: https://cursor.com/docs/agent/security/run-modes
[cursor-plugins]: https://cursor.com/docs/plugins
[cursor-subagents]: https://cursor.com/docs/agent/subagents
[zed-acp]: https://zed.dev/docs/ai/external-agents
[zed-panel]: https://zed.dev/docs/ai/agent-panel
[zed-sandbox]: https://zed.dev/docs/ai/sandboxing
[zed-profiles]: https://zed.dev/docs/ai/agent-profiles
[zed-instructions]: https://zed.dev/docs/ai/instructions
[zed-skills]: https://zed.dev/docs/ai/skills
[amp-threads]: https://ampcode.com/docs/collaborate/thread-sharing
[amp-runners]: https://ampcode.com/docs/cli/runners
[amp-plugins]: https://ampcode.com/docs/customize/plugins
[amp-agentsmd]: https://ampcode.com/docs/customize/agents-md
[amp-skills]: https://ampcode.com/docs/customize/skills
[dsh-desktop]: https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/desktop/README.md
[dsh-arch]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md
[dsh-preset]: https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/preset/agent-preset-registry/README.md
[dsh-team]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/agent-team.md
[dsh-subagent]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/subagent.md
[dsh-plugin-manager]: https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/boot/plugin-manager/README.md
[dsh-market]: https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/boot/plugin-market/README.md
[dsh-rules]: https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/context/agent-instructions/README.md
[dsh-compaction]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/compaction.md
[dsh-checkpoint]: https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/session/session-checkpoint-policy/README.md
[dsh-sandbox]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/sandbox.md
[dsh-permission]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/permission-presets.md
[dsh-goal]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/goal.md
[dsh-schedule]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/schedule.md
[dsh-jobs]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/jobs.md
[dsh-webhook]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/webhook.md
[dsh-acp]: https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/acp/README.md
[dsh-web]: https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/bundle/web-app/README.md
[dsh-liveshare]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/liveshare.md
[dsh-computer]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/computer-use.md
[dsh-skills]: https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/skills.md
[dsh-memory]: https://github.com/deepseek-ai/deepseek-harness/tree/master/packages
