# 记忆与项目指令

## 现状

Kiana 目前有两条互不相关的链路。项目指令由 `kiana-resources` 的 `context_files` 负责：从 `<agentDir>` 与 cwd 的每一级祖先目录按固定候选顺序（`AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md`、`CLAUDE.MD`）各取一个文件，经 worktree 影子去重后拼成 system prompt 的 `project_context` 段（`crates/kiana-resources/src/loader/context_files.rs:43-213`、`crates/kiana-resources/src/system_prompt.rs:152-161/420-424`）；发现链路完整，但没有大小上限、`@` 引用展开、子目录按需加载、附加目录加载、排除列表和托管指令，AGENTS/CLAUDE 也不受项目信任门控。持久记忆由 `kiana-memory` 实现：MEMORY.md 索引（200 行/25 KB）、topics、召回注入、抽取状态机、权限门控的 `memory` 工具、审计与墓碑都已落地，43 个集成测试覆盖（`crates/kiana-memory/tests/`）。但生产配置入口只有两个环境变量，`/memory`、`/init`、`/context` 都没有。最关键的缺口有三个：后台自动抽取在权限层开启时对 `<cwd>/.kiana/memory` 的写入必然被“受保护目录每次 Ask”拒绝，而后台没有 UI 可批准，等于不可用；记忆没有任何 settings/CLI 入口；子 agent 的 `omitClaudeMd` 与 `memory` frontmatter 只解析、不使用。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 指令：全局用户指令文件 | `~/.claude/CLAUDE.md`（user 作用域），启动时加载 | `$CODEX_HOME/AGENTS.override.md` 优先，否则 `AGENTS.md`，只取第一个非空文件 | ✅ 完整：先加载 `<agentDir>` 候选文件 | `crates/kiana-resources/src/loader/context_files.rs:155`（`load_project_context_files`）；`crates/kiana-core/src/config.rs:1638`（`get_agent_dir`，默认 `~/.kiana/agent`，`KIANA_CODING_AGENT_DIR` 可改） | P2 | S | 保持；文档写清全局文件位置随 agentDir 变化 |
| 指令：项目祖先链逐目录加载 | 从 cwd 递归到 `/`，每级读 CLAUDE.md/CLAUDE.local.md | 从项目根（默认 git 根，可用 `project_root_markers`）到 cwd，每目录最多一个文件，root→cwd 拼接 | ✅ 完整：全局 → 根祖先 → cwd，最近的最后 | `context_files.rs:155-213`（循环到 `dirname == current`）；`crates/kiana-resources/src/loader/mod.rs:1275-1287`（reload 第 24 步） | P1 | S | 补可选 `projectRootMarkers` 边界与总预算（见下两行） |
| 指令：同目录候选与 override 文件名 | `CLAUDE.md` 与 `CLAUDE.local.md`（后者为本地个人文件） | `AGENTS.override.md` > `AGENTS.md` > `project_doc_fallback_filenames` | ✅ 完整：5 个候选，只取第一个可读 | `context_files.rs:43-51`（`CONTEXT_FILE_CANDIDATES`）、`:65-107`（`load_context_file_from_dir`） | P2 | S | 候选列表改为 `instructions.files` 配置项 |
| 指令：worktree 影子文件去重 | 未记载 | 未记载 | ✅ 完整（独有）：linked worktree 根有同名文件时跳过主仓库根的同名文件 | `context_files.rs:116-153`（`find_shadowed_context_file`） | P2 | S | 保持；补 bare/submodule 回归测试 |
| 指令：注入渲染与转义 | 作为系统提示之后的 user message 投递，不拼 XML 结构 | 拼接进 instructions（模型指令通道） | 🟡 部分：作为 system prompt `project_context` 段；内容原样拼入，不做 XML 转义 | `system_prompt.rs:149-161`（注释明示不转义，含 `</project_instructions>` 会破坏结构）、`:420-424`（插入 section） | P1 | S | 至少对 `</project_instructions>` 做无害化；或改为独立 user message 投递（对齐 Claude Code，缓存与注入安全更好） |
| 指令：单文件与总预算上限 | 单文件超过 4 MiB 跳过并告警 | `project_doc_max_bytes` 默认 32 KiB，累计到上限停止 | ❌ 缺失：全量 `fs::read`，无任何大小检查 | `context_files.rs:65-107`；`loader/mod.rs:385` 只有 `no_context_files` 开关 | P1 | S | 增加 `instructions.maxFileBytes`（默认 4 MiB，超限跳过并告警）与 `maxTotalBytes`（默认 128 KiB，截断+告警） |
| 指令：`@import` 引用展开 | `@path` 最多 4 跳，跳过行内代码与围栏，跨目录外部导入需批准 | 未记载（参照细节待确认） | ❌ 缺失：读取原文，无引用解析 | `context_files.rs:65-107` 返回 `strip_bom` 后原文；`crates/kiana-resources/src`、`crates/kiana-session/src` 无 import 处理 | P1 | M | loader 内递归展开：深度 4、跳过 code span/fence、跨工作区导入要求 trust |
| 指令：子目录按需加载 | 读取/写入/编辑某子目录文件后加载该目录的 CLAUDE.md | 不加载（仅 root→cwd） | ❌ 缺失：只在会话构造/`/reload` 时加载祖先链 | `loader/mod.rs:1275-1287`；`crates/kiana-session/src/agent_session/run.rs:203`（`pending_next_turn_messages` 机制已存在但无指令触发） | P1 | M | 读/写/编辑工具成功后沿目标目录向上找未加载的 AGENTS/CLAUDE，去重后作为下一轮 user message |
| 指令：附加目录加载（`--add-dir`） | `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1` 时加载附加目录的 CLAUDE.md | 未记载 | ❌ 缺失：`--add-dir` 只加可写权限根，不加指令 | `crates/kiana-coding-agent/src/app.rs:2415`（`add_permission_directories`）；`crates/kiana-coding-agent/src/cli/args.rs:201/537-543/782` | P2 | S | 增加 `instructions.additionalDirectories` 或同名环境变量，复用 `--add-dir` 列表 |
| 指令：排除列表 | `claudeMdExcludes` 支持 glob | 只有 fallback 文件名，无排除 | ❌ 缺失：选项只有 `no_context_files` 与 `agents_files_override` | `loader/mod.rs:385`、`:405`（`DefaultResourceLoaderOptions`） | P2 | S | 增加 `instructions.exclude` glob，在发现结果上过滤；嵌入方仍可用 `agents_files_override` 兜底 |
| 指令：项目信任门控 | 项目配置由 trust 对话框决定是否启用 | 无 trust 概念（用 approval/sandbox 模型） | 🟡 部分：项目 `.kiana/SYSTEM.md`、`APPEND_SYSTEM.md` 需 `is_project_trusted()`；AGENTS/CLAUDE 不检查信任 | `loader/mod.rs:1948-1984`（`discover_system_prompt_file`、`discover_append_system_prompt_file`）；`context_files.rs:155` 无信任参数 | P2 | S | 明确策略：不受信仓库标记来源或按 `instructions.requireTrust` 跳过；避免两套规则 |
| 指令：托管/管理员指令文件 | 管理路径 `/etc/claude-code/CLAUDE.md`（macOS/Windows 各有路径） | `requirements.toml` 只支持 `allow_managed_hooks_only`，指令无托管路径（参照细节待确认） | ❌ 缺失：`ManagedPolicy` 无指令字段 | `crates/kiana-config/src/settings/layers.rs:956-973`（`ManagedPolicy`）、`:154-195`（策略层标准路径） | P2 | M | `ManagedPolicy.instructionsFile` 与 `instructionFileMode: claude-md-or-agents-md / managed-only`，在 `project_context` 前注入 |
| 指令：子 agent 继承与 `omitClaudeMd` | 子 agent 默认继承项目 CLAUDE.md；frontmatter 有 `memory: user/project/local`（`omitClaudeMd` 参照细节待确认） | 未记载 | 🟡 部分：`omitClaudeMd` 已解析，内置 explore/plan/reviewer 设为 true，但子 agent prompt 根本不含父指令 | `crates/kiana-session/src/agent_definition/mod.rs:296/862-863`、`:1330/1362/1394`（三个内置定义设 true）；`crates/kiana-session/src/subagent/runtime.rs:663-676`（只拼 definition.prompt）、`:678-680`（`omit_claude_md()` 无调用者） | P1 | M | 子 agent prompt 构建时注入父级 project_context（按 omit 过滤、去重），并接 `definition.memory` |
| 记忆：持久存储与索引 | `~/.claude/projects/<project>/memory/MEMORY.md`，自动加载前 200 行/25 KB | `features.memories`（默认关）+ `memories.*`；自动抽取与整合 | ✅ 完整：MEMORY.md 严格格式 v1 + 200 行/25 KB/200 字符/2 MB 正文等硬上限 | `crates/kiana-memory/src/index.rs:1-31`（格式与上限）、`:143`（`render_index`）、`:223-245`（版本校验）；`crates/kiana-memory/src/config.rs:26-60`；`crates/kiana-memory/src/store.rs:377`（`load_snapshot`） | P1 | S | 保持；补“开启→写入→重启→召回”端到端验收 |
| 记忆：召回注入 | MEMORY.md 索引进入上下文，主题文件按需读取 | 自动注入（细节参照细节待确认） | ✅ 完整：每轮最多一次 `<memory-context>` user 消息，带“非用户输入”系统提示与 token 预算 | `crates/kiana-session/src/memory_wiring.rs:896-908`（`system_prompt_index`）；`run.rs:355-373`（召回与 `pending_memory_contexts`）、`:468`（清理）；`crates/kiana-memory/src/recall.rs:28-32/402-411` | P1 | S | 召回预算/开关进 settings；`/context` 显示本次召回用量 |
| 记忆：写入工具 | 模型用 Write/Edit 直接改 memory 文件；`#` 快捷记忆参照细节待确认 | 无工具，自动生成（参照细节待确认） | ✅ 完整：`memory` 工具支持 add/replace/remove/patch/forget/list/batch，project/user 两个 target | `memory_wiring.rs:1312-1349`（`memory_tool_definition`）；`crates/kiana-session/src/agent_session/core_init.rs:219-247`（注入 `custom_tools`） | P1 | S | 工具描述补充 scope 与审批语义；与 `/memory` 共享同一实现 |
| 记忆：写入审批体验 | 首次写 memory 目录需批准，会话内可不再询问 | 无逐次批准（自动记忆） | 🟡 部分：交互式弹权限卡；`AllowAlways` 被忽略（`always_scopes` 为空），且 `.kiana` 受保护路径每次 Ask | `memory_wiring.rs:1228-1300`（`SessionMemoryGate`）、`:1604-1655`（`approve_if_needed`，`always_scopes: Vec::new()`）；`crates/kiana-permissions/src/policy.rs:1233-1247`（受保护子目录每次 Ask） | P1 | S | 让 `AllowAlways` 落到会话批准集合；或 `memory.writes.rememberApproval`；为 memory 工具开受保护目录的窄例外 |
| 记忆：后台自动抽取可用性 | 自动记忆提取在后台写入，无需逐次批准 | `features.memories` 默认关，开启后 `memories.generate_memories` 默认 true | ❌ 缺失（代码在，生产必失败）：抽取/整理写 `<cwd>/.kiana/memory` → 受保护 Ask → 同步 gate 无 UI → `PermissionDenied` | `memory_wiring.rs:1160-1185`（抽取使用 `project.service`）；`crates/kiana-memory/src/extract.rs:943`（`apply(..., WriteSource::Extraction)`）、`:972`（`write_summary`）；`memory_wiring.rs:1285-1300`（Ask 直接转 `PermissionDenied`）；`policy.rs:1233-1247` | P0 | M | 抽取与整理使用独立 `TrustedGate`（或 `memory.writes.autoApproveSources:["extraction"]`）；补“权限开启 + autoExtract”集成测试，防止再次静默失效 |
| 记忆：配置入口（settings/CLI） | settings + `/memory` + env | `features.memories` + `memories.*`（config.toml） | 🟡 部分：只有 `KIANA_MEMORY`/`KIANA_MEMORY_AUTO_EXTRACT`；settings 无 memory 键，CLI 无 `--memory` | `memory_wiring.rs:77-107`（`from_env`、`env_truthy`）；`crates/kiana-session/src/sdk.rs:813`（`memory: None`）；`core_init.rs:32`（回退 env） | P0 | S | 增加 `memory` settings 段（先例：`continuity` 走 `raw("continuity")`，`crates/kiana-config/src/settings/schema.rs:240`）与 `--memory/--no-memory`；env 保留为兼容覆盖 |
| 记忆：`/memory` 命令 | `/memory` 查看/编辑/打开记忆文件 | 参照细节待确认 | ❌ 缺失：交互命令表无 memory | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:889-1160`（命令 dispatch 全集）；全 crate 仅 `session.rs:151` 出现 "In-memory" | P0 | M | `/memory list/show/edit/enable/disable/rebuild/audit`，edit 用 `$EDITOR` 并保留严格格式 |
| 记忆：`/init` 生成项目指令 | `/init` 生成 CLAUDE.md | `/init`（参照细节待确认） | ❌ 缺失：无 AGENTS.md/CLAUDE.md 生成器 | `commands/mod.rs:889-1160` 无 init；`crates/kiana-resources/src` 只有读取，无生成 | P1 | S | 扫描构建/测试/目录结构，生成 AGENTS.md 草稿，走 Write 审批 |
| 记忆：`/context` 与占用可见性 | `/context all` 显示 memory 文件与 token 占用 | 参照细节待确认 | 🟡 部分：资源面板只列 system prompt 来源与 agents 文件，无 token/大小；无 context 命令 | `crates/kiana-interactive/src/interactive_mode/resources.rs:780-830`；`commands/mod.rs:889-1160` 无 context | P2 | M | 汇总 system prompt 各段、指令文件、记忆索引、本次召回与 token 估计 |
| 记忆：`#` 快捷记忆 | 现行官方文档未记载（参照细节待确认；参考实现有 remember 提示） | 参照细节待确认 | ❌ 缺失：`#` 是编辑器补全触发符，但没有记忆语义 | `crates/kiana-tui/src/components/editor/mod.rs:602`（`DEFAULT_AUTOCOMPLETE_TRIGGER_CHARACTERS` 含 `#`）；`crates/kiana-tui/src/autocomplete.rs:656-690`（只解析 `@"`、`"`、`@`） | P2 | M | `# text` 生成 feedback 类型记忆草稿，复用同一审批与脱敏 |
| 记忆：整理摘要文件 | 无独立摘要文件（参照细节待确认） | `memories.consolidation_model` 等 | 🟡 部分：`memory_summary.md` 只写不读，是死文件 | `crates/kiana-memory/src/store.rs:538-547`（`write_summary` 唯一写入）；全仓无 reader（仅 `config.rs:232` 路径定义） | P2 | S | 召回或 system prompt 读取摘要；否则删除该文件与写入，避免误导 |
| 记忆：TOCTOU 安全写 | 未记载 | 未记载 | ⚪ stub：`stage_replace`/`approve` 的字节 pin 只被测试调用，生产走“先卡后写” | `crates/kiana-memory/src/service.rs:305-368`（`stage_replace`）、`:357-410`（`approve`）；仅 `tests/governance.rs` 调用；生产路径 `memory_wiring.rs:1592-1600`（`write_authorization → approve_if_needed → apply`） | P2 | M | 交互审批改为 stage→pin→approve→commit，防审批后 intent 内容再变 |
| 记忆：审计可观测 | 无 | 无 | 🟡 部分：audit.jsonl 写入与读取函数齐全，但 `audit()` 是死代码，无 UI/CLI | `service.rs:43`（版本）、`:459/:479/:521`（写）、`:812`（`read_audit`）；`memory_wiring.rs:1084`（`#[allow(dead_code)]`） | P1 | S | `/memory audit` 或 debug 面板；支持导出 JSONL 与按 scope 过滤 |
| 记忆：local 作用域 | subagent frontmatter `memory: user/project/local` | 未记载 | 🟡 部分：`AgentMemoryScope` 有 `Local`，但记忆引擎只有 User/Project | `agent_definition/mod.rs:140-165`；`crates/kiana-memory/src/config.rs:68-73`（`MemoryScope` 只有 User/Project）；`definition.memory` 无消费者 | P2 | S | 增加 `<cwd>/.kiana/memory.local` scope，或明确文档拒绝并删掉该枚举值 |
| 记忆：目录可配置 | `CLAUDE_CONFIG_DIR` 改变配置目录 | `CODEX_HOME` 改变 home | 🟡 部分：`root`/`user_root` 仅 SDK 测试用；默认目录硬编码 | `memory_wiring.rs:61-74`（`MemoryWiringOptions.root/user_root`）；`crates/kiana-memory/src/config.rs:246-259`（`user_at`=`home/.kiana/memory`，`project_at`=`cwd/.kiana/memory`） | P1 | S | `memory.root`/`memory.userRoot` settings 与 `--memory-dir` |
| 记忆：重建与自愈入口 | 手工编辑 MEMORY.md + `/memory` | 参照细节待确认 | 🟡 部分：`rebuild_index` 存在，无外部入口；启动不做格式自愈 | `service.rs:411-432`（`rebuild_index`）；`store.rs:865-893`（损坏→`CorruptIndex`/`UnsupportedFormat`，只给备份路径） | P2 | S | `/memory rebuild`；启动时校验 `kiana-memory-format` 版本，损坏则备份后重建索引 |
| 记忆：手工编辑容错 | MEMORY.md 是自由 Markdown，可手写 | 未知（参照细节待确认） | 🟡 部分：MEMORY.md 是严格机器格式，任何额外行都判损坏，整个 scope 加载失败 | `index.rs:1-25`（“解析是严格的……任何内容都视为文件损坏”）；`store.rs:865-893` | P2 | S | 增加“用户备注区”或宽松解析模式；`/memory edit` 校验并提示格式 |
| 记忆：`/reload` 覆盖范围 | 新会话重载（无 reload 命令） | 重启进程 | 🟡 部分：重载 keybindings/extensions/skills/prompts/themes/context files，不含记忆快照 | `crates/kiana-interactive/src/interactive_mode/reload.rs:85-175` | P2 | S | reload 时调用 `after_compaction` 刷新记忆快照并重建 system prompt diff |
| 记忆：无头模式写入 | print 模式可写文件（普通文件权限） | exec 可自动记忆 | ❌ 缺失（fail-closed）：无 UI 时记忆写入一律 `PermissionDenied` | `memory_wiring.rs:1226-1227`（注释明示 RPC/print 无 UI fail-closed）、`:1649-1652`（返回 None 即失败） | P2 | M | `memory.writes.autoApprove` 或 permission 白名单；需放开 memory 工具对 `.kiana` 的硬 Ask 例外 |

