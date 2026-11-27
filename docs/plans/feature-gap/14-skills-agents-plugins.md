# Skills、Subagent 与插件

## 现状

三块拼图的成熟度差异明显。**技能（Skills）**是三者中最完整的：`SkillFrontmatter` → `SkillMetadata` → `SkillDefinition` 的类型链、用户/项目/`.agents/skills`/显式路径四种发现入口、first-wins + realpath 去重、按上下文窗口预算生成的渐进披露索引、模型侧 `skill` 工具、`allowed-tools` 临时权限、`/skill:` 用户展开、`/skill:deactivate` + TTL、激活审计 JSON 都已接通并有调用链（`crates/kiana-resources/src/skills/mod.rs:325 load_skills`、`skills/tool.rs:150 invoke`、`skills/prompt.rs:99 format_skills_for_prompt`、`crates/kiana-session/src/agent_session/commands.rs:18 expand_skill_command`）；但 `context: fork`、`agent`、`hooks`、`model`/`effort` 等高级 frontmatter 字段只解析不生效，命名参数替换文档声称支持而实现没有，且没有任何内置技能。**子代理（Subagent）**次之：Markdown+YAML 定义加载、四个内置代理、`task` 委派工具、独立上下文/工具池/权限/模型、后台执行与至少一次通知、Work/Run 信封与 `RequirePassed` 验收、worktree/cow-clone 隔离、resume 与声明式 stages 均已实现（`crates/kiana-session/src/agent_definition/mod.rs:521 AgentDefinition::load`、`crates/kiana-session/src/subagent/task_tool.rs:245 run_delegation`、`crates/kiana-session/src/subagent/runtime.rs:570 build`），缺的是控制面（send/wait/interrupt）、`/agents` UI、`--agents` CLI，以及一个安全缺口——项目 `.kiana/agents` 的定义加载完全没有项目信任门禁。**插件/包（Plugins & Packages）**以 `package.json#kiana` 四类资源（extensions/skills/prompts/themes）+ rquickjs/oxc JS 扩展运行时 + `kiana install/remove/update/list/config` 为骨架，项目包存储与项目资源已受 `is_project_trusted` 门控（`crates/kiana-resources/src/package/mod.rs:51`、`package/paths.rs:1237`），但清单不支持 agents/hooks/mcpServers 声明，插件的 `agents/` 目录约定没有生产调用点，也没有市场。总体判断：**技能与子代理的"主干"已可用，缺口集中在高级字段的运行时消费、可发现性/管理面、以及插件清单表达力**。

## 功能清单

