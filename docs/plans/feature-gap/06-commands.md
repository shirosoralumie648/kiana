# 斜杠命令与自定义命令

## 现状

Kiana 的斜杠命令已经有完整、可跑通的骨架。25 个内建命令（`settings`、`model`、`tree`、`thinking`、`scoped-models`、`export`、`import`、`share`、`bug`、`copy`、`name`、`session`、`diff`、`changelog`、`hotkeys`、`fork`、`clone`、`trust`、`login`、`logout`、`new`、`compact`、`resume`、`reload`、`quit`）定义在 `crates/kiana-core/src/slash_commands.rs:114` 的 `BUILTIN_SLASH_COMMANDS`，由 `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881` 的 `dispatch_submit` 逐条分派；面板命令（`/permissions`、`/tasks`、`/work`、`/restore`）、扩展命令（JS `registerCommand`）、MCP prompt 命令（`/mcp__server__prompt`）、skills（`/skill:<name>`）、prompt 模板（`/<name>`）与 bash（`!` / `!!`）都接在同一条提交链路上，TUI 还把六类命令合并进一个模糊补全列表并支持参数补全（`crates/kiana-interactive/src/interactive_mode.rs:2408`、`crates/kiana-tui/src/autocomplete.rs:2347`）。成熟度：内建命令、面板命令、扩展命令、MCP prompt 命令与 bash 已达到可日常使用的完整度；prompt 模板与 skill 的命令语义只覆盖了子集（1-based `$N`、无 `$ARGUMENTS[N]`、无命名参数、无命名空间、无占位符时参数被丢弃、skill 用户调用完全不做参数替换），并且缺少 `/help`、`/init`、`/review`、`/status` 等命令发现与工程化入口，非交互模式也只识别面板命令（`crates/kiana-rpc-print/src/print_mode.rs:716`）。配置面分散在 7 类入口、命名约定不统一、校验只在个别路径存在。本子系统没有 P0：命令属于 UX/工作流层，缺失不会让 Kiana 失去编码 agent 的基本能力；但下表的 P1 项决定它能否与 Claude Code / Codex 同级。

## 功能清单

> 证据均为仓库内路径；`crates/...` 省略前缀时按仓库根解析。Claude Code / Codex 的细节来自各自公开文档，无法确证处标注「参照细节待确认」。

