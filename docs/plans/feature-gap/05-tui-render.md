# TUI 渲染与界面反馈

## 现状

Kiana 的 TUI 渲染与反馈链路已经是一个完整可用的实现，而不是移植期的空壳：`kiana-tui` 提供组件树、Markdown lexer/渲染器、布局、终端控制与图片协议，`kiana-interactive` 提供 InteractiveMode/render_core、工具卡片、审批卡、footer、状态指示器与各类选择器，`kiana-tools` 的 renderers 为每个内置工具提供专属渲染，`kiana-ui-kit` 提供 Myers diff 与可视化截断，`kiana-theme` 提供 56 token 主题、系统主题生成与语法高亮，`kiana-config` 提供 settings/keybindings schema。Markdown 流式渲染（含未闭合围栏裁剪）、代码块语法高亮、Mermaid flowchart→Unicode、LaTeX→Unicode、Thinking 折叠与 Ctrl+T、工具卡片（折叠、耗时、错误背景、内联图片）、单列 diff（行级+词级）、审批卡（作用域、危险确认、风险提示、ModalArbiter 队列）、footer 状态行、四类状态指示器、全屏 alternate-screen 模式、屏幕阅读器/减少动态、i18n、OSC 9 通知、OSC 9;4 进度、OSC 7501 程序状态都已接线且有用户入口（命令、设置或 CLI）。整体成熟度高，P0 级"能用的编码 agent"渲染与反馈基线完整；关键缺口集中在达到 Claude Code / Codex 水平的层面：代码块高亮只覆盖 21 种急加载语言、审批拒绝无法填写原因、通知无通道与焦点判定、没有 Todo 面板与子 agent 实时视图、状态行不可配置、diff 无语法高亮与并排模式。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状（✅完整 / 🟡部分 / ⚪stub / ❌缺失） | 证据 | 优先级（P0 没有就不算可用的编码 agent / P1 达到两者水平 / P2 差异化或锦上添花） | 工作量（S/M/L） | 建议做法 |
|---|---|---|---|---|---|---|---|
| Markdown 块级/行内渲染（标题、列表、引用、表格、任务列表、GFM） | ✅ 终端 Markdown 渲染 | ✅（细节待确认） | ✅ 完整 | `crates/kiana-tui/src/markdown/{block,inline,list,table}.rs`；`crates/kiana-interactive/src/components/markdown/mod.rs:1-50`（渲染流程与缓存） | P1 | S | 保持；补 CommonMark/GFM 边界快照 |
| 流式增量渲染与未闭合围栏裁剪 | ✅ | ✅ | ✅ 完整 | `kiana-tui/src/components/markdown/mod.rs:755` `trim_partial_closing_fences`；`components/assistant_message.rs:191` `update_content_streaming` | P0 | S | 保持；对长代码块补渲染耗时基准 |
| 代码块语法高亮 | ✅ | ✅ `tui.theme` 可覆盖高亮主题 | 🟡 部分 | `kiana-core/src/syntax_highlight.rs:20-50`（21 种急加载语言 + html/xml/diff/plaintext；167 种目录语言恒为 plaintext）、`:217`、`:850`、`:862`；`interactive_mode.rs:3277` 调用 `load_all_highlight_languages` | P1 | L | 真正按需注册剩余语言 grammar（优先 yaml/toml/sql/css/markdown/jsx/tsx）；当前 `load_all_highlight_languages` 只置 AtomicBool，需实现或移除以免误导 |
| 代码块缩进与超长行截断 | 待确认 | 待确认 | ✅ 完整 | `crates/kiana-config/src/settings/schema.rs:756` `markdown.codeBlockIndent`；`kiana-ui-kit/src/visual_truncate.rs:41,55,71` | P2 | S | 保持 |
| Mermaid 图渲染 | 终端显示源码（待确认） | 参照细节待确认 | 🟡 部分 | `components/mermaid.rs:1-50`（仅 flowchart 子集，失败回退原文）；`schema.rs:356` `MermaidRenderingMode=off/final/streaming` | P2 | M | 补 sequence/class/state 子集；统计 unsupported 类型并给一行提示 |
| LaTeX 数学渲染 | 待确认 | 待确认 | ✅ 完整 | `kiana-tui/src/latex.rs:1-40`；`components/markdown/mod.rs:179` `render_latex` | P2 | S | 保持（Kiana 独有） |
| OSC 8 超链接 | ✅（终端超链接，细节待确认） | 参照细节待确认 | ✅ 完整 | `kiana-tui/src/components/markdown/mod.rs:1-50`（OSC8 与 `(url)` 回退）；`terminal_image.rs:1170-1230` `KIANA_HYPERLINKS` | P2 | S | 保持 |
| 内联图片（Kitty/iTerm2） | 待确认 | 待确认 | ✅ 完整 | `terminal_image.rs:40-70`（能力检测与协议）；`components/tool_execution.rs:129-144`（`show_images` 默认 true、`image_width_cells` 60）；`KIANA_IMAGE_PROTOCOL` | P2 | M | 保持；补 tmux passthrough 使用说明 |
| 终端能力探测与降级（真彩/超链接/图片/键盘协议） | ✅ | ✅（alternate screen 等） | ✅ 完整 | `terminal_image.rs:1188` `detect_capabilities`；`KIANA_TRUE_COLOR` / `KIANA_HYPERLINKS` / `KIANA_IMAGE_PROTOCOL`；`terminal.rs:972-982` | P1 | S | 把探测结果在 `/settings` 或 `/debug` 中可见 |
| ANSI/控制字符清洗 | 待确认 | 待确认 | ✅ 完整 | `components/bash_execution.rs:508-524`（strip_ansi，拒绝 U+0085/U+202E/BEL） | P2 | S | 保持 |
| 终端标题 | ✅ 标签页标题 + OSC 7501（官方文档） | ✅ `tui.terminal_title` 条目数组 | 🟡 部分 | `interactive_mode.rs:3802-3816` 自动拼 `APP_TITLE - session - cwd`；`terminal.rs:1676-1678` OSC 0；无配置项 | P2 | S | 增加 `terminalTitle` 条目配置，复用状态行 item 枚举 |
| 终端程序状态 OSC 7501 | ✅（官方文档） | 参照细节待确认 | ✅ 完整 | `terminal.rs:965-982`；`program_status` 模块；`KIANA_PROGRAM_STATUS` | P2 | S | 保持 |
| 主题系统（内置/跟随系统/auto/自定义 JSON/热重载） | ✅ dark/light/daltonized/ansi；`~/.claude/themes` + 热重载（官方文档） | 🟡 `tui.theme` 仅语法主题覆盖 | ✅ 完整 | `kiana-theme/src/theme.rs:1214`（仅 dark/light）、`:1584` `load_theme_from_path`、`:1633` `parse_auto_theme_setting`、`:1654` `resolve_theme_setting`；`system_theme.rs`；`kiana-resources/src/loader/themes.rs:60-80`；`theme_controller.rs:393` | P1 | M | 保持；补主题预览与 token 校验反馈 |
| 色盲/ANSI 主题预设 | ✅ dark-daltonized/light-daltonized/dark-ansi/light-ansi（官方文档） | 参照细节待确认 | ❌ 缺失 | `theme.rs:1214` 仅 dark/light；全仓 grep `colorblind`/`daltoniz` 无结果 | P2 | S | 新增 daltonized 与 ansi 两套内置 JSON，接入 `/settings` 主题子菜单 |
| 自定义主题 token 校验 | ✅ 未知 token/非法颜色忽略，有交互编辑器（官方文档） | 参照细节待确认 | 🟡 部分 | `kiana-theme/src/theme_schema.rs:164-200` `ThemeJson` 只保留已知 token，未知项静默丢弃；`loader/themes.rs:1-30` 只对文件级错误告警 | P2 | S | 加载时产出 warning 列出未知 token/非法颜色 |
| 屏幕阅读器模式 / 减少动态 | ✅ 屏幕阅读器模式（官方文档） | ✅ `tui.animations` | ✅ 完整 | `interactive_mode.rs:723-728`（`KIANA_SCREEN_READER` / `KIANA_REDUCE_MOTION`）、`:1616-1620` 强制 regular、`:2778` 线性 footer；`render_core/approval.rs` screen-reader 变体 | P2 | S | 保持 |
| 界面多语言（i18n） | 参照细节待确认 | 参照细节待确认 | ✅ 完整 | `render_core/i18n.rs:46-48`、`:679` `Translator::t`、`:871` 环境探测；`schema.rs:725-726` `ui.locale`；用户 locale 目录 | P2 | S | 通知文案改走 Translator（见通知行） |
| 输出样式（output styles） | ✅ `outputStyle` + `/output-style` + 自定义 Markdown（官方文档） | 参照细节待确认 | ❌ 缺失 | 全仓 grep `output_style`/`outputStyle` 无结果 | P2 | M | 在 system prompt 组装层加 `outputStyle`，文件放 `<agent-dir>/output-styles` |
| 工具调用卡片与每工具渲染器 | ✅ | ✅ | ✅ 完整 | `kiana-tools/src/renderers/{bash,read,write,edit,grep,find,ls}.rs`；`components/tool_execution.rs:107,129,169,846` | P0 | S | 保持；新增工具必须提供 renderer |
| 工具输出折叠/展开（Ctrl+O、单卡点击、状态提示） | ✅（Ctrl+O 展开，细节待确认） | ✅ `tui.collapse_turn_details` | ✅ 完整 | `kiana-config/src/keybindings/mod.rs:267` `app.tools.expand=ctrl+o`；`extension_ui/widgets.rs:1284-1295`；`tool_execution.rs:753` | P1 | S | 保持 |
| 工具耗时计时器 | 待确认 | 待确认 | ✅ 完整 | `kiana-tools/src/render_utils.rs:475,501`；`tool_execution.rs:169` `duration_ms` | P2 | S | 保持 |
| 编辑/写入 diff 预览 | ✅ | ✅ | ✅ 完整 | `kiana-tools/src/renderers/edit.rs:328,391` `render_diff` | P0 | S | 保持 |
| 单列 diff（行级 + 词级） | ✅ `diffAdded`/`diffRemoved`/`diffAddedWord` token（官方文档） | ✅（细节待确认） | ✅ 完整 | `kiana-ui-kit/src/diff.rs:1-60`（jsdiff Myers 移植）、`:178` 词级、`:253` `render_diff` | P0 | S | 保持 |
| diff 语法高亮 | 待确认 | 待确认 | ❌ 缺失 | `diff.rs` 无 `highlight_code` 调用；颜色仅 added/removed/context | P2 | M | 行内容按扩展名高亮后再叠加 diff 前景/背景 |
| 并排 diff / 全屏 diff 面板 | ✅ 全屏 diff 面板（官方文档） | 参照细节待确认 | ❌ 缺失 | `diff.rs` 单列；`interactive_mode.rs:942,3100` 全屏布局无 diff panel | P2 | L | 宽度 ≥100 时自动并排，再考虑全屏侧栏 |
| `/diff` 工作区视图 | ✅（有 `/diff`，细节待确认） | 参照细节待确认 | ✅ 完整 | `interactive_mode/commands/diff.rs:1-46,321,381`（HEAD + untracked、10s 超时、16 MiB 上限、400 行 patch 上限） | P1 | S | 保持 |
| 工具错误渲染 | 待确认 | 待确认 | ✅ 完整 | `tool_execution.rs:846` `ToolErrorBg`；`bash_execution` 的 `set_executor_error` | P1 | S | 保持 |
| 审批卡片（每工具预览、作用域、危险确认、风险提示、队列） | ✅（权限提示，可评论） | ✅（approval 选项） | ✅ 完整 | `render_core/approval.rs:1-31,55-62,133,247-275,416,471`；`extension_ui/mod.rs:431-452`；ModalArbiter FIFO | P0 | M | 保持；补审批等待通知 |
| 审批拒绝原因输入 | ✅ "No, and tell Claude what to do differently"（官方文档） | ✅（可写说明，待确认） | 🟡 部分 | `approval.rs:433` Escape 固定 "Approval was cancelled."、`:451` Reject 的 reason 为 None；仅扩展 `permission_card` 有输入（`extension_ui/mod.rs:1475-1496`） | P1 | S | 审批卡加原因输入行，`Reject { reason }` 回传 |
| 审批时编辑命令/参数后执行 | 参照细节待确认 | 参照细节待确认 | ❌ 缺失 | `approval.rs:247-265` 仅 AllowOnce/AllowAlways/Reject；无 edit 路径 | P2 | M | 卡片内嵌可编辑命令，确认后执行修改版 |
| 权限模式指示与 `/permissions` 面板 | ✅ | ✅ | ✅ 完整 | `components/permissions_dialog.rs:1-5,886`；`commands/permissions.rs:61`；`footer.rs:467-543` `permission_mode_visual` | P1 | M | 保持 |
| 加载动画/spinner/四类状态指示器/重试倒计时 | ✅ | ✅ `tui.animations` | ✅ 完整 | `kiana-tui/src/components/loader.rs:70`（80ms 帧）；`components/status_indicator.rs:75-90`、`:596-629` retry | P1 | S | 保持 |
| Footer 状态行（模型/effort/provider、权限模式、cwd/git/session、上下文%、token） | ✅ 内置 footer badges | ✅ `tui.status_line` 条目数组 | ✅ 完整 | `components/footer.rs:1-40,101,111,144,305,658-742` | P1 | M | 保持；把条目化 item 抽成公共枚举供状态行/标题复用 |
| 自定义状态行 | ✅ `statusLine {type:command, command, padding, refreshInterval}`，stdin 收 JSON（官方文档） | ✅ `tui.status_line` 有序 item 列表 | 🟡 部分 | 扩展 `FooterFactory` + `setFooter` 可整体替换 footer（`kiana-ext-api` ui.rs:433-437,702；`extension_ui/mod.rs:1016-1051`）；settings 无 `statusLine` 键 | P1 | M | 内置 item 列表 + 可选 shell 命令模式（CancellationToken + 超时） |
| 操作反馈提示（toast/状态行提示） | 待确认 | 待确认 | ✅ 完整 | `extension_ui/widgets.rs:1284-1295`、`:1365-1380`（`show_status` 提示 Thinking/Tool output 状态） | P2 | S | 保持 |
| 思考块显示/隐藏与 Ctrl+T | ✅（thinking 显示，细节待确认） | ✅（reasoning 显示，细节待确认） | ✅ 完整 | `assistant_message.rs:81,96,155,191`（连续 Thinking 合并、按 run 点击覆盖）；`keybindings/mod.rs:269-270`；`widgets.rs:1365` | P1 | S | 保持；把"隐藏标签"做成可配置文案 |
| 停止原因/截断/中止提示 | ✅ | 待确认 | ✅ 完整 | `assistant_message.rs`（Length "Response was truncated before completion."、Aborted "Operation aborted"、Error: {message}） | P1 | S | 保持 |
| OSC 133 提示符标记 | 待确认 | 待确认 | ✅ 完整 | `components/user_message.rs:64-66,238,243`；`assistant_message.rs:56-57,425`（无工具调用时才写 A/B/C） | P2 | S | 保持 |
| 回合结束/后台任务完成通知 | ✅ Notification 事件 + hook（官方文档） | ✅ `tui.notifications` | ✅ 完整 | `interactive_mode/events.rs:105,113,127,231,248-257`；`terminal.rs:345` OSC 9 | P1 | S | 文案国际化，增加审批等待事件 |
| 通知通道/焦点判定/事件选择 | ✅ `preferredNotifChannel` auto/terminal_bell/iterm2/kitty/ghostty + Notification hook（官方文档） | ✅ `tui.notification_method` auto/osc9/bel、`notification_condition` unfocused/always、`notifications` 数组 | ❌ 缺失 | `schema.rs:735-736` 仅 `enabled`；无 focus 检测（grep 空）；固定 OSC 9 | P1 | M | 新增 method/condition/events；用 DECSET 1004 focus 事件 |
| 终端进度 OSC 9;4 | 待确认 | 待确认 | ✅ 完整 | `terminal.rs:99-103`；`schema.rs:701-707` `terminal.showTerminalProgress` | P2 | S | 保持 |
| 后台任务面板 `/tasks` | ✅ `/tasks` 与 Todo 分开（官方文档） | 参照细节待确认 | ✅ 完整 | `components/tasks_dialog.rs:1-70,239,262-263`；`commands/tasks.rs:52,95,147-160` | P1 | M | 保持；补 agent 子任务跳转 |
| Todo/任务清单面板 | ✅ Ctrl+T，最多 5 条，跨会话恢复（官方文档） | 待确认 | ❌ 缺失 | 全仓无 TodoWrite 工具，仅 `kiana-ai/src/api/anthropic_messages.rs:141` 的名称归一化字符串 | P1 | L | 新 todo 工具 + 持久化 + footer 上方 5 行面板 + Ctrl+T |
| 子 agent 实时嵌套视图 | ✅ prompt 下方 subagent 面板，可打开 transcript、观察与干预（官方文档） | 参照细节待确认 | 🟡 部分 | 后台 agent 任务已注册（`agent_session/subagent.rs:367-380`），`/tasks` 以 agent 类型展示（`tasks_dialog.rs` TaskKind）；无嵌套实时 transcript | P1 | L | 复用聊天组件渲染子会话事件流；先只读后干预 |
| 全屏 alternate-screen 模式 | ✅ `/tui fullscreen` + `CLAUDE_CODE_NO_FLICKER`（官方文档） | ✅ `tui.alternate_screen` auto/always/never | ✅ 完整 | `schema.rs:382,968-972`；`interactive_mode.rs:942,3100`；`cli/args.rs:631-645` `--tui-mode` | P1 | M | 保持；补退出后 transcript 行为文档 |
| 启动欢迎/首次设置对话框 | ✅ | ✅（welcome/tooltips/presets） | ✅ 完整 | `kiana-coding-agent/src/cli/startup_ui.rs:1-45`（`show_startup_selector` / `show_first_time_setup` / `show_startup_input`） | P2 | S | 保持 |
| 版面边距/硬件光标/补全条数 | 待确认 | 待确认 | ✅ 完整 | `schema.rs:956-959`（`editorPaddingX`/`outputPad`/`showHardwareCursor`/`autocompleteMaxVisible`） | P2 | S | 保持 |

