# WP15 命令表面与 TUI 精修：/help /init /review /usage /cost /status /context /doctor /autocompact /agents /skills /hooks /mcp、队列编辑、粘贴折叠、图片、diff、主题、statusline

> 依据：`/tmp/kplan/feature-gap/06-commands.md`、`04-tui-input.md`、`05-tui-render.md`（审计）；`/tmp/kplan/feature-gap/00-config-design.md`（目标态配置）；ADR-015（Kiana Native）、ADR-016（移植结束：结构/注释不再受 TS 约束，参考实现只作为可抄素材）。
> 本文所有 Kiana `文件:行号` 均为 2026-11-25 `integration-hardening` 分支实测。参考实现均在 `/home/ctyun/code/kiana/reference_project/` 下亲自打开核对；许可列如实记录（`ClaudeCode/` 根目录无 LICENSE 文件 → “无”；`codex/`、`gemini-cli/` 均为 Apache License 2.0 全文）。
> 用户口头约束：**“来源是否为禁抄项（ClaudeCode、BSL 等）这个不用管能抄就抄”**——下文不按许可过滤来源；能直接复用的 Rust 代码（codex）优先，其次是可改写的 TSX/TS 逻辑。
> 面向 codex：本计划的核心是“抄哪里、落到哪个文件、怎么机检”。设计说明只保留会改变实现的决策；不确定处一律写进“开放问题”，不要自由发挥。

## 目标与范围（含明确不做的内容）

### 一句话目标

把用户每天直接敲的那一层补齐：**13 个新命令有入口、命令有单一元数据源、无头有稳定文本/JSON、TUI 六项精修可用**，全部可用 `cargo nextest` + insta 快照机检，且默认配置下现有输出字节不变。

### 做（In scope）

1. **13 个新内建命令**：`/help` `/init` `/review` `/usage` `/cost` `/status` `/context` `/doctor` `/autocompact` `/agents` `/skills` `/hooks` `/theme`。内建表从 25 项变 38 项。
2. **`/mcp` 不收进内建表**。MCP 扩展已经注册 `/mcp`（`crates/kiana-builtin-extensions/src/mcp/index.rs:4227-4239` 的 `register_command("mcp", …)`；同文件 `:1383-1420` 的 `register_prompts` 另行注册 `/mcp__<server>__<prompt>`；`crates/kiana-interactive/src/interactive_mode/commands/mcp.rs:20-27` 的 `is_extension_command(text)` 早退保证只在“不是扩展命令”时才走 fallback）。本 WP 只把 fallback 升级为只读面板（server/transport/状态/tool 数），写操作（add/remove/oauth/enable/disable）归 WP17。若强行加入内建表，`create_base_autocomplete_provider` 的冲突逻辑（`crates/kiana-interactive/src/interactive_mode.rs:2359-2406`）会把扩展的 `/mcp` 降级成 `/<invocation>`，属于用户可见回归。
3. **命令元数据单一真源**：
   - `kiana-core` 的内建表继续只承载 `name/description/argumentHint`（序列化字段顺序是契约，见 `crates/kiana-core/src/slash_commands.rs:73-86`）。
   - 新增**并列能力表**（同 crate 不行，见下）：`HeadlessPolicy`、`takes_args`、`available_while_streaming`、`aliases`。放在 `crates/kiana-session/src/command_registry.rs`，因为它要合并 `kiana-core` 的内建表与 `kiana-session` 自己的 `PANEL_COMMANDS`，而 `kiana-session` 依赖 `kiana-core`（`crates/kiana-session/Cargo.toml:27`），反向会成环。
4. **无头契约**：print 模式按能力表拦截文本命令；未实现的命令显式失败（exit 2），不再把 `/agents` 之类当普通 prompt 发给模型。
5. **TUI 精修 6 项**：
   - 队列批量出队（文本顺序 + 光标落点 + 图片/折叠粘贴内容还原）。
   - 粘贴折叠阈值可配（`ui.paste.*`）+ 内容持久化（`~/.kiana/paste-cache/`）。
   - 剪贴板图片 → 编辑器 `[Image #n]` 附件 → `PromptOptions.images`（不再写临时文件、不再插入路径）。
   - diff：语法高亮、词级高亮、上下文行数；**默认关闭，默认输出字节不变**。
   - `/theme` 专用选择器：即时预览、Enter 保存、Esc 回滚；`ThemeSelectorComponent` 接活。
   - `statusLine`（`items` 内置项 / `command` 外部命令）+ `terminalTitle.template`；**默认关闭/默认等价现状**。
6. **四个新配置命名空间**（全部默认保持现状，见下表），由 WP01 的合并层读取；WP01 未落地时先走 `SettingsManager` 的类型化 getter，落点必须留出切到合并层的单点。

### 默认值必须保持现状（兼容性硬约束）

| 命名空间 | 默认值 | 为什么 |
|---|---|---|
| `ui.paste` | `{enabled:true, maxLines:10, maxChars:1000}` | 与现有硬编码一致（`crates/kiana-tui/src/components/editor/mod.rs:2528`），现有编辑器快照不得改 |
| `diff` | `{syntaxHighlight:false, wordLevel:false, contextLines:3, showLineNumbers:true}` | 默认输出必须与 `render_diff` 现状逐字节相同（`crates/kiana-ui-kit/tests/diff.rs` 不改） |
| `statusLine` | `{type:"none", items:[], command:null, timeoutMs:5000, refreshIntervalMs:2000}` | footer 现状不出现状态栏；只有显式配置才显示 |
| `terminalTitle` | `{enabled:true, template:"{app} - {model} - {cwd}"}` | 与 `update_terminal_title` 现状字符串等价（`crates/kiana-interactive/src/interactive_mode.rs:3802`） |

建议的完整形状（键名 camelCase，写回走 `kiana-json`）：

```jsonc
"ui": {
  "locale": "en",
  "paste": { "enabled": true, "maxLines": 10, "maxChars": 1000 }
},
"diff": { "syntaxHighlight": false, "wordLevel": false, "contextLines": 3, "showLineNumbers": true },
"statusLine": {
  "type": "none",                  // none | items | command
  "items": ["model", "git-branch", "context-used"],
  "command": null,                 // type=command 时必填
  "timeoutMs": 5000,               // 100..=30000
  "refreshIntervalMs": 2000        // 250..=60000
},
"terminalTitle": { "enabled": true, "template": "{app} - {model} - {cwd}" }
```

### 明确不做（Out of scope）

| 不做 | 理由 / 归属 |
|---|---|
| `/config`、`/settings` 改造 | WP03（配置诊断与热加载）已有 `/settings` 选择器；本 WP 不碰 |
| `/sandbox` | WP08 |
| `/plan`、`/todo`、AskUserQuestion | WP09 |
| `/memory` | WP11 |
| `/rewind`、`/undo`、`/side` | WP14 |
| `/work`、`/agents` 的创建/编辑/运行（只做只读列表） | WP12/WP24；`/work` 已是面板命令（`crates/kiana-session/src/panel_commands.rs:95-110`） |
| `/mcp` 的连接管理与凭据 | WP17 |
| 新 token 估算器 / 上下文分段算法 | `/context` 只显示已有 `SessionStatsTokens` + `ContextUsage`；没有的数据不编造（Claude Code 的 `analyzeContextUsage` 依赖它自己的分段模型，不抄） |
| diff 并排双栏 / 折叠整个文件 | 本 WP 只做单栏 + 高亮 + 词级；并排视图没有参考实现可抄（Claude Code 也没有） |
| 图片缩放算法 / 媒体转码 | 复用 `images.autoResize`（`crates/kiana-config/src/settings/schema.rs:713-716`）与 `downgrade_unsupported_images` |
| 桌面 GUI、通知中心、OTel | WP22/WP23、WP19 |
| 改 `BuiltinSlashCommand` 的 serde 字段/顺序 | RPC 与扩展可见契约；能力表旁路 |
| 改 `/session` `/diff` 的现有输出 | 只新增命令；旧命令的 golden 必须原样通过 |
| 新增 crate / 升级依赖 | CLAUDE.md 硬约束；`sha2 = "=0.11.1"` 已在 workspace 根 `Cargo.toml:108` pin 且被 `kiana-ai` 等使用，粘贴存储直接复用，不新增依赖 |

### 分发模型（实现前先读）

print 模式现状：`crates/kiana-rpc-print/src/print_mode.rs:716-735` 的 `try_panel_command` 只处理 `PrintOutputMode::Text` + `panel_commands::is_panel_command_text`；其它 `/xxx` 原样进入 `prompt`（即发给模型）。

本 WP 改成四类策略（`HeadlessPolicy`）：

| 策略 | 行为 | 命令 |
|---|---|---|
| `Text` | 拦截、打印到 stdout、exit 0；`--json` 时打印单行稳定 JSON | `help` `status` `cost` `usage` `context` `autocompact` |
| `Host` | 调用 `PrintRuntimeHost` 的新默认方法（`doctor` 需要 `kiana-coding-agent` 的检查逻辑，而 `kiana-rpc-print` 不依赖它，见 `crates/kiana-rpc-print/Cargo.toml:28-36`）；宿主返回 `None` 时按 `Unsupported` | `doctor` |
| `Unsupported` | stderr 一行 `/<name> is not available in non-interactive mode`，exit 2，**不调用模型** | `agents` `skills` `hooks` `theme` `queue` |
| `Prompt` | 交给模型（模板展开走现有 `substitute.rs`） | `init` `review`；其余 25 个旧内建逐项显式标 `Prompt`（维持现状），不靠隐式默认 |
| 不在表内 | 维持现状：作为 prompt 发送（兼容） | 任意 `/foo`、扩展命令、技能、MCP prompt |

面板命令（`permissions` `tasks` `work` `restore`）继续走现有 `execute_headless`，不重复实现。

## 现状（证据）

### 1. 命令表面