状态口径：✅完整＝有用户入口且有调用链接通；🟡部分＝已接通但缺关键子能力；⚪stub＝只有类型/解析/测试替身；❌缺失＝无实现。证据为仓库相对路径 + 符号名或行号（`crates/kiana-session/src/agent_session/` 正在被并行重构，行号可能漂移，以符号名为准）。Claude Code / Codex 两列只写可确认的官方行为，无法确认处标"参照细节待确认"。

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 技能：SKILL.md + YAML frontmatter 格式 | 有（.claude/skills） | 参照细节待确认 | ✅完整 | `crates/kiana-resources/src/skills/mod.rs:86 SkillFrontmatter`；`skills/discover.rs:360 load_skill_from_file` | P0 | S | 保持与 Claude Code 字段兼容 |
| 技能：用户级目录 `<agent-dir>/skills` | 有（~/.claude/skills） | 参照细节待确认 | ✅完整 | `skills/mod.rs:325 load_skills`；`crates/kiana-core/src/config.rs:1638 get_agent_dir` | P0 | S | 保持；补 docs |
| 技能：项目级目录 `<cwd>/.kiana/skills` | 有（.claude/skills） | 参照细节待确认 | ✅完整 | `skills/mod.rs:325 load_skills`；`crates/kiana-config/src/settings/mod.rs:1197` | P0 | S | 保持 |
| 技能：跨工具 `.agents/skills`（`~/.agents/skills` 与项目祖先目录） | 无（只用 .claude/skills） | 参照细节待确认 | ✅完整（项目侧受信任门禁） | `crates/kiana-resources/src/package/resolve.rs:941 add_auto_discovered_resources`；`package/discover.rs:400 collect_ancestor_agents_skill_dirs` | P2 | S | 保持并写入文档，作为差异化能力 |
| 技能：显式路径（settings `skills` 数组、`--skill`、包） | 有（插件技能） | 参照细节待确认 | ✅完整 | `crates/kiana-config/src/settings/schema.rs SkillsInput`；`settings/mod.rs:2793 get_skill_paths`；`crates/kiana-coding-agent/src/cli/args.rs:585 --skill` | P1 | S | 统一到 `skills.paths`（见建议） |
| 技能：递归扫描与 ignore 规则（.gitignore/.ignore/.fdignore、跳过 node_modules/隐藏项、跟随符号链接） | 参照细节待确认 | 参照细节待确认 | ✅完整 | `package/discover.rs:287 collect_skill_entries_inner`；`skills/ignore_match.rs NpmIgnore` | P2 | S | 保持；扫描无 visited 集合需注明 |
| 技能：重名冲突 first-wins + realpath 去重 + 冲突诊断 | 参照细节待确认 | 参照细节待确认 | ✅完整 | `skills/mod.rs:325 load_skills`；`crates/kiana-interactive/src/interactive_mode/resources.rs:970` | P1 | S | 保持；把冲突诊断暴露到 `/skills` |
| 技能：`name` 校验（UTF-16 长度、字符集） | 参照细节待确认 | 参照细节待确认 | ✅完整 | `skills/validate.rs:26 MAX_NAME_LENGTH`；`validate.rs:59 validate_name` | P2 | S | 保持；加载失败从 warning 提升为可配置 error |
| 技能：`description` 必填与长度校验 | 有（必填） | 参照细节待确认 | ✅完整 | `skills/validate.rs:31 MAX_DESCRIPTION_LENGTH`；`validate.rs:92 validate_description` | P2 | S | 保持 |
| 技能：description 缺失时取正文首段回退 | 不适用（description 必填） | 参照细节待确认 | ❌缺失 | `skills/discover.rs:394-401`、`skills/discover.rs:420-422`（无 description 一律丢弃） | P1 | S | 无 description 时取正文第一个非空段落，仍无则报诊断 |
| 技能：`user-invocable` | 有 | 参照细节待确认 | ✅完整 | `skills/definition.rs SkillMetadata.user_invocable`；`agent_session/commands.rs:55-64 expand_skill_command` | P2 | S | 保持 |
| 技能：`disable-model-invocation` | 有 | 参照细节待确认 | ✅完整 | `skills/definition.rs:310 skill_visible_for_model_in`；`skills/prompt.rs:152 format_skill_definitions_for_prompt_with_cwd` | P2 | S | 保持 |
| 技能：`allowed-tools` 激活期临时权限（deny 优先、不持久化） | 有 | 参照细节待确认 | ✅完整 | `skills/activation.rs:49 parse_allowed_tools`；`skills/activation.rs:136 SkillActivation`；`skills/tool.rs:150 invoke` | P1 | M | 保持；补权限规则合并的回归测试 |
| 技能：`paths` 可见性过滤（按已触达路径） | 参照细节待确认 | 参照细节待确认 | ✅完整 | `skills/definition.rs:330 paths_match_in`；`agent_session/plan_artifacts.rs:92 record_touched_paths` | P2 | S | 保持 |
| 技能：渐进披露提示词索引与字符预算 | 有 | 参照细节待确认 | ✅完整 | `skills/prompt.rs:25 DEFAULT_SKILL_INDEX_BUDGET_CHARS`；`prompt.rs:34 skill_index_budget_chars`；`prompt.rs:99 format_skills_for_prompt` | P1 | S | 保持；budget 参数化到 settings |
| 技能：`skill` 工具（模型加载正文） | 有 | 参照细节待确认 | ✅完整 | `skills/tool.rs:32 SKILL_TOOL_NAME`；`skills/tool.rs:150 invoke`；`agent_session/plan_artifacts.rs:44 ensure_skill_tool` | P0 | S | 保持 |
| 技能：`<skill_files>` 目录清单（上限 200） | 参照细节待确认 | 参照细节待确认 | ✅完整（仅工具路径） | `skills/definition.rs:368 list_skill_directory`；`skills/definition.rs MAX_SKILL_DIRECTORY_ENTRIES`；`skills/tool.rs:179-188` | P2 | S | 用户 `/skill:` 路径也复用 |
| 技能：用户 `/skill:<name>` 展开 | 有（技能可直接斜杠调用） | 参照细节待确认 | 🟡部分 | `agent_session/commands.rs:18 expand_skill_command`：读盘重建块、丢弃 `activate_user` 的渲染结果、不做参数替换、无 `<skill_files>` | P1 | M | 与 `skill` 工具共用同一 renderer，避免二次读盘 |
| 技能：`/skill:deactivate`、`/skill:off` | 无对应 | 参照细节待确认 | ✅完整 | `agent_session/commands.rs:24-35`；`skills/tool.rs:104 deactivate` | P2 | S | 保持；补 `/skills` 中的状态展示 |
| 技能：激活 TTL 自动过期 | 无对应 | 参照细节待确认 | ✅完整 | `agent_session/plan_artifacts.rs:66 skill_activation_ttl`；`skills/tool.rs set_ttl` | P2 | S | 保持；非法值应报诊断而非静默 |
| 技能：`$ARGUMENTS`、`$1..$N` 位置参数替换 | 有 | 参照细节待确认 | ✅完整（仅工具路径） | `skills/tool.rs:344 substitute_arguments`；`skills/tool.rs:289 validate_and_render_arguments` | P1 | S | 用户路径复用 |
| 技能：命名参数 `${name}`、`$name` | 有（`arguments` 声明） | 参照细节待确认 | ❌缺失（文档声称支持，实现未替换） | `skills/tool.rs:344-350` 只处理 `$ARGUMENTS` 与 `$N`；`skills/tool.rs:289-338` 的文档注释与实现不符 | P1 | S | 实现命名参数，或删除文档声明并加诊断 |
| 技能：`argument-hint` 展示 | 有 | 参照细节待确认 | ⚪stub | `skills/definition.rs SkillMetadata.argument_hint` 解析后无消费者；`crates/kiana-interactive/src/interactive_mode.rs:2602-2612` 补全只有描述 | P2 | S | 补全项与 `/skill:` 帮助展示 hint |
| 技能：`arguments` 必填/未知参数校验 | 有 | 参照细节待确认 | ✅完整 | `skills/tool.rs:289 validate_and_render_arguments`；`skills/definition.rs:66 SkillArgument` | P2 | S | 保持 |
| 技能：`model` / `effort` frontmatter 生效 | 有 | 参照细节待确认 | ⚪stub | 字段解析进 `SkillFrontmatter` 与 `SkillActivation`，无运行期消费者；`crates/kiana-session/src/subagent/work.rs:1230-1253` 仅用于身份哈希 | P2 | M | 激活时覆盖当前 run 的模型/effort，或加载期报"已识别未实现" |
| 技能：`context: fork` 子上下文运行 | 有 | 参照细节待确认 | ⚪stub | `skills/definition.rs:38-62 SkillContext` 只识别 `"fork"`，无 fork 执行路径 | P2 | M | 接入子代理运行时，技能正文作为初始 prompt |
| 技能：`agent` 字段（在指定子代理内运行） | 有 | 参照细节待确认 | ⚪stub | `skills/mod.rs SkillFrontmatter.agent` 解析后无消费者 | P2 | M | 与 `context: fork` 一起实现 |
| 技能：技能级 `hooks` | 有 | 参照细节待确认 | ⚪stub | `skills/mod.rs SkillFrontmatter.hooks` 与 `skills/activation.rs:136-157 SkillActivation.hooks` 均无执行方 | P2 | M | 激活期注册到 `kiana-hooks` 调度，退出即注销 |
| 技能：未知 frontmatter 字段诊断 | 忽略 | 参照细节待确认 | 🟡部分 | `skills/mod.rs:152-176 from_map` 把未知键塞进 `extra: IndexMap`，全仓库无消费者也无诊断 | P2 | S | 加载期按白名单报 warning，列出未识别字段 |
| 技能：激活审计 JSON（稳定键序） | 无对应 | 参照细节待确认 | ✅完整 | `skills/activation.rs:196-204 to_json`；`skills/activation.rs SkillActivationSet` | P2 | S | 保持；接入事件日志导出 |
| 技能：会话结束清空激活 | 无对应 | 参照细节待确认 | ✅完整 | `agent_session/plan_artifacts.rs:159 end_skill_session` | P2 | S | 保持 |
| 技能：`/skills` 列表与详情 | 有（参照细节待确认） | 参照细节待确认 | 🟡部分 | 仅启动/`/reload` 时 `interactive_mode/resources.rs:850-881 show_loaded_resources` 与冲突诊断；`crates/kiana-core/src/slash_commands.rs BUILTIN_SLASH_COMMANDS` 无 skills | P2 | M | 新增 `/skills`：来源、scope、TTL、allowed-tools、冲突 |
| 技能：技能补全 | 有 | 参照细节待确认 | 🟡部分 | `interactive_mode.rs:2602-2612` 仅生成 `skill:<name>` + description，无参数提示、无禁用过滤 | P2 | S | 补 hint 与 `user-invocable` 过滤 |
| 技能：内置技能分发（bundled SKILL.md） | 有（官方技能/插件） | 参照细节待确认 | ❌缺失 | `skills/definition.rs:187-190 is_bundled` 只认 source=builtin 或 `builtin:` 前缀；`find crates -name SKILL.md` 无结果；`crates/kiana-builtin-extensions/src/lib.rs` 四个内置均为扩展 | P1 | M | 用 `builtin:` 技能源打包 3-5 个起步技能（提交、评审、发布流程） |
| 技能：技能安装与市场 | 有（/plugin marketplace） | 参照细节待确认 | ❌缺失 | `package_manager_cli.rs` 只有包级 install/remove；无技能级安装 | P2 | L | 先支持 `kiana install <skill-package>`，市场后置 |
| 技能：技能资源工具面（skills.list/read/installations） | 参照细节待确认 | 参照细节待确认 | ❌缺失 | 全仓库 grep 无对应工具或命令 | P2 | L | 作为扩展或内置工具提供只读 list/read |
| 技能：`enableSkillCommands` 开关 | 有 | 参照细节待确认 | ✅完整 | `crates/kiana-config/src/settings/mod.rs:2871 get_enable_skill_commands` | P2 | S | 保持 |
| 技能：旧 settings 迁移 | 不适用 | 不适用 | ✅完整 | `crates/kiana-config/src/settings/migrations.rs:130-160 migrate_skills` | P2 | S | 保持；新增字段继续走迁移 |
| 子代理：Markdown + YAML 定义格式 | 有（.claude/agents） | 无原生子代理（参照细节待确认） | ✅完整 | `crates/kiana-session/src/agent_definition/mod.rs:250-315 AgentDefinition`；`agent_definition/mod.rs:521 load` | P0 | S | 保持 |
| 子代理：来源与优先级 Builtin < Plugin < User < Project < Policy < Flag | 有（内置+用户+项目+插件） | 参照细节待确认 | 🟡部分 | `agent_definition/mod.rs:48-75 AgentDefinitionSource`；`agent_definition/mod.rs:521 load`；Plugin 源无生产调用 | P1 | M | 接通包内 agents 目录，见下 |
| 子代理：用户/项目/策略目录 | 有（~/.claude/agents、.claude/agents） | 参照细节待确认 | ✅完整 | `agent_definition/mod.rs:469-486 with_default_roots`（`<agent_dir>/agents`、`<cwd>/.kiana/agents`、`/etc/kiana/agents`） | P1 | S | 保持；项目侧加信任门禁 |
| 子代理：项目定义的信任门禁 | 有（项目代理在项目信任后生效） | 参照细节待确认 | ❌缺失（安全缺口） | `agent_definition/mod.rs:469-486 with_default_roots` 无条件加入 `<cwd>/.kiana/agents`；`agent_session/subagent.rs load_subagent_definition` 直接构造 loader，无 `is_project_trusted`；对比 `package/mod.rs:51-52`、`package/paths.rs:1237-1244` | P0 | S | 项目目录仅在项目受信时加入；`/agents` 显示 trust 状态 |
| 子代理：内置代理 general-purpose/explore/plan/reviewer | 有（通用+计划） | 参照细节待确认 | ✅完整 | `agent_definition/mod.rs:1272 REVIEWER_AGENT_NAME`；`agent_definition/mod.rs:1274-1400 builtin_agent_definitions` | P1 | S | 保持；补发布/测试类内置代理 |
| 子代理：`task` 委派工具 | 有（Task tool） | 参照细节待确认 | ✅完整（默认不激活） | `crates/kiana-session/src/subagent/task_tool.rs:30 TASK_TOOL_NAME`；`task_tool.rs:156-210 create_task_tool_definition`（`default_active: Some(false)`） | P0 | S | 保持；`/agents` 中可手动开启 |
| 子代理：独立上下文/工具池/权限/模型 | 有 | 参照细节待确认 | ✅完整 | `crates/kiana-session/src/subagent/runtime.rs:570-620 build`；`agent_session/subagent.rs:29-71 subagent_parent_context` | P0 | M | 保持 |
| 子代理：`acceptance_criteria` 必填 + `RequirePassed` 验收 | 无强制验收 | 参照细节待确认 | ✅完整 | `task_tool.rs:128-151 parse_request`；`task_tool.rs:245-325 run_delegation`（`WorkAcceptancePolicy::RequirePassed`） | P1 | S | 保持；作为差异化 |
| 子代理：后台执行与至少一次通知 + ack | 有（后台任务） | 参照细节待确认 | ✅完整 | `task_tool.rs run_delegation`；`crates/kiana-session/src/continuity.rs:580 take_background_notifications`、`:612 ack_background_notification`；`agent_session/tool_policy.rs:102-192` | P1 | M | 保持 |
| 子代理：shared/worktree/cow-clone 隔离 | 有（worktree） | 参照细节待确认 | ✅完整 | `crates/kiana-session/src/subagent/isolation.rs:76 IsolationMode`；`isolation.rs:409 create_workspace` | P1 | M | 保持；补隔离目录清理回归 |
| 子代理：remote 隔离 | 有（remote 执行） | 参照细节待确认 | ❌缺失 | `agent_definition/mod.rs isolation 解析只接受 shared/worktree/cow-clone，remote 直接拒绝`；`isolation.rs:76` | P2 | L | 明确不做则文档标注，不保留"remote"字样 |
| 子代理：`maxTurns` | 有 | 参照细节待确认 | ✅完整 | `agent_definition/mod.rs:832-856` 解析；`subagent/runtime.rs:690-714 max_turns/record_turn` | P1 | S | 保持 |
| 子代理：`initialPrompt` | 有 | 参照细节待确认 | ✅完整 | `subagent/runtime.rs:791-800 seed_initial_prompt` | P2 | S | 保持 |
| 子代理：`permissionMode` | 有 | 参照细节待确认 | ✅完整 | `agent_session/subagent.rs prepare_subagent`（Headless 审批）；`subagent/runtime.rs build` 的 `ToolPermissionSet::resolve` | P2 | S | 保持 |
| 子代理：`omitClaudeMd` | 有 | 参照细节待确认 | ✅完整 | `subagent/runtime.rs:676-680 omit_claude_md` | P2 | S | 保持 |
| 子代理：resume | 有（resume） | 参照细节待确认 | ✅完整 | `agent_session/subagent.rs prepare_subagent/resume_subagent` | P1 | M | 保持 |
| 子代理：`stages` 声明式流水线 | 无对应 | 参照细节待确认 | ✅完整（prepare/resume 拒绝 stages） | `crates/kiana-session/src/agent_session/work_stages.rs:19 run_staged_work`、`:476 finalize_staged_outcome`、`:673 staged_stage_token_budget` | P2 | L | 保持；文档化"仅前台一次执行"限制 |
| 子代理：预加载技能（preload skills） | 有（skills 字段） | 参照细节待确认 | 🟡部分 | `subagent/runtime.rs:664-674 system_prompt` 只输出 `Preloaded skills:\n- <name>`，不激活、不注入正文/allowed-tools | P1 | M | 复用 `SkillTool::invoke` 结果注入子代理上下文 |
| 子代理：agent `hooks` | 有 | 参照细节待确认 | ⚪stub | `agent_definition/mod.rs:836-837` 原始 JSON 收下后无执行方 | P2 | M | 运行期注册到钩子调度，随子代理结束注销 |
| 子代理：agent `mcpServers` | 有 | 参照细节待确认 | ⚪stub | `agent_definition/mod.rs:1195-1220 parse_mcp_servers`；`subagent/runtime.rs build` 不注入 MCP | P2 | M | 子代理工具池按定义限定 MCP server |
| 子代理：agent `memory` | 有 | 参照细节待确认 | ⚪stub | `agent_definition/mod.rs:140-155 AgentMemoryScope`；无读写路径 | P2 | M | 先实现 user 级记忆文件读写 |
| 子代理：agent `effort` | 有 | 参照细节待确认 | ⚪stub | `agent_definition/mod.rs AgentEffort`；`resolve_subagent_model` 只处理模型 | P2 | S | 与模型一起传给 provider 请求 |
| 子代理：agent `background` | 有 | 参照细节待确认 | ⚪stub | 字段解析后仅进 `subagent/work.rs:1230-1253` 身份哈希；实际后台由 `task.run_in_background` 参数控制 | P2 | S | 定义级默认值落到 `TaskRequest` |
| 子代理：控制面（send_message/followup/wait/interrupt/resume_agent） | 有（SendMessage 等） | 参照细节待确认 | ❌缺失 | 全仓库 grep `send_message`/`wait_agent`/`interrupt` 无委派控制工具；只有 `work_graph` 内部可中断/恢复 | P1 | L | 基于 BackgroundTaskManager 暴露四个工具，复用 work id |
| 子代理：禁止嵌套委派 | 参照细节待确认 | 参照细节待确认 | ✅完整（设计） | `agent_session/subagent.rs:29-71 subagent_parent_context` 过滤 `is_delegation_tool_name`；`task_tool.rs:403-405` | P2 | S | 保持；诊断中说明 |
| 子代理：Work/Run 信封 + DurableWorkStore | 无对应 | 参照细节待确认 | ✅完整 | `task_tool.rs run_delegation`；`continuity.rs:370-420` 构造 `DurableWorkStore` | P1 | M | 保持；作为平台差异化 |
| 子代理：结果详情（taskId/workId/runId/outputPath/acceptance） | 有（任务输出） | 参照细节待确认 | ✅完整 | `task_tool.rs:245-325 run_delegation` 前台/后台 details | P2 | S | 保持 |
| 子代理：`/agents` 管理 UI | 有（/agents） | 无对应 | ❌缺失 | `crates/kiana-core/src/slash_commands.rs BUILTIN_SLASH_COMMANDS` 25 项无 agents；`crates/kiana-session/src/panel_commands.rs:81-111 PANEL_COMMANDS` 无 agents | P1 | M | 新增 `/agents` 列出来源/trust/模型/工具/状态 |
| 子代理：`--agents` CLI 动态定义 | 有（JSON） | 无对应 | ❌缺失 | `crates/kiana-coding-agent/src/cli/args.rs` 无该 flag；`agent_definition/mod.rs:499 add_flag_json` 只有测试调用 | P1 | S | 加 `--agents <json>` 与 `--agent <file>`，复用 add_flag_json |
| 插件：`package.json#kiana` 资源声明 | 有（plugin.json） | 无插件系统（MCP 走 config） | 🟡部分 | `crates/kiana-core/src/kiana_manifest.rs:53-66 KianaManifest` 仅 extensions/skills/prompts/themes | P1 | M | 增加 agents/hooks/mcpServers 三类声明 |
| 插件：包声明 `agents` | 有 | 无 | ❌缺失 | `kiana_manifest.rs:53-66` 无字段；`agent_definition/mod.rs:494 add_plugin_dir` 无生产调用 | P2 | M | 清单加 `agents`，安装时登记目录并在 load 时加入 |
| 插件：包声明 `hooks` | 有 | 无 | ❌缺失 | `kiana_manifest.rs:53-66` 无 hooks；settings 钩子是唯一入口 | P2 | S | 清单加 `hooks`，受包信任门控 |
| 插件：包声明 `mcpServers` | 有 | 有（config.toml） | 🟡部分 | JS 运行时可 `registerMcpServer`（`crates/kiana-extensions/src/loader/mod.rs:8118`），但不回写配置、不参与 `mcp.json` 合并 | P2 | M | 清单声明合并进 MCP 注册表，标注来源包 |
| 插件：包来源 npm:/git:/local | 有（市场/git） | 参照细节待确认 | ✅完整 | `crates/kiana-resources/src/package/parse.rs:187-220 parse_source` | P1 | S | 保持；补版本锁定与完整性校验 |
| 插件：安装/移除/更新/列表/配置 CLI | 有（/plugin） | 参照细节待确认 | ✅完整 | `crates/kiana-coding-agent/src/package_manager_cli.rs:1074-1100`（install/remove/update/list/config） | P1 | M | 保持；补 `kiana package doctor` |
| 插件：自动发现与启用/禁用覆盖（autoload/glob） | 参照细节待确认 | 参照细节待确认 | ✅完整 | `package/resolve.rs:941-1070 add_auto_discovered_resources`；`settings/schema.rs:782-799 PackageSourceObject` | P2 | M | 保持；文档化 `!`/`+`/`-` 覆盖语义 |
| 插件：项目包存储与项目资源信任门禁 | 有（项目信任） | 参照细节待确认 | ✅完整 | `package/mod.rs:51-52`；`package/paths.rs:1237-1244`；`package/resolve.rs:999-1010` | P1 | S | 保持；把同一门禁用于 agents |
| 插件：JS 扩展运行时（rquickjs + oxc） | 无 JS 扩展运行时 | 无 | ✅完整 | `crates/kiana-extensions/`；`crates/kiana-builtin-extensions/src/lib.rs` 四个内置扩展 | P2 | L | 保持；作为差异化 |
| 插件：扩展注册 API（tool/command/shortcut/renderer/MCP） | 无等价 JS API | 无 | ✅完整 | `crates/kiana-extensions/src/loader/mod.rs:7643 registerTool`、`:7704 registerCommand`、`:7804 registerShortcut`、`:8020 registerToolRenderer`、`:8118 registerMcpServer` | P1 | M | 保持；补 API 文档与类型声明 |
| 插件：扩展事件 `kiana.on`（41 个重载折叠） | 有 hooks | 参照细节待确认 | ✅完整 | `crates/kiana-extensions/js/api.js:17-21 on`；`crates/kiana-extensions/src/runner/dispatch.rs:2006-2072` 事件映射 | P1 | M | 保持；补事件列表文档 |
| 插件：扩展工具渲染器 | 参照细节待确认 | 无 | ✅完整 | `kiana-extensions/src/loader/mod.rs:8020 registerToolRenderer` | P2 | M | 保持 |
| 插件：MCP 配置（全局 + 项目 + trust） | 有 | 有（config.toml） | ✅完整 | `crates/kiana-builtin-extensions/src/mcp/config.rs`（`<agent_dir>/mcp.json` 后读 `<cwd>/.kiana/mcp.json`，仅项目受信） | P1 | S | 保持；补 `kiana mcp` 管理命令 |
| 插件：settings hooks（10 个事件） | 有 | 参照细节待确认 | ✅完整 | `crates/kiana-hooks/src/event.rs HookEvent::ALL`（PreToolUse…PostCompact 共 10） | P1 | M | 保持；补 `PermissionDenied` 等新事件的用户文档 |
| 插件：Marketplace | 有（/plugin marketplace） | 无 | ❌缺失 | 全仓库无 marketplace/registry 代码；`package_manager_cli.rs` 只认显式来源 | P2 | L | 先做索引文件（git 仓库）方案，不做服务端 |
| 插件：插件 `agents/` 目录约定 | 有 | 无 | ❌缺失 | `agent_definition/mod.rs:494 add_plugin_dir` 无生产调用；包解析只认四类资源 | P2 | M | 与清单 agents 一起接通 |
| 插件：主题资源 | 有（有限） | 无 | ✅完整 | `crates/kiana-resources/src/loader/mod.rs get_themes`；`--theme/--use-theme/--no-themes` | P2 | S | 保持 |
| 插件：Prompt 模板 | 有（自定义命令） | 有（custom prompts） | ✅完整 | `crates/kiana-resources/src/prompts`；`agent_session/commands.rs:279 expand_prompt_template`；`--prompt-template` | P2 | S | 保持；与 `/skill:` 统一补全 |