## 用户现在怎么配置

TUI 相关配置分散在四类入口：settings.json、keybindings.json、主题目录、环境变量/CLI/扩展 API。

### 1. settings.json（两个层级）

- 全局：`~/.kiana/agent/settings.json`。agent dir 由 `kiana-core/src/config.rs:1638-1645` 的 `get_agent_dir()` 求出（`CONFIG_DIR_NAME=".kiana"`，`:163`），可用 `KIANA_CODING_AGENT_DIR` 覆盖（`:177-178` 的 `ENV_AGENT_DIR`）。
- 项目：`<cwd>/.kiana/settings.json`。路径拼接见 `kiana-config/src/settings/mod.rs:1197-1211`；合并后的具体来源可用 `InteractiveMode::settings_config_origin`（`crates/kiana-session/src/agent_session/mod.rs:4198`）查询。
- `$schema` 字段由 `Settings` 定义（`schema.rs:913-914`），仓库内生成 `schemas/settings.schema.json`（`schema.rs:3`）。
- 写回保持键序且无结尾换行，有逐字节黄金用例（`settings/mod.rs:100`）。

现有 TUI 相关键（均可写入上述任一 settings.json）：

| 键 | 取值/默认 | 作用 | 代码 |
|---|---|---|---|
| `theme` | `dark` / `light` / `light/dark` / `system` / 自定义主题名 | 当前主题；`light/dark` 按终端明暗自动选择 | `kiana-theme/src/theme.rs:1633,1654` |
| `themes` | 字符串数组 | 额外的主题目录或 `.json` 文件路径 | `schema.rs:945`；`kiana-resources/src/loader/themes.rs:60-80` |
| `hideThinkingBlock` | bool | 隐藏思考块 | `schema.rs:928` |
| `markdown.codeBlockIndent` | 字符串，默认两个空格 | 代码块缩进 | `schema.rs:756` |
| `markdown.mermaid` | `off` / `final` / `streaming` | Mermaid 渲染时机 | `schema.rs:356,757` |
| `terminal.showImages` | bool | 工具结果内联图片总开关 | `schema.rs:701-707` |
| `terminal.imageWidthCells` | 数字，默认 60 | 图片宽度（单元格） | `schema.rs:701-707`；`tool_execution.rs:143-144` |
| `terminal.clearOnShrink` | bool | 内容缩短时清屏 | `schema.rs:701-707` |
| `terminal.showTerminalProgress` | bool | OSC 9;4 进度 | `schema.rs:701-707` |
| `terminal.hyperlinks` | `true` / `false` / `auto` | OSC 8 超链接 | `schema.rs:701-707` |
| `terminal.images` | `kitty` / `iterm2` / `auto` / `false` | 图片协议（`true` 非法） | `schema.rs:489-500` |
| `terminal.trueColor` | `true` / `false` / `auto` | 真彩色 | `schema.rs:701-707` |
| `notifications.enabled` | bool | 回合结束/后台任务完成的 OSC 9 通知 | `schema.rs:735-736` |
| `ui.locale` | 字符串，如 `en` / `zh-CN` | 界面语言；无白名单校验 | `schema.rs:725-726` |
| `tuiMode` | `regular` / `fullscreen` | 普通或全屏 alternate-screen | `schema.rs:382,968` |
| `fullscreenExitOutput` | `transcript` / `resume-hint` | 退出全屏后的输出方式 | `schema.rs:969`；`:390` |
| `fullscreenScrollbar` | `auto` / `always` / `hidden` | 全屏滚动条 | `schema.rs:970`；`:398` |
| `fullscreenCopyOnSelect` | bool | 全屏下选中即复制 | `schema.rs:971` |
| `fullscreenWheelScrollLines` | 数字/设置 | 全屏滚轮行数 | `schema.rs:972` |
| `editorPaddingX` | 数字 | 输入区左右留白 | `schema.rs:956` |
| `outputPad` | 数字 | 输出区留白 | `schema.rs:957` |
| `showHardwareCursor` | bool | 显示终端硬件光标 | `schema.rs:959` |
| `autocompleteMaxVisible` | 数字 | 补全列表条数 | `schema.rs:958` |
| `images.autoResize` / `images.blockImages` | bool | 图片发送相关（与 TUI 展示相邻） | `schema.rs:714-715` |

