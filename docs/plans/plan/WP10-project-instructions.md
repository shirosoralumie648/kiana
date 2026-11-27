# WP10 项目指令

> 执行者：codex（gpt-6.2-sol）。除特别注明外，路径均相对 /home/ctyun/code/kiana。
> 动手前必读：`docs/COMMENT_STYLE.md`、`ARCHITECTURE.md` §4.3 与 §5、`spec/ca-resources.md`（context files / prompts 段）、`crates/kiana-resources/src/loader/context_files.rs`、`crates/kiana-resources/src/system_prompt.rs`。
> 参考实现位于 `reference_project/`（浅克隆）。来源许可见下表；按用户指示不做禁抄过滤，能抄就抄。
> 本计划只允许改代码与本文档列出的 Markdown；不得用 `cargo fmt` 改文件（只能 `--check`）。

## 目标与范围（含明确不做的内容）

### 目标（可验收的终态）

1. 项目指令（AGENTS.md / CLAUDE.md 一类文件）有一条**单一、可配置、可诊断**的加载管线：来源分层（managed → user → project → additional dirs）、逐目录候选与 override、worktree 遮蔽、`@import`（深度、环、包含性）、大小预算与截断、exclude、信任门、转义，全部由 `instructions` 配置块控制，且**不配置时保持现有可观察行为**。
2. 指令文件的**原始内容**与**系统提示视图**分离：`get_instructions()` 返回未转义、带来源/字节数/截断标记/诊断的完整结果；`get_agents_files()` 返回系统提示用的转义视图。渲染进 `<project_instructions>` 的路径与内容都不再能破坏 XML 结构。
3. 所有“加载了但有损”的情况（截断、预算耗尽、导入被拒、深度超限、环、追加目录缺失、配置值非法）都产生**确定的 `ResourceDiagnostic`**，而不是只打 tracing 日志；诊断在 `kiana-interactive` 的 `/reload` 资源面板以 `Instruction issues` 段可见，在 `/context all` 中列出。never silent。
4. 子目录指令按需加载：`read` 工具成功读取 cwd 之下的文件后，把该文件所在目录（逐级向上、不含 cwd）的指令文件作为**一次性 meta user 消息**注入下一次请求，格式 `Contents of <path>:\n\n<content>`；同一路径只注入一次，`/reload` 后清空缓存可重新注入。
5. 注入的指令 overlay 与会话 recall overlay **分仓管理**：`pending_memory_contexts` 仍在每次 run 开始时清空（run.rs:468），指令 overlay 存到独立 store，跨 run 保留；两者都不落盘。
6. 子代理继承父会话的项目指令：`SubagentParentContext` 带 `project_context` 快照，`SubagentRuntime::system_prompt()` 在 `!omit_claude_md()` 时追加；`omit_claude_md = true` 的定义（内置 explore / plan / reviewer）不继承。
7. `--add-dir` 的目录可选地作为指令来源（`instructions.additionalDirectories` 打开），只读顶层候选，按 cwd 之后的顺序追加，`--no-context-files` 时仍然全关。
8. `/init` 作为内置 prompt 模板（不是内建 slash 命令）可用：`/init` 在交互、SDK、print 三条路径都被展开成“分析仓库并写 AGENTS.md”的提示词；用户 `init.md` 模板可覆盖；`BUILTIN_SLASH_COMMANDS` 的 25 项黄金表**不动**。
9. `/context` 与 `/context all` 可用：`/context` 输出上下文占用摘要 + 指令文件清单（路径、字节、估算 token、来源）；`/context all` 追加全部 request 分段与指令诊断。交互模式经面板命令分发，print 模式经 `execute_headless` 输出。
10. 所有写入磁盘/协议/模型的 JSON 仍走 `kiana-json`；本计划不新增任何持久化格式，也不改会话文件 schema，旧会话文件、旧配置继续可读。
11. 不新增依赖：glob 匹配复用已 pin 的 `globset = "=0.4.20"`（`Cargo.toml:123`）；**不直接复用** `skills/definition.rs:505` 的 `compile_paths`（它静默丢弃非法 pattern，与 AC06 的“非法 pattern 必须给诊断”冲突），改为照它的 `GlobBuilder::new(p).literal_separator(false)` 口径在 `instructions.rs` 内逐条构建并收集错误；XML 转义复用 `kiana-resources/src/skills/prompt.rs:377` 的 `escape_xml`；token 估算复用 `kiana_ai::utils::estimate::estimate_text_tokens`（`crates/kiana-ai/src/utils/estimate.rs:132`）。
12. 新增注释/文档遵守 `docs/COMMENT_STYLE.md`；新模块登记进 `ARCHITECTURE.md` §5 模块树。

### 明确不做

- 不做 ClaudeCode 的 `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD` 环境变量门控；用配置项 `additionalDirectories` 替代。
- 不做 `@url` / 远程导入（`https://`、`file://` 等 scheme 一律拒绝并给诊断）；不做 `@import` 的 glob 展开（只支持具体路径）。
- 不做 `claudeMdExcludes` 的 picomatch 语义兼容（不引入 picomatch）；用 globset，语义差异写进文档与开放问题。
- 不做“超长指令只警告不截断”的 Claude 行为；预算默认硬截断 + 诊断（诊断文案取 codex 风格）。
- 不做子目录指令的磁盘持久化、跨会话缓存、cwd 变化自动触发；只由成功的 `read` 触发，只在进程内记忆。
- 不改 `BUILTIN_SLASH_COMMANDS`（25 项黄金表）、不改 `PANEL_COMMANDS` 的既有四项语义、不改扩展协议 `BuildSystemPromptOptions` / `ContextFile` 的 wire 格式。
- 不做 managed 指令文件的策略默认值（`/etc` 路径、组织策略下发）；WP19 决定，WP10 只提供 `managedFile` 能力。
- 不做 `/context` 的图形化/ANSI 渲染与交互式选中；只输出稳定纯文本。
- 不做信任门的策略变更（默认 `default_project_trust` 不动）；`requireTrust` 默认 `false`。

### 关键设计口径（codex 必须按此实现）

#### 1) 配置块 `instructions`

配置从 `Settings::raw("instructions")` 读取（不新增 typed 字段，避免与 WP01 的配置分层改造耦合）。`Settings::raw` 在 `crates/kiana-config/src/settings/schema.rs:240`，`get_settings` 在 `settings/mod.rs:1348`。`Settings::raw` 返回 `serde_json::Value`；这是**读**侧类型，不写入磁盘、不进入协议，不违反“写盘/协议 JSON 必须走 kiana-json”的硬约束（写回 settings 仍走既有 settings 读写路径与 `kiana_json::stringify`）。默认值：

```json
{
  "enabled": true,
  "files": ["AGENTS.override.md", "AGENTS.md", "AGENTS.MD", "CLAUDE.md", "CLAUDE.MD"],
  "projectFiles": [],
  "managedFile": null,
  "maxBytes": 32768,
  "maxFileBytes": 4194304,
  "maxImportFiles": 64,
  "imports": true,
  "maxImportDepth": 5,
  "includeSubdirectories": true,
  "additionalDirectories": false,
  "exclude": [],
  "requireTrust": false,
  "escape": "xml"
}
```

说明：

- `files` 默认就是 `CONTEXT_FILE_CANDIDATES`（context_files.rs:43）的 5 项顺序，保证 override 优先与字节兼容；每项必须是**纯文件名**（含 `/` 或 `\` → 该目录忽略该项并给一条 warning）。
- `projectFiles` 默认空数组。`00-config-design.md:677-686` 的 `.kiana/AGENTS.md` 是**推荐值**，不是默认值；否则无配置的仓库只要存在该文件就会多加载一份，破坏 AC02。每项是相对目录的路径，允许子目录，不允许绝对路径与 `..` 越界。
- `maxBytes` 是全量指令总预算（含 managed、user、project、additional、import；`0` 表示不限），默认 32768 取自 `00-config-design.md:682`。`maxFileBytes` 是单文件上限（`0` 表示不限），默认 4194304（4 MiB），取自 `01-memory.md:119-120`；若单文件也默认 32 KiB，常见的大 AGENTS.md 会被默认截断，故单文件上限必须更宽。`maxImportFiles` 是一次加载内成功导入的文件总数上限（`0` 表示不限），默认 64，先例见 goose `import_files.rs:15` 的 `MAX_REFERENCE_OPERATIONS = 64`。单位是**解码后 UTF-8 字节数**（BOM 已剥离，转义前）。
- `maxImportDepth`：根文件深度 0，直接导入的文件深度 1；只加载深度 ≤ `maxImportDepth` 的文件。`0` 等价于关闭导入。
- `imports` 与 `maxImportDepth` 同时生效（任一关闭即不导入）。
- `includeSubdirectories` 控制子目录按需加载；关闭时 `load_nested_instructions` 直接返回空。
- `escape`：`"xml"`（默认）或 `"off"`；`"off"` 必须逐字节复现旧视图（AC11）。
- 非法值（类型错、负数、未知枚举、非法 glob）→ 用默认值 + 一条 `ResourceDiagnostic`；**解析永不 panic、永不返回 Err**。未知键忽略（向前兼容）。
- 解析实现放在 `crates/kiana-resources/src/loader/instructions.rs`，签名：`InstructionsConfig::from_raw(raw: Option<&serde_json::Value>) -> (InstructionsConfig, Vec<ResourceDiagnostic>)`（类型就是 `serde_json::Value`，这里只读不写）。

#### 2) 数据模型与两个视图（kiana-resources）

新模块 `crates/kiana-resources/src/loader/instructions.rs`：

```rust
pub enum InstructionOrigin { Managed, User, Project, AdditionalDir, Import, Subdirectory }

pub struct InstructionFile {
    pub path: String,              // 绝对路径，分隔符统一为 '/'
    pub content: String,           // 原文：去 BOM、lossy UTF-8、未转义
    pub origin: InstructionOrigin,
    pub import_parent: Option<String>,
    pub bytes: usize,              // 实际载入的解码字节数
    pub original_bytes: usize,     // 截断前解码字节数
    pub truncated: bool,
    pub depth: usize,              // 根文件 0
}

pub struct InstructionsResult { pub files: Vec<InstructionFile>, pub diagnostics: Vec<ResourceDiagnostic> }
```

`ResourceLoader` trait（`crates/kiana-resources/src/loader/mod.rs:512-544`；`get_agents_files` 在 `:523`，`reload` 在 `:536-544`）新增两个**带默认实现**的方法，保证所有 mock 不改也能编译：

```rust
fn get_instructions(&self) -> InstructionsResult {
    // 默认由 get_agents_files() 反推：origin = Project, bytes = content.len(), 无诊断
}
fn load_nested_instructions(&self, dirs: &[String]) -> InstructionsResult {
    let _ = dirs;
    InstructionsResult::default()
}
```

`DefaultResourceLoader`：

- reload 时计算并缓存 `instructions: InstructionsResult`（原始视图）与 `agents_files: AgentsFilesResult`（转义视图），`get_instructions()` / `get_agents_files()` 都返回缓存克隆。
- `get_agents_files()` 由 `instructions` + `config.escape` 派生：`escape: "xml"` 时路径走 `escape_xml`，内容把 `</project_instructions` 替换为 `&lt;/project_instructions`；`escape: "off"` 时原样。
- `get_instructions` 的值是 `AgentsFilesResult` 消费方之外的唯一原始入口：`/context`、资源面板、子代理渲染、诊断。
- `DefaultResourceLoaderOptions`（mod.rs:343-410）新增 `additional_instruction_dirs: Vec<String>`，默认空。

`render_project_context`（system_prompt.rs:152）改为 `pub`，文档注释改成“调用方必须传已转义的 `ContextFile`；本函数不做转义”。`render_project_context` 的字节格式**不变**。系统提示消费链（`plan_artifacts.rs:16` 的 `get_agents_files()` → `tool_loadout.rs:386-432` 的 `context_files`）不改。

#### 3) 加载顺序与去重

顺序（先加载的排前，预算按此顺序消耗）：

1. `managedFile`（若配置；不可被 exclude/信任门移除）。
2. user 全局：`<agent_dir>` 目录级候选（`files` 的胜者 + `projectFiles`）。
3. project 链：从**文件系统根**到 cwd 逐级向下（根祖先在前、cwd 在最后）——与现有 `load_project_context_files`（context_files.rs:155）一致，**不**收缩到 git 根；每级同 user 的规则。
4. 追加目录（按 `--add-dir` 顺序）：只读该目录顶层候选，不做祖先遍历。
5. 每个根文件的导入按 DFS 紧跟其后（父文件先出现，子导入按出现顺序）。

项目根（仅用于导入边界与 worktree 判定）：从 cwd 向上找最近的含 `.git` 的目录，找不到则 cwd。它**不**限制根文件收集范围：git 根之上的祖先目录里已有的 AGENTS.md/CLAUDE.md 仍按旧行为加载（AC02/AC03 锁定），但这些文件里的 `@import` 会因解析结果落在项目根之外而被拒绝（`outside allowed roots`），需在文档中写明。worktree 遮蔽沿用 `find_shadowed_context_file`（context_files.rs:116）的既有语义。

根文件去重继续用旧逻辑（raw 字符串 + seen_paths），不改行为；**导入与子目录**另建 canonical 路径集合（`canonicalize` 失败则用绝对规范化路径）做去重。`read` 触发用同样的 canonical 集合，初始值来自本次 eager 根文件，避免重复注入。

#### 4) `@import`

扫描器手写在 `crates/kiana-resources/src/loader/instruction_imports.rs`，照 gemini 的字符扫描（`memoryImportProcessor.ts:103-165` 的 `findImports` 与 `:167-188` 的 `findCodeRegions`）：不引入正则。规则：

- `@` 前必须是行首或空白；邮箱等 `xx@yy` 不触发。
- 路径从 `@` 后第一个字符开始，到空白或行尾结束；必须以下列之一开头：`.`、`/`、`~`、字母或数字。
- 反引号代码区（含 fenced block 与 inline code span）内的 `@` 不算导入；HTML 注释内的 `@` 也**不算**导入：遇到 HTML token 时先剥掉 `<!-- ... -->` 注释区，只扫描剩余文本，其余 HTML token 整体跳过（ClaudeCode `claudemd.ts:451-535` 的实测语义：`<!-- @c.md -->` 不导入，`<!-- note --> @./file.md` 的残文会导入）。
- 去掉 `#fragment`；`\ ` 还原为空格；`~` 展开为 home。
- 路径解析：相对路径相对于**声明它的文件所在目录**。
- 文件缺失：静默跳过（Claude parity，不给诊断）。目录、URL/scheme、解析后落在允许根之外、符号链接指向根外：拒绝 + 一条 warning。
- 允许根集合：项目根、cwd、agent_dir、每个 additional dir、managed 文件所在目录；一律 `canonicalize` 后做前缀包含判断（fail-closed，解析失败即拒绝）。
- 深度、环：DFS 栈检测环（`a -> b -> a` 只报一条）；同一文件全局只加载一次（菱形去重静默）。
- 扇出上限：一次加载（一个 reload 或一次 nested 加载）里成功导入的文件数不得超过 `maxImportFiles`（默认 64）；达到上限后不再导入，给一条聚合诊断 `Import limit ({limit}) reached; skipped {n} import(s) from {file}`，其余根文件照常处理。
- 导入按父文件“加载后立即递归”的顺序进入结果；每个导入文件在系统提示中同样是独立的 `<project_instructions path=...>` 块。
- 导入在**截断前**的完整文本上扫描（保证后面的导入不会被前面的截断吞掉）。