## 用户现在怎么配置

### 技能

- **目录约定（零配置）**：用户级 `<agent-dir>/skills`（`agent-dir` 默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖）；项目级 `<cwd>/.kiana/skills`；跨工具 `~/.agents/skills` 与 `<cwd>` 及其祖先的 `.agents/skills`（项目侧需项目受信）。证据：`crates/kiana-resources/src/skills/mod.rs:325 load_skills`、`package/resolve.rs:941 add_auto_discovered_resources`、`crates/kiana-core/src/config.rs:178 ENV_AGENT_DIR`。
- **显式路径**：全局 `<agent-dir>/settings.json` 或项目 `<cwd>/.kiana/settings.json` 的顶层 `skills` 数组；CLI `--skill <path>`（可重复）与 `--no-skills`（`-ns`）。证据：`crates/kiana-config/src/settings/schema.rs SkillsInput`、`settings/mod.rs:2793 get_skill_paths`、`crates/kiana-coding-agent/src/cli/args.rs:585 --skill`、`:615 --no-skills`。
- **开关与 TTL**：顶层 `enableSkillCommands`（布尔）、`skillActivationTtlSeconds`（或旧名 `skillActivationTtl`）；旧的对象形态 `skills: { enableSkillCommands, customDirectories }` 会由 `migrate_skills` 迁移，`customDirectories` 非空时覆盖 `skills` 数组。证据：`settings/mod.rs:2871`、`settings/migrations.rs:130-160`、`agent_session/plan_artifacts.rs:66-81`。
- **技能文件字段**（YAML frontmatter）：`name`、`description`、`user-invocable`、`disable-model-invocation`、`allowed-tools`、`model`、`effort`、`context`、`agent`、`hooks`、`paths`、`arguments`、`argument-hint`；未识别键进 `extra`。证据：`skills/mod.rs:86-176`、`skills/definition.rs:88-157`。
- **包内技能**：`package.json` 的 `kiana.skills` 列表，或 `packages` 设置条目中的 `skills` 开关。证据：`crates/kiana-core/src/kiana_manifest.rs:53-66`、`settings/schema.rs:782-799 PackageSourceObject`。
- **会话内命令**：`/skill:<name> [args]`、`/skill:deactivate <name>`、`/skill:off <name>`；**没有** `/skills`。证据：`agent_session/commands.rs:18-110`、`crates/kiana-core/src/slash_commands.rs BUILTIN_SLASH_COMMANDS`。
- **可发现性**：仅启动或 `/reload` 时由 `show_loaded_resources` 打印技能分组与冲突诊断（`crates/kiana-interactive/src/interactive_mode/resources.rs:850-881`、`:970`）。