## 用户现在怎么配置

### 项目指令

| 入口 | 位置/写法 | 说明 |
| --- | --- | --- |
| 全局指令 | `<agentDir>/AGENTS.override.md`、`<agentDir>/AGENTS.md`、`<agentDir>/AGENTS.MD`、`<agentDir>/CLAUDE.md`、`<agentDir>/CLAUDE.MD` | `<agentDir>` 默认 `~/.kiana/agent`，由 `KIANA_CODING_AGENT_DIR` 覆盖（`crates/kiana-core/src/config.rs:1638`）。同目录只取第一个可读候选 |
| 项目指令 | `<cwd>/` 与每一级父目录的同名候选文件 | 顺序为全局 → 根祖先 → … → cwd；一直走到文件系统根，不截断到 git 根（`context_files.rs:155-213`） |
| 关闭指令加载 | `kiana --no-context-files` 或 `-nc` | 帮助文案：Disable AGENTS.md and CLAUDE.md discovery and loading（`crates/kiana-coding-agent/src/cli/args.rs:621-622/794`）；SDK 对应 `DefaultResourceLoaderOptions.no_context_files` |
| 项目级系统提示 | `<cwd>/.kiana/SYSTEM.md`、`<cwd>/.kiana/APPEND_SYSTEM.md` | 仅项目受信任时生效，否则退回 `<agentDir>/` 下的同名文件（`loader/mod.rs:1948-1984`） |
| 刷新 | `/reload` | 重载 context files、prompts、skills 等（`reload.rs:85-175`） |
| SDK 覆盖 | `DefaultResourceLoaderOptions.agents_files_override` | 整体替换自动发现结果（`loader/mod.rs:405`） |
| 查看来源 | 资源面板 | 显示 system prompt 来源与 agents 文件列表（`resources.rs:780-830`） |