#### 5) 预算与截断

- 单文件先应用 `maxFileBytes`（>0 时）：从字节上限向前退到 UTF-8 字符边界，绝不切半个字符；`bytes < original_bytes` 时 `truncated = true` 并给一条诊断。
- 再应用总预算 `maxBytes`（>0 时）：按加载顺序扣减；剩余不足以放完整文件时尽量截断（同一 UTF-8 边界规则）；剩余为 0 时跳过该文件与所有后续文件，并给一条聚合诊断列出被跳过的路径（最多列 5 个，其余写 `...and N more`）。
- 若第一个字符就放不下：该文件以空内容进入结果 + 截断诊断（保证“文件存在但超预算”可见），后续照常按预算处理。
- 无诊断的静默丢弃一律不允许；预算耗尽也必须有诊断。
- 诊断文案（英文、稳定，测试按子串断言）：
  - 单文件：`Loaded only {loaded} of {total} bytes from {path} under the {budget}-byte per-file instruction budget`
  - 总预算：`Loaded only {loaded} of {total} bytes from {path} under the {budget}-byte project instruction budget`
  - 预算耗尽：`Project instruction budget exhausted ({budget} bytes); skipped {n} file(s): {list}`

#### 6) 转义

- `escape: "off"`：`get_agents_files()` 的 `path` 与 `content` 与原始字节完全一致，用于 AC02 的兼容对照。
- `escape: "xml"`（默认）：路径用 `escape_xml`（`& < > " '`）；内容只做闭合定界符中和：把每一处 `</project_instructions` 替换成 `&lt;/project_instructions`（大小写敏感，后面无论跟空白还是 `>` 都被中和）。不做全量 XML 转义（否则会改写正常 Markdown/HTML）。
- 中和结果必须满足：渲染后的系统提示中，每个指令块有且只有一个真正的 `</project_instructions>`。

#### 7) 子目录按需加载（kiana-session）

新增 `crates/kiana-session/src/agent_session/nested_instructions.rs`，在 `Core::handle_agent_event`（agent_events.rs:397）里接线：

- `ToolExecutionStart`（agent_events.rs:770）且 `tool_name == "read"`：把 `args` 按 `tool_call_id` 存进 `Core.pending_read_args: Mutex<HashMap<String, Value>>`。
- `ToolExecutionEnd`（agent_events.rs:808）：取出并删除该 entry；仅当 `is_error == false`、`tool_name == "read"`、args 里有字符串 `path` 时继续。
- 路径解析：相对 `Core.cwd`；`canonicalize` 失败 → 不触发。必须是**严格位于cwd之下**的文件（`canonical.starts_with(cwd)` 且 ≠ cwd）。触发只看 `is_error == false`，不看文件类型：图片等非文本文件读取成功时同样按路径触发其所在目录；`read` 目录通常返回错误（`is_error == true`），因此不触发（AC19 锁定）。
- 候选目录：从文件父目录开始逐级向上，直到（不含）cwd，**祖先在前、目标目录在最后**（对 `cwd/a/b/f.rs` 得到 `[cwd/a, cwd/a/b]`，与 Claude `attachments.ts` 的 `nestedDirs.reverse()` 顺序一致）；用 `loader.load_nested_instructions(&dirs)` 一次性加载。
- 会话侧去重：`Core.loaded_instruction_paths`（canonical，初始化与 `/reload` 时用 eager 根文件播种）与 `Core.nested_instruction_dirs`（已处理的目录）；已存在路径不注入，已处理目录不再请求。
- 命中后：把 `InstructionFile` 追加到 `Core.nested_instruction_files`，为每个文件构造 meta user 消息并按 `message_key = format!("instruction:{path}")` 推入 `Core.pending_instruction_overlays`。消息格式：`{"role":"user","content":[{"type":"text","text":"Contents of <path>:\n\n<content>"}],"timestamp":0}`（照 messages.ts:3703；用现有 recall overlay 的消息构造 helper）。
- 每次注入使用一份**全新的** `maxBytes` 预算（不与 eager 预算共享）；exclude、`requireTrust`、`includeSubdirectories` 同样生效。
- 只有 `read` 触发；grep/ls/find、失败的 read、`../` 之外的文件都不触发。
- 同步文件 IO：与现有 loader 读取一致，单目录有界，不做异步化改造；在注释里说明这是单线程事件循环内的有界读取。

#### 8) overlay 生命周期（kiana-session）

- `Core` 新增 `pending_instruction_overlays: Mutex<Vec<PendingMemoryContext>>`（结构复用 `types.rs:840` 的 `PendingMemoryContext`）。
- `run.rs:468` 的 `pending_memory_contexts.clear()` **不动**；在它旁边加注释说明指令 overlay 不清。
- `attach_pending_memory_overlays`（core_init.rs:456-471）同时追加两个 store，按 `message_key` 去重；`is_pending_memory_context`（core_init.rs:443-451）同时检查两个 store，从而都不落盘。
- `/reload`（extension_api.rs:108，内部 `self.loader().reload(None)`）成功后调用 `Core::reset_instruction_state()`：清空 pending overlays、nested files、nested dirs、nested diagnostics、pending_read_args，并用新 eager 文件重新播种 `loaded_instruction_paths`。

#### 9) 子代理继承（kiana-session）

- `SubagentParentContext`（subagent/runtime.rs:62-93）新增 `pub project_context: Option<String>`，构造器 `with_project_context(mut self, Option<String>)`；手写 `Debug`（:95-115）只输出 `project_context: true/false`，不输出正文。
- `agent_session/subagent.rs:29-71` 的 `subagent_parent_context()`：取 `self.resource_loader().get_agents_files().agents_files`，非空时调用 `kiana_resources::system_prompt::render_project_context(&files)` 填入；空则 `None`。
- `SubagentRuntime::system_prompt()`（:664-675）在现有 skills 段之后追加：`\n\n` + `project_context`，仅当 `!self.omit_claude_md()` 且 `project_context` 非空；`omit_claude_md()` 在 `:678`。
- `omit_claude_md` 的解析与内置值（`crates/kiana-session/src/agent_definition/mod.rs:296`；general-purpose `:1298` 为 false，explore/plan/reviewer `:1330`/`:1362`/`:1394` 为 true）不改。

#### 10) `/init`（内置 prompt 模板，不是 slash 命令）

- 新模块 `crates/kiana-resources/src/prompts/builtin.rs`：`pub fn builtin_prompt_templates() -> Vec<PromptTemplate>`，只含 `init`。
- `PromptTemplate` 字段（prompts/mod.rs:61-80）：`name: "init"`、`description: "Initialize a new AGENTS.md file with codebase documentation"`、`argument_hint: None`、`file_path: "builtin:init"`、`source_info` 用 `create_synthetic_source_info("builtin:init", SyntheticSourceInfoOptions { source: "builtin".into(), ..Default::default() })`（source_info.rs:164/180；没有 `SourceScope::Builtin`，scope 保持默认 Temporary）。
- `prompt_templates_snapshot()`（agent_session/commands.rs:9）在刷新 loader 后返回 `user_templates` 再 `extend(builtin_prompt_templates())`，即内置排在用户模板之后（名字冲突时用户模板先匹配，天然覆盖）。
- 该位置同时被四条路径消费，无需另接：run.rs:83 的 `/init` 展开、commands.rs:254 的 `queue_user_input`（展开在 `:279-283`）、accessors.rs:312 的 `prompt_templates()`（自动补全与资源面板）、session_init.rs:336 的 `get_commands`（source = prompt）。
- 模板正文（从 init.ts:6-26 的 `OLD_INIT_PROMPT` 改写，目标文件改 AGENTS.md，不要用 `NEW_INIT_PROMPT` 的 AskUserQuestion 流程）：

````text
Please analyze this codebase and create an AGENTS.md file, which will be given to future instances of Kiana to operate in this repository.

What to add:
1. Commands that will be commonly used, such as how to build, lint, and run tests. Include the necessary commands to develop in this codebase, such as how to run a single test.
2. High-level code architecture and structure so that future instances can be productive more quickly. Focus on the "big picture" architecture that requires reading multiple files to understand.

Usage notes:
- If there's already an AGENTS.md, suggest improvements to it.
- When you make the initial AGENTS.md, do not repeat yourself and do not include obvious instructions like "Provide helpful error messages to users", "Write unit tests for all new utilities", "Never include sensitive information (API keys, tokens) in code or commits".
- Avoid listing every component or file structure that can be easily discovered.
- Don't include generic development practices.
- If there are Cursor rules (in .cursor/rules/ or .cursorrules) or Copilot rules (in .github/copilot-instructions.md), make sure to include the important parts.
- If there is a README.md, make sure to include the important parts.
- Do not make up information such as "Common Development Tasks", "Tips for Development", "Support and Documentation" unless this is expressly included in other files that you read.
- Be sure to prefix the file with the following text:

```markdown
# AGENTS.md

This file provides guidance to Kiana (and other coding agents) when working with code in this repository.
```
````

- 模板不含 `$1`/`${1:-...}` 占位符，因此 `/init foo` 的参数被忽略、正文不变（`substitute_args` 行为，expand.rs）。
- `BUILTIN_SLASH_COMMANDS`（slash_commands.rs:114-168，25 项；`builtin_slash_commands()` 在 `:174`）与其黄金 fixture 不动；要更新的是两个把“模板列表”断言成精确值的测试（见 AC24）：`crates/kiana-session/tests/regression_live_resource_loader.rs:21-86`、`crates/kiana-rpc-print/tests/rpc_dispatch_parity.rs:2258-2291`。

#### 11) `/context`

- `PANEL_COMMANDS`（panel_commands.rs:81-108）追加一项：`name: "context"`、`description: "Show context window usage"`、`argument_hint: Some("all")`、`tui: false`。
- `execute_headless`（panel_commands.rs:143-170）新增分支 `name == "context"`：参数必须是空或 `all`，否则 `Err("Usage: /context [all]")`；然后调用新的 `execute_context(session, args)`。该分支必须像现有 `work` 一样放在 `if !args.is_empty()` 的通用用法守卫（`:162-164`）**之前**，否则 `/context all` 会被通用守卫拦成 `Usage: /context`。
- 新模块 `crates/kiana-session/src/context_command.rs`：
  - `pub(crate) fn execute_context(session: &AgentSession, args: &str) -> Result<String, String>`：若 `session.is_streaming() || session.is_compacting()` → `Err("Context report is unavailable while the session is busy")`；否则 `session.context_report(ContextReportOptions::new("[next user prompt]")).map_err(|e| e.to_string())`；指令快照用新 accessor `session.instruction_snapshot()`。
  - `pub fn format_context_summary(report: &ContextReport, instructions: &InstructionsResult) -> String`。
  - `pub fn format_context_all(report: &ContextReport, instructions: &InstructionsResult) -> String`。
- `instruction_snapshot()`（accessors.rs 新增）：`loader.get_instructions()` 的 files + `Core.nested_instruction_files`，diagnostics 合并 loader 与 nested。
- 输出为纯文本、无 ANSI、无 markdown 标题符号。固定段落与顺序：
  - `Context Usage`（总 token、上下文窗口、百分比、messages/system prompt/turn context/tools 四项分解、request 消息数；窗口未知时写 `unknown` 并省略百分比）
  - `Instruction Files (n)`（仅 n>0 时出现；每行 `路径  <bytes> bytes  ~<tokens> tokens  <origin>`；origin 用 `managed|user|project|additional|import|subdirectory`，import 追加 ` (from <父文件>)`）
  - `/context all` 追加 `Segments`（按 tools → prompt → turnContext → segments 顺序，每行 `[kind] label  <tokens> tokens`）与 `Instruction diagnostics (n)`（仅 n>0；每行 `[warning|error|collision] message`，有 path 时追加 ` (path)`）
- 路径显示：在 cwd 之下用相对路径，否则绝对路径；数字用十进制无千分位；百分比一位小数。
- 交互：panels.rs:16-29 的异步分支条件加入 `/context`（`text == "/context" || text.starts_with("/context ")`），复用 `handle_text_command` → `execute_headless` → `show_panel_text`；`Some(Err)` 走 `show_warning`。`handle_text_command` 的 `None` 兜底文案不动（`/context` 已注册，不会走 None）。
- print/headless：`is_panel_command_text` 自动放行；`kiana-rpc-print` 的 `try_panel_command`（print_mode.rs:716）只在 `PrintOutputMode::Text` 拦截（`:722` 的守卫），内部调 `execute_headless`（`:727`），不需要改。`PrintOutputMode::Json` 下 `/context` 不会作为面板命令拦截、会当普通提示发出——这是既有限制，写进文档（AC36 只验证 Text 路径）。
- 资源面板：`resources.rs` 在聚合诊断处新增 `add_diagnostics("Instruction issues", loader.get_instructions().diagnostics)`，并把它排在 `Prompt conflicts` 之后；`get_agents_files()` 只用于路径列表的逻辑不变。

#### 12) `--add-dir`

- CLI 已有 `--add-dir`（`crates/kiana-coding-agent/src/cli/args.rs:200-201`、`:533-545`、`:782`），语义是可写工作区根。把解析结果同时传进 loader：`app.rs:2223-2242` 构造 `DefaultResourceLoaderOptions` 时填 `additional_instruction_dirs: captures.parsed.add_dirs.clone()`；`sdk.rs:373` 保持空。
- loader 内解析相对 cwd 的路径并 canonicalize；不存在或不是目录 → warning `Additional instruction directory not found: {path}`；只读顶层候选；不继承信任门（用户显式给的根）。
- `instructions.additionalDirectories` 默认 `false`：即使传了 `--add-dir` 也不加载指令，只保留可写根语义。
- `--no-context-files`（`cli/args.rs:226-227`、`:621-622`）优先级最高：`instructions.enabled=false` 等价 + 子目录/追加目录全关；`agents_files_override` 仍按旧行为覆盖（mod.rs:1285-1287）。