### 子代理

- **目录约定（零配置）**：`<agent-dir>/agents`、`<cwd>/.kiana/agents`、`/etc/kiana/agents`；**没有** settings 键、CLI flag 或 UI 入口；`add_plugin_dir`、`add_flag_json` 已有实现但无生产调用。证据：`crates/kiana-session/src/agent_definition/mod.rs:469-499 with_default_roots/add_root/add_plugin_dir/add_flag_json`、`crates/kiana-session/src/agent_session/subagent.rs load_subagent_definition`。
- **定义格式**：Markdown 正文 + YAML frontmatter，字段 `name`、`description`、`tools`、`model`、`effort`、`permissionMode`、`maxTurns`、`skills`、`mcpServers`、`hooks`、`memory`、`background`、`isolation`、`initialPrompt`、`omitClaudeMd`、`stages`。证据：`agent_definition/mod.rs:21-30`（字段表）、`:832-856`（解析）、`:1195-1220 parse_mcp_servers`。
- **内置代理**：`general-purpose`、`explore`、`plan`、`reviewer`（reviewer 只读工具且 `omitClaudeMd: true`）。证据：`agent_definition/mod.rs:1274-1400 builtin_agent_definitions`。
- **委派参数**：`task` 工具要求 `description`、`prompt`、`acceptance_criteria`，可选 `subagent_type`、`run_in_background`；工具默认不激活。证据：`crates/kiana-session/src/subagent/task_tool.rs:34-44 TaskRequest`、`:156-210`。
- **后台/持久化**：settings 的 `continuity` 对象（`enabled`、`dir`、`background`、`work`、`acceptance`、`max_execution_attempts` 等）与环境变量 `KIANA_CONTINUITY*`。证据：`crates/kiana-session/src/continuity.rs:69-84 ContinuityOptions`、`:109 from_env`、`:215-250 from_settings`。
- **没有** `/agents`、`--agents`，也没有运行中代理的 send/wait/interrupt 命令。