格式就是普通 Markdown，没有必填字段；同一目录同时存在 `AGENTS.override.md` 与 `AGENTS.md` 时后者不会被读取（`context_files.rs:58-64`）。

### 持久记忆

唯一的生产开关是两个环境变量（`memory_wiring.rs:77-107`）：

```bash
KIANA_MEMORY=1 kiana                          # 启用记忆（召回 + memory 工具 + 索引注入）
KIANA_MEMORY=1 KIANA_MEMORY_AUTO_EXTRACT=1 kiana   # 再打开后台自动抽取
```

真值判定为 `1` / `true` / `yes` / `on`（大小写不敏感、允许前后空白），其余值一律视为关闭。

目录布局（两套 scope 结构相同，`crates/kiana-memory/src/config.rs:1-16/201-259`）：

```text
~/.kiana/memory/                 # user scope
<project>/.kiana/memory/         # project scope
├── MEMORY.md                    # 索引；首行必须是 <!-- kiana-memory-format: 1 -->，第二行 <!-- revision: N -->
├── memory_summary.md            # 抽取整合摘要（只写不读）
├── topics/<id>.md               # 条目正文 + frontmatter（name/description/type 等）
├── state/extraction.json        # 抽取水位、租约、每日预算
├── state/tombstones.jsonl       # 删除墓碑
├── audit.jsonl                  # 审计（格式版本 1）
├── state/audit.lock
├── state/extraction.lock
└── .memory.lock                 # 写锁
```