#### 13) 诊断来源与文案（除预算类，其余按子串断言）

| 场景 | kind | 文案（英文，稳定） |
|---|---|---|
| 配置值非法 | Warning | `Invalid instructions.{key} value; using default` |
| 非法 exclude glob | Warning | `Invalid instruction exclude pattern {pattern}: {error}` |
| 指令文件读失败（非 NotFound） | Warning | `Instruction file could not be read: {path}` |
| 项目不受信任 | Warning | `Project instructions skipped because the project is not trusted: {path}`（每文件一条，最多 5 条） |
| managed 读失败 | Warning | `Managed instructions file could not be read: {path}` |
| 追加目录缺失 | Warning | `Additional instruction directory not found: {path}` |
| 导入深度超限 | Warning | `Import depth limit ({limit}) exceeded at {path}; skipped {import}` |
| 导入环 | Warning | `Import cycle detected: {a} -> {b} -> {a}` |
| 导入越界/scheme/目录 | Warning | `Import {import} in {file} rejected: {reason}`，reason ∈ `outside allowed roots` / `URL imports are not supported` / `path is a directory` / `unresolvable path` |
| 导入数量超限 | Warning | `Import limit ({limit}) reached; skipped {n} import(s) from {file}` |
| 文件名非法（含分隔符/绝对路径/`..`） | Warning | `Ignored instruction file pattern {pattern}: must be a file name` |

diagnostic 的 `path` 字段填相关文件的绝对路径（能确定时）。同一场景在一次 reload 内不重复刷同一条相同文案（按 `(kind, message, path)` 去重）。

## 现状（证据）

1. **候选与加载**：`crates/kiana-resources/src/loader/context_files.rs:43` 定义 `CONTEXT_FILE_CANDIDATES = ["AGENTS.override.md","AGENTS.md","AGENTS.MD","CLAUDE.md","CLAUDE.MD"]`；`:65 load_context_file_from_dir` 做存在性 → `is_file` → `fs::read` → lossy 解码 → 去 BOM，非文件静默跳过，stat/读失败只 tracing；`:116 find_shadowed_context_file`；`:155 load_project_context_files` 先 agent_dir、再从根祖先到 cwd，`seen_paths` 是 raw 字符串，worktree 遮蔽靠 canonicalize 当前目录 + basename。**没有**大小上限、导入、exclude、`projectFiles`、managed、信任门。
2. **顺序与刷新**：`crates/kiana-resources/src/loader/mod.rs:1275-1289` 的 reload 第 24 步调用上述函数（`no_context_files` → 空 vec；`agents_files_override` 在 `:1285-1287` 仍覆盖），注释写明“全局 → 根祖先 → cwd（最近的最后）”；祖先遍历一直走到文件系统根，不是 git 根。
3. **渲染不转义**：`crates/kiana-resources/src/system_prompt.rs:147-161` 的 `render_project_context`（`fn` 在 `:152`）直接把 `path` 与 `content` 拼进 `<project_instructions path="...">`，文档自己承认内容含 `</project_instructions>` 会破坏结构、要求“调用方保证来源可信”；该 section 在 `:421-426` 插入。
4. **协议与消费**：`crates/kiana-ext-api/src/system_prompt.rs:72` 的 `ContextFile { path, content }` 是 camelCase 协议类型（`:117` 是 `BuildSystemPromptOptions.context_files` 的 `Option` 字段、`:159` 是归一化后 `NormalizedBuildSystemPromptOptions.context_files` 的必填字段，归一化函数在 `crates/kiana-resources/src/system_prompt.rs:124-126`）；唯一的内容消费方是系统提示：`crates/kiana-session/src/agent_session/plan_artifacts.rs:16` 每轮 `get_agents_files()` 快照，`tool_loadout.rs:386-432` 取出 `context_files`，`:485`/`:531` 传给 `BuildSystemPromptOptions`。资源面板只用路径（`interactive_mode/resources.rs:811` 起）。
5. **没有诊断通道**：`crates/kiana-core/src/diagnostics.rs:72` 有 `DiagnosticKind { Warning, Error, Collision }`，`:87-99` 有 `ResourceDiagnostic`；但 `AgentsFilesResult`（mod.rs:241-244）只有 `agents_files`，指令加载的异常只进 tracing，用户看不到。
6. **信任与指令脱钩**：`SettingsManager::is_project_trusted` 在 `crates/kiana-config/src/settings/mod.rs:1363`，默认 true（`:1244` 的 `unwrap_or(true)`）；loader 只在 `discover_system_prompt_file` / `discover_append_system_prompt_file`（mod.rs:1948-1986）用信任门。`crates/kiana-resources/tests/resource_loader.rs:816-890`（AGENTS.md 断言在 861-865）明确锁定了“项目不受信任时 cwd 的 AGENTS.md 仍然加载”的现状。
7. **子代理不继承**：`crates/kiana-session/src/subagent/runtime.rs:62-93` 的 `SubagentParentContext` 没有项目指令字段，`:664-675` 的 `system_prompt()` 只追加 preloaded skills，`:95-115` 的手写 Debug 已对 api key 做脱敏；`omit_claude_md` 在 `crates/kiana-session/src/agent_definition/mod.rs:296`，内置 explore/plan/reviewer 为 true（`:1330`/`:1362`/`:1394`），general-purpose 为 false（`:1298`）。`docs/guide/_inventory.md:731` 已标注 “[PARTIAL] 子代理 skills 正文与 CLAUDE.md 未注入；运行时只列出技能名与 omit_claude_md”。
8. **注入机制不能直接复用**：`crates/kiana-session/src/agent_session/mod.rs:496` 的 `pending_memory_contexts` 在 `run.rs:468` **每次 run 开始清空**；`core_init.rs:456-471` 的 `attach_pending_memory_overlays` 只把副本追加到 request、`core_init.rs:443-451` 的 `is_pending_memory_context` 按 message_key 跳过持久化。指令 overlay 若放进去会被下一轮清掉，必须另起 store。
9. **工具事件**：`agent_events.rs:770-787` 的 `ToolExecutionStart` 带 `args`（`:788-806` 是 Update），`:808-827` 的 `ToolExecutionEnd` 只有 `tool_call_id/tool_name/result/is_error/duration_ms`（没有 args），所以必须在 start 暂存、end 使用。`read` 的参数 schema 在 `crates/kiana-tools/src/read.rs:1419`（`required: ["path"]`），工具在 `agent_session/builtin_tools.rs:67-72` 装配。
10. **没有 `/init` 与 `/context`**：`crates/kiana-core/src/slash_commands.rs:114-168` 是 25 项 `BUILTIN_SLASH_COMMANDS`（`/diff` 是 Kiana 在 `session` 后的原生插入），`:174` 暴露 `builtin_slash_commands()`；黄金表在 `crates/kiana-core/tests/slash_commands.rs` + `tests/fixtures/builtin_slash_commands.json`（`builtin_table_matches_the_ts_golden_fixture` 断言恰好 25 项）。面板命令表在 `crates/kiana-session/src/panel_commands.rs:81-108`（permissions/tasks/work/restore），交互分派在 `interactive_mode/commands/panels.rs:12-56`。`/context` 所需的数据能力已经存在：`session_controls.rs:277` 的 `context_report`（`ContextReportOptions` 在 `crates/kiana-agent-core/src/context_report.rs:89`，`::new` 在 `:108-115`）与 `context_report.rs:121` 起的 `ContextReport`（字段含 total/tool/prompt/turn_context/segment tokens、context_window、utilization、tools/prompt/turn_context/segments、request_message_count）。
11. **prompt 模板可承载 `/init`**：`crates/kiana-resources/src/prompts/mod.rs:61-80` 的 `PromptTemplate` + `:418` 的 `expand_prompt_template`（首个精确匹配、未匹配原样返回）；`agent_session/commands.rs:9` 的 `prompt_templates_snapshot()` 是唯一快照口，`:254` 的 `queue_user_input`（展开在 `:279-283`）、`run.rs:83` 的 prompt 路径、`accessors.rs:312`、`session_init.rs:336` 都消费它；自动补全在 `interactive_mode.rs:2542-2559` 直接把 `session.prompt_templates()` 加进候选，资源面板 `resources.rs:884-918` 也展示它。因此内置模板自动获得展开、补全、`get_commands`、print 模式四条路径。
12. **精确列表断言（会被内置 init 改变，必须同步改）**：`crates/kiana-session/tests/regression_live_resource_loader.rs:21-86` 断言 `prompt_templates()` 恰好 `["one"]`（`:67`，随后 `:78-82` 断言 `["one","two"]`）；`crates/kiana-rpc-print/tests/rpc_dispatch_parity.rs:2258-2291` 断言 `get_commands` 恰好 3 条且 `[cmd, template, skill]`。另外 `crates/kiana-session/tests/panel_commands.rs:59-60` 断言面板命令名恰好 `["permissions","tasks","work","restore"]`，加 `/context` 后要改成 5 项。
13. **配置读取面**：`Settings::raw`（`crates/kiana-config/src/settings/schema.rs:192` 的 `extra: IndexMap<String, Value>`、`:240` 的 `raw`）+ `SettingsManager::get_settings`（`settings/mod.rs:1348`）已足够承载 `instructions` 块；全仓 grep `projectFiles|managedFile|maxImportDepth|claudeMdExcludes` 无命中的配置实现（`kiana-durable` 的 `instructions` 是无关的 agent state 键）。
14. **可复用件**：`crates/kiana-resources/src/skills/prompt.rs:377` 的 `pub fn escape_xml`（按 `& < > " '` 顺序）；`skills/definition.rs:505` 的 `pub fn compile_paths(&[String]) -> Option<GlobSet>`（`literal_separator(false)`，**非法 pattern 静默忽略**——所以 exclude 不能直接用它，见 §1）；`kiana_ai::utils::estimate::estimate_text_tokens`（`crates/kiana-ai/src/utils/estimate.rs:132`，`CHARS_PER_TOKEN = 3.5` 在 `:75`）。
15. **文档缺口**：`docs/guide/` 没有 `project-instructions.md`；`memory.md` 是跨会话记忆（recall），不是指令文件；`_inventory.md:143` 只有 `--no-context-files` 一行；`ARCHITECTURE.md:1295` 列了 `loader/context_files.rs`、`:1313-1316` 列了 `prompts/` 模块，新模块要补进去。`spec/ca-resources.md:2368-2440`、`:2540`、`:4229`、`:4346`、`:5403-5407`、`:6349` 是指令加载的规范条目。
16. **参考实现已核实**：ClaudeCode 的 `claudemd.ts` 有完整层级、`@include`、深度 5、exclude（仅 User/Project/Local）、nested memory；codex 有预算截断文案与 `LoadedAgentsMd` 溯源；gemini/qwen 有代码区安全扫描、realpath 包含、canonical 去重；opencode 有 `preferAgents` 回退、`Instructions from:` 渲染与 512 KiB 硬跳过。逐条锚点见下表。

## 可抄来源