### 2. keybindings.json

`<agent-dir>/keybindings.json` 只读加载并做版本迁移（`kiana-config/src/keybindings/mod.rs:17-19,49,940-942`），当前 90 个绑定。与 TUI 反馈直接相关的有：`app.tools.expand` 默认 `ctrl+o`（`:267`），`app.thinking.toggle` 默认 `ctrl+t`（`:269-270`）。

### 3. 主题文件

- 默认扫描 `<agent-dir>/themes/*.json` 与 `<cwd>/.kiana/themes/*.json`，再按 `themes` 设置的显式路径加载；文件级错误只产生 warning（`kiana-resources/src/loader/themes.rs:1-30,60-80`）。
- 文件格式为 `{ "$schema", "name", "appearance", "vars", "colors", "export" }`；`colors` 只保留已知 token，`vars` 支持变量引用（`kiana-theme/src/theme_schema.rs:147-200`）。`theme` 选中文件名或 `name`，`system` 则按终端配色现生成。
- 热重载由主题 watcher 提供（`kiana-theme/src/theme_controller.rs:393`）。

### 4. 命令、CLI、环境变量、扩展 API

- 命令：`/settings`（约 47 个可调项，含主题子菜单 `settings_selector.rs:41-43,1072-1220`）、`/permissions`（`commands/permissions.rs:61`）、`/tasks`、`/queue`、`/diff`、`/thinking`、`/hotkeys`、`/work`、`/restore`。注意没有 `/theme`，主题只能在 `/settings` 子菜单里改。
- CLI：`--theme`（`cli/args.rs:598`）、`--use-theme`（`:604`）、`--tui-mode regular|fullscreen`（`:631-645`）、`--permission-mode`（`:475`）。
- 环境变量：`KIANA_SCREEN_READER`、`KIANA_REDUCE_MOTION`（`interactive_mode.rs:723-728`）、`KIANA_HYPERLINKS` / `KIANA_IMAGE_PROTOCOL` / `KIANA_TRUE_COLOR`（`terminal_image.rs:1170-1230`）、`KIANA_PROGRAM_STATUS`（`terminal.rs:965-982`）、`KIANA_LANG`（`i18n.rs:871-879`，优先级 `KIANA_LANG` > `LC_ALL` > `LC_MESSAGES` > `LANG`）、`KIANA_CODING_AGENT_DIR`、`KIANA_TUI_DEBUG` / `KIANA_TUI_DEBUG_REDRAW` / `KIANA_TUI_ESC_TIMEOUT` / `KIANA_TUI_WRITE_LOG`。
- 扩展 API：`FooterFactory` + `setFooter` 可整体替换 footer（`kiana-ext-api` ui.rs:433-437,702；`extension_ui/mod.rs:1016-1051`），`setTitle` 可改标题（`extension_ui/mod.rs:955,2592`），`permission_card` 自定义审批 UI 可带文本输入（`extension_ui/mod.rs:1475-1496`）。