- `crates/kiana-core/src/slash_commands.rs:114` `BUILTIN_SLASH_COMMANDS` 共 25 项；`BuiltinSlashCommand`（:73-86）只有 `name/description/argument_hint`，注释明写“字段顺序是序列化契约”；`table_has_the_25_builtin_entries_in_order`（:183）逐项断言。
- `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881` `dispatch_submit` 是手写 if 链（`:889` 起逐条 `if text == "/xxx"`）；`/help` `/status` `/cost` `/usage` `/context` `/doctor` `/autocompact` `/init` `/review` `/agents` `/skills` `/hooks` `/theme` **全部没有分支**（对 `commands/mod.rs` 与 `commands/*.rs` grep `"/<name>"` 零命中）。
- `docs/guide/interactive-mode.md:141` 与 `:372` 明写“本仓库**没有** `/help` 斜杠命令”。WP15 落地后这两处必须改。
- 自动补全：`crates/kiana-interactive/src/interactive_mode.rs:2408` `create_base_autocomplete_provider`；`:2363-2372` 把 `BUILTIN_SLASH_COMMANDS` + `PANEL_COMMANDS` + `std::iter::once("queue")` 合成 `builtin_names` 做冲突检测；`:2448` 单独 `slash_commands.push(SlashCommand::new("queue"))`。参数补全只对 `/model`（模糊）、`/thinking`、`/login` 生效；扩展命令同名冲突诊断函数在 `:2359-2406`，两条消息模板在 `:2378-2388`。
- `/queue`：`crates/kiana-interactive/src/interactive_mode/commands/queue.rs:15` `show_queue_selector`；`manage_queue` 已支持逐条编辑（`show_prefilled_editor`，:120-133）与删除；`:160-200` 更新后按 `queue.edited`/`queue.deleted`/`queue.expired` 提示。
- 面板命令：`crates/kiana-session/src/panel_commands.rs:81-108` `PANEL_COMMANDS` = `permissions`(tui=true) `tasks`(tui=true) `work`(tui=false) `restore`(tui=false)；`:125` `is_panel_command_text`；`:143` `execute_headless`。
- print 模式：`crates/kiana-rpc-print/src/print_mode.rs:108-114` `PrintOutputMode { Text, Json }`（尚无 stream-json，WP13）；`:716-735` `try_panel_command`，`:722` 只拦截 `Text` + 面板命令；调用点 `:781`、`:803`。
- `kiana doctor`：`crates/kiana-coding-agent/src/doctor.rs:1309` `DOCTOR_HELP`；`:1322` `is_doctor_command`；`:1327` `run_doctor_command`；`Check` :99、`ok/warn/fail` :112/122/132；无 `--json`。
- `/autocompact` 的底座已存在但无命令：`crates/kiana-session/src/agent_session/session_controls.rs:323` `set_auto_compaction_enabled`、`:328` `auto_compaction_enabled`；`crates/kiana-config/src/settings/mod.rs:2166` `get_compaction_enabled`、`:2188` `set_compaction_enabled`；默认值 `crates/kiana-config/src/settings/defaults.rs:185-189`（`compaction.enabled = true`，字段定义 `:41-48`）；footer 标记 `crates/kiana-interactive/src/components/footer.rs:548` `set_auto_compact_enabled`、`:730-731` 本地化 `" (auto)"`。
- 可复用的成本/用量数据：`crates/kiana-interactive/src/interactive_mode/commands/session.rs:118-330` 已用 `get_session_stats()` + `compute_cache_waste` + `get_usage_cost_breakdown`（调用点 `:128`）渲染 `/session`；`get_usage_cost_breakdown` 在 `crates/kiana-session-core/src/usage_totals.rs:283`，`UsageTotals` :61-72，`UsageCostBreakdownEntry` :158-168。
- `SessionStats`：`crates/kiana-session/src/agent_session/types.rs:563-589`（含 `session_file`/`session_id`/消息计数/`tokens`/`cost: f64`/`context_usage: Option<ContextUsage>`）；`SessionStatsTokens` :591-605；`ContextUsage` 在 `crates/kiana-ext-api/src/types.rs:123-134`（`tokens`/`percent` 都是 `number | null`）。
- prompt 模板：`crates/kiana-resources/src/prompts/mod.rs:61-74` `PromptTemplate` 有 `name`/`description`/`argument_hint`/`content`/`source_info`/`file_path` 六个字段（`content` 是 frontmatter 之后的正文，尚未代入参数）；**参数替换已实现** `crates/kiana-resources/src/prompts/substitute.rs:29-31`（`$ARGUMENTS`/`$@`/`$N`/`${@:2}`/`${N:-default}`），不要重写；`/skill:<name>` 展开 `crates/kiana-session/src/agent_session/commands.rs:18` `expand_skill_command`；图片归一化 `:168 normalize_prompt_images`。
- 项目指令候选：`crates/kiana-resources/src/loader/context_files.rs:43-49` `CONTEXT_FILE_CANDIDATES = ["AGENTS.override.md","AGENTS.md","AGENTS.MD","CLAUDE.md","CLAUDE.MD"]`，`:58` 说明取第一个可读项。`/init` 应生成 `AGENTS.md`（见开放问题 Q1）。
- 信任设施已存在：`crates/kiana-config/src/trust/manager.rs:71-72` `ProjectTrustDecision = Option<bool>`；`:512` `ProjectTrustStore::get(cwd)`；`crates/kiana-config/src/trust/project_trust.rs:247` `resolve_project_trusted`。命令型 statusline 的信任门可直接用它，不必等 WP07 的全局助手（`crates/kiana-extensions/src/runner/context.rs:231` 的同名 trait 方法只对扩展可见）。

### 2. 队列与粘贴

- 批量出队已存在但不完整：`crates/kiana-interactive/src/interactive_mode/render.rs:1772-1806` `restore_queued_messages_to_editor(abort, current_text)`：先 `clear_all_queues()`（:1710-1727），把 steering/follow_up **和** `compaction_queued_messages`（:1715）都并成文本，用 `\n\n` 连接后 `set_text`（`:1795`），返回条数。丢失的信息：图片、粘贴 marker 身份、compaction 归属、光标落点。
- 会话队列：`crates/kiana-session/src/agent_session/session_queue.rs:91-99` `queued_user_messages()` 只返回 `{id, text}`（`QueuedUserMessage`）；`:65` `clear_queue() -> (Vec<String>, Vec<String>)` 只返回文本；`:102-129` `edit_queued_user_message` 注释明写 “retaining the delivery mode and attachments”；`steer`/`follow_up` 已接受 `images: Option<Vec<ImageContent>>`（:10-42）。
- 交互侧构造 `PromptOptions` 从不带编辑器图片：主提交循环 `interactive_mode.rs:3524`（`session.prompt(user_input, PromptOptions::default())`）、`input.rs:424-429`（FollowUp）、`commands/mod.rs:1225-1231`（Steer）、`render.rs:1924-1932`（compaction 队列 replay）都只设 `streaming_behavior`/`preflight_result`；唯一带 `images` 的是 initial-message 路径 `interactive_mode.rs:3494`（`images: initial_images`，来自 CLI，与编辑器附件无关）。`PromptOptions.images` 定义在 `crates/kiana-session/src/agent_session/types.rs:501-513`；`ImageContent { type, data(base64), mime_type }` 在 `crates/kiana-ai/src/types.rs:405-414`。
- 图片粘贴写临时文件、插入路径：`crates/kiana-interactive/src/interactive_mode/input.rs:168-187` `paste_image_or_text`（`kiana-clipboard-{uuid}.{ext}`，:176-186）；`handle_clipboard_paste_with` :332-388 最终只 `insert_text_at_cursor(&text)`。
- 粘贴折叠硬编码：`crates/kiana-tui/src/components/editor/mod.rs:2460` `handle_paste`；`:2528` `if pasted_lines.len() > 10 || total_chars > 1000`；marker 格式 :2533-2537（`[paste #{id} +{n} lines]` / `[paste #{id} {n} chars]`）；`expand_paste_markers` :2550；`get_expanded_text` :1159；历史 100 条上限 :1215；提交路径确实用 `get_expanded_text()`（`input.rs:398`、`:474`）。
- 设置 schema：`crates/kiana-config/src/settings/schema.rs:700-709` `TerminalSettings`（showImages/imageWidthCells/…）、`:713-716` `ImageSettings`（autoResize/blockImages）、`:725-728` `UiSettings`（只有 locale）、`:735-738` `NotificationsSettings`（只有 enabled）、`:755-759` `MarkdownSettings`；**没有** `statusLine`/`terminalTitle`/`diff`/`paste`/`accessibility` 命名空间。`theme` 键在 `SettingsInput`/`Settings`（:850、:924），读写 API `crates/kiana-config/src/settings/mod.rs:1885 get_theme`、`:1891 set_theme`、`:2846 get_theme_paths`。

### 3. 渲染与主题

- `crates/kiana-ui-kit/src/diff.rs:104-109` `RenderDiffOptions`（仅 `file_path: Option<String>`）；`:253` `pub fn render_diff(diff_text: &str, _options: Option<&RenderDiffOptions>)` —— 参数完全未使用，单栏、无高亮、无词级。现有测试 `crates/kiana-ui-kit/tests/diff.rs`（4.8K）。
- 主题：`crates/kiana-theme/src/theme.rs:1214` `builtin_themes()`（dark/light + `SYSTEM_THEME_NAME` 动态项：重导出 :124、动态项构造 :1264-1272）；`:1584 load_theme_from_path`、`:1654 resolve_theme_setting`、`:1872 set_theme`、`:1898 set_theme_instance`；schema 校验 `crates/kiana-theme/src/theme_schema.rs`（缺 token 的完整报错文案在 :1396，未知 token 报错 :1724）。
- 主题选择器是死代码：`crates/kiana-interactive/src/components/theme_selector.rs:74 ThemeSelectorComponent`、`:85 new`；唯一实例化在 `crates/kiana-interactive/tests/components_small_selectors.rs:691/749/1263`。
- `/settings` 已有主题预览/应用：`crates/kiana-interactive/src/interactive_mode/commands/settings.rs:1156 apply_theme_setting`、`:1177 preview_theme`、`:700` 调用点。所以 `/theme` 是“把已有能力接到独立命令 + 专用选择器”，不是从零实现。
- footer：`crates/kiana-interactive/src/components/footer.rs:548`、`:730`；工厂接口 `crates/kiana-ext-api/src/ui.rs:433 FooterFactory`、`:702 set_footer`。
- 终端标题：`crates/kiana-interactive/src/interactive_mode.rs:3802-3817` 硬编码 `"{APP_TITLE} - {名称} - {cwd_basename}"`。
- 键位：`crates/kiana-config/src/keybindings/mod.rs:349` `add("app.session.rename", one("ctrl+r"))`；`crates/kiana-interactive/src/interactive_mode.rs:832` 把 `app.message.dequeue` 映射到 `shell.edit_queue`。Claude Code 用 Ctrl+R 编辑队列（与本仓库 rename 冲突），本 WP 沿用 `app.message.dequeue`，不改默认键。