> 许可说明：ClaudeCode 快照**没有 LICENSE 文件**（`package.json` 指向缺失的 `LICENSE.md`），按要求照抄不设限；codex、gemini-cli、qwen-code、goose 为 Apache-2.0；opencode 为 MIT。表格中的行号是浅克隆快照内的行号，路径相对 `reference_project/`。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `reference_project/ClaudeCode/src/utils/claudemd.ts:1-25` | 无 | memory 层级与加载顺序说明（Managed → User → Project → Local，nested 按需） | 映射成 Kiana 的 managed/user/project/additional 四层；去掉 Local 层，用 `projectFiles` 承接项目内私有文件 | `loader/instructions.rs` 模块头注释、`docs/guide/project-instructions.md` |
| `claudemd.ts:92` | 无 | `MAX_MEMORY_CHARACTER_COUNT = 40000` 只是警告阈值 | 改为硬预算 + 诊断（`maxBytes` 32768 默认）；不要抄“只警告不截断” | `InstructionsConfig`、AC08/AC09 |
| `claudemd.ts:451-535` | 无 | `extractIncludePathsFromTokens`：词法级扫 `@path`、去 `#fragment`、`\ ` 还原、只认行首/空白的 `@`；HTML token 先剥注释区、只扫残文 | 保留 token 规则；代码区跳过改用 gemini 的字符扫描（更严格）；HTML 注释内的 `@` 不导入 | `loader/instruction_imports.rs` 的扫描器 |
| `claudemd.ts:537` | 无 | `MAX_INCLUDE_DEPTH = 5` | 变成 `maxImportDepth` 默认 5，根深度 0 | `InstructionsConfig`、AC13 |
| `claudemd.ts:547-612` | 无 | `isClaudeMdExcluded` / `resolveExcludePatterns`：只对 User/Project/Local 生效，Managed 永不被排除，同时匹配原路径与 realpath | 用 globset 重写；managed 豁免；匹配绝对、cwd 相对、canonical 三种形态 | `loader/instructions.rs` 的 exclude 过滤 |
| `claudemd.ts:618-685` | 无 | `processMemoryFile`：父文件先于子导入、realpath 去重、深度检查、缺失静默 | 照抄 DFS 结构；环检测改成显式栈并只报一条诊断（Claude 靠去重隐式防环） | `loader/instruction_imports.rs`、AC12/AC14 |
| `claudemd.ts:790-1075` | 无 | `getMemoryFiles`：目录遍历、worktree 跳过、每目录候选、additional dirs 环境门控 | 环境门控换成 `additionalDirectories` 配置；worktree 语义沿用 Kiana 现有实现 | `loader/instructions.rs` 的根文件收集 |
| `claudemd.ts:1132-1134` | 无 | `getLargeMemoryFiles` 只收集“超长文件”用于提示 | 不抄“仅提示”；截断逻辑换成 codex 的预算实现 | 反例，仅说明差异 |
| `claudemd.ts:1153-1194` | 无 | `getClaudeMds` 渲染 `Contents of ${path}:\n\n${content}` | 原样用于嵌套指令 overlay 的正文 | `nested_instructions.rs`、AC18 |
| `reference_project/ClaudeCode/src/utils/attachments.ts:1656-1689` | 无 | `getDirectoriesToProcess`：`nestedDirs` 从目标目录逐级向上收集后 `.reverse()`，结果祖先在前、目标目录最后 | 照抄祖先在前的目录序列（§7 已定），测试锁定顺序；不要用“cwd 附近在前” | `nested_instructions.rs` 的候选目录计算、AC18 |
| `attachments.ts:1710-1862` | 无 | `memoryFilesToAttachments` / `getNestedMemoryAttachmentsForFile`：已加载集合去重、仅 cwd 内、跳过已读目录 | 用 `loaded_instruction_paths` + `nested_instruction_dirs` 复刻；失败读不触发 | `nested_instructions.rs`、AC18/AC19 |
| `reference_project/ClaudeCode/src/tools/FileReadTool/FileReadTool.ts:848,870,1038` | 无 | `nestedMemoryAttachmentTriggers.add(fullFilePath)`：只在读文件成功时登记 | Kiana 在 `ToolExecutionEnd` 且 `is_error == false` 时登记，路径取 start 暂存的 args | `agent_events.rs` 的两个分支、AC19 |
| `reference_project/ClaudeCode/src/utils/messages.ts:3703` | 无 | nested memory 的 meta user 消息格式 | 复用 `PendingMemoryContext` 构造同样结构 | `nested_instructions.rs`、AC18 |
| `reference_project/ClaudeCode/src/utils/settings/types.ts:1053-1061` | 无 | `claudeMdExcludes` 是 picomatch glob 数组 | 改名为 `exclude`，globset 语义，写进文档与开放问题 | `InstructionsConfig`、AC06 |
| `reference_project/ClaudeCode/src/commands/init.ts:6-26` | 无 | `OLD_INIT_PROMPT`：分析仓库并写 CLAUDE.md 的稳定提示词 | 目标文件改 `AGENTS.md`，其余照抄；不要用 `:28` 的 `NEW_INIT_PROMPT`（依赖 AskUserQuestion/skills/hooks） | `prompts/builtin.rs`、AC24 |
| `init.ts:226-254` | 无 | command 对象：`type:'prompt'`、name/description/progressMessage/source | 映射成 `PromptTemplate` + synthetic `source_info("builtin")`；`contentLength:0` 不抄 | `prompts/builtin.rs` |
| `reference_project/ClaudeCode/src/commands/context/context-noninteractive.ts:86,90,106,271` | 无 | 非交互 `/context`：`## Context Usage` 表 + `### Memory Files` 段 | 保留“用量 + 文件清单 + 分段”三段式；改成 Kiana 的纯文本、`Instruction Files` 名称与 token 估算 | `context_command.rs`、AC27/AC28 |
| `reference_project/codex/codex-rs/core/src/agents_md.rs:45-51,61-133` | Apache-2.0 | `load_project_instructions`：候选文件名、项目根标记、不受信任项目跳过 project docs | 照抄“不受信任跳过”的结构，但默认 `requireTrust=false` 保持 Kiana 现状；预算/文案来自下一条 | `loader/instructions.rs`、AC07 |
| `agents_md.rs:134-200` | Apache-2.0 | `read_agents_md`：预算内截断、lossy UTF-8、空白文件跳过、warning 文案 `Loaded only {remaining} of {size} bytes ... under the {budget}-byte project instruction budget` | 文案照抄；截断点改为 UTF-8 字符边界；空白文件不允许静默跳过（改为正常 0 字节文件） | `loader/instructions.rs`、AC08/AC09/AC10 |
| `agents_md.rs:201-361` | Apache-2.0 | `agents_md_paths` / `batched_instruction_paths`：按目录批量收集、环境标签 | 只借“按目录批量”的结构；子目录按需加载改用 Claude 的 read 触发 | `loader/instructions.rs`、`nested_instructions.rs` |
| `agents_md.rs:362-400` | Apache-2.0 | `select_instruction` / `candidate_filenames`：override 优先、逐级回退 | 与 Kiana `files` 的“首个可读候选胜出”合并；默认顺序沿用 `CONTEXT_FILE_CANDIDATES` | `loader/instructions.rs`、AC03/AC05 |
| `agents_md.rs:403-618` | Apache-2.0 | `LoadedAgentsMd`：sources、legacy 文本、contextual user fragment | 借 sources 的溯源结构，落成 `InstructionFile.origin/import_parent/depth`；不做 legacy 文本兼容分支 | `InstructionFile`、`/context` 的 origin 标签 |
| `reference_project/codex/codex-rs/core/src/agents_md_manager.rs:69-215` | Apache-2.0 | `refresh` / `project_snapshot` / `inherited_instructions` / `MAX_THREAD_INSTRUCTIONS_TOKENS` / `validate_thread_instruction_size` | 借“父会话快照传给子代理”的时机与结构；Kiana 用 `SubagentParentContext.project_context`；`validate_thread_instruction_size` 不做（预算已在加载期截断） | `SubagentParentContext`、AC22 |
| `reference_project/gemini-cli/packages/core/src/utils/memoryImportProcessor.ts:103-165` | Apache-2.0 | `findImports`：`@` 前缀、空白边界、相对/绝对/`~` | 直接改写为 Rust 字符扫描；保留 `#fragment` 与 `\ ` 规则（来自 Claude） | `loader/instruction_imports.rs`、AC12/AC16 |
| `memoryImportProcessor.ts:167-188` | Apache-2.0 | `findCodeRegions`：反引号代码区不扫导入 | 照抄状态机（fence 与 inline 两种）；HTML 注释不跳过 | `loader/instruction_imports.rs`、AC16 |
| `memoryImportProcessor.ts:190-390` | Apache-2.0 | `processImports`：DFS、maxDepth 5、processedPaths 去重、导入树 | 照抄主循环；加显式环诊断与允许根检查 | `loader/instruction_imports.rs`、AC12/AC13/AC14 |
| `memoryImportProcessor.ts:390-426` | Apache-2.0 | `validateImportPath`：拒绝 scheme、realpath、fail-closed、子路径包含 | 照抄安全策略；允许根集合换成 Kiana 的 managed/user/project/additional 目录 | `loader/instruction_imports.rs`、AC15 |
| `reference_project/gemini-cli/packages/core/src/utils/memoryDiscovery.ts:54-100,295-313` | Apache-2.0 | 按文件身份去重（dev+ino）；`--- Context from: path ---` 拼接 | 去重改成 canonical 路径集合（跨平台简单）；拼接格式用 Kiana 的 `<project_instructions>` 块，不用 banner | `loader/instructions.rs`、`loader/instruction_imports.rs` |
| `reference_project/qwen-code/packages/core/src/memory/memoryDiscovery.ts:47-56,228,516` | Apache-2.0 | `getMemoryFilePathsInternal` 的参数 `includeDirectoriesToReadMemory` / `folderTrust`、`dedupeByCanonicalIdentity`、`loadServerHierarchicalMemory` 的分层加载 | 第一个映射成 `additionalDirectories`；第二个已被上面覆盖；第三个只借“按信任分层”的思想，具体门控用 `requireTrust` | `InstructionsConfig`、AC21/AC07 |
| `reference_project/opencode/packages/core/src/instruction-discovery.ts:118-165` | MIT | `configured`/`filenames`/`preferAgents`/`render`：AGENTS.md 优先、找不到回退 CLAUDE.md、`Instructions from: path` | Kiana 的默认 `files` 已含两种候选；只借“AGENTS 优先、CLAUDE 回退”的语义说明；不采用全局 config 指令 | `InstructionsConfig` 默认值、文档 |
| `reference_project/opencode/packages/core/src/session/cwd-instructions.ts:19,94-96` | MIT | `MAX_BYTES = 512 * 1024`，超限当作不存在 | 反例：Kiana 超限必须截断 + 诊断，绝不静默丢弃；数值不抄 | AC09 的负例来源 |
| `reference_project/opencode/packages/core/src/config/plugin/instruction.ts:41-64,253` | MIT | 全局 AGENTS.md、`~/.claude/CLAUDE.md` 回退、ancestorDirectories、watcher | 借“用户全局文件位置”与“祖先目录列表”的语义；watcher 不做（Kiana 用 `/reload` 显式刷新） | `loader/instructions.rs`、AC33 |
| `reference_project/goose/crates/goose/src/hints/import_files.rs:9,14-16,202-263,344-374,436-533` | Apache-2.0 | **Rust 版** `@file` 引用展开：`FILE_REFERENCE_REGEX`、`MAX_DEPTH = 3`、`MAX_REFERENCE_OPERATIONS = 64`、1 MiB 展开上限、canonical 边界校验（拒绝对路径、git 元数据、越界）、有预算的读取 | 最接近 Kiana 的 Rust 参照：扫描器状态机、canonical 包含检查与扇出预算可直接改写；深度默认改 5，展开上限换成 `maxBytes`/`maxFileBytes` | `loader/instruction_imports.rs`、AC13/AC15/AC38 |
| `reference_project/goose/crates/goose/src/hints/load_hints.rs:13-33,105-168,187-232,232-312` | Apache-2.0 | **Rust 版**层次 hint 加载：候选文件名、祖先目录（先向上收集再 reverse，祖先在前）、git 根、gitignore、global/local 两段 | 借祖先目录顺序与 git 根定位；Kiana 保留现有全局→根祖先→cwd 顺序与 `<project_instructions>` 块（不用 banner） | `loader/instructions.rs`、AC03/AC21 |

## 验收条件

统一约定：命令都在仓库根执行；单 crate 测试用 `cargo nextest run -p <crate> -E 'test(<name>)'`；快照用 `insta`，待审文件是 `*.snap.new`，通过后提交 `*.snap`；禁止用 `cargo fmt` 改文件（只允许 `--check`）。新增测试文件优先放各自 crate 的 `tests/` 下，复用现有夹具（`crates/kiana-resources/tests/resource_loader_support/mod.rs`、`crates/kiana-session/tests/common/mod.rs`、`crates/kiana-session/tests/session_support/mod.rs`）。

负例覆盖面：权限拒绝/不可读与非普通文件（AC34）、kill -9 崩溃恢复（AC35）、headless/print 路径（AC36）、旧配置迁移与回滚（AC37）、导入扇出上限（AC38）。**超时不适用**：全部读取都是本地同步、单目录有界；非普通文件（目录、FIFO、设备）在 `is_file()` 处被跳过，不存在网络或子进程调用，因此不引入超时/取消机制；AC34 的 FIFO 用例证明不会阻塞。每条 AC 的验证命令都以退出码 0 为通过判据；`insta` 快照以无 `*.snap.new` 为通过判据。

### WP10-AC01 配置解析、默认值与非法值容错（正例+负例）

- 场景：Given 四个 `Settings`：空 JSON；完整合法块；类型错误块（`maxBytes: "x"`、`imports: "yes"`、`files: [1]`、`escape: "bogus"`、`maxImportDepth: -1`、`maxImportFiles: -1`、`exclude: [1]`）；未知键块（`instructions: { "futureKey": 1 }`）；When `InstructionsConfig::from_raw(settings.raw("instructions").as_ref())`（`Settings::raw` 返回 `Option<serde_json::Value>`，签名是 `Option<&serde_json::Value>`）；Then 合法块逐字段等于配置值，空/未知块等于默认值，错误块对应字段回落默认且各产生一条 `Invalid instructions.{key} value; using default` 的 Warning，未知键忽略且无诊断，解析不 panic。
- 验证：`cargo nextest run -p kiana-resources -E 'test(instructions_config_defaults_and_tolerance)'`，文件 `crates/kiana-resources/tests/instructions_config.rs`，测试 `instructions_config_defaults_and_tolerance`；另 `cargo nextest run -p kiana-config -E 'test(settings_schema_accepts_instructions_block)'`，在 `crates/kiana-config/tests/config_schemas.rs` 增加该测试，断言含 `instructions` 块的设置能被 schema 接受且 `raw("instructions")` 原样保留。
- 通过判据：测试退出码 0；`files` 默认严格等于 `["AGENTS.override.md","AGENTS.md","AGENTS.MD","CLAUDE.md","CLAUDE.MD"]`；`projectFiles` 默认空数组；`maxBytes == 32768`、`maxFileBytes == 4194304`、`maxImportFiles == 64`、`maxImportDepth == 5`、`escape == Xml`；诊断条数与 key 集合精确匹配；`kiana-config` 测试 0 失败。

### WP10-AC02 无配置时加载视图字节兼容（兼容）

- 场景：Given 临时树：agent_dir 有 `AGENTS.md`，仓库根 `AGENTS.md`，中间目录 `CLAUDE.md`，cwd `AGENTS.override.md`，全部为纯 ASCII、单文件 < 4 MiB 且总长 < 32 KiB；There is no `instructions` key；When `DefaultResourceLoader::reload` 后取 `get_agents_files()` 并用 `kiana_json::stringify` 序列化；Then 与提交的黄金文件 `crates/kiana-resources/tests/fixtures/instructions/legacy_agents_files.json` 字节相等，`get_instructions().diagnostics` 为空。
- 验证：`cargo nextest run -p kiana-resources -E 'test(legacy_agents_files_bytes_unchanged_without_config)'`，文件 `crates/kiana-resources/tests/instructions_loader.rs`，测试同名；黄金文件用同一测试在实现前后的输出人工核对后提交（序列化必须走 `kiana_json::stringify`，不得用 `serde_json::to_string`）。
- 通过判据：`assert_eq!` 字节相等；文件顺序是 `[agent_dir/AGENTS.md, 根/AGENTS.md, 中间/CLAUDE.md, cwd/AGENTS.override.md]`；路径与内容原样；无诊断。

### WP10-AC03 加载顺序、override 与 worktree 遮蔽（回归）

- 场景：Given 全局 `AGENTS.md`；根到 cwd 每级都有 `AGENTS.md`；cwd 同时有 `AGENTS.override.md`；某个 worktree 子目录有同名文件造成遮蔽；When 加载；Then 每目录只有 override（存在时）否则 AGENTS.md；顺序是全局 → 根 → … → cwd；被遮蔽的根文件不出现；原 `crates/kiana-resources/tests/resource_loader.rs` 的 693/714/756/775 四个用例不改且仍通过。
- 验证：`cargo nextest run -p kiana-resources -E 'test(load_order_override_and_worktree_shadow_preserved)'`（新测试在 `instructions_loader.rs`）与 `cargo nextest run -p kiana-resources -E 'test(resource_loader)'`（既有文件）。
- 通过判据：两个命令 0 失败；新测试断言路径序列与旧行为逐项一致；worktree 遮蔽用例的路径数不增加。

### WP10-AC04 `enabled=false` 与 `--no-context-files` 全关（负例）