### 现有配置的问题

1. **入口分散、命名不一致**：`tuiMode`、`editorPaddingX`、`hideThinkingBlock` 在顶层，`markdown.*`、`terminal.*`、`ui.*`、`notifications.*` 在命名空间里；同一类"界面"配置没有统一视图。
2. **缺校验与反馈**：`ui.locale` 字符串不做白名单（`schema.rs:725-726` 注释自述）；自定义主题的未知 token/非法颜色被静默丢弃（`theme_schema.rs:164-200`）；`theme` 名称写错要到加载时才报；`terminal.imageWidthCells` 是 `f64` 且无范围约束。
3. **国际化不一致**：通知正文硬编码中文，`events.rs:113` 为 `"回合完成"`、`:248-257` 为 `"后台任务 {task_id} 完成"`，与 `ui.locale` 脱节。
4. **状态行/终端标题只能靠扩展替换**：普通用户想加 git 分支或成本信息，需要写扩展注册 `FooterFactory`，没有 settings 入口。
5. **通知只有一个布尔开关**：无法选 OSC 9 / bell / 命令，无法只在失焦时通知，无法选择事件类型。
6. **全屏配置四个键分散**：`tuiMode` + `fullscreen*` 四个字段，没有分组，也没有在 `/settings` 之外成体系地文档化。
7. **终端能力探测结果不可见**：只能靠环境变量覆盖，用户无法在界面里确认当前是否启用图片/真彩/超链接。