### 插件与扩展

- **包清单**：`package.json#kiana` 目前只认 `extensions`、`skills`、`prompts`、`themes` 四类；**不接受** `agents`、`hooks`、`mcpServers`。证据：`crates/kiana-core/src/kiana_manifest.rs:53-66`。
- **包来源与安装**：`npm:`、`git:`、本地路径；`kiana install/remove/update/list/config`，`update` 支持 `--self/--extensions/--models/--all/--extension/--force`，`config -l` 列出。证据：`package/parse.rs:187-220`、`crates/kiana-coding-agent/src/package_manager_cli.rs:1074-1100`。
- **设置入口**：settings 的 `packages`（字符串或对象 `{ source, autoload, extensions, skills, prompts, themes }`）；项目包存储需项目受信（`/trust`）。证据：`settings/schema.rs:782-799`、`package/mod.rs:51-52`、`package/paths.rs:1237-1244`。
- **JS 扩展**：`kiana.registerTool/registerCommand/registerShortcut/registerToolRenderer/registerMcpServer/unregisterMcpServer` 与 `kiana.on(event, handler)`；CLI `--extension/-e`、`--no-extensions/-ne`。证据：`kiana-extensions/src/loader/mod.rs:7643-8135`、`kiana-extensions/js/api.js`、`cli/args.rs:576-583`。
- **MCP**：`<agent-dir>/mcp.json`，项目受信时再读 `<cwd>/.kiana/mcp.json` 合并；`--no-mcp` 关闭。证据：`crates/kiana-builtin-extensions/src/mcp/config.rs`、`cli/args.rs --no-mcp`。
- **Hooks**：settings 中的钩子配置，10 个事件（PreToolUse、PostToolUse、PostToolUseFailure、PermissionDenied、UserPromptSubmit、SessionStart、SessionEnd、Stop、PreCompact、PostCompact）。证据：`crates/kiana-hooks/src/event.rs HookEvent::ALL`。