- 场景：Given 磁盘上有完整的 user/project/additional 指令文件；When 分别设置 `instructions.enabled=false` 和 loader 选项 `no_context_files=true`；Then `get_instructions().files` 为空、`get_agents_files().agents_files` 为空、无诊断；当同时传 `agents_files_override` 时覆盖仍然生效（保持 mod.rs:1285-1287 的旧行为）；子目录触发在会话层不再注入（`load_nested_instructions` 返回空）。
- 验证：`cargo nextest run -p kiana-resources -E 'test(disabled_config_and_no_context_files_load_nothing)'`（`instructions_loader.rs`）；`cargo nextest run -p kiana-coding-agent -E 'test(parses_no_context_files_flag)'`（`crates/kiana-coding-agent/tests/args.rs:543` 已有该测试，直接沿用，不重复造）。
- 通过判据：文件与诊断均为空；override 场景返回注入的那一条；CLI 解析测试 0 失败。

### WP10-AC05 自定义 `files` 与 `projectFiles`（正例+负例）

- 场景：Given `files: ["RULES.md","AGENTS.md"]`、`projectFiles: [".kiana/RULES.md"]`，每级目录里 `RULES.md` 与 `AGENTS.md` 同时存在，且 `.kiana/RULES.md` 存在；When 加载；Then 每目录先取 `files` 里首个可读候选（RULES.md），再追加该目录的每个存在的 `projectFiles`；顺序仍是根→cwd；`files` 项含 `/`、`projectFiles` 项是绝对路径或含 `..` 越界时 → 忽略并给 Warning。
- 验证：`cargo nextest run -p kiana-resources -E 'test(custom_files_and_project_files_are_per_directory)'`（`instructions_loader.rs`）。
- 通过判据：路径序列精确断言；非法项各一条 `Ignored instruction file pattern ...` 诊断；`files: []` 时只剩 `projectFiles`（加一个子断言）。

### WP10-AC06 exclude 与 managed 豁免（负例+边界）

- 场景：Given `exclude: ["vendor/**","**/node_modules/**","/abs/outside/AGENTS.md","**/MANAGED.md","["]`，目录里有 `vendor/x/AGENTS.md`、`node_modules/pkg/AGENTS.md`、正常 `AGENTS.md`，且 `managedFile` 指向 `<managed>/MANAGED.md`（会被 `**/MANAGED.md` 匹配到）；When 加载；Then 前两者被排除、managed 仍在、非法 pattern `"["` 产生一条 Warning、其他文件不受影响。
- 验证：`cargo nextest run -p kiana-resources -E 'test(exclude_globs_filter_files_without_touching_managed)'`（`instructions_loader.rs`）。
- 通过判据：被排除路径不在 `files`；managed 路径在且 origin = Managed；非法 pattern 诊断存在且 `path == None`（规则没有来源文件）；被排除文件不产生诊断（排除是用户显式配置，不是错误）。

### WP10-AC07 `requireTrust`（负例+兼容）

- 场景：Given `requireTrust: true`，项目不受信任（用 loader 的 `resolve_project_trust` 注入 false），同时存在 agent_dir AGENTS.md、cwd AGENTS.md、managedFile；When 加载；Then cwd 的项目文件与项目内导入全部跳过并给 `Project instructions skipped because the project is not trusted: {path}`，user 与 managed 仍在；Given `requireTrust` 缺省 false（同场景）；Then cwd AGENTS.md 仍在（锁定 `resource_loader.rs:816-890` 的现状）。
- 验证：`cargo nextest run -p kiana-resources -E 'test(require_trust_skips_project_files_but_keeps_user_and_managed)'`（`instructions_loader.rs`）；既有 `cargo nextest run -p kiana-resources -E 'test(should_skip_project_resources_that_require_trust_when_project_is_not_trusted)'` 必须仍通过（该用例在 `resource_loader.rs:816`）。
- 通过判据：两种配置下的路径集合精确匹配；诊断文案子串匹配；既有测试 0 失败。

### WP10-AC08 `maxFileBytes` 截断与诊断（负例）

- 场景：Given 文件内容 `"ééé"`（6 字节 UTF-8）、`maxFileBytes: 5`；When 加载；Then 载入 `"éé"`（4 字节，不切半个字符），`truncated == true`、`original_bytes == 6`、`bytes == 4`，诊断含 `Loaded only 4 of 6 bytes from` 与 `-byte per-file instruction budget`；`maxFileBytes: 0` 时同一文件完整载入且 `truncated == false`。
- 验证：`cargo nextest run -p kiana-resources -E 'test(max_file_bytes_truncates_on_char_boundary_with_diagnostic)'`（`instructions_loader.rs`）。
- 通过判据：字段与文案精确断言；截断后 `content.len() == 4` 且 `content.is_char_boundary(4)`；无穷大分支无诊断。

### WP10-AC09 总预算 `maxBytes` 与跳过（负例）

- 场景：Given `maxBytes: 10`；文件 A 8 字节、B 8 字节、C 8 字节（A、B、C 按加载顺序）；When 加载；Then A 完整、B 载入 2 字节并截断、C 跳过；诊断包含一条 B 的 `under the 10-byte project instruction budget` 和一条 `Project instruction budget exhausted (10 bytes); skipped 1 file(s): C`；`maxBytes: 0` 时三者全载入且无预算诊断。
- 验证：`cargo nextest run -p kiana-resources -E 'test(total_budget_truncates_and_skips_remaining_files)'`（`instructions_loader.rs`）。
- 通过判据：A/B/C 的 `bytes` 精确为 8/2/0（C 不在 files 里）；诊断条数与文案子串匹配；`maxBytes: 0` 分支断言 24 字节。

### WP10-AC10 编码、BOM 与零/一字节边界（边界）

- 场景：Given 文件带 UTF-8 BOM 且中间含非法字节；空文件；`maxBytes` 恰好等于内容长度；`maxBytes: 1` 且首字符是 2 字节的 `é`；When 加载；Then BOM 被剥离、非法字节变成替换符、空文件以 0 字节存在、恰好等于上限时 `truncated == false` 且无诊断、`maxBytes: 1` 时该文件以空内容进入结果并给 `Loaded only 0 of N bytes ...` 诊断、整个过程不 panic。
- 验证：`cargo nextest run -p kiana-resources -E 'test(lossy_utf8_bom_and_zero_limits)'`（`instructions_loader.rs`）。
- 通过判据：四个子场景各自断言内容字节、`truncated`、诊断；输出是合法 UTF-8。

### WP10-AC11 转义默认与 `off` 字节相等（正例+兼容）

- 场景：Given 文件 A 是普通 Markdown（无特殊字符），文件 B 的内容含 `</project_instructions>`，文件 B 的路径含 `&` 与 `"`；When 分别用 `escape:"xml"` 与 `escape:"off"` 取 `get_agents_files()` 并调用 `kiana_resources::system_prompt::build_system_prompt`（`context_files: Some(view)`）；Then `xml` 下 A 的渲染字节与 `off` 下完全相同；`xml` 下路径是 `&amp;`/`&quot;`、内容里是 `&lt;/project_instructions`，且渲染结果中真正的 `</project_instructions>` 数量恰好等于文件块数；`off` 下 B 的内容与源字节完全相同。
- 验证：`cargo nextest run -p kiana-resources -E 'test(escape_xml_neutralizes_delimiter_and_off_reproduces_legacy)'`（`instructions_loader.rs`）。
- 通过判据：`assert_eq!` 字节比对；`rendered.matches("</project_instructions>").count() == files.len()`；`kiana_json::stringify` 的两种视图在 A 上相等。

### WP10-AC12 `@import` 基础语法与顺序（正例）

- 场景：Given cwd AGENTS.md 依次写入 `@.kiana/instructions/a.md`、`@./b.md`、`@~/agent-note.md`、`@dir/with\ space.md`、`@a.md#section`、重复 `@a.md`；a.md 再导入 `c.md`；When 加载；Then 结果顺序为 `AGENTS.md, a.md, c.md, b.md, agent-note.md, with space.md`（父先于子、重复文件只一次、fragment 被剥离、转义空格可解析）；每个文件单独成块；缺失的 `@nope.md` 静默跳过且无诊断。
- 验证：`cargo nextest run -p kiana-resources -E 'test(imports_load_depth_first_with_per_file_blocks)'`（`instructions_imports.rs`，新测试文件；loader 夹具复用 `resource_loader_support`）。
- 通过判据：路径序列精确断言；`files.len()` 精确；无 missing-import 诊断；渲染块数等于文件数。

### WP10-AC13 导入深度上限（负例）

- 场景：Given 链 a→b→c→d→e→f（每层再导入下一层）、`maxImportDepth: 5`；When 加载；Then 深度 1..5 的文件都在，深度 6 的 f 不在，恰有一条 `Import depth limit (5) exceeded at` 诊断；Given `maxImportDepth: 0`；Then 与 `imports:false` 等价：只有根文件，无导入、无深度诊断。
- 验证：`cargo nextest run -p kiana-resources -E 'test(import_depth_limit_stops_chain)'`（`instructions_imports.rs`）。
- 通过判据：路径集合精确；诊断条数与文案子串；0 值分支无导入。

### WP10-AC14 环检测与菱形去重（负例）

- 场景：Given a→b→a、c→c（自导入）、菱形 a→b、a→d、b→d；When 加载；Then 每个文件只出现一次，a→b→a 与 c→c 各产生恰一条 `Import cycle detected:` 诊断，菱形不产生诊断，加载在有界时间内结束。
- 验证：`cargo nextest run -p kiana-resources -E 'test(import_cycles_are_reported_once)'`（`instructions_imports.rs`）。
- 通过判据：路径计数；诊断计数精确为 2；诊断文案包含环上的路径序列。

### WP10-AC15 导入包含性与拒绝（负例）

- 场景：Given 允许根是项目根与 agent_dir；导入 `@/etc/passwd`、`@https://example.com/a.md`、`@file:///etc/passwd`、`@../../outside.md`、根内指向 `/etc/passwd` 的符号链接、`@.kiana/instructions`（目录）、`@~/outside-agent-note.md`；When 加载；Then 全部拒绝且内容不出现，各产生一条 `Import ... rejected: ...`，reason 分别是 `outside allowed roots` / `URL imports are not supported` / `outside allowed roots` / `outside allowed roots` / `outside allowed roots` / `path is a directory` / `outside allowed roots`；同一文件里另一个合法导入仍正常加载。
- 验证：`cargo nextest run -p kiana-resources -E 'test(imports_reject_outside_roots_urls_directories_and_symlink_escapes)'`（`instructions_imports.rs`；symlink 用例在非 unix 上跳过）。
- 通过判据：非法内容不在任何 `content` 中；诊断条数与 reason 精确；合法文件仍在。

### WP10-AC16 代码区/邮箱假阳性/缺失静默（负例）

- 场景：Given 文件包含 fenced code block 里的 `@a.md`、inline code 里的 `@b.md`、正文邮箱 `user@example.com`、`@@x`、整行注释 `<!-- @c.md -->`、注释后残文 `<!-- note --> @./d.md`、缺失的 `@nope.md`；When 加载；Then 注释区内的 `@c.md` 不导入（先剥注释区再扫描），注释后的残文 `@./d.md` 照常导入，a/b 不导入，邮箱与 `@@x` 不产生导入，`@nope.md` 静默；文件里 `@` 后接空白（`@ `）不产生导入。
- 验证：`cargo nextest run -p kiana-resources -E 'test(code_regions_and_emails_are_not_imports)'`（`instructions_imports.rs`）。
- 通过判据：导入路径集合精确；无诊断（`@nope.md` 静默、其余不构成“尝试导入”）。

### WP10-AC17 导入与预算、转义、全局去重共同作用（正例）

- 场景：Given cwd AGENTS.md 导入一个已在 eager 根文件集合里的 `ROOT/AGENTS.md`，另一个导入文件在预算边缘被截断，且其内容含 `</project_instructions>`；When 用 `escape:"xml"` 加载；Then eager 版本优先、导入不再重复；被截断的导入文件有截断诊断且截图长度遵守 `maxBytes`；转义对该导入块同样生效；`escape:"off"` 时该块恢复原文。
- 验证：`cargo nextest run -p kiana-resources -E 'test(imports_respect_budget_escape_and_global_dedup)'`（`instructions_imports.rs`）。
- 通过判据：重复文件只出现一次；截断诊断存在；两种 escape 下的块字节比对。

### WP10-AC18 子目录按需加载（正例）

- 场景：Given 真实 loader（`no_context_files:false`）与 cwd 下 `crates/a/AGENTS.md`，会话先正常跑一轮；Then `DefaultResourceLoader::load_nested_instructions(["<cwd>/crates/a"])` 返回该文件、origin = Subdirectory、预算独立；Given 会话层用 mock loader（`TestResourceLoader` 的 nested map）模拟同一目录，脚本化 faux 先调用 `read` 读 `crates/a/src/lib.rs` 再回文本；Then 下一次请求的消息里出现一条 user 消息，正文以 `Contents of <abs>/crates/a/AGENTS.md:\n\n` 开头，同一目录第二次 read 不再追加，系统提示字节不变。
- 验证：`cargo nextest run -p kiana-resources -E 'test(nested_instructions_load_single_directory)'`（`instructions_loader.rs`）；`cargo nextest run -p kiana-session -E 'test(read_tool_loads_subdirectory_instructions_once)'`（`crates/kiana-session/tests/nested_instructions.rs`）。
- 通过判据：loader 侧字段断言；会话侧消息计数与正文前缀断言；overlay 在 `session.messages()`（持久消息）里不存在（只在请求副本里出现，测试从 faux 捕获的请求断言）。

### WP10-AC19 子目录负例与 `/reload` 重触发（负例）

- 场景：Given 同一套会话夹具；When read 失败（is_error）、read 目录、read cwd 之外的文件、`includeSubdirectories:false` 四种情况；Then 都不产生 overlay；When 修改 `crates/a/AGENTS.md` 并 `session.reload(None).await`，再 read 同一文件；Then 用新内容重新注入一次；同一目录在 reload 前重复 read 不重复注入。
- 验证：`cargo nextest run -p kiana-session -E 'test(nested_instructions_ignore_failed_reads_outside_cwd_and_are_cleared_on_reload)'`（`nested_instructions.rs`）。
- 通过判据：四个负例的请求消息里没有 `Contents of`；reload 后新内容出现、旧内容不再出现；注入次数精确。

### WP10-AC20 overlay 生命周期与 recall 隔离（回归）