所有阈值目前是编译期常量，不能配置：索引 200 行/25 000 字节/单条 200 字符、召回 5 条/2 000 token、整个 scope 正文 2 MB、抽取每天 12 次/4 MB、单次最多 10 个会话、连续失败 3 次熔断、side query 超时 800 ms（`crates/kiana-memory/src/config.rs:26-60`）。

写入必须过权限层：`memory` 工具在交互模式下弹权限卡（`memory_wiring.rs:1604-1655`），`.kiana` 是受保护子目录，规则上每次都要 Ask（`crates/kiana-permissions/src/policy.rs:1233-1247`），用户「总是允许」不会持久化。后台抽取没有 UI，因此只能在 bypass 权限模式或权限层关闭时写成功。

### 现在的问题

1. 记忆没有任何正式配置入口：无 settings 键、无 `--memory`、无 `/memory`；`AgentSessionConfig.memory` 只有嵌入方 SDK 能传，`crates/kiana-session/src/sdk.rs:813` 自己传的是 `None`，最终靠 `KIANA_MEMORY` 环境变量兜底（`core_init.rs:32`）。
2. 自动抽取/整理在默认权限层下必然失败：抽取写入 `<cwd>/.kiana/memory` 命中受保护目录 Ask，同步 gate 不能弹 UI，直接 `PermissionDenied`（`memory_wiring.rs:1160-1185/1285-1300`、`extract.rs:943`、`policy.rs:1233-1247`）。由于抽取失败只记 `last_extraction`，用户看不到任何提示。
3. 记忆写入体验差：每次写入都要弹卡，`AllowAlways` 被丢弃（`memory_wiring.rs:1627`），批量整理会连续打断。
4. 项目指令没有大小上限：一个巨大的 CLAUDE.md 会直接吃满上下文（`context_files.rs:65-107`）；而 Claude Code 4 MiB、Codex 32 KiB 都有上限。
5. MEMORY.md 是严格机器格式，手工加一行说明就判整文件损坏，整个 scope 加载失败（`index.rs:1-25`、`store.rs:865-893`），与 Claude Code 的自由 Markdown 体验差距大。
6. `memory_summary.md` 只写不读（`store.rs:538-547`）；`audit()`、`last_extraction()` 是 `#[allow(dead_code)]`（`memory_wiring.rs:1084/1095`）；`stage_replace`/`approve` 只被测试调用（`service.rs:305-410`）。这些能力对用户不可见。
7. 子 agent 完全不继承项目指令，也不接 `memory`/`omitClaudeMd`（`subagent/runtime.rs:663-680`）；内置 explore/plan/reviewer 声明了 `omitClaudeMd: true` 但没有效果。
8. 文档漂移：`docs/guide/memory.md` 仍写“记忆需权限层，否则 fail-closed”，而 `core_init` 现在总会装 Workspace 权限引擎，实际表现是“交互可用、后台必失败”；`layers.rs` 的 `ConfigLayerSource::User` 注释写 `~/.kiana/settings.json`，实际是 `<agentDir>/settings.json`。