## 建议的配置形态

继续沿用 `settings.json`（不要另起一套配置系统），只做"新增命名空间 + 既有键扩展 + 校验增强"。推荐的目标形态：

```json
{
  "theme": "dark",
  "themes": ["~/.kiana/agent/themes"],
  "tuiMode": "fullscreen",
  "hideThinkingBlock": false,
  "statusLine": {
    "type": "command",
    "command": "~/.kiana/statusline.sh",
    "refreshInterval": 2,
    "padding": 1
  },
  "terminalTitle": ["app", "session", "cwd"],
  "notifications": {
    "enabled": true,
    "method": "auto",
    "condition": "unfocused",
    "events": ["turnEnd", "backgroundTask", "approvalRequired"],
    "command": null
  },
  "diff": {
    "syntaxHighlight": true,
    "sideBySide": "auto",
    "contextLines": 3
  },
  "todo": {
    "maxVisible": 5
  },
  "subagents": {
    "liveTranscript": true
  },
  "markdown": {
    "codeBlockIndent": "  ",
    "mermaid": "render",
    "syntaxHighlight": {
      "mode": "onDemand",
      "priority": ["yaml", "toml", "sql", "css", "markdown", "tsx"]
    }
  },
  "terminal": {
    "showImages": true,
    "imageWidthCells": 60,
    "showTerminalProgress": true
  }
}
```