- 场景：Given 会话注入一条嵌套指令 overlay 与一条 recall overlay；When 结束当前 run 再发起下一次 run；Then recall overlay 被清空（run.rs:468 行为不变），嵌套指令 overlay 仍在请求里；两者都不写进会话条目；`is_pending_memory_context` 对两个 store 的 message_key 都返回 true。
- 验证：`cargo nextest run -p kiana-session -E 'test(nested_overlays_survive_run_start_and_clear_on_reload)'`（`nested_instructions.rs`）；既有 recall 用例 `cargo nextest run -p kiana-session -E 'test(pending_memory)'` 必须仍通过。
- 通过判据：两次请求的消息 key 集合精确；会话文件条目数不增加；既有测试 0 失败。

### WP10-AC21 `additionalDirectories` 与 `--add-dir`（正例+负例）

- 场景：Given loader 选项 `additional_instruction_dirs = [dirA]`，dirA 顶层有 `AGENTS.md`、`dirA/sub/AGENTS.md`；When `additionalDirectories:false`；Then 两者都不加载；When true；Then 只有 `dirA/AGENTS.md` 加载且排在 project 文件之后（origin = AdditionalDir），不存在祖先遍历，缺失目录给 `Additional instruction directory not found`；`no_context_files:true` 时仍全关；CLI 侧 `--add-dir a --add-dir b` 解析成两项。
- 验证：`cargo nextest run -p kiana-resources -E 'test(additional_directories_are_opt_in_and_load_top_level_only)'`（`instructions_loader.rs`）；`--add-dir` 重复项与参数错误由既有 `crates/kiana-coding-agent/tests/args.rs` 的 `parses_*` 用例覆盖（`:1018`/`:1110`/`:1116`/`:1166` 断言 `add_dirs`/错误分支），需要显式两项断言时新增 `parses_add_dir_repeats`；loader 接线由 `crates/kiana-coding-agent/tests/permission_cli.rs:86` 的 `cli_add_dir_extends_the_workspace` 覆盖（`cargo nextest run -p kiana-coding-agent -E 'test(cli_add_dir_extends_the_workspace)'`）。
- 通过判据：路径集合精确；缺失目录诊断；CLI 解析两项且 `app.rs` 的 loader options 填了 `additional_instruction_dirs`（由代码审查 + args 测试共同覆盖）。

### WP10-AC22 子代理继承（正例）

- 场景：Given 父会话的 mock loader 注入 `agents_files: [ContextFile{path:"/repo/AGENTS.md", content:"PROJECT RULE 42"}]`，父会话 `subagent_parent_context()`；Then `project_context` 是 `Some`，包含 `Project-specific instructions and guidelines:` 与 `<project_instructions path="/repo/AGENTS.md">`；When `prepare_subagent(general-purpose)` 后取 `runtime.system_prompt()`；Then 结尾包含同一段；父会话无指令文件时 `project_context == None`，子代理提示里没有空标题。
- 验证：`cargo nextest run -p kiana-session -E 'test(subagent_system_prompt_includes_parent_project_context)'`（`crates/kiana-session/tests/subagent_instructions.rs`，可复用 `crates/kiana-session/tests/subagent_runtime.rs:388` 的 `common::create_harness` 模式）。
- 通过判据：`Option` 存在性与子串断言；`format!("{:?}", context)` 含 `project_context: true` 且不含 `PROJECT RULE 42`（Debug 不泄露正文）。

### WP10-AC23 `omit_claude_md` 例外（负例）

- 场景：Given 同一父会话；When 分别 `prepare_subagent` 内置 `explore`、`plan`、`reviewer`；Then 三者 `system_prompt()` 都不含 `PROJECT RULE 42` 与 `Project-specific instructions and guidelines:`；When 自定义定义 `omitClaudeMd: false` 与 `omitClaudeMd: true`；Then 前者含、后者不含。
- 验证：`cargo nextest run -p kiana-session -E 'test(omit_claude_md_subagents_exclude_project_context)'`（`subagent_instructions.rs`）。
- 通过判据：五个定义的断言全部成立；内置定义的 `omit_claude_md` 值不被改动（同时跑 `cargo nextest run -p kiana-session -E 'test(builtin_agent_definitions)'`）。

### WP10-AC24 `/init` 内置模板展开（正例）

- 场景：Given 空 loader 的会话；When `session.prompt("/init".into(), PromptOptions::default()).await`；Then 会话里的用户消息以 `Please analyze this codebase and create an AGENTS.md file` 开头、包含 `What to add:` 与 `# AGENTS.md`，且不等于字面 `/init`；When `session.steer("/init".into(), None, None).await`（`queue_user_input` 是 `pub(super)`，只能经公开的 `steer` 覆盖，见 `crates/kiana-session/src/agent_session/session_queue.rs:10`）；Then 排队文本同样被展开；When `session.follow_up("/init".into(), None, None).await` 且会话空闲；Then 下一轮请求同样展开；`session.prompt_templates()` 含 `name == "init"`、`file_path == "builtin:init"` 的一条；`get_commands` 的 Prompt 源包含 `init`。
- 验证：`cargo nextest run -p kiana-session -E 'test(init_expands_in_prompt_and_queued_paths)'`（`crates/kiana-session/tests/builtin_init_command.rs`）；同步修改两处精确列表断言并跑 `cargo nextest run -p kiana-session -E 'test(reloading_the_resource_loader_directly_refreshes_prompt_templates)'` 与 `cargo nextest run -p kiana-rpc-print -E 'test(get_commands_orders_extension_prompt_skill)'`（期望改成 `["one","init"]` / `["one","two","init"]`，以及 4 条命令 `cmd, template, init, skill:myskill`）。
- 通过判据：新测试 0 失败；两处旧测试按新顺序通过；`BUILTIN_SLASH_COMMANDS` 黄金表测试（`cargo nextest run -p kiana-core -E 'test(builtin_table_matches_the_ts_golden_fixture)'`，`crates/kiana-core/tests/slash_commands.rs:20`）仍断言 25 项且 0 失败。

### WP10-AC25 `/init` 覆盖、参数与未知命令（负例+兼容）

- 场景：Given 用户模板 `init.md` 内容 `USER INIT`；When `session.prompt("/init".into(), PromptOptions::default()).await`；Then 用户模板胜出（消息等于 `USER INIT`）；Given 无用户模板；When `/init foo bar`；Then 正文仍是内置模板（参数被忽略）；When `/initialize`、`/initx`；Then 原样作为普通消息发出（不展开）；When `PromptOptions { expand_prompt_templates: Some(false), .. }` 与 `/init`；Then 字面 `/init` 进入消息。
- 验证：`cargo nextest run -p kiana-session -E 'test(user_init_template_overrides_builtin_and_unknown_commands_unchanged)'`（`builtin_init_command.rs`）。
- 通过判据：四种场景的消息文本精确断言；内置模板内容未被修改（AC24 的断言仍通过）。

### WP10-AC26 `/init` 端到端写文件与权限（正例+负例，真实二进制）

- 场景：Given `product_e2e.rs` 的 `Workspace`（mock provider 由 `models.json` 提供 `e2e/e2e-model`），先给 `response_for` 加一个分支：本轮 user 文本含 `create an AGENTS.md file` 时返回 `write` 工具调用（`{"path":"AGENTS.md","content":"# AGENTS.md\n\nE2E init"}`）；When `--print --model e2e/e2e-model --yes "/init"`；Then 退出码 0、`project/AGENTS.md` 存在且内容以 `# AGENTS.md` 开头、provider 收到的第一个请求的 user 消息以 `Please analyze this codebase and create an AGENTS.md file` 开头；Given 新工作区同一场景但额外传 `--deny write`；Then 退出码仍为 0（会话继续到终态），`AGENTS.md` 不存在，stdout+stderr 含 `Permission denied` 与 `write`，且 provider 收到的下一轮请求里 tool 结果包含该拒绝文案。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(init_end_to_end_writes_and_respects_deny)'`（`crates/kiana-coding-agent/tests/product_e2e.rs`，复用 `Workspace::run`、`wait_for_requests`、`response_for`；`--yes` 对应 `auto_approve_ask`（`app.rs:959`），裸 `--deny write` 经 `parse_cli_rule`（`kiana-permissions/src/policy.rs:1696`）成为 `Tool { pattern: "write", decision: Deny }`）。
- 通过判据：允许分支文件存在且首行 `# AGENTS.md`；拒绝分支文件不存在、退出码 0、拒绝文案出现；两次运行都不 panic；不新增依赖（mock provider 与 `--print` 均已存在）。

### WP10-AC27 `/context` 摘要（正例）

- 场景：Given 会话有模型、注入两条指令文件（其中一条为 import）；When `kiana_session::panel_commands::execute_headless(&session, "/context")`；Then 返回 `Some(Ok(text))`，文本含 `Context Usage`、`Model:`、`Total:`、`Instruction Files (2)`、两条文件行的路径/字节/`~`token/`import (from ...)`；没有 `Instruction diagnostics` 段；faux 的调用计数不变（不触发模型请求）。
- 验证：`cargo nextest run -p kiana-session -E 'test(context_summary_lists_usage_and_instruction_files)'`（`crates/kiana-session/tests/context_command.rs`）；快照 `insta::assert_snapshot!("summary", text)` → `crates/kiana-session/tests/snapshots/context_command__summary.snap`（把临时 cwd 用 `insta::with_settings!` 的 filters 归一为 `[cwd]`）。
- 通过判据：测试 0 失败；快照与新生成一致（无 `*.snap.new`）；`call_count` 前后相等。

### WP10-AC28 `/context all` 与诊断（正例）

- 场景：Given 注入的 `InstructionsResult` 含一条截断诊断与一条导入拒绝诊断，会话有一条长消息与工具分段；When `/context all`；Then 文本追加 `Segments`（按 tools → prompt → turnContext → segments 顺序，每段 `label` 与 token 数）与 `Instruction diagnostics (2)`，每条诊断一行且 kind 前缀为 `[warning]`；不含 ANSI 转义；`/context all` 也不触发模型请求。
- 验证：`cargo nextest run -p kiana-session -E 'test(context_all_adds_segments_and_instruction_diagnostics)'`（`context_command.rs`）；快照 `context_command__all`。
- 通过判据：快照字节相等；断言 `text.contains("\u{1b}[") == false`；诊断行数精确。

### WP10-AC29 `/context` 错误、流式与非法参数（负例）

- 场景：Given 参数 `foo`；When `/context foo`；Then `Some(Err("Usage: /context [all]"))`；Given 会话正在流式（用 `common::WaitTool` 卡在 tool 调用）；When `/context`；Then `Err("Context report is unavailable while the session is busy")` 且不改变会话状态；Given 没有模型（直接对 `AgentSessionError::NoModelSelected` 调错误映射 helper）；Then 得到的字符串等于 `AgentSessionError::NoModelSelected.to_string()`。
- 验证：`cargo nextest run -p kiana-session -E 'test(context_command_reports_bad_args_and_busy_session)'`（`context_command.rs`）；交互分支的 warning 渲染由 `crates/kiana-interactive/tests/interactive_mode_context_command.rs::context_command_shows_usage_warning` 覆盖（`cargo nextest run -p kiana-interactive -E 'test(context_command)'`）。
- 通过判据：三处断言精确；流式场景结束后 `abort` 正常、会话可继续。

### WP10-AC30 旧会话文件兼容与 overlay 不落盘（兼容）

- 场景：Given 用 `crates/kiana-session-core/tests/session_manager_migration.rs` 同款 v1 内联 JSONL 写出一个旧格式会话文件；When `SessionManager` 打开并跑一轮带嵌套注入的对话；Then 打开成功、迁移正常；新写出的每一行都能被 `load_entries_from_file` 解析，条目类型只出现既有类型，任何一行都不含 `Contents of ` 文本；旧文件在迁移前后的未知字段保留。
- 验证：`cargo nextest run -p kiana-session -E 'test(instruction_overlays_are_never_persisted)'`（`nested_instructions.rs`）；`cargo nextest run -p kiana-session-core -E 'test(should_add_id_and_parent_id_to_v1_entries)'` 保持通过。
- 通过判据：新会话文件逐行解析成功；grep `Contents of` 为空；旧格式测试 0 失败。

### WP10-AC31 资源面板 `Instruction issues` 与恢复（正例）

- 场景：Given 交互测试夹具的 loader 返回一条指令截断诊断；When `/reload` 面板渲染；Then 输出包含 `Instruction issues` 段与该诊断文案；诊断为空时该段不出现；修复文件后再次 reload，段消失。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(instruction_diagnostics_appear_in_loaded_resources)'`（`crates/kiana-interactive/tests/interactive_mode_resources.rs` 新增，扩展该文件的 `Resources` 夹具加 `instructions` 覆盖与 `instruction_diagnostics` 字段）。
- 通过判据：三个断言（出现/不出现/消失）；既有资源面板测试 0 失败。

### WP10-AC32 系统提示字节稳定（正例）

- 场景：Given 同一会话连续两轮：第一轮普通提问，第二轮先用 `read` 触发嵌套注入；When 比较两轮请求的 system prompt；Then 字节完全相同；只有 messages 数组增长（overlay 作为消息追加），系统提示里的 `<project_instructions>` 块数不变。
- 验证：`cargo nextest run -p kiana-session -E 'test(nested_overlays_do_not_change_system_prompt_bytes)'`（`nested_instructions.rs`；用 faux 捕获的请求或 `common` 的 `CapturedOptions` 机制）。
- 通过判据：`assert_eq!` 系统提示字节；第二轮请求的 messages 以第一轮请求的 messages 为前缀（逐条相等）；第二轮新增的消息里恰有一条以 `Contents of ` 开头的 overlay，其余为 read 工具轮次产生的 assistant/tool 消息（不硬编码增量条数）；第一轮请求里没有 `Contents of`。

### WP10-AC33 `/reload` 重新读取指令文件（正例）

- 场景：Given 会话启动后修改 cwd `AGENTS.md`、修改 `instructions` 配置（新增 exclude）、新增一个 `projectFiles` 文件；When `session.reload(None).await`；Then 下一轮请求的系统提示包含新内容、不含被排除内容；`session.instruction_snapshot()` 的文件与字节更新；嵌套缓存清空（由 AC19 的 reload 子用例覆盖）。
- 验证：`cargo nextest run -p kiana-session -E 'test(reload_refreshes_instructions)'`（`nested_instructions.rs`，使用真实 loader 的会话或 `TestResourceLoader` 的可变 fields + `reload` 重置）。
- 通过判据：新旧字符串的出现/缺失断言；快照/字节对比；无残留诊断。

### WP10-AC34 不可读与非普通指令文件（负例：权限拒绝/不阻塞）