## 建议的配置形态

### 原则

- 沿用现有分层，不新造系统：用户/项目文件仍是 `<agentDir>/settings.json` 与 `<cwd>/.kiana/settings.json`，管理员仍走 `/etc/kiana/{settings,managed-settings,enterprise-settings}.json`（`layers.rs:154-195`）。
- 记忆是运行时状态，建议先作为“原始键”接入，和 `permissions`/`hooks`/`cron`/`continuity` 同一层级：`settings_manager.get_settings().raw("memory")`（`crates/kiana-config/src/settings/schema.rs:240`），成熟后再提升为 59 个类型化键之外的正式 schema。
- 环境变量保留为兼容层：显式 settings > 环境变量 > 内置默认（现状是 env 即全部）。
- 指令发现属于资源加载，不放进 settings 的 59 键主表，走 `DefaultResourceLoaderOptions` 扩展 + 一个 `instructions` 原始键。

### 设置文件示例

`<cwd>/.kiana/settings.json`（项目）或 `<agentDir>/settings.json`（用户）：

```json
{
  "instructions": {
    "files": ["AGENTS.override.md", "AGENTS.md", "CLAUDE.md"],
    "maxFileBytes": 4194304,
    "maxTotalBytes": 131072,
    "imports": { "enabled": true, "maxDepth": 4 },
    "subdirectoryLoading": true,
    "additionalDirectories": false,
    "exclude": ["vendor/**", "**/node_modules/**"],
    "requireTrust": false
  },
  "memory": {
    "enabled": true,
    "autoExtract": true,
    "root": null,
    "userRoot": null,
    "scopes": { "user": true, "project": true },
    "limits": {
      "maxIndexLines": 200,
      "maxIndexBytes": 25000,
      "maxTotalBytes": 2000000
    },
    "recall": { "maxSelected": 5, "tokenBudget": 2000 },
    "extraction": {
      "minSessionAgeMs": 300000,
      "maxRunsPerDay": 12,
      "maxBytesPerDay": 4000000,
      "model": null,
      "consolidationModel": null
    },
    "writes": {
      "requireApproval": true,
      "rememberApproval": true,
      "autoApproveSources": ["extraction"]
    }
  }
}
```