各新增/扩展键的语义：

| 键 | 取值 | 说明 |
|---|---|---|
| `statusLine.type` | `items` / `command` / `off` | `items` 用内置条目拼装；`command` 运行脚本；`off` 只保留内置 footer |
| `statusLine.items` | 有序字符串数组 | 共享条目：`model` `effort` `provider` `permissionMode` `cwd` `gitBranch` `gitStatus` `sessionName` `context` `tokens` `extension` `todo` `version` |
| `statusLine.command` | 字符串 | 仅 `type=command`；stdin 收 JSON，stdout 前 3 行作为状态行；用 CancellationToken 取消并设 5s 超时 |
| `statusLine.refreshInterval` | 秒，0 表示只在事件驱动时刷新 | 与 Claude Code 的 `refreshInterval` 对齐 |
| `statusLine.padding` | 数字 | 左右留白 |
| `terminalTitle` | 有序字符串数组或 `null` | 与 Codex 的 `tui.terminal_title` 对齐；`null` 关闭标题更新 |
| `notifications.method` | `auto` / `osc9` / `bell` / `command` / `off` | `auto` 按终端能力选 OSC 9 或 bell；`command` 走 `notifications.command` |
| `notifications.condition` | `unfocused` / `always` | 失焦判定用 DECSET 1004 focus 事件；无 focus 支持的终端退化为 `always` |
| `notifications.events` | 字符串数组 | `turnEnd` / `backgroundTask` / `approvalRequired` / `error` |
| `diff.syntaxHighlight` | bool | 对 diff 行内容做语法高亮 |
| `diff.sideBySide` | `auto` / `always` / `never` | `auto` 在宽度 ≥100 时并排 |
| `diff.contextLines` | 数字 | 折叠上下文行数 |
| `todo.maxVisible` | 数字，默认 5 | footer 上方 Todo 面板条数 |
| `subagents.liveTranscript` | bool | 是否允许打开子 agent 实时 transcript |
| `markdown.syntaxHighlight.mode` | `off` / `eager` / `onDemand` | `onDemand` 在首次遇到语言时加载 grammar |
| `markdown.syntaxHighlight.priority` | 语言数组 | 预热列表，兼顾启动延迟 |
| `outputStyle` | 字符串 | 新建 `<agent-dir>/output-styles/*.md`，frontmatter 含 `name`/`description`/`keep-coding-instructions` |