- 场景（`#[cfg(unix)]` 门控）：Given `cwd = <tmp>/mid/sub`，祖先目录 `mid/` 只有 `CLAUDE.md` 且权限 `000`，cwd 有可读的 `AGENTS.md`；When 加载；Then 恰有一条 `Instruction file could not be read: {mid/CLAUDE.md 的绝对路径}`，cwd `AGENTS.md` 照常载入，`reload()` 返回 Ok；Given `cwd = <tmp>/fifo-cwd` 且该目录只有名为 `CLAUDE.md` 的 FIFO（`mkfifo`，无写端）；When 加载；Then loader 在 `metadata().is_file()` 处静默跳过（沿用 `context_files.rs:71-79` 的三步流程），测试正常返回、`files` 为空、无诊断；Given 以 root 运行（`#[cfg(target_os = "linux")]` 读 `/proc/self/status`，`Uid:` 行四个字段全为 0）；Then chmod 000 不影响读取，测试打印 `skip: running as root` 并提前返回，不误报失败。
- 验证：`cargo nextest run -p kiana-resources -E 'test(unreadable_and_non_regular_instruction_files_are_handled)'`（`crates/kiana-resources/tests/instructions_loader.rs`）。
- 通过判据：读失败诊断文案与条数精确；FIFO 用例不挂起（若实现退化为直接 `read_to_string`，测试会阻塞并被 `.config/nextest.toml` 的 `slow-timeout`（120s 标记、240s 终止）判失败）；root 下 skip 而非失败；不引入新依赖（root 检测读 `/proc`，不用 libc）。

### WP10-AC35 SIGKILL 后的会话完整性与 overlay 不重放（崩溃恢复）

- 场景：Given `product_e2e.rs` 增加 `Workspace::spawn(args) -> Child`（`run` 改为复用它）与 `MockProvider` 的“第 2 个请求挂起”开关（记录请求体后阻塞在 `Condvar`，上限 30s，测试 kill 后 release）；项目里建 `project/sub/AGENTS.md` 与 `project/sub/inside.txt`；When `--print --model e2e/e2e-model 'E2E-READ-SECRET:"sub/inside.txt"'` 启动，`wait_for_requests(2)` 后确认第 2 个请求体含 `Contents of `（overlay 已生成），随即 `child.kill()`（Unix 上是 SIGKILL）并 release；Then `wait()` 的 `status.code() == None`（被信号杀死而非正常退出）；`<root>/session.jsonl` 中每个以 `\n` 结尾的完整行都能被 `kiana_json::parse` 解析、首行仍是 `version == 3` 的 session header、任何行都不含 `Contents of `（末尾无换行的残行允许存在，`session_manager.rs:2545-2558` 会跳过它）；When 用同一 `--session` 文件与同一 agent_dir 重启 `--print --model e2e/e2e-model "after restart"`；Then 退出码 0（会话文件可正常加载），新请求体不含 `Contents of `（overlay 不落盘、也不被重放），且 `after restart` 只出现一次。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(sigkill_after_nested_injection_recovers)'`（`crates/kiana-coding-agent/tests/product_e2e.rs`；同时把文件头 `E2E-E（SIGKILL 对账）仍为 UNVERIFIED` 的注释改为指向本测试）。
- 通过判据：`status.code() == None`；完整行全部可解析且无 `Contents of `；重启退出码 0 且请求里 overlay 不出现；`docs/implementation/kiana-v1/INTEGRATION-HARDENING.md:246-247` 的 E2E-E 条目同步改为已执行并附测试名与运行结果。

### WP10-AC36 print/headless 路径（正例+负例，无 UI）

- 场景：Given `Workspace` 且 `project/AGENTS.md` 写入 `E2E instruction`；When `--print --model e2e/e2e-model "/context"`；Then 退出码 0、stdout 含 `Context Usage` 与 `Instruction Files (1)`、`workspace.provider.request_count() == 0`（面板命令不触发模型请求）；Given 另一个空 `Workspace`（无 AGENTS.md）；When 同样 `/context`；Then stdout 含 `Context Usage`、不含 `Instruction Files`、请求数 0；When `--print "/context foo"`；Then 退出码 1、stderr 含 `Usage: /context [all]`、请求数 0；When `--print --model e2e/e2e-model "/init"`；Then 退出码 0 且 provider 第一个请求的 user 消息以 `Please analyze this codebase and create an AGENTS.md file` 开头（只验证模板进入 headless prompt，不代表模型一定写文件；写文件由 AC26 覆盖）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(print_mode_context_and_init_paths)'`（`crates/kiana-coding-agent/tests/product_e2e.rs`；`try_panel_command` 的 Text 守卫在 `crates/kiana-rpc-print/src/print_mode.rs:722`，用法错误 → `errors.write_line` + 退出码 1 在 `:716-735`、`:690-694`）。
- 通过判据：三段 stdout/stderr 子串断言；四次运行的请求计数分别为 0/0/0/≥1；退出码 0/0/1/0；`PrintOutputMode::Json` 下 `/context` 不作为面板命令拦截属既有限制，只写入文档，不在本 AC 断言。

### WP10-AC37 `instructions` 配置的旧数据兼容、往返与回滚（迁移/回滚）

- 场景：Given 临时 agent_dir 的 `settings.json` 含完整 `instructions` 块（每字段均为非默认值）与 `"$schema"`、一个无关未知键；When `SettingsManager::create(cwd, agent_dir)` 加载后 `Settings::raw("instructions")` 读回，并 `manager.reload().await`；Then 读回的 `Value` 与初始块用 `kiana_json::stringify` 序列化后逐字节相等；`manager.reload().await` 前后磁盘 `settings.json` 字节不变（不写回、不重排、无迁移）；`Settings::known_keys().len() == 59`（`instructions` 走 `extra`，不新增 typed 字段，`config_schemas.rs:784-785` 的断言不动）；`settings_schema_accepts` 接受含 `instructions` 的文档（顶层 `additionalProperties: true`，`schema.rs:1035`）；When 从文件删除该块并再次 `reload()`；Then `raw("instructions") == None`、loader 回落 AC02 的默认值、磁盘字节仍等于用户手写的原始字节。
- 验证：`cargo nextest run -p kiana-config -E 'test(instructions_block_round_trips_without_migration)'`（`crates/kiana-config/tests/config_schemas.rs` 新增，复用 `schema::{Settings, settings_schema_accepts}`、`SettingsManager::create`、`kiana_json::{parse, stringify}`）。
- 通过判据：两次字节比较相等；`known_keys` 仍 59；schema 接受；删除块后回落默认；全程无新迁移逻辑、无新依赖、无持久化格式变更。

### WP10-AC38 导入扇出上限（负例：资源耗尽防护）

- 场景：Given cwd `AGENTS.md` 有 70 行 `@f1.md` … `@f70.md`（每行一个导入，目标文件都存在且各 1 字节），其余默认（`maxImportFiles: 64`）；When 加载；Then origin = Import 的条目恰 64 条（f1..f64，父先于子），恰有一条 `Import limit (64) reached; skipped 6 import(s) from {AGENTS.md 绝对路径}`；When `maxImportFiles: 0`；Then 70 条全部导入且无该诊断；When `maxImportFiles: 1`；Then 只导入 f1，诊断文案是 `skipped 69 import(s)`；Given 同一次加载的第二个根文件也导入 10 个，前一个根文件已用掉 60 个额度；Then 计数是**一次加载内的全局计数**：第二个根文件只进 4 个，诊断 `skipped 6 import(s) from {第二个根文件}`。
- 验证：`cargo nextest run -p kiana-resources -E 'test(import_fanout_is_bounded_by_max_import_files)'`（`crates/kiana-resources/tests/instructions_imports.rs`）。
- 通过判据：导入条目数与诊断文案精确；`0` 表示不限；`1` 表示只留第一个；跨根文件按全局计数而非每文件计数。

### DoD（全部满足才算完成）

1. WP10-AC01 至 WP10-AC38 全部通过（AC26/AC35/AC36 已改为 `product_e2e` 自动测试，不再有人工 e2e 项；PR 描述附这三个测试名与运行结果）。
2. `cargo nextest run -p kiana-resources -p kiana-config -p kiana-core -p kiana-session -p kiana-interactive -p kiana-rpc-print -p kiana-coding-agent` 零失败；已知时序 flake 重试两次后 FLAKY 需注明。
3. `cargo clippy -p kiana-resources -p kiana-session -p kiana-interactive -p kiana-coding-agent --all-targets` 无新增 warning。
4. `cargo fmt --check -p kiana-resources -p kiana-session -p kiana-interactive -p kiana-coding-agent` 通过；全程未用 `cargo fmt` 改文件。
5. `cargo insta review` 审阅通过，仓库无 `*.snap.new`；新增 `context_command__summary.snap`、`context_command__all.snap` 已提交。
6. 新增/修改代码的磁盘/协议 JSON 均走 `kiana-json`；`grep -rn "serde_json::to_string" crates/kiana-resources/src/loader crates/kiana-session/src/context_command.rs` 为空；无新增依赖，`Cargo.toml` 未改。
7. 文档更新：新建 `docs/guide/project-instructions.md`（层级、配置、导入、预算、子目录、/init、/context、故障排查）；`docs/guide/README.md` 加索引；`docs/guide/_inventory.md` 更新 `:143`（`--no-context-files` 行为）与 `:731`（子代理指令注入从 PARTIAL 改为 DONE）；`docs/guide/cli.md`（`--add-dir` 的指令语义）；`docs/guide/settings.md`（`instructions` 全字段与默认值）；`docs/guide/subagents.md`（继承与 `omitClaudeMd`）；`docs/guide/interactive-mode.md`（`/context`、`/init`）；`docs/guide/memory.md`（区分 recall 与指令文件）；`ARCHITECTURE.md` §5 注册 `loader/instructions.rs`、`loader/instruction_imports.rs`、`prompts/builtin.rs`、`agent_session/nested_instructions.rs`、`context_command.rs`；`spec/ca-resources.md`（2368-2440、2540、4229、4346、5403-5407、6349 段按新管线改写）；`spec/ca-session.md`（overlay 生命周期、`/context`）；`spec/ca-interactive-mode.md` §3.2（面板命令表）；`docs/specs/01_KIANA_PRODUCT_SPEC.md`（项目指令与 /init、/context 的用户可见行为）；`docs/implementation/kiana-v1/INTEGRATION-HARDENING.md`（E2E-E 从 UNVERIFIED 改为已执行，附 AC35 测试名与运行结果）。
8. 注释只写“为什么/约束”，不逐行翻译代码；新模块的模块级注释说明不变量（转义边界、预算单位、overlay 不落盘）。

## 任务切片

### S1 配置块、加载骨架、诊断通道与转义视图（2 天）

- 前置：无。
- 目标：`instructions` 配置解析 + `InstructionsConfig` 默认值/容错；`InstructionFile`/`InstructionsResult` 类型；`ResourceLoader::get_instructions` 默认实现；`DefaultResourceLoader` 缓存原始视图并按 `escape` 派生 `get_agents_files()`；`render_project_context` 改 pub 并更新注释；诊断通道打通（资源面板可见；`/reload` 仍能刷）；`DefaultResourceLoaderOptions.additional_instruction_dirs` 字段（仅字段与解析，不接 CLI）。
- 抄源：`codex/codex-rs/core/src/agents_md.rs:45-51,61-133,362-400`（候选与顺序）、`ClaudeCode/src/utils/claudemd.ts:1-25`（层级）、`goose/crates/goose/src/hints/load_hints.rs:13-33,187-232`（Rust 版层级发现与祖先链）、`ClaudeCode/src/utils/settings/types.ts:1053-1061`（exclude 配置形态，仅借命名）、`kiana` 现有 `context_files.rs:43,65,116,155` 与 `mod.rs:1275-1289`（保留语义）。
- 落点：`crates/kiana-resources/src/loader/instructions.rs`（新建）、`loader/mod.rs`（options/trait/reload）、`system_prompt.rs`（pub + 注释）、`crates/kiana-interactive/src/interactive_mode/resources.rs`（`Instruction issues` 段）、`crates/kiana-resources/tests/instructions_config.rs`、`instructions_loader.rs` 起步、黄金 fixture、`crates/kiana-config/tests/config_schemas.rs`（AC37 的配置往返）。
- 覆盖 AC：AC01、AC02、AC03、AC04、AC05、AC34、AC37，以及 AC11 的视图骨架（AC06/AC07 的 exclude 与 requireTrust 在 S5）。
- 完成标志：AC01-AC05 的测试通过；`get_agents_files()` 在默认配置下与旧输出字节一致；资源面板能显示一条注入的指令诊断；`ARCHITECTURE.md` §5 先登记 `loader/instructions.rs`。

### S2 预算、截断、编码边界与转义实现（1.5 天）

- 前置：S1。
- 目标：`maxFileBytes`/`maxBytes` 预算与 UTF-8 边界截断；三类预算诊断；BOM/非法 UTF-8/空文件/0 值边界；`escape:"xml"` 的路径转义与闭合定界符中和、`escape:"off"` 字节兼容。
- 抄源：`codex/codex-rs/core/src/agents_md.rs:134-200`（截断文案与 lossy）、`opencode/packages/core/src/session/cwd-instructions.ts:19,94-96`（反例：不要硬跳过）、`kiana` 的 `skills/prompt.rs:377`（escape_xml）。
- 落点：`loader/instructions.rs`（budget/escape 函数）、`instructions_loader.rs` 新测试。
- 覆盖 AC：AC08、AC09、AC10、AC11（依赖 S1 的视图）。
- 完成标志：四个 AC 的测试通过；截断后的内容始终是合法 UTF-8；诊断文案与设计口径逐字一致。

### S3 `@import` 全量语义（2 天）

- 前置：S1、S2（预算与转义要作用于导入）。
- 目标：字符扫描器（空止边界、`#fragment`、`\ `、`~`、代码区跳过、HTML 注释扫描）；允许根与 realpath 包含；深度、环、全局去重；导入预算与转义；父先于子的顺序。
- 抄源：`gemini-cli/packages/core/src/utils/memoryImportProcessor.ts:103-165,167-188,190-390,390-426`（扫描/代码区/DFS/安全）、`ClaudeCode/src/utils/claudemd.ts:451-535,537,618-685`（token 规则/深度/DFS）、`gemini-cli/packages/core/src/utils/memoryDiscovery.ts:54-100`（canonical 去重）、`goose/crates/goose/src/hints/import_files.rs:9,14-16,202-263,344-374,436-533`（Rust 版 `@file` 扫描/边界/扇出预算）。
- 落点：`crates/kiana-resources/src/loader/instruction_imports.rs`（新建）、`crates/kiana-resources/tests/instructions_imports.rs`（新建）。
- 覆盖 AC：AC12、AC13、AC14、AC15、AC16、AC17、AC38。
- 完成标志：七个 AC 的测试通过；导入树在结果中的位置可预测；symlink 用例在 Linux 上通过。