### 当前问题

1. **入口分散**：技能有目录约定、`skills` 数组、`--skill`、包清单、`.agents/skills`、扩展 `skills_override` 六类入口；子代理只有三个硬编码目录，`add_plugin_dir`/`add_flag_json` 是"有代码无入口"；包/扩展/Hook/MCP 各有一套配置，用户无法在一处回答"我现在加载了什么、来自哪里、为什么没生效"。
2. **命名不一致**：`skills` 同时是"路径数组"和"设置对象"；`enableSkillCommands` 在顶层但旧版嵌在 `skills` 内；TTL 有 `skillActivationTtlSeconds` 与 `skillActivationTtl` 两个名字；`customDirectories` 已废弃却仍参与迁移覆盖；agent frontmatter 的 `memory`/`isolation` 取值集合与文档不同步。
3. **缺校验**：技能名/描述只产生 warning（`skills/validate.rs:92-108`），未知 frontmatter 字段静默进 `extra`（`skills/mod.rs:152-176`），`argument-hint` 解析后无人消费，TTL 非法值静默当作不过期（`plan_artifacts.rs:79`）；agent 的 `hooks`/`mcpServers` 原样收 JSON 不校验（`agent_definition/mod.rs:836-837`、`:1195-1220`），`isolation` 拒绝 remote 但不给用户可读解释；最严重的是项目 `.kiana/agents` 未做信任门禁（`with_default_roots` 无 `is_project_trusted`）。
4. **无文档、无发现性**：没有 `/skills`、`/agents`、`--agents`；唯一的资源清单只在启动/`/reload` 打印；`SKILL_TOOL_DESCRIPTION` 声称技能可以"install hooks, or select a model/effort"，但这两项均未实现（`skills/tool.rs:354`），属于对模型的错误承诺。