字段对应关系：`memory.*` 直接映射 `MemoryConfig`/`MemoryLimits`/`RecallConfig`/`ExtractionConfig`（`crates/kiana-memory/src/config.rs:100-200`）；`root`/`userRoot` 落到 `MemoryWiringOptions`（`memory_wiring.rs:61-74`）；`model`/`consolidationModel` 替换现在“借用当前会话模型”的 `Weak<Core>` 桥（`tool_loadout.rs:300-320`）；`autoApproveSources` 是修复“后台抽取必失败”的最小开关，抽取与整理仍走脱敏、审计与墓碑，只是不再要求交互式 Ask。

托管层（`/etc/kiana/managed-settings.json`）建议给 `ManagedPolicy` 增加两个字段，而不是新文件：

```json
{
  "managedInstructionsFile": "/etc/kiana/CLAUDE.md",
  "instructionFileMode": "claude-md-or-agents-md",
  "allowedMemoryScopes": ["project"]
}
```

`instructionFileMode` 取 `claude-md-or-agents-md`（兼容现状）或 `managed-only`（只允许管理员指令，忽略项目 AGENTS/CLAUDE），语义与 Claude Code 的同名设置对齐。

### 命令行与斜杠命令

```text
kiana --memory / --no-memory           # 覆盖 settings，优先级高于环境变量
kiana memory list|show|edit|rebuild|audit --scope user|project
/memory [list|show|edit|enable|disable|rebuild|audit]
/init                                  # 生成 AGENTS.md 草稿
/context all                           # 指令文件、记忆索引与 token 占用
```