### S4 子目录按需加载与 overlay 生命周期（2 天）

- 前置：S1、S3（导入在嵌套加载同样生效）。
- 目标：`load_nested_instructions` 的 `DefaultResourceLoader` 实现；`Core` 的 events 暂存/触发/去重/注入；独立 overlay store 与 `attach`/`is_pending` 双读；`reset_instruction_state` 接到 `reload`；`--no-context-files`/`includeSubdirectories` 门控。
- 抄源：`ClaudeCode/src/utils/attachments.ts:1656-1689,1710-1862`（目录选择/去重）、`FileReadTool.ts:848,870,1038`（成功触发）、`claudemd.ts:1153-1194`（消息格式）、`messages.ts:3703`、`codex/codex-rs/core/src/agents_md_manager.rs:69-215`（快照时机）。
- 落点：`crates/kiana-session/src/agent_session/nested_instructions.rs`（新建）、`agent_events.rs`、`core_init.rs`、`mod.rs`（Core 字段）、`extension_api.rs`（reload 清状态）、`agent_session/accessors.rs`（`instruction_snapshot`）、`crates/kiana-session/tests/nested_instructions.rs`、`common/mod.rs`（`InstructionsResult` 覆盖 + nested map）、`crates/kiana-coding-agent/tests/product_e2e.rs`（AC35 杀掉后重启的端到端夹具）。
- 覆盖 AC：AC18、AC19、AC20、AC30、AC32、AC33、AC35。
- 完成标志：七个 AC 的测试通过；`run.rs:468` 的注释说明两个 store 的差异；会话文件无新增条目。

### S5 exclude、requireTrust、managedFile 与 `--add-dir` 接线（1 天）

- 前置：S1。
- 目标：exclude（globset + 三形态匹配 + managed 豁免 + 非法 pattern 诊断）；`requireTrust`（默认 false，保持现状）；`managedFile`（首加载、不可排除、不可信任门、读失败诊断）；`additionalDirectories` 与 `--add-dir` 的 loader 接线（app.rs/sdk.rs）。
- 抄源：`ClaudeCode/src/utils/claudemd.ts:547-612`（exclude 语义）、`codex/codex-rs/core/src/agents_md.rs:61-133`（不受信任跳过）、`qwen-code/packages/core/src/memory/memoryDiscovery.ts:47-56,516`（additional dirs/信任分层）、`goose/crates/goose/src/hints/load_hints.rs:105-168`（Rust 版 managed/user 分层与覆盖规则）。
- 落点：`loader/instructions.rs`、`app.rs:2223-2242`、`sdk.rs:373`、`crates/kiana-coding-agent/tests/args.rs`、`instructions_loader.rs`。
- 覆盖 AC：AC06、AC07、AC21。
- 完成标志：三个 AC 的测试通过；`--add-dir` 不改变可写根语义；`resource_loader.rs:816-890` 旧断言仍通过。

### S6 子代理继承（1 天）

- 前置：S1、S4（`get_agents_files` 与 `instruction_snapshot` 稳定）。
- 目标：`SubagentParentContext.project_context` 与 `with_project_context`；`subagent_parent_context()` 渲染父指令；`SubagentRuntime::system_prompt()` 追加；Debug 脱敏；`omit_claude_md` 门控。
- 抄源：`codex/codex-rs/core/src/agents_md_manager.rs:169-215`（父子快照）、`ClaudeCode/src/utils/attachments.ts:1710-1862`（去重后在子会话的呈现思路，仅参考）。
- 落点：`crates/kiana-session/src/subagent/runtime.rs`、`crates/kiana-session/src/agent_session/subagent.rs`、`crates/kiana-session/tests/subagent_instructions.rs`（新建）。
- 覆盖 AC：AC22、AC23。
- 完成标志：两个 AC 的测试通过；内置三个定义的 omit 值不变；`cargo nextest run -p kiana-session -E 'test(subagent_runtime)'` 与 `-E 'test(subagent_runner)'` 0 失败。

### S7 `/init` 内置模板（1 天）

- 前置：S1（`get_agents_files` 视图稳定更利于回归测试，非硬依赖）。
- 目标：`prompts/builtin.rs` 与 `init` 模板；`prompt_templates_snapshot` 追加顺序；synthetic source_info；两处精确列表测试更新；资源面板/补全自动获得。
- 抄源：`ClaudeCode/src/commands/init.ts:6-26`（OLD_INIT_PROMPT）、`:226-254`（命令元数据）。
- 落点：`crates/kiana-resources/src/prompts/builtin.rs`（新建）、`agent_session/commands.rs`、`crates/kiana-session/tests/builtin_init_command.rs`（新建）、`crates/kiana-session/tests/regression_live_resource_loader.rs:21-86`、`crates/kiana-rpc-print/tests/rpc_dispatch_parity.rs:2258-2291`。
- 覆盖 AC：AC24、AC25。
- 完成标志：两个 AC 的测试通过；`kiana-core` 的 25 项黄金表不动；`kiana-session` 与 `kiana-rpc-print` 的精确列表测试按新顺序通过。

### S8 `/context` 面板与格式化（1.5 天）

- 前置：S1（`instruction_snapshot` 依赖），S4（嵌套文件参与清单）。
- 目标：`PANEL_COMMANDS` 加 `context`；`execute_headless` 分支与 `execute_context`；纯格式化函数与两段输出；交互分派接入；资源面板诊断；面板命令精确列表测试更新。
- 抄源：`ClaudeCode/src/commands/context/context-noninteractive.ts:86,90,106,271`（三段式）、`kiana` 的 `context_report.rs:121`（字段来源）。
- 落点：`crates/kiana-session/src/panel_commands.rs`、`crates/kiana-session/src/context_command.rs`（新建）、`crates/kiana-session/src/lib.rs`、`crates/kiana-interactive/src/interactive_mode/commands/panels.rs`、`crates/kiana-session/tests/context_command.rs`（新建）、`crates/kiana-session/tests/panel_commands.rs:59-60`、`crates/kiana-interactive/tests/interactive_mode_context_command.rs`（新建）、`crates/kiana-coding-agent/tests/product_e2e.rs`（AC36 的 print 路径）。
- 覆盖 AC：AC27、AC28、AC29、AC31、AC36。
- 完成标志：五个 AC 的测试通过；两张 insta 快照审阅并提交；`--print "/context"` 由 AC36 自动验证（退出码 0 + 零模型请求）。

### S9 文档、端到端与全量验收（1 天）

- 前置：S1-S8 全部完成。
- 目标：`docs/guide/project-instructions.md` 与各处文档更新；复核 AC26/AC35/AC36 三个自动 e2e；跑全量 DoD；清理 `*.snap.new`；确认无 `serde_json` 直写与无新依赖。
- 抄源：`ClaudeCode/src/utils/claudemd.ts:1-25`（层级说明可作文档结构参考）、`codex/codex-rs/core/src/agents_md.rs:134-200`（预算文案解释）。
- 落点：`docs/guide/*`、`ARCHITECTURE.md`、`spec/ca-resources.md`、`spec/ca-session.md`、`spec/ca-interactive-mode.md`、`docs/specs/01_KIANA_PRODUCT_SPEC.md`、`docs/implementation/kiana-v1/INTEGRATION-HARDENING.md`。
- 覆盖 AC：AC26、AC35、AC36 复核 + DoD 全部条目。
- 完成标志：DoD 1-8 全部满足；文档中的字段默认值与代码一致（用 AC01 的测试值核对）；PR 描述附 AC26/AC35/AC36 的测试名与运行结果。

## 依赖与开放问题

### 与其他 WP 的依赖

- **WP01 配置真源**：WP10 通过 `Settings::raw("instructions")` 读配置，避免与 WP01 的配置分层/typed 字段改造冲突。WP01 需要在 settings schema 文档中承认 `instructions` 是已知扩展块（AC01 的 `config_schemas` 测试）；若 WP01 改变 `Settings` 的构造或 `raw` 语义，必须保证 `raw("instructions")` 仍返回原始值。
- **WP04 权限规则 / WP07 信任门**：`requireTrust` 复用 `SettingsManager::is_project_trusted` 与 loader 的 `resolve_project_trust` 注入点；默认 `false` 以保持现状。WP07 若改变默认信任策略，本计划的 AC07 需要重新确认。
- **WP06 hooks**：Claude 有 `InstructionsLoaded` 钩子；Kiana 的 WP06 若要接同一时机，WP10 需要在 `InstructionsResult` 计算完成后暴露一个稳定回调点（建议在 S1 完成后由 WP06 追加，避免本计划范围膨胀）。本计划不实现 hook。
- **WP11 记忆**：两者共用 `PendingMemoryContext` 形状与 `attach_pending_memory_overlays`；WP10 只新增独立 store，不改 recall 的 run 起点清空。`/context` 的 `Instruction Files` 与 WP11 可能的 `Memory Files` 段要在 `context_command.rs` 的格式化层面合并（建议 WP11 提供 `MemorySnapshot`，WP10 的 formatter 预留第二个参数位置，或由 WP11 在 S8 后扩展）。
- **WP13 headless/SDK**：`/context` 在 print 模式通过 `execute_headless` 可用（`is_panel_command_text` 自动放行）；`/init` 在 SDK/print 的 `prompt` 路径自动展开。WP13 若增加 headless 的 `get_commands` 快照或命令清单，需要包含 `init` 与 `context`。
- **WP15 命令与 TUI**：`/context` 的分派与 `show_panel_text` 属于 WP15 的 TUI 命令面；本计划只新增一个面板命令并保持既有四项语义。WP15 若重排 `dispatch_submit` 的冻结顺序，需要保留“面板命令在内置表之后、普通消息之前”的位置。
- **WP19 运维**：`managedFile` 的默认路径、组织策略与分发属 WP19；WP10 只提供字段与加载语义（默认 null）。
- **WP14 会话检查点**：指令 overlay 不落盘、不进入检查点；WP14 若做 transcript 导出需确认不把 overlay 写进导出（本计划已通过 `is_pending_memory_context` 保证不落盘）。
- **WP20 集成 / WP24 Work 产品化**：不直接依赖；集成验收时若要演示“子代理带项目指令”，以 AC22 的用例为准。
- **不依赖**：WP02（CLI/profiles）、WP03（诊断热加载）、WP05（shell）、WP08（沙箱）、WP09、WP12、WP16、WP17、WP18、WP21、WP22、WP23。

### 开放问题（需用户决策，未决前按“建议”执行）

1. **默认预算**：`00-config-design.md:682` 给 `maxBytes: 32768`（总预算），`01-memory.md:119-120` 给 `maxFileBytes: 4194304`（单文件 4 MiB）与 `maxTotalBytes: 131072`（总 128 KiB）。本计划取“总 32 KiB + 单文件 4 MiB”：默认 32 KiB 会对超大 AGENTS.md 造成行为变化（首次截断 + 诊断），但不会因为常见的大文件被单文件上限提前截断。
   建议：按 32 KiB 总预算 / 4 MiB 单文件实现；文档写清“默认开启截断”，并在 `docs/guide/project-instructions.md` 的迁移说明里给出 `"maxBytes": 0`（不限）与 `"maxFileBytes": 0`（不限）的关闭方式。
2. **`requireTrust` 默认值**：`false` 保持 Kiana 现状（不受信任也加载 cwd AGENTS.md），但 WP07 的安全方向可能希望默认 `true`。
   建议：默认 `false`，文档标注“安全敏感环境请设 true”；等 WP07 落地后统一评估。
3. **`escape` 默认值**：默认 `"xml"` 会改写含 `</project_instructions` 的指令正文（极少数），但能防结构破坏；`"off"` 完全兼容旧字节。
   建议：默认 `"xml"`，只中和闭合定界符（不全量转义），并提供 `"off"`；AC11 锁定两种模式的差异。
4. **`/init` 目标文件**：Claude 写 `CLAUDE.md`，Kiana 同时认 `AGENTS.md` 与 `CLAUDE.md`。写成 `AGENTS.md` 更符合 Kiana 的自有产品方向，但用户的既有仓库可能只有 `CLAUDE.md`。
   建议：默认写 `AGENTS.md`；若仓库已存在 `CLAUDE.md` 且无 `AGENTS.md`，提示词里让模型“建议改进现有文件”，不自动新建 `AGENTS.md`（AC25 不含该分支，作为文档建议）。
5. **`/init` 是否自动写文件**：Claude 的 `/init` 是 prompt 型命令，由模型决定是否调用写工具；Kiana 可能希望 `/init` 直接生成模板文件（不调模型）。
   建议：保持 prompt 型（AC24/AC26），写入走权限门；自动生成模板可作为 `/init --template` 的后续增量，不在本计划。
6. **导入允许根的信任放宽**：设计 §4.7 提到“默认禁止越出工作区”，但受信任项目是否能导入 agent_dir 之外的文件未定。
   建议：一律强制包含性检查（不因信任放宽）；需要跨根导入时把目录加进 `--add-dir`。这比 Claude 的宽松行为更安全，也简化 AC15。
7. **`--add-dir` 是否隐式加载指令**：Claude 需要环境变量显式开启，qwen 有独立配置；Kiana 提供 `additionalDirectories` 默认 `false`。
   建议：默认 `false`（显式开启），并让 `--add-dir` 的 help 文案注明“需 instructions.additionalDirectories=true 才作为指令来源”。
8. **exclude 的 glob 语义**：Claude 用 picomatch，Kiana 用 globset（`literal_separator(false)`）。`*` 是否跨 `/`、大小写敏感性会有差异。
   建议：globset 语义；文档给出常用模式（`vendor/**`、`**/node_modules/**`）与“绝对路径/cwd 相对路径/realpath 三形态都会匹配”的说明；不引入新依赖。
9. **子目录 overlay 的预算与持久化语义**：Claude 每个 nested 文件独立注入、会话内不再重读；Kiana 选择“每次注入独立 `maxBytes`、只在内存、reload 清空”。
   建议：按本计划实现；若用户希望跨会话避免重复注入，需要新增持久化缓存（属于会话 schema 变更，另立 WP）。
10. **`/context` 是否属于 panel 命令而不是内置 slash 命令**：本计划选择 panel（不改 25 项黄金表，print 模式可用），代价是 `PANEL_COMMANDS` 多一项、资源面板的 Prompts 段不会出现 `/context`。
    建议：按 panel 实现；若用户希望 `/context` 出现在内置表/help 的 25 项里，需要接受黄金表与 `tests/fixtures/builtin_slash_commands.json` 的变更，另立小 WP。