## 建议的配置形态

原则：**不引入新配置系统**，在现有 `settings.json`、`package.json#kiana`、SKILL.md/agent frontmatter 上做增量收敛；保留旧键读取并继续走 `migrate_skills` 式的版本化迁移。

### 1. 技能配置收敛为一个 `skills` 对象块

```json
{
  "skills": {
    "paths": ["./skills", "~/shared/skills"],
    "enableCommands": true,
    "activationTtlSeconds": 600
  }
}
```

- `skills` 数组形态继续接受（等价于 `paths`），对象形态新增 `paths`；`enableSkillCommands`、`skillActivationTtlSeconds` 作为顶层兼容别名保留一个版本，读取优先级：新对象 > 顶层 > 旧嵌套。
- 写入统一走对象形态，`migrate_skills` 增加下一版本迁移即可，不新建文件。
- 未知键在加载时报警告并列出，不再静默。

### 2. 新增与 `skills` 对称的 `agents` 顶层键

```json
{
  "agents": {
    "paths": ["./agents", "~/shared/agents"],
    "enabled": ["reviewer", "release-checker"],
    "disabled": ["explore"]
  }
}
```

- `paths` 是用户显式声明的目录（视为已受信）；**项目 `.kiana/agents` 只在项目受信时加载**，与 `package/mod.rs:51-52`、`package/resolve.rs:999-1010` 使用同一 `is_project_trusted` 判定。
- `enabled`/`disabled` 控制模型可见的代理集合，对应 `default_active` 与 `AgentDefinition` 合并结果；不引入第二套优先级。
- `kiana --agents '<json>'` 与重复的 `--agent <file>` 直接复用现有 `add_flag_json`/`add_root`（`agent_definition/mod.rs:488-499`），让"临时定义一个代理"不需要落盘。