`/memory edit` 用 `$EDITOR` 打开 `topics/<id>.md` 或 `MEMORY.md`，保存时按 `index.rs` 严格格式校验；失败时保留 `.bak` 并提示是格式问题还是条目问题（现在 `store.rs:877-891` 已生成备份路径，只缺 UI 呈现）。

### 落地顺序

1. `MemoryWiringOptions::from_settings` + `core_init.rs:32` 改为“显式配置 → settings → env”三级回退（P0，S）。
2. `writes.autoApproveSources` 与 `TrustedGate` 接入抽取（P0，M），先补一个“权限引擎开启 + autoExtract”回归测试证明当前必失败、修复后成功。
3. `/memory` 最小子集：`list`（读 `MEMORY.md` 与两个 scope）、`edit`、`enable/disable`（P0，M）。
4. `instructions.maxFileBytes`/`maxTotalBytes`/`files` 三项先落 `DefaultResourceLoaderOptions`（P1，S），再加 `@import` 与子目录按需加载（P1，M）。
5. 子 agent 注入父级 `project_context` 并接 `omitClaudeMd`、`definition.memory`（P1，M）。
6. `ManagedPolicy` 指令字段与 `instructionFileMode`（P2，M），与管理员权限策略同一批发布。

## Kiana 独有能力