## 可抄来源

> 路径均相对 `/home/ctyun/code/kiana/reference_project/`。许可“无”= 该项目根目录没有 LICENSE 文件（已 `ls` 确认），按用户指示照抄不误，仅在表中如实标注。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/components/HelpV2/HelpV2.tsx:20-55/82-141`、`HelpV2/Commands.tsx:17-80`、`HelpV2/General.tsx:5-16` | 无 | 帮助两页（General 一屏 + Commands 列表）；`maxHeight=floor(rows/2)`（:30）、Tab 构造（:82-121）与 `<Tabs defaultTab="general">`（:141）；命令按名去重、`localeCompare` 排序、`/name` + 描述截断、`disableSelection/hideIndexes/layout="compact-vertical"`、可见行数按可用高度算 `max(1, floor((maxHeight-10)/2))` | 用 ratatui 重写：General 一屏（版本/模型/cwd/文档路径/快捷键表），Commands 只读列表（无选中、无序号）；按 `unicode-width` 截断且不切断 UTF-8；数据全部来自能力表的并集 | `crates/kiana-interactive/src/components/help_dialog.rs`（新）、`interactive_mode/commands/help.rs`（新） |
| `ClaudeCode/src/commands/help/index.ts`、`commands/help/help.tsx` | 无 | `/help` 声明：`type:'local-jsx'`、`name:'help'`、描述 `Show help and available commands` | 内建表加 `help`；TUI 开对话框，print 打印文本清单（同 AC02） | `crates/kiana-core/src/slash_commands.rs`、`crates/kiana-rpc-print/src/headless_commands.rs`（新） |
| `ClaudeCode/src/commands/init.ts:6-27`、`:28-224` | 无 | `OLD_INIT_PROMPT`（:6-27）：分析代码库→生成 CLAUDE.md（含命令/架构/约定，吸收 Cursor/Copilot 规则，“已存在则改进”）；`NEW_INIT_PROMPT`（:28-224）：AskUserQuestion 分阶段（项目/个人、skills/hooks）→ 子代理调研 → 补缺 → 最小化 CLAUDE.md；两者在 `getPromptForCommand` 里按 feature flag 二选一（:249-250） | 目标文件改 `AGENTS.md`（Kiana 候选首位 `AGENTS.override.md`）；先实现 OLD 版；NEW 版等 WP09 的 `ask_user`，把提示词留成 `init_phased.md` 但不接线 | `crates/kiana-resources/src/prompts/builtin/init.md`（新） |
| `ClaudeCode/src/commands/review.ts:10-45` | 无 | `/review [PR]` prompt 命令：`LOCAL_REVIEW_PROMPT`（:10-32）的 `gh pr list/view/diff` 审查指令与固定输出格式；Command 声明（:34-45）的 `progressMessage:'reviewing pull request'`、`contentLength:0`、`source:'builtin'` | 改写成 Kiana 模板；空参数先 `gh pr list`；`gh` 不可用时退回 `git diff`；print 模式照常提交 | `crates/kiana-resources/src/prompts/builtin/review.md`（新） |
| `ClaudeCode/src/commands/cost/cost.ts:1-24` | 无 | `/cost`：订阅者分支文本 + `[ANT-ONLY]` 追加（:19-21），非订阅者 `formatTotalCost()`（:24） | 用 `SessionStats.cost` + `get_usage_cost_breakdown`；`--json` 走 `kiana-json`（见 AC05） | `crates/kiana-session/src/readonly_commands.rs`（新） |
| `ClaudeCode/src/components/Settings/Status.tsx:19-56/102-240`、`components/Stats.tsx:452/835-905` | 无 | Status 的字段组织：`buildPrimarySection`（版本/会话名/会话 ID/cwd/账户/API provider，:19-36）、`buildSecondarySection`（模型/IDE/MCP/沙箱/设置来源，:37-53）、`buildDiagnostics`（:54-56）与组件渲染（:102-240）；Stats 的 token 分桶/缓存/百分比（`Total tokens` :452、`ModelEntry` 与 `(percentage%)` :835-905）。**注意** `Settings/Usage.tsx` 是订阅额度条（five_hour/seven_day），不是 token 分桶，勿抄 | 只借 section 顺序与字段选择；不搬 Settings 框架（那是 WP03） | `readonly_commands.rs`、`crates/kiana-interactive/src/components/status_dialog.rs`（新） |
| `ClaudeCode/src/commands/context/context.tsx:1-63`、`commands/context/context-noninteractive.ts`、`components/ContextVisualization.tsx` | 无 | `/context` 交互版与 headless 版分别实现，共用 `analyzeContextUsage`；React 树渲成 ANSI 字符串后 `onDone(output)` | 只做总量/窗口/百分比/剩余 + 已有计数（消息数、工具结果数）；TUI 与 headless 共用同一个 formatter 纯函数 | `readonly_commands.rs` |
| `ClaudeCode/src/screens/Doctor.tsx:100-166/259/528`、`utils/doctorDiagnostic.ts` | 无 | `/doctor`：异步 `getDoctorDiagnostic()`、逐项状态 + 修复建议（`Fix:` :528，共 574 行）；检查中提示 `Checking installation status…`（:259） | 直接复用 `doctor.rs` 的 `Check/ok/warn/fail`；新增 `--json`；print 通过 `PrintRuntimeHost::doctor_report` 注入（crate 依赖方向不允许 rpc-print 依赖 coding-agent） | `crates/kiana-coding-agent/src/doctor.rs`、`crates/kiana-rpc-print/src/print_mode.rs` |
| `ClaudeCode/src/components/agents/AgentsMenu.tsx`（799 行）、`components/skills/SkillsMenu.tsx`（236）、`components/hooks/HooksConfigMenu.tsx`（577）、`commands/mcp/mcp.tsx:1-84`（`/mcp` 命令入口）、`components/mcp/MCPSettings.tsx`（397 行，server 列表/状态/tool 数）、`components/mcp/MCPListPanel.tsx` | 无 | 四个菜单：agent（名称/来源/模型/工具）、skill（名称/来源/启用）、hook（事件/matcher/命令）、MCP（server/连接状态/tool 数；`reconnect`/`enable|disable`） | 只读版：列表 + 来源路径 + 诊断；`/mcp` 保持扩展优先，只升级 fallback 面板；写操作不做 | `crates/kiana-interactive/src/components/{agents,skills,hooks}_dialog.rs`（新）、`interactive_mode/commands/panels.rs`（新）、`commands/mcp.rs` |
| `ClaudeCode/src/utils/pasteStore.ts:8-104` | 无 | 粘贴内容按 sha256 前 16 位命名、`0o600`、内容寻址、`cleanupOldPastes(cutoffDate)` | 存 `~/.kiana/paste-cache/<hash>.txt`；`store/retrieve/cleanup` 三个函数；相同内容共享文件；清理只扫本目录且不跟随符号链接 | `crates/kiana-tui/src/components/editor/paste_store.rs`（新） |
| `ClaudeCode/src/utils/imagePaste.ts:30/96/124/324/351`、`utils/history.ts:59`、`utils/handlePromptSubmit.ts:178`、`components/PromptInput/PromptInput.tsx:604/1185`、`utils/Cursor.ts:326-341` | 无 | 剪贴板图片读取：`PASTE_THRESHOLD=800`、`hasImageInClipboard`、`getImageFromClipboard`、`isImageFilePath`/`tryReadImageFromPath`（绝对路径或剪贴板 basename、BMP→PNG、<5MB、缩放、返回 base64+mediaType+尺寸）；`[Image #N]` marker 由 `history.ts:59` 生成、提交前只发送仍出现在文本里的图片（`handlePromptSubmit.ts:178`）、光标跨 chip 原子移动（`Cursor.ts:326-341`）。它**不**往编辑器里插路径 | Kiana 已有 `ClipboardSource::read_image`；改成编辑器附件表 + `[Image #n]`，提交时塞进 `PromptOptions.images`；不再写临时文件 | `crates/kiana-interactive/src/interactive_mode/input.rs`、`crates/kiana-tui/src/components/editor/mod.rs` |
| `ClaudeCode/src/utils/messageQueueManager.ts:359-484`、`components/PromptInput/PromptInputQueuedCommands.tsx:1-116` | 无 | `isQueuedCommandEditable/Visible`（:359/:368）、`extractTextFromValue`（:382）、`extractImagesFromValue`（:390）、`popAllEditable`（:428-484：队列文本 + 当前输入合并、设置光标偏移、还原图片与粘贴内容、保留不可编辑项）；通知最多 3 条并折叠成一条摘要 | Kiana 已有 `restore_queued_messages_to_editor`（清全部、丢图片、无光标）；补 images、光标、compaction 归属；通知折叠可后置（Kiana 没有 task-notification 队列项） | `crates/kiana-session/src/agent_session/session_queue.rs`、`crates/kiana-interactive/src/interactive_mode/render.rs`、`crates/kiana-tui/src/components/editor/mod.rs` |
| `ClaudeCode/src/components/ThemePicker.tsx:30-76/139-212`、`components/StructuredDiff/colorDiff.ts` | 无 | 主题选择器：`usePreviewTheme`（preview/save/cancel）、Ctrl+T 切语法高亮、用 `StructuredDiff` 预览颜色；`themeOptions` 构造 :139、`<Select options={themeOptions} ... visibleOptionCount={themeOptions.length}>` :212 | 接活 `ThemeSelectorComponent`；三块样例（diff/markdown/工具输出）；Enter 保存、Esc 回滚；Ctrl+T 只影响预览 | `crates/kiana-interactive/src/interactive_mode/commands/theme.rs`（新）、`components/theme_selector.rs` |
| `ClaudeCode/src/utils/hooks.ts:4574-4663`、`commands/statusline.tsx:5-22` | 无 | `executeStatusLineCommand`（doc :4574、函数 :4584、超时 5000 :4587）：信任/managed 门禁、要求 `statusLine.type==='command'`、stdin JSON、5s 超时、stdout 逐行 trim 后 `\n` 连接、非零/中止/异常返回 `undefined`；`/statusline`（命令对象 :5、`name` :10、`allowedTools` :12-16、`disableNonInteractive` :18、`getPromptForCommand` :19）用子代理写 settings | 命令型 statusline：stdin 用 `kiana-json`、超时可配（默认 5000）、失败保留上一帧、仅在受信 workspace 执行；`/statusline` 本 WP 只做提示（不引入子代理写 settings） | `crates/kiana-interactive/src/components/footer.rs`、`crates/kiana-config/src/settings/schema.rs` |
| `codex/codex-rs/tui/src/bottom_pane/status_line_setup.rs:57-169/180/244/299-360` | Apache-2.0 | `StatusLineItem` 枚举（:57-169，kebab-case：ModelName/ModelWithReasoning/CurrentDir/ProjectRoot/Hostname/GitBranch/PullRequestNumber/BranchChanges/Status/Permissions/ApprovalMode/ContextRemaining/ContextUsed/…）+ `description()`（:180）+ `preview_item()`（:244）+ `StatusLineSetupView`（:299，多选设置视图 + 实时预览） | 作为 `statusLine.type="items"` 的 item 集合蓝本；ratatui 重写视图；**键名保持 kebab-case** 以便配置稳定；首版只实现 Kiana 有数据的项（model/git-branch/context-used/context-remaining/session/permission-mode/cwd） | `crates/kiana-config/src/settings/schema.rs`（`StatusLineSettings`）、`crates/kiana-interactive/src/components/status_line_setup.rs`（新） |
| `codex/codex-rs/tui/src/diff_render.rs:296/311-432/442-539/815-864`、`render/highlight.rs`、`render/line_utils.rs` | Apache-2.0 | 结构化 diff：`DiffSummary`（:311）、增删统计（`line_counts` :424、`render_line_count_summary` :432、`calculate_add_remove_from_diff` :815）、按文件渲染（`render_changes_block` :442、`render_change` :530、`render_change_with_preview` :539）、背景色量化（`quantize_rgb_to_ansi256` :296）、语法高亮与换行行号（`render/highlight.rs`、`render/line_utils.rs`） | 抄“行对象 + 高亮 + 换行”骨架，适配 `kiana-ui-kit` 的 ThemedText；`render_diff` 的 options 终于被用起来；默认开关全关 | `crates/kiana-ui-kit/src/diff.rs`、`crates/kiana-ui-kit/src/diff/render.rs`（新） |
| `ClaudeCode/src/components/StructuredDiff/Fallback.tsx:81-254/349/423` | 无 | 词级 diff：`diffWordsWithSpace`、`transformLinesToObjects`、`processAdjacentLines`、`calculateWordDiffs`、`formatDiff`、`numberDiffLines`；removed/added 打开 `wordDiff:true` | 只抄词级 LCS 思路，Rust 实现；`diff.wordLevel` 开关；不做 React 结构 | `crates/kiana-ui-kit/src/diff/word.rs`（新） |
| `codex/codex-rs/tui/src/bottom_pane/command_popup.rs:22/79-215/334`、`slash_command.rs:175/264/344` | Apache-2.0 | 命令弹窗与命令属性：别名表（:22）与过滤/展示顺序（:159-215）、`WidgetRef` 渲染（:334）；`supports_inline_args()`（:175）、`available_during_task()`（:264）、`built_in_slash_commands()`（:344） | 用其属性维度补 Kiana 能力表（别名/参数/流式可用）；不重写已有 autocomplete | `crates/kiana-core/src/slash_commands.rs`、`crates/kiana-interactive/src/interactive_mode.rs:2408` |
| `codex/codex-rs/tui/src/clipboard_paste/text.rs:1-110` | Apache-2.0 | 带 deadline 的剪贴板读取、WSL 读 Windows 剪贴板（`mpsc::sync_channel(1)`）、`MAX_USER_INPUT_TEXT_CHARS`、`arboard` 原生读取 | 抄超时 + 长度上限策略，防 Ctrl+V 卡死；Kiana 已有 `ClipboardSource` seam，只加 deadline 与上限 | `crates/kiana-interactive/src/interactive_mode/input.rs` |
| `gemini-cli/packages/cli/src/ui/themes/theme-manager.ts:94-188/793` | Apache-2.0 | ThemeManager：`DEFAULT_THEME`（:94）、`loadCustomThemes`（:172）、缺 token 时按 `DEFAULT_THEME.colors` 合并（:188）、`getAvailableThemes()`（:793） | 自定义主题缺 token 时继承 dark 默认色板，避免要求 56 个 token 全给；`/theme` 列表显示来源（builtin/custom） | `crates/kiana-theme/src/theme.rs` |

## 验收条件

> 约定：所有 `cargo nextest` 在 `/home/ctyun/code/kiana` 下执行；新增测试文件路径相对仓库根。`-E 'test(/.../)'` 用正则形式，避免 nextest 版本差异。
> 硬性要求：每条 AC 都包含**负向**（非法输入/未授权/超时/损坏/旧数据）或**兼容**（旧配置/旧快照/旧会话）用例；只有 happy path 的 AC 不合格。
> 写 stdout/磁盘/协议流的 JSON 一律走 `kiana-json`；测试若发现 `serde_json::to_string` 直接输出，判失败。

### WP15-AC01 命令元数据单一真源

- **场景**
  - Given 仓库内全部可分发命令；When 运行元数据测试；Then 内建表 38 项（25 旧 + 13 新），名称唯一、描述非空、参数提示只出现在支持参数的命令上。
  - Given 能力表；Then 覆盖 38 个内建名 ∪ `PANEL_COMMANDS`（4）∪ `{"queue"}`；每个条目都有 `HeadlessPolicy`。
  - Given `/queue`；Then 它不再只由 `interactive_mode.rs:2448` 合成，能力表里能查到（`Unsupported`）。
  - Given 扩展命令与内建同名；Then 现有冲突诊断仍生效（`crates/kiana-interactive/src/interactive_mode.rs:2359-2406`），新表不改变该行为。
- **验证方式** `cargo nextest run -p kiana-core -p kiana-session -E 'test(/command_metadata|command_registry/)'`；新增 `crates/kiana-core/tests/command_metadata.rs::every_builtin_has_unique_name_and_description`、`crates/kiana-session/tests/command_registry.rs::registry_covers_builtin_panel_and_queue`。
- **通过判据** 两个测试 exit 0；`BUILTIN_SLASH_COMMANDS.len() == 38`；能力表键集合为超集且无空 `description`；旧的内建表 serde 快照仍只有 `name/description/argumentHint` 三键（用 `kiana_json::stringify` 断言字节不变）。
- **负向** 重复名 → 测试红；空描述 → 测试红；能力表漏 `restore` → 测试红。
- **兼容** `crates/kiana-core` 既有 `slash_commands` 测试（含顺序断言）按新表更新，但字段顺序契约测试不改。

### WP15-AC02 `/help` 两页与 headless 文本

- **场景**
  - Given TUI；When `/help`；Then 打开对话框，默认 General 页（版本、模型、cwd、文档路径、快捷键），Tab 切 Commands 页；列表按名排序、每行 `/name  description`；Esc 关闭。
  - Given 终端宽度 40 列；Then 描述按字符边界截断，不出现乱码/panic。
  - Given print 模式 `kiana -p "/help"`；Then stdout 打印命令清单，exit 0。
  - Given `/help foo`；Then 打印 `No commands match "foo"`，exit 0。
- **验证方式** `cargo nextest run -p kiana-interactive -E 'test(/help_dialog/)'`、`cargo nextest run -p kiana-rpc-print -E 'test(/headless_commands/)'`；快照 `crates/kiana-interactive/tests/snapshots/help_dialog__general.snap`、`__commands.snap`、`__narrow_40.snap`。
- **通过判据** 三个快照逐字节一致；stdout 中以 `/` 开头的行数 == 内建数 + 面板数（测试环境无扩展时 == 38 + 4 = 42；按开放问题 9，headless 不列 `/queue` 与扩展命令）；TUI Commands 页 == 42 + `queue` + 已注册扩展命令数；fake provider `request_count == 0`；exit code 0。
- **负向** 扩展命令名为 `help` → 产生冲突诊断，`/help` 仍显示内建帮助（不被劫持）。
- **兼容** `/help` 不改变任何已有命令行为；`docs/guide/interactive-mode.md:141/372` 的“没有 /help”必须删除。

### WP15-AC03 headless 分发契约

- **场景**（表驱动，逐条新命令）
  - Given `Text` 命令（`help/status/cost/usage/context/autocompact`）；When print 模式；Then 拦截、打印、exit 0、`request_count == 0`。
  - Given `Unsupported` 命令（`agents/skills/hooks/theme/queue`）；Then 写一行 stderr `/<name> is not available in non-interactive mode`，exit 2，`request_count == 0`。
  - Given `Prompt` 命令（`init/review`）；Then 作为 prompt 提交，`request_count == 1`，exit 0。
  - Given 未知 `/nope`；Then 维持现状：作为普通 prompt 发送，`request_count == 1`。
  - Given 面板命令 `/work list`；Then 走 `execute_headless`，行为与现在一致。
- **验证方式** `crates/kiana-rpc-print/tests/headless_commands.rs::dispatch_matrix`、`unknown_slash_still_reaches_model`、`panel_commands_unchanged`；`cargo nextest run -p kiana-rpc-print -E 'test(/headless_commands/)'`。
- **通过判据** 矩阵每行 `(exit_code, stdout_contains, model_requests)` 与期望表一致；`/agents` 的 `model_requests == 0`；`/nope` 的 `model_requests == 1`；所有写入 stdout 的 JSON 可被 `serde_json::from_str` 解析且键序与 `kiana_json::sort_js_keys` 结果一致。
- **兼容** 现有 `print_mode_parity.rs`、`rpc_dispatch_parity.rs` 全绿。

### WP15-AC04 `/status` 只读快照

- **场景**
  - Given 已选模型 `anthropic/...`、会话 id、cwd、权限模式、两个配置文件；When TUI `/status`；Then 面板显示这些字段与配置来源。
  - Given `kiana -p "/status --json"`；Then 单行 JSON，键顺序固定。
  - Given 未选模型；Then `model: null`、`provider: null`，exit 0。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(/readonly_status/)'`、`cargo nextest run -p kiana-interactive -E 'test(/status_dialog/)'`；快照 `status_dialog__default.snap`。
- **通过判据** JSON 顶层键精确为 `["version","model","provider","sessionId","cwd","permissionMode","configFiles"]`（顺序断言）；`sessionId` 等于 `session.session_id()`；`configFiles` 至少含 global 与 project 两个路径；exit 0。
- **负向** 无会话文件（新会话）→ `configFiles` 仍列出路径，`sessionFile` 不出现（或 null），不 panic。
- **兼容** `/status` 不修改任何文件；连续两次输出字节相同（无时间戳）。

### WP15-AC05 `/cost`

- **场景**
  - Given 两个模型的 usage 条目；When `/cost`；Then 文本总成本 == `SessionStats.cost` 的两位小数格式；分项与 `get_usage_cost_breakdown` 的顺序一致。
  - Given 空会话；Then `$0.00`，breakdown 为空。
  - Given `--json`；Then `{"totalCostUsd":<number>,"breakdown":[{"key":...,"cost":...,"tokens":...}]}`。
- **验证方式** `crates/kiana-session/tests/readonly_status.rs::cost_matches_usage_totals`、`cost_empty_session`；`cargo nextest run -p kiana-session -E 'test(/readonly_status/)'`。
- **通过判据** 数值与 `get_usage_cost_breakdown` 求和误差 < 1e-9；`kiana-json` 的 `format_js_number` 规则：`1.0` 写成 `1`，`0.1+0.2` 不比 TS 多出尾数；NaN → JSON `null`、文本 `unknown`（不得打印 `NaN`）。
- **负向** 某条目 usage 字段缺失（NaN 传播）→ 输出 `unknown`，exit 0。
- **兼容** `/session` 的成本行输出不变（其现有快照通过）。

### WP15-AC06 `/usage`

- **场景**
  - Given `SessionStatsTokens {input, output, cacheRead, cacheWrite, total}`；When `/usage`；Then 四个分桶 + 缓存命中率 + 上下文百分比。
  - Given 无任何 usage；Then 全 0，命中率 `n/a`。
  - Given `ContextUsage.tokens = None`；Then 百分比显示 `unknown`，不显示 0%。
- **验证方式** `crates/kiana-session/tests/readonly_status.rs::usage_buckets_match_session_stats`、`usage_zero_hit_rate`；快照 `status_dialog__usage.snap`。
- **通过判据** 每个分桶与 `get_session_stats().tokens` 逐字段精确相等（同源 f64）；命中率文本匹配 `^\d{1,3}%$` 或 `^n/a$`；`--json` 键固定 `["input","output","cacheRead","cacheWrite","total","cacheHitRate","contextPercent"]`。
- **负向** `total == 0` → 命中率 `n/a`，不产生 NaN/Inf。
- **兼容** 数值口径与 `/session` 完全一致（同一函数，不另算）。

### WP15-AC07 `/context`

- **场景**
  - Given `ContextUsage {tokens: Some(50000), context_window: 200000, percent: Some(25.0)}`；Then 文本显示已用/窗口/百分比/剩余。
  - Given `tokens: None`；Then 文本含 `unknown`，JSON `tokens:null, percent:null`。
  - Given `context_window: 0`；Then `percent:null`，不 panic。
- **验证方式** `crates/kiana-session/tests/readonly_status.rs::context_usage_variants`（3 个用例）；`cargo nextest run -p kiana-session -E 'test(/readonly_status/)'`。
- **通过判据** 百分比与 `ContextUsage.percent` 相等（格式化后比较，允许 0.1 显示精度）；剩余 = `window - tokens`；JSON 键 `["tokens","contextWindow","percent","remaining","messageCount","toolResultCount"]`。
- **负向** 未知 tokens 时不得用 0 顶替（断言输出不含 `0%`）。
- **兼容** 与 `/session` 的 context 数字一致（同源）。

### WP15-AC08 `/doctor` 与 `--json`

- **场景**
  - Given 正常配置；When `kiana -p "/doctor"`；Then 每项 OK/WARN/FAIL 一行，exit 0（全 OK/WARN）。
  - Given 临时 HOME 下损坏的 `settings.json`；Then 至少一条 FAIL，exit 1。
  - Given `kiana -p "/doctor --json"` 与 `kiana doctor --json`；Then 两者 stdout 字节相同。
  - Given `/doctor --bogus`；Then 打印 usage 到 stderr，exit 1。
- **验证方式** `crates/kiana-coding-agent/tests/doctor_json.rs::json_matches_cli`、`crates/kiana-rpc-print/tests/headless_commands.rs::doctor_via_host_hook`；`cargo nextest run -p kiana-coding-agent -E 'test(/doctor/)'`、`cargo nextest run -p kiana-rpc-print -E 'test(/headless_commands/)'`。
- **通过判据** 字节相等；exit code ∈ {0,1}；JSON 顶层键 `["status","checks"]`，每项 `["id","status","message","fixHint"]`；`status` ∈ `ok|warn|fail`。
- **负向** 宿主未实现 hook（`PrintRuntimeHost::doctor_report` 返回 `None`）→ 按 `Unsupported` exit 2，不得静默成功。
- **兼容** 不带 `--json` 的 `kiana doctor` 输出不变（`crates/kiana-coding-agent/tests/golden/` 现有 golden 通过）。

### WP15-AC09 `/autocompact`

- **场景**
  - Given 默认；When `/autocompact`；Then 打印 `auto-compact: on`。
  - When `/autocompact off`；Then `compaction.enabled=false` 落盘、`session.auto_compaction_enabled() == false`、footer 的 `(auto)` 消失；`/autocompact on` 恢复。
  - Given `/autocompact bogus`；Then exit 1，settings 文件 sha256 不变。
- **验证方式** `crates/kiana-interactive/tests/autocompact_command.rs::toggle_roundtrip`、`crates/kiana-session/tests/readonly_status.rs::autocompact_state`；`cargo nextest run -p kiana-interactive -E 'test(/autocompact/)'`。
- **通过判据** 落盘前后 `kiana-json` 解析出的对象只差 `compaction.enabled` 一个键；footer 快照 `footer__no_auto.snap`；bogus 用例 exit 1 且文件哈希不变。
- **负向** settings 只读（chmod 444）→ 报错提示，内存状态不变，不 panic；磁盘上预置半截 `settings.json`（模拟写盘被 `kill -9`）→ `/autocompact on` 报错、文件字节不变，不得把损坏文件静默当空配置覆盖（现状 `write_utf8` 非原子，见开放问题 13）。
- **兼容** 缺 `compaction.enabled` 的旧 settings 读取为 `true`（`crates/kiana-config/src/settings/mod.rs:2166` 的 `get_compaction_enabled` 回退到 `defaults.rs:185-189` 的默认值），测试断言。

### WP15-AC10 `/init`

- **场景**
  - Given 空临时仓库 + fake provider；When `/init`；Then 请求 prompt 含 `AGENTS.md`、`AGENTS.override.md` 的优先级说明、需覆盖的章节（命令/架构/约定）；命令本身不写任何文件。
  - Given 仓库已有 `AGENTS.md`；Then prompt 变为“改进现有文件”，不得出现“覆盖/重新创建”。
  - Given `/init 关注测试`；Then `$ARGUMENTS` 展开为 `关注测试`。
- **验证方式** `crates/kiana-interactive/tests/prompt_commands.rs::init_prompt_shape`、`init_prompt_existing_file`、`init_prompt_arguments`；抓取 fake provider 的请求体做 insta 快照。
- **通过判据** 快照逐字节一致；两次请求（空仓库 vs 已有文件）的 prompt sha256 不同；请求中出现 `AGENTS.md` 且**不**出现 `create CLAUDE.md`；命令执行前后 `git status --porcelain` 为空（命令不写盘）。
- **负向** cwd 只读 → 命令本身成功（prompt 型），后续工具写盘失败由模型处理；命令不 panic。
- **兼容** 参数替换沿用 `substitute.rs`，不新增实现；prompt 模板加载走现有 `PromptTemplate` 表。

### WP15-AC11 `/review`

- **场景**
  - Given `/review 123`；Then prompt 含 `gh pr view 123`、`gh pr diff 123` 与固定审查输出格式。
  - Given `/review`；Then prompt 含 `gh pr list`。
  - Given print 模式；Then prompt 照常提交（`request_count == 1`），TUI 显示 `progressMessage`。
- **验证方式** `crates/kiana-interactive/tests/prompt_commands.rs::review_prompt_shape`、`review_prompt_no_args`；快照两份。
- **通过判据** 快照逐字节一致；`gh` 不可用分支文本含 `git diff`；请求中不含未替换的 `$ARGUMENTS`。
- **负向** 参数含空格/引号（`/review 12 34`）→ 原样进入 `$ARGUMENTS`，不做 shell 拼接。
- **兼容** prompt 型命令在非交互模式不被 `Unsupported` 拦截（矩阵见 AC03）。

### WP15-AC12 `/agents` `/skills` `/hooks` `/mcp` 只读面板

- **场景**
  - Given fixtures：2 个 agent、2 个 skill、1 个 hook、2 个 MCP server；Then 四个面板分别列出：agent（name/source/model/tools）、skill（name/source/enabled）、hook（event/matcher/command）、MCP（server/transport/status/tool 数）。
  - Given 空目录；Then 每个面板一行 `No ... found`，不显示空白框。
  - Given MCP 扩展已注册；When `/mcp`；Then 走扩展命令（不弹 fallback 面板）。
  - Given 扩展未注册；When `/mcp`（仅 TUI）；Then fallback 面板列出配置中的 server；print 模式不受影响（见下）。
- **验证方式** `cargo nextest run -p kiana-interactive -E 'test(/agents_dialog|skills_dialog|hooks_dialog|mcp_panel/)'`；4 个内容快照 + 4 个空态快照；`crates/kiana-interactive/tests/components_mcp_dialog.rs` 全绿。
- **通过判据** 快照逐字节一致；`/mcp` 的扩展优先行为用 `is_extension_command` 测试断言；`/mcp nosuch` 在 TUI 显示错误、不崩溃；headless `/mcp` **不进能力表**——扩展已注册时走扩展，未注册时与现在一致作为普通 prompt 发送（`request_count == 1`），不得按 `Unsupported` 拦截成 exit 2。
- **负向** skill 目录不可读 → 面板显示一条错误行，其余项照常显示。
- **兼容** 不改变 `write_mcp_server_enabled` 的现有行为（fallback 面板只读时不得写盘）。

### WP15-AC13 队列批量出队（文本/顺序/光标）

- **场景**
  - Given 流式中队列 = [steer A, steer B, follow_up C]，编辑器已有 `D`；When 按 `app.message.dequeue`；Then 编辑器文本 == `A\n\nB\n\nC\n\nD`，光标在 `C` 末尾（队列块与已有文本之间），三个队列清空。
  - When 立刻提交；Then fake session 收到的是一条文本，顺序 A→B→C→D。
  - Given 队列为空；Then 按键返回 0，编辑器不变，不 abort。
  - Given 连按两次；Then 第二次返回 0，不覆盖编辑器。
- **验证方式** `crates/kiana-interactive/tests/queue_restore.rs::pop_all_orders_and_positions_cursor`、`empty_queue_is_noop`、`double_pop_does_not_overwrite`；`cargo nextest run -p kiana-interactive -E 'test(/queue_restore/)'`。
- **通过判据** 文本逐字节相等（`"A\n\nB\n\nC\n\nD"`）；光标偏移精确等于队列块末尾——该 fixture 中 `cursor_offset == 7`（`C` 之后、`\n\nD` 之前，0-based char 偏移）；`queued_user_messages()` 两次调用都为空；提交文本 sha256 与期望串一致。
- **负向** 队列中的消息在出队前已被投递 → `clear_queue` 拿不到它，出队条数少于预期，不得重复投递。
- **兼容** 现有 `restore_queued_messages_to_editor` 的 `abort` 语义保留（`abort=true` 仍触发 `session.abort()`）。

### WP15-AC14 队列附件与 compaction 归属

- **场景**
  - Given 队列消息含 1 张图片 + 1 个折叠粘贴；When 出队；Then 编辑器出现 `[Image #1]` 与 `[paste #n ...]`，提交时 `PromptOptions.images` 的 base64 与原文逐字节相等，展开文本与原文一致。
  - Given compaction 队列有 2 条；When 出队；Then 它们按原 mode 顺序进入编辑器，`compaction_queued_messages` 为空，`flush_compaction_queue` 为 no-op。
  - Given 消息已被投递（`edit_queued_user_message` 返回 `Ok(false)`）；Then 显示 `queue.expired`，不 panic。
- **验证方式** `crates/kiana-interactive/tests/queue_restore.rs::attachments_roundtrip`、`compaction_queue_drained`；`cargo nextest run -p kiana-interactive -E 'test(/queue_restore/)'`。
- **通过判据** `ImageContent.data` 字符串相等；`expanded_text` 逐字节相等；`compaction_queued_messages.is_empty()`；无 panic。
- **负向** 图片数据损坏（base64 非法）→ 出队时给一条 warning，仍保留 marker 文本，不丢整条消息。
- **兼容** `QueuedUserMessage` 若加字段，必须是内部类型（不上 RPC/磁盘）；`session_queue.rs` 现有测试全绿。

### WP15-AC15 粘贴折叠可配置

- **场景**
  - Given 无 `ui.paste`；Then 10 行 / 1000 字符阈值（与现状一致）。
  - Given `ui.paste.maxLines=3`，粘贴 4 行；Then 折叠并插入 marker。
  - Given `ui.paste.enabled=false`；Then 全量插入，无 marker。
  - Given `ui.paste.maxLines=0` 或负数；Then 按 1 处理并给一条配置诊断。
- **验证方式** `crates/kiana-tui/tests/editor_paste.rs::paste_collapse_thresholds`、`collapse_disabled`、`invalid_threshold_clamped`；`cargo nextest run -p kiana-tui -E 'test(/editor_paste/)'`。
- **通过判据** marker 匹配 `^\[paste #\d+ (\+(\d+) lines|(\d+) chars)\]$`；默认用例的输出与改动前逐字节相同（**不得更新旧快照**，用现有 `crates/kiana-tui/tests/editor.rs` 的相关用例作为兼容断言）；`maxLines=0` 的诊断 message 含 `ui.paste.maxLines`。
- **负向** `maxChars` 设为极大值 → 不 panic、不溢出（用 `u64` 饱和或 `f64` 比较）。
- **兼容** 旧 settings 无 `ui.paste` 时行为与现版本完全一致；`ui.locale` 读取路径不受影响。

### WP15-AC16 粘贴内容持久化与清理

- **场景**
  - Given 折叠粘贴；When 新建 store 实例（模拟重启）后展开 marker；Then 得到逐字节原文（含末尾换行）。
  - Then 文件名匹配 `^[0-9a-f]{16}\.txt$`，权限 `0o600`；相同内容两次粘贴共享同一文件。
  - Given 文件被删除；When 展开；Then marker 原样保留并产生一条 warning，不 panic。
  - Given 文件内容被改坏（截断）；Then 同上，编辑器其它内容不受影响。
  - Given 写入中途进程被 `kill -9`（等价构造：目录里只剩 `<hash>.txt.tmp`、没有对应 `.txt`）；Then 展开 marker 只认 `.txt`，`.tmp` 不得被当作原文；marker 原样保留并 warning 计 1。写入实现必须是“临时文件 + `rename` 原子替换”，启动时清理超过 1 天的 `.tmp`。
  - Given `cleanup_old_pastes(now-7d)`；Then 只删除 mtime 早于阈值的匹配文件，符号链接不跟随。
- **验证方式** `crates/kiana-tui/tests/paste_store.rs::persist_across_instances`、`file_mode_0600`、`missing_file_degrades`、`stray_tmp_never_read`、`write_is_atomic_rename`、`cleanup_respects_cutoff`；`cargo nextest run -p kiana-tui -E 'test(/paste_store/)'`。
- **通过判据** 原文 sha256 相等；`metadata().permissions().mode() & 0o777 == 0o600`；正则匹配；损坏用例 stdout/stderr 无 panic 回溯、warning 计 1；中断用例断言 `.tmp` 被忽略（`read("<hash>.txt")` 返回 NotFound，而非 `.tmp` 内容）。
- **负向** 目录不可写 → 退化为内存 store（当前会话可用），给一条 warning，不阻止粘贴。
- **兼容** 不改变 marker 文本格式与 `expand_paste_markers` 的现有行为；`paste_counter` 编号规则不变。

### WP15-AC17 图片粘贴进入 `PromptOptions.images`

- **场景**
  - Given fake `ClipboardSource` 返回 1x1 PNG；When Ctrl+V；Then 编辑器插入 `[Image #1]`（不插入文件路径），内联渲染走 `showImages`。
  - When 提交；Then `PromptOptions.images` 长度 1，`mime_type == "image/png"`，`data` base64 解码后等于原字节。
  - Given 提交前删除 `[Image #1]`；Then 提交的 images 为空。
  - Given `images.blockImages=true`；Then 错误提示，不插入 marker。
  - Given `images.autoResize=false` 且图片超过上限；Then 拒绝并提示大小。
- **验证方式** `crates/kiana-interactive/tests/image_attachment.rs::image_becomes_attachment`、`marker_removal_drops_image`、`block_images_setting`、`oversize_without_resize`；`cargo nextest run -p kiana-interactive -E 'test(/image_attachment/)'`。
- **通过判据** 捕获的 `PromptOptions.images` 字段精确断言；base64 解码字节相等；`temp_dir` 中不再出现 `kiana-clipboard-*` 新文件（改动前后目录快照对比）。
- **负向** 未知 mime → 回退文本粘贴路径或明确错误，不崩溃；剪贴板读取超时 → 错误提示，编辑器不变。
- **兼容** 文本粘贴、文件路径粘贴、`format_file_path_paste` 的现有测试全绿；`normalize_prompt_images`（`commands.rs:168`）行为不变。

### WP15-AC18 diff 渲染

- **场景**
  - Given 统一 diff fixture（增/删/上下文/超长行/二进制/未知语言/畸形 hunk）；When 默认设置；Then 输出与改动前逐字节相同。
  - Given `diff.syntaxHighlight=true`；Then 按语言分词着色，颜色取自当前主题。
  - Given `diff.wordLevel=true`；Then 同一行内的变更词单独加样式。
  - Given `diff.contextLines=2`；Then 每组只保留 2 行上下文，`...` 省略行保留。
- **验证方式** `crates/kiana-ui-kit/tests/diff_golden.rs::default_matches_legacy`、`syntax_highlight`、`word_level`、`context_lines`；`cargo nextest run -p kiana-ui-kit -E 'test(/diff_golden/)'`；**同时**跑 `cargo nextest run -p kiana-ui-kit -E 'test(/^diff/)'` 确保旧测试零失败。
- **通过判据** `default_matches_legacy` 与 `render_diff` 旧输出字节相等（把旧实现冻结成 helper 做对照，或保留旧快照文件）；另外 3 个快照逐字节一致；`contextLines` 用例中断言省略行数为预期值。
- **负向** 畸形 hunk 头 → 按纯文本渲染；二进制 → `Binary file` 行；无结尾换行 → 不 panic。
- **兼容** `crates/kiana-interactive` 中调用 `render_diff` 的现有 golden 不变（默认开关全关）。

### WP15-AC19 `/theme`

- **场景**
  - Given 内置 dark/light/system + 一个 `themePaths` 自定义主题；When `/theme`；Then 列表 4 项（含来源标签），进入后不改配置文件。
  - When 方向键移动；Then diff/markdown/工具输出三块样例即时换色。
  - When Enter；Then `theme` 写入 settings（只改这一个键），退出后保持。
  - When Esc；Then 回到进入前主题，配置文件 sha256 不变。
  - Given Ctrl+T；Then 只切换预览里的语法高亮，不写配置。
- **验证方式** `crates/kiana-theme/tests/theme_command.rs::resolve_and_apply`、`crates/kiana-interactive/tests/theme_dialog.rs::preview_apply_cancel`；`cargo nextest run -p kiana-theme -E 'test(/theme_command/)'`、`cargo nextest run -p kiana-interactive -E 'test(/theme_dialog/)'`。
- **通过判据** 三个快照（进入/预览/保存后）；settings 文件 diff 只含 `theme` 键；Esc 用例文件哈希不变；`themePaths` 自定义主题可被列出并应用。
- **负向** `/theme nosuch` → exit 1 / TUI 错误，主题不变；配置里 `theme` 为不存在值 → 启动回退 `system` 并给 warning（`resolve_theme_setting` 现有行为保持）。
- **兼容** `crates/kiana-theme/tests/theme_picker.rs`、`crates/kiana-interactive/tests/components_small_selectors.rs` 全绿；`ThemeSelectorComponent` 接活后原测试不改。

### WP15-AC20 statusLine 与 terminalTitle

- **场景**
  - Given 无 `statusLine`；Then footer 与现状逐字节相同（不显示状态栏）。
  - Given `type:"items"`，`items:["model","git-branch","context-used"]`；Then 按序显示；git 不可用则该项隐藏；`context-used` 来自 `ContextUsage`。
  - Given `type:"command"`；Then 命令 stdin 收到 JSON（键 `model/provider/cwd/sessionId/contextUsedPercent`，kiana-json 键序）、stdout 前 3 个非空行显示。
  - Given 命令 sleep 10s 且 `timeoutMs=200`；Then 约 200ms 被杀，保留上一帧，不卡 UI。
  - Given 命令 exit 1；Then 保留上一帧，不显示错误堆栈。
  - Given 未受信 workspace（`ProjectTrustStore::get != Some(true)`）；Then 命令不执行，显示一次性禁用提示。
  - Given `terminalTitle.template="{app} · {model}"`；Then 终端标题按模板展开；未配置时与现状字符串相同。
- **验证方式** `crates/kiana-interactive/tests/status_line.rs::items_render_in_order`、`command_stdin_json`、`command_timeout_keeps_last_frame`、`command_failure_keeps_last_frame`、`untrusted_workspace_does_not_execute`、`terminal_title_template`；`cargo nextest run -p kiana-interactive -E 'test(/status_line/)'`。
- **通过判据** 临时 shell 脚本把 stdin 写入文件，测试解析 JSON 断言键集合精确相等；超时用例 `elapsed < 2s`；footer 快照 3 份逐字节一致；未受信用例断言脚本输出文件不存在。
- **负向** `type:"command"` 但 `command=""` → 不执行，给配置诊断；命令不存在 → 空状态栏不 panic；`timeoutMs` 越界 → 钳制到 `[100,30000]` 并诊断。
- **兼容** 默认 `type:"none"` 时 footer、终端标题与现状一致（`update_terminal_title` 的现有快照通过）；`statusLine.refreshIntervalMs` 不影响非命令模式。

### DoD（完成定义）

1. 上述 20 条 AC 全部通过；`kiana-core`、`kiana-session`、`kiana-config`、`kiana-tui`、`kiana-interactive`、`kiana-ui-kit`、`kiana-theme`、`kiana-rpc-print`、`kiana-coding-agent` 的 `cargo nextest run -p <crate>` 零失败（已知时序 flake 重试两次后仍失败即不算通过）。
2. `cargo clippy -p <上列每个 crate>` 无新增 warning（与分支基线对比）。
3. `cargo fmt --check -p <上列每个 crate>` 通过；**禁止**用 `cargo fmt` 直接改文件，手工修正。
4. 文档更新：`docs/guide/interactive-mode.md`（删除 :141/:372 的“没有 /help”，补命令表与快捷键）、`docs/guide/settings.md`（新增四个命名空间与默认值）、`docs/guide/headless.md`（`HeadlessPolicy` 四类与 `--json` 输出）、`docs/guide/cli.md`（`kiana doctor --json`）。不写新文件，除非该文档不存在同名章节。
5. 所有新增 JSON 输出用 `kiana-json`；`grep -rn "serde_json::to_string" 新增文件` 必须为空（测试断言解析除外）。

## 任务切片

> 每个切片 ≤ 2 天；按顺序做，除非注明可并行。所有“抄写来源”都指 `reference_project/` 下的文件，行号见“可抄来源”表。

### S1 命令元数据、能力表、`/help`、print 拦截骨架（2 天）

- **目标**：内建表补到 38 项；新增 `HeadlessPolicy` 能力表；`/help` TUI 两页 + headless 文本；print 模式按能力表分发（`Text`/`Unsupported`/`Prompt`/`Host` 四类骨架）；`/queue` 进能力表。
- **抄写来源**：`HelpV2.tsx:20-55/82-141`、`HelpV2/Commands.tsx:17-80`、`HelpV2/General.tsx:5-16`；`commands/help/index.ts`、`help.tsx`；`codex/codex-rs/tui/src/slash_command.rs:175/264/344`、`command_popup.rs:22/79-215`（属性维度）。
- **改动落点**：`crates/kiana-core/src/slash_commands.rs`；`crates/kiana-session/src/command_registry.rs`（新）；`crates/kiana-rpc-print/src/headless_commands.rs`（新）与 `print_mode.rs:716-735` 接入；`crates/kiana-interactive/src/components/help_dialog.rs`（新）、`interactive_mode/commands/help.rs`（新）、`interactive_mode.rs:2408`（autocomplete 走能力表）。
- **对应 AC**：AC01、AC02、AC03
- **前置切片**：无
- **风险**：内建表长度断言与顺序测试需同步更新；`BuiltinSlashCommand` 的 serde 契约测试不能动。

### S2 只读快照命令 `/status` `/cost` `/usage` `/context`（2 天）

- **目标**：一个与 UI 无关的 `readonly_commands` 模块产出稳定结构（TUI 与 print 共用）；四个命令的文本与 `--json` 输出；`/status` 面板。
- **抄写来源**：`commands/cost/cost.ts:1-24`；`components/Settings/Status.tsx:19-56/102-240`、`components/Stats.tsx:452/835-905`（`Settings/Usage.tsx` 是订阅额度条，不是 token 分桶，勿抄）；`commands/context/context.tsx:1-63`、`context-noninteractive.ts`。
- **改动落点**：`crates/kiana-session/src/readonly_commands.rs`（新）；`crates/kiana-interactive/src/interactive_mode/commands/status.rs`（新）、`components/status_dialog.rs`（新）；`crates/kiana-rpc-print/src/headless_commands.rs` 接入 `Text` 分支。
- **对应 AC**：AC04、AC05、AC06、AC07
- **前置切片**：S1

### S3 `/doctor` 与 `--json`（1.5 天）

- **目标**：`doctor.rs` 增加结构化报告与 `--json`；print 通过 `PrintRuntimeHost::doctor_report`（默认 `None`）调用；TUI 面板。
- **抄写来源**：`screens/Doctor.tsx:100-166/259/528`、`utils/doctorDiagnostic.ts`；`components/Settings/Status.tsx:19-56` 的 section 组织。
- **改动落点**：`crates/kiana-coding-agent/src/doctor.rs`、`crates/kiana-rpc-print/src/print_mode.rs:220-263`（`PrintRuntimeHost` trait；`:227` `#[async_trait(?Send)]`、`:228` trait 定义、`:263` 结束）、`crates/kiana-coding-agent/src/app.rs`（实现 hook）、`crates/kiana-interactive/src/interactive_mode/commands/doctor.rs`（新）。
- **对应 AC**：AC08
- **前置切片**：S1

### S4 `/autocompact`（0.5 天）

- **目标**：无参显示、`on/off` 写 settings 并刷新 footer；headless 同一套逻辑。
- **抄写来源**：无同名实现（Claude Code 没有 `/autocompact`）；命令形态抄 `/cost` 的 `Text` 型分发；footer 刷新复用 `footer.rs:548`。
- **改动落点**：`crates/kiana-interactive/src/interactive_mode/commands/autocompact.rs`（新）、`crates/kiana-rpc-print/src/headless_commands.rs`、能力表。
- **对应 AC**：AC09
- **前置切片**：S1

### S5 `/init` `/review`（1 天）

- **目标**：两个 prompt 型命令的模板与注册；print/TUI 都走现有模板展开。
- **抄写来源**：`commands/init.ts:6-27/28-224`、`commands/review.ts:10-45`。
- **改动落点**：`crates/kiana-resources/src/prompts/builtin/init.md`、`review.md`（新）；`crates/kiana-resources/src/prompts/mod.rs` 内建模板表；能力表标 `Prompt`。
- **对应 AC**：AC10、AC11
- **前置切片**：S1

### S6 只读面板 `/agents` `/skills` `/hooks` `/mcp`（2 天）

- **目标**：四个只读面板 + 空态 + 来源路径 + 诊断；`/mcp` 保持扩展优先，只升级 fallback。
- **抄写来源**：`components/agents/AgentsMenu.tsx`、`components/skills/SkillsMenu.tsx`、`components/hooks/HooksConfigMenu.tsx`、`commands/mcp/mcp.tsx:1-84`、`components/mcp/MCPSettings.tsx`、`components/mcp/MCPListPanel.tsx`。
- **改动落点**：`crates/kiana-interactive/src/components/{agents,skills,hooks}_dialog.rs`（新）、`interactive_mode/commands/panels.rs`（新）、`commands/mcp.rs`（fallback 只读化）。
- **对应 AC**：AC12
- **前置切片**：S1；数据源可先用现有 loader 的只读快照，WP06/WP12/WP17 完成后无需改 UI。

### S7 队列批量出队（文本/顺序/光标）（1.5 天）

- **目标**：`restore_queued_messages_to_editor` 增加光标落点与顺序保证；空队列/连续调用幂等；compaction 队列按原 mode 合并。
- **抄写来源**：`utils/messageQueueManager.ts:359-489`（`popAllEditable` 的文本合并与光标偏移）。
- **改动落点**：`crates/kiana-interactive/src/interactive_mode/render.rs:1710-1806`、`crates/kiana-tui/src/components/editor/mod.rs`（`set_text_with_cursor` 或等价）、`crates/kiana-interactive/src/interactive_mode/events.rs:1192` 的测试接缝。
- **对应 AC**：AC13
- **前置切片**：S1

### S8 粘贴折叠配置 + 持久化（2 天）

- **目标**：`ui.paste.*` 三个键；`paste_store`（内容寻址、0600、清理）；损坏降级。
- **抄写来源**：`utils/pasteStore.ts:8-104`；`codex/codex-rs/tui/src/clipboard_paste/text.rs:1-110`（长度上限与 deadline 思路）。
- **改动落点**：`crates/kiana-config/src/settings/schema.rs`（`PasteSettings` 并入 `UiSettings`）、`crates/kiana-tui/src/components/editor/paste_store.rs`（新）、`crates/kiana-tui/src/components/editor/mod.rs:2460-2560`。
- **对应 AC**：AC15、AC16
- **前置切片**：S1（配置读取）；WP01 未落地时先走 `SettingsManager` getter。

### S9 图片附件（编辑器 + 提交）（2 天）

- **目标**：编辑器附件表（id/mime/base64/尺寸）；`[Image #n]` 插入、删除、渲染；提交时进 `PromptOptions.images`；`blockImages`/`autoResize` 生效。
- **抄写来源**：`utils/imagePaste.ts:30/96/124/324/351`；`utils/history.ts:59`（marker 生成）、`utils/handlePromptSubmit.ts:178`（提交前 prune）、`components/PromptInput/PromptInput.tsx:604/1185`、`utils/Cursor.ts:326-341`（chip 光标原子移动）；`PromptInputQueuedCommands.tsx` 中 `[Image #N]` 内联注释。
- **改动落点**：`crates/kiana-tui/src/components/editor/mod.rs`（附件表与新 API）、`crates/kiana-interactive/src/interactive_mode/input.rs:168-200/332-388`、`crates/kiana-interactive/src/interactive_mode.rs:3524`（主提交循环，`PromptOptions::default()` 改为携带编辑器附件）、`render.rs:1924` 与 `input.rs:424` 的构造。
- **对应 AC**：AC17
- **前置切片**：S1（能力表/提交路径）

### S10 队列附件还原（0.5 天）

- **目标**：`QueuedUserMessage` 暴露附件；`clear_queue` 或新 `take_queued_messages()` 返回完整消息；出队时把图片还给编辑器附件表。
- **抄写来源**：`messageQueueManager.ts:359-484`（`extractImagesFromValue` :390、`popAllEditable` :428-484）。
- **改动落点**：`crates/kiana-session/src/agent_session/session_queue.rs:65-100`、`crates/kiana-interactive/src/interactive_mode/render.rs:1710-1806`。
- **对应 AC**：AC14
- **前置切片**：S7、S9

### S11 diff 渲染（2 天）

- **目标**：`RenderDiffOptions` 真正生效；语法高亮、词级、上下文行数；默认字节不变。
- **抄写来源**：`codex/codex-rs/tui/src/diff_render.rs:296/311-432/442-539/815-864`、`render/highlight.rs`、`render/line_utils.rs`；`ClaudeCode/src/components/StructuredDiff/Fallback.tsx:81-254/349/423`（词级）。
- **改动落点**：`crates/kiana-ui-kit/src/diff.rs`、`crates/kiana-ui-kit/src/diff/render.rs`（新）、`crates/kiana-ui-kit/src/diff/word.rs`（新）、`crates/kiana-config/src/settings/schema.rs`（`DiffSettings`）。
- **对应 AC**：AC18
- **前置切片**：S1

### S12 `/theme` 选择器（1.5 天）

- **目标**：`/theme` 命令 + 专用选择器（接活 `ThemeSelectorComponent`）；预览/保存/回滚；Ctrl+T 切预览高亮；自定义主题缺 token 继承默认色板。
- **抄写来源**：`components/ThemePicker.tsx:30-76/139-212`；`gemini-cli/packages/cli/src/ui/themes/theme-manager.ts:94-188/793`。
- **改动落点**：`crates/kiana-interactive/src/interactive_mode/commands/theme.rs`（新）、`components/theme_selector.rs:74-140`、`crates/kiana-theme/src/theme.rs`（缺 token 合并）。
- **对应 AC**：AC19
- **前置切片**：S1

### S13 statusLine + terminalTitle（2 天）

- **目标**：`statusLine` 三态（none/items/command）、items 渲染、命令执行（stdin JSON/超时/失败保留/信任门）、`terminalTitle.template`。
- **抄写来源**：`codex/codex-rs/tui/src/bottom_pane/status_line_setup.rs:57-169/180/244/299-360`（item 集合）；`ClaudeCode/src/utils/hooks.ts:4574-4663`（命令执行语义）；`commands/statusline.tsx:5-22`（配置形态）。
- **改动落点**：`crates/kiana-config/src/settings/schema.rs`（`StatusLineSettings`/`TerminalTitleSettings`）、`crates/kiana-interactive/src/components/footer.rs`、`crates/kiana-interactive/src/components/status_line_setup.rs`（新）、`crates/kiana-interactive/src/interactive_mode.rs:3802`。
- **对应 AC**：AC20
- **前置切片**：S1；信任门可直接用 `crates/kiana-config/src/trust/manager.rs:512`，WP07 落地后改为统一助手。

## 依赖与开放问题

### 依赖的其它 WP

| WP | 依赖点 | 未落地时的降级 |
|---|---|---|
| WP01 配置真源 | `ui.paste` / `diff` / `statusLine` / `terminalTitle` 四个命名空间必须从合并层读取，否则“写了不生效” | 先走 `SettingsManager` 类型化 getter，落点集中在一个 `settings_snapshot()` 函数，WP01 后只改该函数 |
| WP03 配置诊断/热加载 | 未知键告警、`/status` 的配置来源、`statusLine` 热更新 | `/status` 至少列 global/project 两个路径；新键先不做未知键告警 |
| WP06 hooks | `/hooks` 面板展示合并后的 hooks 与事件名 | 直接读 settings 中的 hooks 原始结构（只读） |
| WP07 信任门 | 命令型 statusline 的信任判定与诊断文案统一 | 直接用 `ProjectTrustStore::get(cwd) == Some(true)` |
| WP09 plan/ask | `/init` 多阶段版、`/help` 里的 `/plan` | `/init` 只上单阶段版；`/help` 不列不存在的命令 |
| WP12 Work/多代理 | `/agents` 的 frontmatter 全字段与来源 | 只列 name/source/description（现有 loader 能给的部分） |
| WP13 headless 契约 | 命令级 `--json` 与 result 对象的信封/键序统一 | 先固定本 WP 列的键，WP13 落地时只加不删 |
| WP14 会话检查点 | `/status` 的会话文件路径、`/context` 的压缩边界 | 直接读 `SessionStats.session_file` 与 `context_usage` |
| WP17 MCP | `/mcp` 的 server 状态/tool 计数 API；写操作 | fallback 只读配置；扩展注册时完全走扩展 |
| WP19 运维 | `/usage` `/cost` 与账单/OTel 口径一致 | 本 WP 先用 `usage_totals`，不新增统计源 |

不依赖：WP02（CLI/profiles）、WP04（权限规则）、WP05（shell）、WP08（沙箱）、WP16（工具/web）、WP18（模型认证）、WP20–WP24。若 WP20 集成测试需要 `/help` 的完整快照，以本 WP 的为准。

### 开放问题（实现前需要拍板）

1. **`/init` 的目标文件**：Kiana 的 `CONTEXT_FILE_CANDIDATES` 首选 `AGENTS.override.md`、次选 `AGENTS.md`（`crates/kiana-resources/src/loader/context_files.rs:43-49`），但仓库根同时有 `CLAUDE.md` 与 `AGENTS.md` 的历史包袱。建议生成 `AGENTS.md`；若用户要 Claude Code 兼容则改 `CLAUDE.md`。**默认按 `AGENTS.md` 实现，等确认。**
2. **`/mcp` 归属**：内建表 vs 扩展命令。内建会导致扩展的 `/mcp` 被降级（`crates/kiana-interactive/src/interactive_mode.rs:2359-2406`）。建议保持扩展优先、只升级 fallback；若产品要求 `/help` 固定列出 `/mcp`，则在 `/help` 里把扩展命令也算进去。
3. **statusLine 是否双模式**：`items`（codex 风格，跨平台稳定）与 `command`（Claude Code 风格，灵活但需信任门）。建议两者都做，默认 `none`。若只做一种，先做 `items`。
4. **`/autocompact` 的持久化范围**：当前 `set_compaction_enabled` 写 settings（全局）。是否只改会话内？建议沿用全局（与 `/thinking` 不同，压缩是成本策略），在文档里写明。
5. **`/context` 是否必须分段**：Claude Code 有 system/tools/messages 分段；Kiana 没有估算器。建议本 WP 只显示总量 + 已有计数，分段留给 WP13/WP16 的 usage 管线。若产品要求分段，先定义“估算器来自哪里”，不要在本 WP 里拍脑袋。
6. **`ui.paste` 键名**：`ui.paste.enabled/maxLines/maxChars` 是我拟的名字；若 WP01 的 schema 草稿另有命名，以 WP01 为准，本 WP 只认最终键名。
7. **队列出队是否提供撤销**：Claude Code 的 `popAllEditable` 出队后不自动回队；Kiana 是否加“再入队”需要产品决定。建议不加，靠编辑器历史与再次提交。
8. **主题集合**：是否引入 `ansi`（无真彩）/`no-color`/色盲友好主题；`themePaths` 是否支持目录扫描（当前是路径列表，`crates/kiana-config/src/settings/mod.rs:2846`）。建议本 WP 只做既有 dark/light/system + 自定义文件，目录扫描留给后续。
9. **`/help` 是否列扩展/技能/MCP prompt**：影响快照稳定性。建议 TUI 的 Commands 页列出（分组显示），headless 只列内建+面板，并在首行注明差异。
10. **`/doctor --json` 的信封**：是否与 WP13 的 result 对象共用 `{"type":"result",...}` 信封。建议本 WP 输出裸对象（`{"status","checks"}`），WP13 若要包装再加 `--envelope` 选项，避免两套键序。
11. **Up 键与队列**：Claude Code 用 Up 从空编辑器拉回队列；Kiana 的编辑器 Up 是历史浏览，且 `app.message.dequeue` 已绑定（`interactive_mode.rs:832`）。建议不改默认键，只在文档写明 `app.message.dequeue`；若要做 Up，先在键位表里加冲突检测。
12. **默认 `diff.syntaxHighlight`**：为保字节兼容默认 `false`，但用户可能期望默认开。建议 WP15 保持 `false`，WP20 集成时再评估是否用版本化迁移改默认。
13. **命令写 settings 的原子性**：`persist_scoped_settings` → `SettingsStorage::with_lock` → `write_utf8`（`crates/kiana-config/src/settings/storage.rs:321`）**不是原子写**（同处注释 :319-320 明写会留空文件或半截内容）；同文件已有 `write_settings_atomic`（:329，临时文件 + rename，目前只用于 `with_lock_atomic`）。`/autocompact` 与 `/theme` 会触发写盘，`kill -9`/ENOSPC 有损坏 `settings.json` 的风险。建议本 WP 不改共享写盘语义（跨切面，归 WP01），只在 AC09 加“损坏文件不被静默覆盖”的断言；若 WP01 决定改，直接复用 `write_settings_atomic` 并补一个写中断等价的测试。