| 子能力 | Claude Code | Codex | Kiana 现状（✅完整 / 🟡部分 / ⚪stub / ❌缺失） | 证据 | 优先级（P0 没有就不算可用的编码 agent / P1 达到两者水平 / P2 差异化或锦上添花） | 工作量（S/M/L） | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 基础内建命令（会话/模型/设置/压缩/导出/退出） | ✅ 完整 | ✅ 完整（版本相关） | ✅ 25 项，覆盖交互日常 | `crates/kiana-core/src/slash_commands.rs:114`；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881` | — | — | 保持；新增命令同步表、分派与 `tests/slash_commands.rs` |
| `/help` 帮助与命令发现 | ✅ `/help` 列出内建与自定义命令、用法 | 版本相关；`/help` 参照细节待确认 | ❌ 明确未实现，文档专门注明 | `docs/guide/interactive-mode.md:141`、`:372`；`dispatch_submit` 无分支 | P1 | S | 新增 `/help [command]`，聚合内建/面板/模板/skill/扩展/MCP，并显示配置位置与参数提示 |
| `/init` 项目初始化 | ✅ 生成 `CLAUDE.md` | ✅ 生成 `AGENTS.md` | ❌ 无 | 无分支；上下文文件候选见 `crates/kiana-resources/src/loader/context_files.rs:44-51`（AGENTS/CLAUDE） | P1 | M | `/init` 扫描仓库，由模型生成/更新 `AGENTS.md`（Kiana 已读取该文件） |
| `/review` 代码审查 | ✅ | ✅ | ❌ 无内建命令；仓库也没有随包 review skill（只有测试 fixture） | `find . -name SKILL.md` 仅命中 `crates/kiana-resources/tests/fixtures/**` | P1 | M | 随包一个 review skill + `/review` 薄封装（`--comment`/`--fix`），内部调 `git diff` |
| `/status` `/cost` `/usage` | ✅ 三者都有 | ✅ `/status` | 🟡 仅 `/session` 输出 tokens、cache、cost | `crates/kiana-interactive/src/interactive_mode/commands/session.rs:118` | P2 | S | 增加 `/status` 别名，或从 `/session` 拆出 `/cost`、`/usage` |
| 上下文占用明细 `/context` | ✅ | 🟡 `/status` 内展示 | 🟡 footer 百分比 + `/session` token 统计，无按来源分解 | `docs/guide/interactive-mode.md:71`；`commands/session.rs:118` | P2 | M | 复用系统提示/上下文组装结果，输出分段占用表 |
| `/memory` 上下文文件管理 | ✅ | 🟡 手工编辑 `AGENTS.md` | ❌ 只加载，不提供管理命令 | `context_files.rs:44-51`；无命令分支 | P2 | M | 列出已加载 AGENTS/CLAUDE 文件，支持查看、打开、新建 |
| 资源浏览 `/skills` `/agents` `/hooks` | `/agents`、`/hooks` 有；`/skills` 版本相关（细节待确认） | 🟡 `/skills` | ❌ 仅补全里出现 skill 命令，无浏览/管理面板 | `crates/kiana-interactive/src/interactive_mode.rs:2441`（skill 命令补全） | P2 | M | `/skills` 列表（名称/来源/user-invocable），复用 `/trust`、`/settings` 的面板范式 |
| `/theme` | 有主题设置（`/config` 或 `/theme`，细节待确认） | 参照细节待确认 | 🟡 `/settings` Theme 子菜单 + `--use-theme`，无命令 | `docs/guide/interactive-mode.md:253-270` | P2 | S | `/theme [name]` 复用现有主题选择器 |
| 回退/撤销（会话+文件） | ✅ `/rewind` | `/undo` 参照细节待确认，版本相关 | 🟡 `/restore` 只恢复文件，依赖 checkpoints（continuity 默认关）；`/tree` 只切会话分支 | `crates/kiana-session/src/panel_commands.rs:527`；`crates/kiana-session/src/continuity.rs` | P2 | L | 把 checkpoint 与对话回退合并成一条 rewind；默认按需记录基线 |
| 导出/导入/分享 | ✅ `/export`；分享无对应命令 | 参照细节待确认 | ✅ `/export`、`/import`、`/share` | `crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:67,105,185` | — | — | 保持；补 `/share` 真实网络路径的冒烟验证 |
| 权限面板 | ✅ `/permissions` | ✅ `/permissions` | ✅ `/permissions` | `crates/kiana-session/src/panel_commands.rs:81` | — | — | — |
| MCP 管理 | ✅ `/mcp` | ✅ `/mcp` | ✅ `/mcp`（扩展缺失时退化为配置查看） | `crates/kiana-builtin-extensions/src/mcp/index.rs:4227`；`commands/mcp.rs:20` | — | — | — |
| 后台任务/队列面板 | 有后台任务管理（命令名与细节待确认） | ❌ | ✅ `/tasks`、`/queue` | `panel_commands.rs:81`；`interactive_mode.rs:2448`（queue 补全） | — | — | — |
| 上下文压缩 `/compact [instructions]` | ✅ | ✅ | ✅ | `crates/kiana-interactive/src/interactive_mode/commands/bash_compact.rs:275` | — | — | — |
| 会话切换/分支 `/resume` `/new` `/fork` `/clone` `/tree` | `/resume`、`/clear`；`/fork`、`/clone` 参照细节待确认；无 `/tree` | 🟡 | ✅（`/tree` 为 Kiana 强化） | `slash_commands.rs:114`；`commands/` 下对应 handler | — | — | — |
| 模型/思考档位 `/model` `/thinking` `/scoped-models` | `/model` 有；thinking 档位设置细节待确认 | 🟡 | ✅ | `commands/model.rs:80`；`commands/thinking.rs:72` | — | — | — |
| Bash `!` / `!!` | ✅ `!` | ✅ `!` | ✅（`!!` 排除出上下文） | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:1160` | — | — | — |
| 非交互/脚本模式斜杠命令 | `claude -p "/cmd"` 可执行命令 | `codex exec` 对命令支持参照细节待确认 | 🟡 仅 print 文本模式拦面板命令；内建命令被当普通文本发给模型 | `crates/kiana-rpc-print/src/print_mode.rs:716`（`try_panel_command` 只在 Text 模式） | P1 | M | 在 print/RPC 入口先跑无 UI 的内建命令表（`/session`、`/compact`、`/model`、`/permissions` 等），返回结构化结果 |
| 模板自动发现（用户/项目/包/CLI/settings） | ✅ `.claude/commands/` + `.claude/skills/` | ✅ `~/.codex/prompts/`（仅顶层） | ✅ 两默认目录 + `prompts` 数组 + CLI + 扩展 `prompt_paths` + 包清单 | `crates/kiana-resources/src/prompts/mod.rs:284`；`crates/kiana-resources/src/loader/mod.rs:1184-1206` | — | — | — |
| 模板 frontmatter 基础字段 | ✅ | ✅ `description`/`argument-hint` | ✅ 同样两个字段；空描述回退正文首行（60 UTF-16 单元 + `...`） | `prompts/mod.rs:112-180` | — | — | — |
| 模板 frontmatter 扩展字段（`allowed-tools`/`model`/`effort`/`context`/`agent`/`hooks`/`arguments`） | ✅ 完整字段表 | 🟡 仅 2 字段 | ❌ 未解析，未知键静默忽略 | `prompts/mod.rs:144-172`；对照 `crates/kiana-resources/src/skills/definition.rs:88`（`SkillMetadata` 已有这些字段） | P2 | M | 复用 `SkillMetadata` 的字段名与解析器；未知键产生 warning |
| 参数占位符 `$ARGUMENTS` / `$@` / `$N` | ✅ 另有 `$ARGUMENTS[N]`（0-based） | ✅ `$1`–`$9`、`$ARGUMENTS` | 🟡 1-based `$N`、`$@`、`${N:-d}`、`${@:N:L}`；无 `$ARGUMENTS[N]` | `crates/kiana-resources/src/prompts/substitute.rs:61,90` | P1 | S | 增补 `$ARGUMENTS[N]`（0-based）与 `$0`；文档写清 1-based `$N` 与 Claude Code 0-based 的差异 |
| 命名参数 `$name` / `KEY=value` | ✅ `$name` | ✅ 命名 `KEY=value` | ❌ 仅位置参数 | `substitute.rs` 只识别数字/`ARGUMENTS`/`@` | P1 | M | frontmatter `arguments: [issue, focus]`（沿用 skill 字段），解析 `k=v` 与 `$issue` |
| 无占位符时追加 `ARGUMENTS:` | ✅ 自动追加 | 参照细节待确认 | ❌ 参数被静默丢弃 | `prompts/expand.rs:39`；`substitute.rs` 无追加逻辑 | P1 | S | 无占位符且有参数时追加 `\n\nARGUMENTS: <原文>` |
| 转义 `\$` / `$$` | ✅ `\$` | ✅ `$$` | ❌ 无反斜杠转义，字符串无法输出字面 `$1` | `substitute.rs`（单遍扫描，无 escape 分支） | P2 | S | 支持 `\$` 与 `$$`，保持单遍替换 |
| 命令命名空间/子目录 | ✅ `/frontend:component`、`/plugin:skill` | ❌ 仅顶层 | ❌ 目录不递归，name = basename | `prompts/mod.rs:274-280`；`load_templates_from_dir` 只扫直接子项 | P1 | M | 递归扫描 → `namespace:name`；沿用 `:` 分隔（与 `/skill:`、`/mcp__` 统一） |
| 命令叠加（一次多个斜杠命令） | ✅ 首个 + 最多 5 个 skill；`-p` 只取首个 | ❌ | ❌ 只按首个 `/name` 处理；`/skill:` 展开也只认开头 | `prompts/expand.rs:39`；`crates/kiana-session/src/agent_session/commands.rs:18` | P2 | M | 解析行首连续命令 token，首条必须是命令，其余按参数/skill 引用处理 |
| shell 预执行（正文内嵌 shell） | ✅ 单遍、失败中止，可全局禁用 | ❌ | ❌ | 无实现；`!` 只在 TUI 提交阶段作为独立 bash 命令 | P2 | L | 设置 `commandShellExecution`（默认 false），复用 bash 工具权限/沙箱，输出注入前截断 |
| `@` 文件引用（附加文件内容） | ✅ `@` 引用会把文件内容附给模型 | ✅ 有 `@` 文件引用（细节待确认） | 🟡 TUI `@` 只补全路径文本，不预读文件 | `crates/kiana-tui/src/autocomplete.rs:634,672,2581`；session 层无 attachment 预处理 | P2 | M | 提交时把 `@path` 解析为附件（读文件、权限检查、计入上下文），非 TUI 也支持 |
| 模板重名去重/冲突诊断 | 覆盖规则参照细节待确认 | 参照细节待确认 | ✅ 首见保留，重复产生 `collision` 诊断 | `crates/kiana-resources/src/loader/mod.rs:2111`（`dedupe_prompts`） | — | — | 保持；策略可配置（first-wins / error） |
| 模板 vs 内建/面板命令冲突 | 内建优先 | 内建优先（推断） | ❌ 无诊断；内建分支先 `return`，同名模板永远不可达，但补全里会重复出现 | `commands/mod.rs:889-1146`（内建先返回）vs `interactive_mode.rs:2540-2556`（模板无过滤追加） | P1 | S | 加载期检测模板名 ∈ 内建/面板/queue，warning 并从补全剔除（或加 `template:` 前缀） |
| 模板参数解析（引号） | ✅ shell 风格 | ✅ | ✅ 单/双引号，空引号产生空参数；不支持反斜杠 | `crates/kiana-resources/src/prompts/args.rs:76` | — | — | 可选补反斜杠转义 |
| 模板热重载 | ✅ 自动 | ❌ 需重启 | ✅ `/reload`（流式/压缩中拒绝） | `crates/kiana-interactive/src/interactive_mode/reload.rs:92` | — | — | — |
| `/skill:<name>` 用户调用 | ✅ 命令即 skill | 🟡 | ✅ 尊重 `user-invocable`，支持 `/skill:deactivate`、`/skill:off` | `crates/kiana-session/src/agent_session/commands.rs:18-110` | — | — | — |
| skill 参数替换 | ✅ `$ARGUMENTS` | ✅ | ❌ 原样追加在 `<skill>` 块后，不做占位符替换 | `commands.rs:101-109` | P1 | S | skill body 走同一套 `substitute_args`；或至少加 `ARGUMENTS:` 标签 |
| skill 命令的 hint/补全 | ✅ | ✅ | ✅ `argument_hint` 显示在补全下拉 | `interactive_mode.rs:2441` | — | — | — |
| 扩展命令注册 | ✅ plugins | ❌ 无扩展命令机制 | ✅ `registerCommand` + 参数补全 + handler | `crates/kiana-ext-api/src/types.rs:473,650`；`crates/kiana-extensions/src/runner/commands.rs:59` | — | — | — |
| 扩展命令重名 | 插件命名空间 | n/a | 🟡 同名全部加 `:n`（首个也变成 `name:1`），只有 `invocation_name` 可调用；`get_command_diagnostics` 恒空 | `runner/commands.rs:59-123,135` | P2 | S | 首个保留原名、后续加后缀；补 diagnostics 或直接拒绝重复注册 |
| MCP prompt 命令 | ✅ `/mcp__server__prompt` | 参照细节待确认 | ✅ 位置/命名参数解析、必填/未知/过多校验，注入 `<mcp_prompt>` 块 | `crates/kiana-builtin-extensions/src/mcp/index.rs:1230,1375,1383,1425` | — | — | — |
| 统一自动补全 | ✅ | ✅ | ✅ 内建+面板+queue+模板+扩展+skill 合并 | `interactive_mode.rs:2408`；`crates/kiana-tui/src/autocomplete.rs:2347` | — | — | — |
| 模糊搜索 | ✅ | ✅ | ✅ 按空白与 `/` 分词后逐 token 模糊匹配 | `crates/kiana-tui/src/fuzzy.rs:292` | — | — | — |
| 无匹配提示 | 有提示（参照细节待确认） | 参照细节待确认 | ❌ crates 内无 "No commands match" 文案 | `grep -rn "No commands match" crates/` 无结果 | P2 | S | 补全候选为空时显示一行提示 |
| 内联参数提示（输入命令后） | ✅ 命令后显示参数提示 | ✅ | 🟡 仅下拉里拼成 `hint — desc`，编辑器无行内提示 | `autocomplete.rs:2397` | P2 | S | 编辑器状态行/ghost text 显示当前命令的 hint |
| 配置入口统一 | 多层 settings + 目录约定 | `config.toml` + `~/.codex/prompts` | ❌ 7 类入口分散，无统一视图 | 见「用户现在怎么配置」 | P1 | M | 见「建议的配置形态」：增加 `disabledCommands` 等顶层键，并提供 `kiana commands list/validate` |
| 配置校验/诊断 | 有 | 有 | 🟡 有解析/冲突/路径诊断，但无未知字段校验、无不可达命令检测、无统一出口 | `loader/mod.rs:1207-1229`；`interactive_mode/resources.rs:996` | P1 | M | 统一 Diagnostics：未知 frontmatter、与内建冲突、重名、路径不存在；启动与 `/reload` 后展示 |
| 命令清单 CLI/文档 | `claude --help` + 官方文档 | `codex --help` + 文档 | ❌ 无 `kiana commands`，只能读源码或文档 | `crates/kiana-coding-agent/src/cli/args.rs` 无该子命令 | P2 | S | `kiana commands list [--json]` / `validate`，同时作为文档生成源 |

## 用户现在怎么配置

内建命令与面板命令不可配置：前者是编译期固定表（`crates/kiana-core/src/slash_commands.rs:114`），后者是 `PANEL_COMMANDS` 常量（`crates/kiana-session/src/panel_commands.rs:81`），用户只能通过 `/settings` 改行为（如 `tuiMode`、`enableSkillCommands`），无法禁用单条内建命令。

自定义命令实际有 7 类入口：

1. **Prompt 模板（`.md` 文件）**
   - 目录：`~/.kiana/agent/prompts/*.md`（用户全局）与 `<cwd>/.kiana/prompts/*.md`（项目，需项目受信）；都只扫直接子项，不递归（`crates/kiana-resources/src/prompts/mod.rs:274-280`）。
   - settings：`~/.kiana/agent/settings.json` 或 `<cwd>/.kiana/settings.json` 的 `prompts: string[]`；项目条目相对 `<cwd>/.kiana`，用户条目相对 `<agentDir>`（`crates/kiana-config/src/settings/schema.rs:870,944`；包清单的 `kiana.prompts` 见 `:787`；`docs/guide/settings.md:258`）。
   - CLI：`--prompt-template <path>`（可多次）、`--no-prompt-templates` / `-np`（`crates/kiana-coding-agent/src/cli/args.rs:592,617`）。
   - 扩展：`resources_discover` 事件返回 `prompt_paths`（`crates/kiana-ext-api/src/events.rs:720`）；包：`package.json` 的 `kiana.prompts`（`crates/kiana-config/src/settings/schema.rs:787`，由 `PackageSourceObject` 承载）。
   - 文件格式：YAML frontmatter 只认 `description` 与 `argument-hint`；名称 = 文件名去 `.md`；正文用 `$ARGUMENTS`、`$@`、`$1..$N`、`${N:-d}`、`${@:N:L}`（`prompts/mod.rs:112-180`；`prompts/substitute.rs:61`）。示例见 `docs/guide/skills-and-extensions.md:127-170`。
2. **Skills（`SKILL.md`）**
   - 目录：`<agentDir>/skills/<name>/SKILL.md`、`<cwd>/.kiana/skills`、`~/.agents/skills`、受信项目及祖先目录的 `.agents/skills`（`crates/kiana-resources/src/package/resolve.rs:938-1040`）。
   - settings：`skills: string[]`、`enableSkillCommands`（默认 `true`，只控制列表/补全，不阻止手输 `/skill:`）、`skillActivationTtlSeconds`；旧 `skills` 对象形式（`customDirectories`、`enableSkillCommands`）会在加载时迁移（`schema.rs:798,1379`；`crates/kiana-config/src/settings/defaults.rs:210`；`docs/guide/skills-and-extensions.md:102`）。
   - CLI：`--skill <path>`、`--no-skills` / `-ns`（`args.rs:586,615`）。
   - 文件格式：`SkillMetadata` 支持 `allowed-tools`、`model`、`effort`、`context`、`agent`、`hooks`、`paths`、`user-invocable`、`disable-model-invocation`、`arguments`、`argument-hint`（`crates/kiana-resources/src/skills/definition.rs:88`）。
3. **扩展命令（JS）**
   - 扩展目录：`<agentDir>/extensions`、`<cwd>/.kiana/extensions`（`crates/kiana-resources/src/loader/source_info_map.rs:349,358`），或 `--extension` / `-e`、`extensions` 设置、包 `kiana.extensions`。
   - 代码里调用 `kiana.registerCommand(name, { description, handler, getArgumentCompletions })`（`crates/kiana-ext-api/src/types.rs:650`）；重名由 runner 统一分配 `name:n`（`crates/kiana-extensions/src/runner/commands.rs:59`）。
4. **MCP prompt 命令**
   - 配置：`~/.kiana/agent/mcp.json`；受信项目 `<cwd>/.kiana/mcp.json`（`crates/kiana-builtin-extensions/src/mcp/cli.rs:123,633,977`）；可用 `kiana mcp add|remove|login|logout` 维护。
   - 暴露为 `/mcp__<server>__<prompt>`（`mcp/index.rs:1375`），参数按位置或 `name=value` 解析（`:1230`）。
5. **面板命令**：`/permissions`、`/tasks`、`/work`、`/restore`（`panel_commands.rs:81`），行为由各自子命令与 settings 决定；`/work` 还有 `KIANA_CONTINUITY*` 环境变量（`crates/kiana-session/src/continuity.rs`）。
6. **行为类 settings**：`enabledModels`（`/scoped-models` 持久化）、`sessionShareDestination`（`/share` 目的地：`auto`/`gist`/`radius`）、`tuiMode` 等（`schema.rs:847,877`）。
7. **环境变量**：`KIANA_CODING_AGENT_DIR` 改 agentDir（`crates/kiana-core/src/config.rs:163,178,1633`）；`KIANA_CONTINUITY`、`KIANA_CONTINUITY_EXECUTION/CHECKPOINTS/BACKGROUND/WORK/ACCEPTANCE`、`KIANA_CONTINUITY_DIR` 控制 continuity 与 `/restore` 的 checkpoint；`KIANA_REDUCE_MOTION`、`KIANA_SCREEN_READER` 只影响 TUI 展示。

**当前问题：**

- **入口分散、无统一视图**：同是"定义一个命令"，模板走 `.md` + `prompts` 数组，skill 走 `SKILL.md` + `skills` 数组，扩展走 JS，MCP 走 `mcp.json`，面板/内建走源码；没有 `kiana commands list` 或 `/help` 能把它们列全。
- **命名不一致**：模板是裸名 `/review`，skill 是 `/skill:<name>`，MCP 是 `/mcp__server__prompt`，扩展重名后是 `/name:1`，面板与内建又是裸名；用户无法从名字判断来源，也没有统一前缀规范。
- **缺校验**：模板 frontmatter 的未知键被静默忽略（`prompts/mod.rs:144-172` 只读两个键）；模板与内建/面板同名无诊断、补全重复且永远不可达（`interactive_mode.rs:2540-2556` 不过滤，`dispatch_submit` 内建先返回）；扩展命令重名时首个也变成 `name:1`，注册名永远不可调用（`runner/commands.rs:59-123`）；`get_command_diagnostics` 恒为空（`:135`）；只有 CLI/settings 显式路径不存在时有 error 诊断（`loader/mod.rs:1207-1229`）。
- **不可发现**：没有 `/help`（`docs/guide/interactive-mode.md:141`），没有命令清单 CLI，`/debug` 这类命令甚至不在 25 项表与补全里（同文档 `:137`）；新用户只能靠文档或逐字输入试错。
- **无法按条禁用**：`disabledCommands` 之类不存在；扩展与内建冲突时只能整条被补全跳过，不能声明"禁用 `/share`"。
- **命名空间缺失**：模板目录不递归，无法像 Claude Code 那样用 `.kiana/prompts/frontend/component.md` 得到 `/frontend:component`；所有模板平铺在一个命名空间里，冲突概率随团队规模上升。
- **模板与 skill 两套相似机制**：都能放 Markdown、都有 `argument-hint`，但只有 skill 支持 `allowed-tools`/`model`/`arguments` 等，参数替换规则也不同（模板替换、skill 不替换），用户要学两套。
- **文档与代码有细节出入**：`slash_commands.rs` 的 `/diff` 注释写"自会话起点以来"（`:105` 附近），实际实现基线是 `HEAD`（`crates/kiana-interactive/src/interactive_mode/commands/diff.rs:10-16`），`docs/guide/interactive-mode.md:104` 的描述才与实际一致。

## 建议的配置形态

原则：沿用现有形态演进，不另起一套——继续用 `<agentDir>/<type>` 与 `<cwd>/.kiana/<type>` 目录、settings 里的字符串数组、YAML frontmatter、camelCase 设置键，以及 `:`/`__` 的命令分隔惯例。只补三类东西：统一的命令文件语义、少量顶层设置键、一个命令清单/校验 CLI。

### 1. 把 prompt 模板升级为"命令文件"，与 skill 共用解析器

目录保持 `<agentDir>/prompts` 与 `<cwd>/.kiana/prompts`，但允许递归子目录，子目录成为命名空间：

```text
~/.kiana/agent/prompts/review.md              -> /review
~/.kiana/agent/prompts/frontend/component.md  -> /frontend:component
<repo>/.kiana/prompts/release/cut.md          -> /release:cut
```

frontmatter 扩展为 skill 字段的子集（字段名与 `SkillMetadata` 一致，避免第二套词汇）：

```markdown
---
description: Review a pull request diff.
argument-hint: "<pr> [--fix]"
arguments: [pr, focus]          # 位置名；也可在调用时用 pr=123 focus=security
allowed-tools: [Read, Grep, Bash(git diff:*)]
model: sonnet                   # 可选，覆盖本次调用的模型
effort: high                    # 可选
shell: false                    # 是否允许正文里的 !`cmd` 预执行，默认 false
---

Review PR $pr against the merge base. Focus on $focus.

当前参数：$ARGUMENTS
```

参数语义统一（模板与 skill 共用同一实现）：

- `$ARGUMENTS` / `$@`：全部参数，按现有规则连接。
- `$1`–`$9`：第 N 个位置参数（保持 Kiana 现有 1-based 契约，不破坏已有模板）。
- `$ARGUMENTS[0]`：0-based 下标（兼容 Claude Code 写法）；`$0` 等价 `$1`。
- `$name`：按 frontmatter `arguments` 顺序映射；调用时也接受 `name=value` 覆盖位置参数。
- `${N:-默认值}`、`${@:N:L}`：保持。
- 无任何占位符且带参数：自动追加 `\n\nARGUMENTS: <原文>`，不再静默丢弃。
- `\$` 输出字面 `$`（`$$` 保留给未来或其他用途）。
- skill 的 `/skill:<name>` 用户路径也走同一替换；`<skill>` 包裹块保留，替换只作用于正文。

### 2. 新增少量顶层 settings 键（沿用 camelCase 与现有键风格）

```json
{
  "prompts": ["./.kiana/prompts", "~/.kiana/agent/prompts"],
  "enablePromptCommands": true,
  "disabledCommands": ["share", "bug"],
  "commandConflictPolicy": "warn",
  "commandShellExecution": false,
  "commandStacking": false
}
```

- `enablePromptCommands`：与 `enableSkillCommands` 对称，只控制列表/补全，不阻止手输（沿用现有 skill 语义）。
- `disabledCommands`：按最终调用名禁用内建/面板/扩展命令；禁用后从补全移除，手输给出明确提示。
- `commandConflictPolicy`：`warn`（默认，现状 first-wins + warning）/ `namespace`（自动加来源前缀）/ `error`（拒绝加载并报错）。
- `commandShellExecution`：全局开关，默认 `false`；模板可用 `shell: true` 逐条开启，但仍受 bash 权限与沙箱约束。
- `commandStacking`：是否允许一行多个斜杠命令，默认 `false`，避免改变现有"只识别首个命令"的行为。

### 3. 命令清单与校验 CLI（补可发现性与脚本入口）

```bash
kiana commands list                 # 表格：调用名、来源（builtin/panel/template/skill/extension/mcp）、文件、参数提示
kiana commands list --json          # 结构化输出；字段与 SlashCommandInfo 对齐
kiana commands validate             # 校验 frontmatter/重名/与内建冲突/不可达命令；非零退出码供 CI 用
kiana commands run review -- 123    # 可选：无 TUI 环境下执行命令（同时解决 print/RPC 模式缺口）
```

`list` 直接复用 `prompt_templates()`、`get_registered_commands()`、`PANEL_COMMANDS` 与 `BUILTIN_SLASH_COMMANDS` 的现有快照（`crates/kiana-session/src/agent_session/mod.rs:1850`），不引入新数据源。

### 4. 诊断与迁移

- 加载期对以下情况产出 `Warning` 并进入资源列表（现有 `ResourceDiagnostic` 通道）：未知 frontmatter 键（`x-` 前缀保留给用户）、模板名与内建/面板/queue 冲突、`arguments` 声明与占位符不匹配、`disable-model-invocation` 与 `user-invocable:false` 同时出现。
- 兼容性：现有模板不改也能运行（裸名、1-based `$N`、first-wins）。命名空间只对子目录生效；`commandConflictPolicy` 默认 `warn`，不改变现有调用结果。配置文件是用户手写资产，不需要数据迁移，但行为变更应写进 `docs/guide/skills-and-extensions.md` 的"行为版本"小节。

## Kiana 独有能力

- **`/work` 全生命周期**：`list`、`create`、`use`、`status`、`runs`、`submit`、`verify`、`accept`、`reject`、`close`、`archive`、`fork`、`approvals`、`approve`、`deny`、`legacy`、`clear`，把 Work 抽象直接暴露为命令（`crates/kiana-session/src/panel_commands.rs:176`）；Claude Code / Codex 没有对应物。
- **`/restore` 文件级 checkpoint 恢复**：先预览最近 checkpoint，`/restore confirm` 才应用；只恢复"当前内容仍等于 agent 最后一次写入"的文件，用户手改会被跳过并报告（`panel_commands.rs:527`）。Claude Code 的 `/rewind` 是另一套语义。
- **`/diff` 只读工作区总览**：`HEAD`（unborn 仓库用空树）为基线，附带 untracked，逐文件 unified diff，限定 400 行/512 KiB/16 MiB 等预算（`crates/kiana-interactive/src/interactive_mode/commands/diff.rs`）。
- **`/tree`、`/scoped-models`、`/session`、`/share`、`/hotkeys`、`/debug`、`/llama`**：会话树分支、Ctrl+P 模型圈选、token/cache/cost 明细、可配置分享目的地、键位表、内部调试落盘、本地 llama.cpp 扩展命令，都是 Kiana 特有或比两者更细的入口。
- **扩展命令的确定性去重与参数补全**：同名命令自动分配 `name:n`、线性探测避免撞车，`getArgumentCompletions` 直接进 TUI 参数补全（`crates/kiana-extensions/src/runner/commands.rs:59`；`crates/kiana-interactive/src/interactive_mode.rs:2408`）。CC 用插件命名空间，Codex 没有扩展命令。
- **skill 用户路径与模型路径共用激活账本**：`/skill:<name>` 与 `skill` 工具共用 `allowed-tools`、`arguments` 校验和激活 TTL，`/skill:deactivate` 可显式停用（`crates/kiana-session/src/agent_session/commands.rs:92-100`）。
- **无头文本模式仍执行面板命令**：`kiana -p "/work status"` 这类文本输出会走 `execute_headless`（`crates/kiana-rpc-print/src/print_mode.rs:716`；`panel_commands.rs:143`），比多数客户端的 `-p` 命令支持更完整（内建命令仍缺，见功能清单）。
- **compaction 队列中的命令重放**：压缩进行中提交的消息按 Steer / Follow-up 排队并在压缩结束后重放（`commands/mod.rs:1200` 附近），命令与普通消息共享同一队列语义。