- **worktree 影子去重**：linked worktree 根目录若有 AGENTS.md，就会跳过主仓库根的同名文件，避免同一指令注入两遍或注入了旧版本（`context_files.rs:116-153`）。Claude Code 与 Codex 文档都未描述等价行为。
- **记忆写入治理**：每次写入都过 `MemoryWriteGate`，带脱敏、审计 JSONL、墓碑、来源 `source_key` 幂等与 revision 校验；还设计了 stage→pin→approve 的防 TOCTOU 路径（`service.rs:1-30/305-410`）。这是 CC/Codex 都没有的审计级能力，虽然目前部分只被测试使用。
- **结构化记忆索引作为独立 system prompt 段**：`## User memory` 与 `## Project memory` 分节注入，并与 `diff_system_prompt_sections` 配合，压缩成功后只推送差异（`memory_wiring.rs:896-927`、`tool_loadout.rs:351-420`）。Claude Code 是把 MEMORY.md 作为整体文件注入，没有按段 diff。
- **抽取状态机**：租约、水位、每日运行/字节配额、连续失败熔断、会话年龄过滤、`source_key` 幂等（`crates/kiana-memory/src/extract.rs:1-220`），比 Codex 的 `memories.*` 窗口参数更细。
- **召回降级策略**：side query 800 ms 超时后回退启发式选择，不阻断主模型调用（`recall.rs`、`config.rs:43`）；注入消息带“[System note: ... NOT new user input ...]”提示，防提示注入（`recall.rs:28-32`）。
- **双 scope 合并**：user 与 project 各自独立存储，索引合并时 project 优先、按 id/name 去重（`memory_wiring.rs:930`）。
- **按会话生命周期刷新**：记忆快照只在会话构造与压缩成功后重建，mid-session 写入不打断缓存前缀（`tool_loadout.rs:405-420`、`:351-366`）。