### 3. 包清单扩展同一 `#kiana` 键

```json
{
  "name": "acme-kiana-pack",
  "kiana": {
    "extensions": ["extensions/index.js"],
    "skills": ["skills/"],
    "prompts": ["prompts/"],
    "themes": ["themes/"],
    "agents": ["agents/"],
    "mcpServers": {
      "acme": { "command": "acme-mcp", "args": ["--stdio"] }
    },
    "hooks": {
      "PreToolUse": [{ "matcher": "bash", "command": "acme-guard" }]
    }
  }
}
```

- `agents` 目录由安装器登记，`AgentDefinitionLoader::load` 加入 Plugin 源；`mcpServers` 合并进 MCP 注册表并标注来源包；`hooks` 受包信任门控，安装时校验命令存在。
- 三类新资源都不改变现有四类的语义，老包无字段即不加载。

### 4. 命令与诊断面复用现有 UI 入口

- `/skills`：列表（来源、scope、user-invocable、disable-model-invocation、allowed-tools、TTL、冲突），数据直接来自 `SkillsResult.diagnostics` 与 `SkillActivationSet`。
- `/agents`：列表（来源 Builtin/User/Project/Policy/Plugin/Flag、trust 状态、模型、工具、stages、最近一次运行状态），未受信项目显示"未加载"而不是静默忽略。
- `/skills`、`/agents` 加入 `BUILTIN_SLASH_COMMANDS`（`crates/kiana-core/src/slash_commands.rs`），`/tasks`、`/work` 继续作为运行面。
- 启动资源清单保留，但改为与 `/skills`、`/agents` 同一渲染函数，避免两套输出。

### 5. 字段生效策略：接通或明确报错

- 已解析未生效的字段（技能的 `context`/`agent`/`hooks`/`model`/`effort`，代理的 `hooks`/`mcpServers`/`memory`/`effort`/`background`）二选一：**接线到现有运行时**（技能 fork 复用子代理运行时；技能 hooks 复用 `kiana-hooks` 调度；代理 mcpServers 复用 MCP 注册表），或在加载诊断中输出"字段已识别、当前版本未实现"，禁止静默。
- `SKILL_TOOL_DESCRIPTION` 与实现对齐；命名参数 `${name}`/`$name` 要么实现，要么从注释和文档删除（`skills/tool.rs:289-350`）。
- 用户 `/skill:` 路径与 `skill` 工具共用同一渲染函数，统一参数替换、`<skill_files>` 与 activation 结果。

### 6. 迁移与文档

- 新增字段一律伴随 settings 迁移版本与测试；旧键（`customDirectories`、`skillActivationTtl`、`skills` 数组）至少保留一个版本，读取时归一化。
- 在 `docs/` 增加一页"技能与代理配置"，内容以本报告的入口表为准；CLI `kiana package list` 与 `/skills`、`/agents` 输出同一份事实。

## Kiana 独有能力

- **Work/Run 信封 + 强制验收**：`task` 委派创建真实 Work/Run，`WorkAcceptancePolicy::RequirePassed` 让"完成"必须过验收标准，结果带 `workId`/`runId`/`acceptance`（`crates/kiana-session/src/subagent/task_tool.rs:245-325 run_delegation`）。
- **持久化 Work 存储 + 至少一次后台通知 + ack**：`DurableWorkStore` 与 `take_background_notifications`/`ack_background_notification` 保证跨进程不丢完成事件（`continuity.rs:370-420`、`:580-645`；`agent_session/tool_policy.rs:102-192`）。
- **cow-clone 隔离**：除 shared/worktree 外提供写时复制工作区（`crates/kiana-session/src/subagent/isolation.rs:76 IsolationMode`、`:409 create_workspace`）。
- **声明式 stages 流水线**：agent 定义里声明阶段、逐阶段 token 预算与 deadline（`agent_session/work_stages.rs:19 run_staged_work`、`:673 staged_stage_token_budget`、`:694 stage_deadline_won`）。
- **rquickjs + oxc 的 JS 扩展运行时**：可注册工具/命令/快捷键/渲染器/MCP server，并有 41 个重载折叠的事件面（`crates/kiana-extensions/src/loader/mod.rs:7643-8135`、`kiana-extensions/js/api.js`、`runner/dispatch.rs:2006-2072`）。
- **技能 `allowed-tools` 与权限系统融合 + 可审计激活**：激活只在存活期合并 allow-only 规则、deny 优先、不落盘，并输出稳定 JSON 审计（`crates/kiana-resources/src/skills/activation.rs:49`、`:136-204`）。
- **技能激活 TTL 与用户显式停用**：`/skill:deactivate`、`/skill:off` 与 `skillActivationTtlSeconds`（`agent_session/commands.rs:24-35`、`skills/tool.rs:104`、`plan_artifacts.rs:66-81`）。
- **跨工具技能目录互操作**：原生读取 `~/.agents/skills` 与项目祖先 `.agents/skills`（`package/resolve.rs:941`、`package/discover.rs:400 collect_ancestor_agents_skill_dirs`）。
- **包自动发现 + `!`/`+`/`-` 启用覆盖 + 项目信任门禁**：`add_auto_discovered_resources` 的顺序即优先级，项目侧统一受 `is_project_trusted` 门控（`package/resolve.rs:941-1070`、`package/mod.rs:51-52`）。
- **运行面板**：`/permissions`、`/tasks`、`/work`、`/restore` 把权限、后台任务、Work 生命周期、回滚暴露为会话内命令（`crates/kiana-session/src/panel_commands.rs:81-111`）。