落地顺序建议：

1. **先扩展已有结构**：新增 `statusLine`、`terminalTitle`、`diff`、`todo` 四个顶层小节；`notifications` 在 `enabled` 旁增 `method`/`condition`/`events`，旧配置零迁移可用。
2. **状态行条目化优先于脚本**：先实现 `type=items`，把 footer 现有 `model_status`、context、git、session 等函数抽成 item 枚举；脚本模式作为 P2，复用 `CancellationToken`，禁止轮询等待。
3. **统一校验入口**：所有新增键进 `settings_object!` schema；加载后做一次语义校验（locale 白名单、主题 token、范围），把 warning 通过启动诊断和 `/settings` 展示，而不是静默丢弃。
4. **主题与无障碍预设**：在 `builtin_themes()` 增加 `dark-daltonized`、`light-daltonized`、`dark-ansi`、`light-ansi` 四个内置 JSON，`theme` 设置与 `/settings` 主题子菜单自动列出。
5. **通知文案国际化**：把 `"回合完成"`、`"后台任务 … 完成"` 移入 `BUILTIN_*_JSON` 的 key，按 `ui.locale` 取。
6. **不做迁移式改键**：`tuiMode` 等既有键保持原名，避免破坏已落盘配置；只有将来做 settings 大版本时再按 keybindings 的版本迁移模式统一收进 `ui.*`。

## Kiana 独有能力

- **Mermaid flowchart → Unicode 终端图**：`components/mermaid.rs:1-50` 用 grok-mermaid 的移植把 flowchart 子集画成字符图，失败时保留源码块；Claude Code / Codex 未见终端图形渲染（参照细节待确认）。
- **LaTeX → Unicode 数学渲染**：`kiana-tui/src/latex.rs:1-40`，`components/markdown/mod.rs:179` 的 `render_latex` 开关；两者未见对应能力。
- **流式未闭合围栏裁剪**：`markdown/mod.rs:755` `trim_partial_closing_fences` 让流式输出不会短暂画出半个代码块，属于渲染字节稳定性设计。
- **系统主题由终端配色现生成**：`system_theme.rs` + `theme_controller.rs`，支持 `light/dark` 自动配对与主题文件热重载；比 Codex 的单一 `tui.theme` 覆盖更完整。
- **终端能力显式降级开关**：`KIANA_IMAGE_PROTOCOL` / `KIANA_HYPERLINKS` / `KIANA_TRUE_COLOR` / `KIANA_PROGRAM_STATUS` 让用户可在不换终端的情况下覆盖探测结果。
- **OSC 7501 程序状态**：`terminal.rs:965-982` 已实现查询、支持确认与缓存，与 Claude Code 文档描述的 Program Status Protocol 同级；Codex 未见公开配置。
- **审批安全细节**：`render_core/approval.rs:133` 的 RiskAdvisory 3 秒超时、`:471` 危险动作 Enter 忽略而 Ctrl+Enter 确认、ModalArbiter FIFO 队列、Session/Local/Project 三作用域；这些是 Kiana 自己的产品化增量。
- **屏幕阅读器线性布局**：`interactive_mode.rs:1616-1620,2778` 强制 regular 并线性输出 footer，审批卡另有 screen-reader 变体；`approval.rs` 与 `KIANA_REDUCE_MOTION` 共同保证可访问性。
- **用户可扩展的 i18n**：`render_core/i18n.rs:46-48,679` 内置 en/zh，并允许 `<agent-dir>/locales` 放用户词条，UI 语言与模型输出语言分离。
- **只读 `/diff` 工作区视图**：`commands/diff.rs:1-46` 用 `GIT_OPTIONAL_LOCKS=0` 读取 HEAD 与 untracked，10s 超时、16 MiB 上限、400 行 patch 上限，是安全的"看改动"入口。
- **OSC 133 段落标记**：`user_message.rs:64-66` 与 `assistant_message.rs:56-57,425` 在无工具调用时写 A/B/C，便于终端做提示符跳转。
- **扩展可整体替换 footer/标题**：`kiana-ext-api` 的 `FooterFactory` 与 `setTitle` 给扩展作者提供了比 settings 更强的定制面。
