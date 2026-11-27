# TUI 输入与交互

## 现状

Kiana 的 TUI 输入层是当前产品里完成度最高的一块：`kiana-tui` 的 `Editor` 已经具备多行编辑、图片/大段粘贴标记（paste marker）、撤销与 yank 环、词级光标移动、100 条输入历史，`kiana-interactive` 在此之上实现了斜杠/`@` 路径/引号路径/命令参数四类补全、流式 Steer/Follow-up/压缩三套排队语义、`!`/`!!` Shell 模式以及扩展编辑器接口。键位系统定义了 90 个 id（47 个 `tui.*` + 43 个 `app.*`），并按平台生成默认表；终端兼容覆盖 Kitty CSI-u、modifyOtherKeys、legacy `\x1b\r`/`\n`、Apple Terminal、Windows Terminal `WT_SESSION`、tmux/screen/zellij 探测与 SSH escape 超时（`crates/kiana-tui/src/keys.rs:1-76`、`crates/kiana-tui/src/terminal.rs:300-313`、`crates/kiana-tui/src/alt_screen.rs:1927-1937`）。全屏 transcript 还额外提供搜索、上下匹配、语义提示跳转与复制选中（`crates/kiana-tui/src/alt_screen_search.rs:416-510`）。

真正的缺口集中在“输入之外”的产品化部分：交互式图片粘贴只落一个临时文件路径，不进入 `PromptOptions.images`；历史只存在内存且上限 100，没有跨会话持久化与 Ctrl+R 搜索；没有内建 vim 模式、chord 键位、send-now、行中斜杠命令与 `#` 记忆快捷；读屏/减动效只能靠环境变量；配置散落在键位文件、settings 文件、环境变量、CLI 与斜杠命令五处，且非法键位静默丢弃、冲突只计算不展示、项目/本机层对多数设置不生效。

## 功能清单

状态以仓库代码为准。Claude Code 一列来自官方文档（键位、编辑器、历史、排队、图片等章节）；Codex 官方 CLI 文档没有完整快捷键表，凡是只能从第三方 cheat sheet 得到的结论都标了“待确认”，不作为确定事实。

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 多行输入与换行 | 支持：反斜杠+Enter、Option+Enter、Shift+Enter（需 terminal setup）、Ctrl+J、粘贴 | 支持（具体键位待确认） | ✅完整：Shift+Enter、Ctrl+J、行尾反斜杠续行 | `crates/kiana-tui/src/components/editor/mod.rs:2160-2205`；`crates/kiana-tui/src/keybindings.rs:350-354`（`tui.input.newLine`） | P2 | S | 保持；在编辑器边框提示当前换行键 |
| Enter 提交 | 支持 | 支持 | ✅完整：Enter 提交，提交前清空并 trim | `crates/kiana-tui/src/keybindings.rs:354`（`tui.input.submit`）；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881-890` | P2 | S | 保持 |
| 光标移动（字符/词/行/跳转） | 支持：Ctrl+A/E 行首尾、Alt+B/F 词移动、Ctrl+P/N 上下 | 支持（细节待确认） | ✅完整：字符/词/行首行尾/括号跳转均有的键位 id | `crates/kiana-config/src/keybindings/mod.rs:545-564`（`tui.editor.cursor*`/`jump*`） | P2 | S | 保持；补一份键位速查到 `/hotkeys` 分组 |
| 撤销与 Yank 环 | 待确认（vim 模式内有 undo） | 待确认 | ✅完整：撤销栈与 kill/yank 环 | `crates/kiana-tui/src/components/editor/mod.rs:928, 3690`；`crates/kiana-config/src/keybindings/mod.rs:449, 563-564` | P2 | S | 保持 |
| 选区与鼠标选择/复制 | 支持（终端原生选择与复制） | 待确认 | ✅完整：应用内选区、拖拽、双击、右键粘贴、复制选中 | `crates/kiana-tui/src/alt_screen.rs:133-135, 463-560`；`crates/kiana-interactive/src/interactive_mode/input.rs:274-285` | P2 | S | 保持 |
| 括号粘贴（bracketed paste） | 支持（终端级） | 支持（终端级） | ✅完整：启用/重包 bracketed paste | `crates/kiana-tui/src/terminal.rs:1425, 1007` | P2 | S | 保持 |
| 大段粘贴折叠（paste marker） | 支持：大段粘贴折叠为 `[Pasted text #N]` | 待确认 | ✅完整：大段粘贴折叠为 marker，原子移动/展开/重编号 | `crates/kiana-tui/src/components/editor/mod.rs:282, 2550, 3111` | P2 | S | 把折叠阈值做成设置项 |
| 外部编辑器 | 支持：Ctrl+G | 支持：Ctrl+G（第三方资料） | ✅完整：Ctrl+G 打开外部编辑器并回填 | `crates/kiana-interactive/src/interactive_mode/input.rs:472-509`；`crates/kiana-config/src/keybindings/mod.rs`（`app.editor.external`） | P2 | S | 保持；补 `$VISUAL` 优先级文档 |
| 输入历史上下翻 | 支持：Up/Down | 支持：Up/Down | ✅完整：Up/Down 翻历史，保留草稿，首行/空行才触发 | `crates/kiana-tui/src/components/editor/mod.rs:912, 1241-1291, 2215-2226` | P2 | S | 保持；可选做前缀过滤 |
| 历史跨会话持久化 | 支持：按工作目录持久化、跨会话 | 支持（存储位置待确认） | 🟡部分：内存 `Vec<String>` 上限 100；会话恢复会回填部分历史，但没有历史文件与设置 | `crates/kiana-tui/src/components/editor/mod.rs:912, 1206-1217`；`crates/kiana-interactive/src/interactive_mode/render.rs:143, 160, 1041-1043` | P1 | M | 增加 `editor.history.persist/scope/maxEntries`，按 cwd 落 `<agentDir>/history/<hash>.jsonl`，启动懒加载 |
| 历史反向搜索（Ctrl+R） | 支持：Ctrl+R 反向搜索对话框/内联 | 支持：Ctrl+R（第三方资料） | ❌缺失：无反向搜索；Ctrl+R 被 `app.session.rename` 占用（仅会话选择器内） | `crates/kiana-config/src/keybindings/mod.rs:349`；`crates/kiana-tui/src/components/editor/mod.rs:1241-1291` | P1 | M | 新增 `app.history.search`（默认 Ctrl+R）与搜索浮层；会话选择器改名换键 |
| Vim 模式 | 支持：`/config` 切换 Editor mode=vim，支持 vim remap | 支持：`/vim`（第三方资料） | ⚪stub：核心只提供“扩展可自带编辑器（vim/emacs）”的接口，没有内建 vim 实现，settings 也没有 editor.mode | `crates/kiana-tui/src/editor_component.rs:56`；`crates/kiana-config/src/settings/schema.rs:840-898` | P1 | L | 先做 Normal/Insert/Visual 三态与常用 motion/operator，再补 `/vim` 与 `editor.mode` |
| 双击 Esc 动作 | 支持：Esc Esc 清空草稿并存入历史；空输入时打开 rewind | 支持：Esc Esc 回溯编辑（第三方资料） | ✅完整：500ms 内双击 Esc 触发 `doubleEscapeAction`（tree/fork/none） | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:711-745`；`crates/kiana-config/src/settings/defaults.rs:222` | P2 | S | 保持；补 `/settings` 的动态说明 |
| 斜杠命令补全 | 支持：`/` 补全 | 支持：`/` 命令 | ✅完整：斜杠菜单、25 个内建命令、前缀过滤 | `crates/kiana-tui/src/autocomplete.rs:131, 186, 198, 342`；`crates/kiana-core/src/slash_commands.rs:103, 114` | P2 | S | 保持；补命令分组与最近使用排序 |
| `@` 文件补全 | 支持：`@` 文件引用 | 支持：`@` 文件提及 | ✅完整：`@` 触发文件补全，支持目录与文件 | `crates/kiana-tui/src/autocomplete.rs:369, 3165` | P2 | S | 保持；可加 `.gitignore` 感知说明 |
| 引号路径补全 | 支持（路径带空格时用引号） | 待确认 | ✅完整：未闭合引号内按路径补全，保留 `@` 前缀 | `crates/kiana-tui/src/autocomplete.rs:581, 631-662, 672, 701` | P2 | S | 保持 |
| 命令参数补全 | 待确认 | 待确认 | ✅完整：`CommandEntry::get_argument_completions` 为命令提供参数候选 | `crates/kiana-tui/src/autocomplete.rs:186, 198, 248` | P2 | S | 为 `/model`、`/thinking`、`/permissions` 补全动态候选 |
| 行中 `/` 触发斜杠命令 | 不支持（命令需在输入开头） | 不支持 | ❌缺失：斜杠菜单仅第一行，且光标前 trim 后必须以 `/` 开头；提交分派也只做开头精确/前缀匹配 | `crates/kiana-tui/src/components/editor/mod.rs:4336-4364`；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881-890` | P2 | S | 允许换行后新起一行以 `/` 触发；提交前按行解析命令 |
| `#` 记忆快捷录入 | 支持：`#` 写入记忆（当前行为细节待确认） | 不支持（用 AGENTS.md） | ❌缺失：`#` 只是默认补全触发字符，没有记忆域；memory 后端需 `KIANA_MEMORY=1`，且没有 `/remember`、`/forget` UI | `crates/kiana-tui/src/components/editor/mod.rs:602`；`crates/kiana-session/src/memory_wiring.rs:77-81`；`crates/kiana-memory/src/service.rs:45-60` | P2 | M | 新增 `/memory` 面板与 `/remember`、`/forget`，`#` 触发记忆搜索或“记住这句话” |
| 流式中途引导（Steer） | 支持：工作中输入会排队/引导（语义细节待确认） | 支持：运行中 Enter 引导（第三方资料） | ✅完整：streaming 时 Enter 以 `StreamingBehavior::Steer` 注入当前回合 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:1216-1241`；`crates/kiana-ext-api/src/events.rs:533-544` | P2 | S | 保持 |
| Send-now（立即发送，不排队） | 支持：`chat:sendNow`（Ctrl+Enter / Ctrl+X Ctrl+S） | 待确认 | ❌缺失：`StreamingBehavior` 只有 Steer/FollowUp，没有 sendNow 分支 | `crates/kiana-ext-api/src/events.rs:533-544`；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:1216-1241` | P1 | S | 增加 `StreamingBehavior::SendNow` 与会话端打断并立即提交；默认 Ctrl+Enter |
| Follow-up 排队 | 支持：工作中输入排队，稍后处理 | 支持：Tab 排队 follow-up（第三方资料） | ✅完整：Alt+Enter 入 Follow-up 队列（Windows/WSL 为 Ctrl+Q） | `crates/kiana-interactive/src/interactive_mode/input.rs:393-455`；`crates/kiana-config/src/keybindings/mod.rs`（`app.message.followUp`） | P2 | S | 保持 |
| 批量取回排队消息 | 支持：Up 取回排队消息编辑 | 待确认 | ✅完整：Alt+Up 清空 Steer+Follow-up 队列并写回编辑器 | `crates/kiana-interactive/src/interactive_mode/input.rs:455-470` | P2 | S | 保持 |
| `/queue` 队列面板 | 不支持（只有内联队列展示） | 不支持 | ✅完整：可单条编辑/删除，保留位置与类型 | `crates/kiana-interactive/src/interactive_mode/commands/queue.rs:15`；`crates/kiana-interactive/src/interactive_mode/panels.rs:46-50` | P2 | S | 保持；补“全部取回/全部清空” |
| 压缩期间排队重放 | 待确认 | 待确认 | ✅完整：压缩中消息分 Steer/Follow-up 入本地队列，压缩结束按序重放 | `crates/kiana-interactive/src/interactive_mode/render.rs:1681-1861`；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:1197-1215` | P2 | S | 保持 |
| 待发消息乐观展示与超时 | 不适用（内部展示） | 不适用 | ✅完整：`Sending...` 乐观展示，150s 无回显转 `Send timed out` 可重试 | `crates/kiana-interactive/src/render_core/pending_user.rs:29, 215`；`crates/kiana-interactive/src/interactive_mode/render_core_host.rs:11` | P2 | S | 把 150s 做成设置项 |
| 提交方式配置 | 不支持 | 不支持 | ✅完整：`steeringMode`/`followUpMode` 支持 `one-at-a-time`/`all` | `crates/kiana-config/src/settings/schema.rs:848-849`；`docs/guide/interactive-mode.md:201` | P2 | S | 保持；在 `/settings` 暴露两项 |
| `!` Shell 模式 | 支持：`!` bash 模式 | 支持：`!` shell 模式（第三方资料） | ✅完整：`!` 进入 bash 模式并执行，结果显示在命令卡 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:1160-1198`；`crates/kiana-interactive/src/interactive_mode/commands/bash_compact.rs:79` | P2 | S | 保持 |
| `!!` 排除上下文的 bash | 待确认（`!` 输出是否入上下文） | 待确认 | ✅完整：`!!` 执行并 `exclude_from_context`，不进入模型上下文 | `crates/kiana-interactive/src/interactive_mode/commands/bash_compact.rs:218-229` | P2 | S | 保持；在提示行明示“不进入上下文” |
| bash 权限拒绝与审批 | 支持：权限规则/审批 | 支持：approval policy | ✅完整：SEC-01-07 拒绝路径 fail-closed，`UserBashEvent` 类型化 | `crates/kiana-interactive/src/interactive_mode/commands/bash_compact.rs:84-97` | P2 | S | 保持 |
| bash 中止与错误展示 | 支持：Esc 打断 | 支持：Esc 打断（待确认） | ✅完整：Esc 中止 bash；启动失败/非零退出/取消分别展示 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:711-745`；`crates/kiana-interactive/src/interactive_mode/commands/bash_compact.rs:193-236` | P2 | S | 保持 |
| 命令行 `@image.png` | 支持：拖入或给出图片路径 | 待确认 | ✅完整：MIME sniff → `process_image` → `initial_images` | `crates/kiana-coding-agent/src/cli/file_processor.rs:120-180`；`crates/kiana-coding-agent/src/cli/initial_message.rs:39, 75`；`crates/kiana-coding-agent/src/app.rs:926, 958` | P2 | S | 保持；补 `--image` 显式参数 |
| 交互式 Ctrl+V 图片 | 支持：Ctrl+V 粘贴为 `[Image #N]` | 支持：Ctrl+V（第三方资料） | 🟡部分：写临时文件后只插入路径文本，不填充 `PromptOptions.images`；会话层已有图片管线 | `crates/kiana-interactive/src/interactive_mode/input.rs:168-190, 332`；`crates/kiana-session/src/agent_session/types.rs:500-520`；`crates/kiana-session/src/agent_session/commands.rs:168-212` | P1 | M | 粘贴即构造 `ImageContent`，随下一次 `prompt` 传入；编辑器显示 `[Image #N]` 缩略标记 |
| 拖拽图片 | 支持：拖拽图片进入终端 | 待确认 | ❌缺失：没有拖拽/文件 drop 事件处理；终端只启用 bracketed paste 与鼠标 | `crates/kiana-tui/src/terminal.rs:1425`；`crates/kiana-tui/src/alt_screen.rs:133-135` | P2 | M | 接收终端 file drop（OSC 1337/协议差异）或至少把拖入路径识别为图片附件 |
| `/copy` 与 Ctrl+X 复制 | 支持：回答内复制；`/copy` 命令待确认 | 待确认 | ✅完整：`/copy`、`/copy code`、Ctrl+X、全屏 copy-on-select | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:978-990`；`crates/kiana-config/src/settings/mod.rs:3183-3202` | P2 | S | 保持 |
| 键位文件自定义 | 支持：`~/.claude/keybindings.json`，`bindings` 数组+context，`$schema`，自动重载，chord，校验告警 | 支持：`/keymap`（待确认） | 🟡部分：`<agentDir>/keybindings.json` 扁平 id→string/array 可用，但无 schema 校验、非法值静默丢弃、冲突只算不显示、无 watcher、无项目/本机层 | `crates/kiana-config/src/keybindings/mod.rs:62-67, 940-950, 1022`；`crates/kiana-config/src/keybindings/key_id.rs:231-254` | P1 | M | 保持扁平格式，补 `$schema`、项目/本机分层、fs watcher、非法项与冲突诊断 |
| 和弦键位（chord） | 支持：空格分隔，3s 超时 | 待确认 | ❌缺失：`KeyId` 只接受单个键组合，没有 chord 语法 | `crates/kiana-config/src/keybindings/key_id.rs:231-254` | P2 | M | 键位字符串支持 `"ctrl+x ctrl+s"`，解析为两段；未续按超时回退第一段 |
| Shift+Tab 权限模式循环 | 支持：Shift+Tab 循环权限模式 | 支持：Shift+Tab 切 Plan（非权限） | 🟡部分：Shift+Tab 绑定 thinking level；权限模式切换只在 `/permissions` 的 `m` 键 | `crates/kiana-config/src/keybindings/mod.rs:247-250`；`crates/kiana-interactive/src/components/approval_mode_indicator.rs:19-25` | P1 | S | 新增 `app.permission.cycle`（默认 Shift+Tab），thinking 改 `Alt+T` 或可配置 |
| Ctrl+O transcript | 支持：Ctrl+O 打开 transcript | 支持：Ctrl+T transcript（第三方资料） | 🟡部分：Ctrl+O 只展开/收起工具输出；transcript 常驻全屏但没有独立 Ctrl+O 视图 | `crates/kiana-config/src/keybindings/mod.rs:267`（`app.tools.expand`）；`crates/kiana-interactive/src/interactive_mode/extension_ui/widgets.rs:1284` | P2 | S | 增加独立 transcript overlay（可复用全屏搜索索引），Ctrl+O 切换 |
| `/hotkeys` 快捷键帮助 | 支持：`/keybindings` 打开键位文件 | 支持：`/keymap`（待确认） | ✅完整：按当前生效键位渲染表格，解绑显示 Unbound，列出扩展快捷键 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:1027-1028`；`docs/guide/interactive-mode.md:106` | P2 | S | 保持；增加搜索/上下文过滤 |
| 平台差异键位（Windows/WSL） | 待确认（Windows 需 terminal setup） | 待确认 | ✅完整：默认表按 win32/WSL 生成不同绑定，并在提示与文档中标注 | `crates/kiana-config/src/keybindings/mod.rs:240-255` 及各平台分支；`docs/guide/interactive-mode.md:333-336` | P2 | S | 保持；把平台解析结果展示在 `/hotkeys` 顶部 |
| Kitty CSI-u 协议 | 支持：Kitty 键盘协议（terminal setup） | 待确认 | ✅完整：Kitty 协议探测与激活，Shift+Enter 正确解析 | `crates/kiana-tui/src/keys.rs:1-76, 99, 107, 2008-2051` | P2 | S | 保持 |
| modifyOtherKeys | 待确认 | 待确认 | ✅完整：modifyOtherKeys 序列解析与匹配 | `crates/kiana-tui/src/keys.rs:1-76, 1226-1235` | P2 | S | 保持 |
| legacy Enter 变体 | 待确认（Apple Terminal 有专门处理） | 待确认 | ✅完整：`\x1b\r`、`\n`、Apple Terminal/Windows 的 `\r` 歧义均有分支 | `crates/kiana-tui/src/keys.rs:1685-1703, 2048-2051`；`crates/kiana-tui/src/terminal.rs:1173` | P2 | S | 保持；补终端矩阵测试 |
| tmux/screen/zellij | 待确认 | 待确认 | ✅完整：检测 TMUX/ZELLIJ/STY/TERM 前缀，降级鼠标上报模式；tmux 超链接探针 | `crates/kiana-tui/src/alt_screen.rs:1927-1937`；`crates/kiana-tui/src/terminal_image.rs:951-1043` | P2 | S | 保持；补 zellij 实机验证 |
| SSH escape 超时 | 待确认 | 待确认 | ✅完整：`KIANA_TUI_ESC_TIMEOUT` 优先，SSH 100ms，其余 10ms | `crates/kiana-tui/src/terminal.rs:300-313` | P2 | S | 保持；把超时收进 settings |
| Windows Terminal `0x08` 歧义 | 待确认 | 待确认 | ✅完整：`WT_SESSION` 且非 SSH 时按 Ctrl+Backspace 解释 | `crates/kiana-tui/src/keys.rs:1232-1250` | P2 | S | 保持 |
| 全屏 transcript 搜索与提示跳转 | 待确认（transcript 内可搜索） | 待确认 | ✅完整：搜索索引、上下匹配、语义提示跳转、Ctrl+Home/End | `crates/kiana-tui/src/alt_screen_search.rs:416-510`；`crates/kiana-tui/src/keybindings.rs:373-440` | P2 | S | 保持 |
| 鼠标滚轮与平滑滚动 | 待确认 | 待确认 | ✅完整：SGR 鼠标、滚轮加速、可配置每格行数 | `crates/kiana-tui/src/alt_screen.rs:133-135, 463-560`；`crates/kiana-config/src/settings/mod.rs:3207-3232` | P2 | S | 保持 |
| 读屏软件模式 | 待确认 | 待确认 | 🟡部分：仅 `KIANA_SCREEN_READER=1`；无 settings/CLI，覆盖范围有限 | `crates/kiana-interactive/src/interactive_mode.rs:723-728`；`docs/guide/interactive-mode.md:245` | P1 | M | 增加 `accessibility.screenReader` 与 `--screen-reader`，审批/选择器统一朗读顺序 |
| 减少动效 | 待确认 | 待确认 | ✅完整：`KIANA_REDUCE_MOTION=1` 跳过过渡并静止工作指示器 | `crates/kiana-interactive/src/interactive_mode.rs:727-728` | P2 | S | 改为 settings 优先，环境变量保留兼容 |
| TUI 模式运行中切换 | 不适用（默认内联渲染，无模式切换） | 待确认 | ✅完整：fullscreen/regular 可运行中切换，活动 overlay 时拒绝 | `crates/kiana-coding-agent/src/cli/args.rs:232-233, 631-652`；`crates/kiana-config/src/settings/defaults.rs:240`；`docs/guide/interactive-mode.md:279-283` | P2 | S | 保持；把拒绝原因做成可操作提示 |

合计 52 项：✅完整 39 项、🟡部分 6 项、⚪stub 1 项、❌缺失 6 项。

## 用户现在怎么配置

### 现有入口

| 入口 | 位置与形态 | 管什么 | 证据 |
|---|---|---|---|
| 全局键位 | `<agentDir>/keybindings.json`，扁平对象 `id -> string 或 string[]`；`agentDir` 默认 `~/.kiana/agent` | 90 个键位 id；`/` 补全、提交、排队、全屏搜索、选择器等 | `crates/kiana-config/src/keybindings/mod.rs:940-950`；`docs/guide/interactive-mode.md:357-368` |
| 全局设置 | `<agentDir>/settings.json`（`SettingsManager` 的 global 作用域） | `steeringMode`、`followUpMode`、`externalEditor`、`terminal.*`、`images.*`、`ui.locale`、`doubleEscapeAction`、`tuiMode`、`fullscreen*` 等 | `crates/kiana-config/src/settings/schema.rs:840-898`；`crates/kiana-core/src/config.rs:1665-1667` |
| 项目设置 | `<cwd>/.kiana/settings.json`（project 作用域，受项目信任门控） | 与全局相同的 typed settings；权限规则 | `crates/kiana-config/src/settings/permissions.rs:25-28`；`crates/kiana-config/src/settings/layers.rs:1-70` |
| 项目本机设置 | `<cwd>/.kiana/settings.local.json` | 整文件作为 Local 层参与 `ConfigLayers`（供权限、workspace roots、hooks、http policy 使用）；但 `SettingsManager` 不读它，`tuiMode` 等 typed UI 设置不能来自本机文件 | `crates/kiana-config/src/settings/permissions.rs:1-16, 162-202`；`crates/kiana-session/src/agent_session/setup.rs:74-105, 272-311` |
| 管理员策略层 | `/etc/kiana/...`（System/Managed/Enterprise） | managed policy、hooks、权限；只有这三层做严格诊断 | `crates/kiana-config/src/settings/layers.rs:1-70` |
| 环境变量 | 见下表 | 终端能力、无障碍、记忆、调试开关 | 见下表 |
| CLI | `--tui-mode`、`--permission-mode`、`--use-theme`、`--theme`、`--no-themes`、位置参数 `@image.png` | 本次运行的 TUI 模式、权限模式、主题、初始图片 | `crates/kiana-coding-agent/src/cli/args.rs:189-190, 232-233, 631-652, 825` |
| 斜杠命令 | `/settings`、`/reload`、`/hotkeys`、`/permissions`、`/queue`、`/copy`、`/model`、`/thinking`、`/scoped-models` | 运行期修改设置、重载键位/扩展、查看有效键位、权限面板、队列编辑 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881-1167`；`docs/guide/interactive-mode.md:88-136` |
| 扩展接口 | 扩展可提供自定义编辑器、快捷键与补全触发字符 | 扩展级输入行为 | `crates/kiana-tui/src/editor_component.rs:56`；`crates/kiana-tui/src/components/editor/mod.rs:1125-1135` |

环境变量清单：

| 变量 | 作用 | 证据 |
|---|---|---|
| `KIANA_CODING_AGENT_DIR` | 覆盖 agentDir（键位、设置、会话等） | `crates/kiana-core/src/config.rs:178, 1638` |
| `KIANA_SCREEN_READER=1` | 读屏模式 | `crates/kiana-interactive/src/interactive_mode.rs:723-724` |
| `KIANA_REDUCE_MOTION=1` | 减少动效 | `crates/kiana-interactive/src/interactive_mode.rs:727-728` |
| `KIANA_TUI_ESC_TIMEOUT` | escape 序列超时（毫秒） | `crates/kiana-tui/src/terminal.rs:300-313` |
| `KIANA_IMAGE_PROTOCOL` | 强制 kitty/iterm2/none | `crates/kiana-tui/src/terminal_image.rs:1177-1201` |
| `KIANA_TRUE_COLOR` | 强制真彩开关 | 同上 |
| `KIANA_HYPERLINKS` | 强制 OSC 8 开关 | 同上 |
| `KIANA_MEMORY` / `KIANA_MEMORY_AUTO_EXTRACT` | 启用 memory 后端与自动抽取 | `crates/kiana-session/src/memory_wiring.rs:77-81` |
| `KIANA_NEXT_RENDER_CORE` | 控制乐观待发消息队列 | `crates/kiana-interactive/src/interactive_mode.rs:1053`；`docs/guide/interactive-mode.md:380` |

### 现有问题

- **两套配置文件、四种命名风格**：键位用点分 id（`app.message.followUp`），设置用 camelCase（`tuiMode`、`fullscreenCopyOnSelect`），环境变量用 `KIANA_*`，CLI 用 kebab-case（`--tui-mode`）；同一个概念在 UI 内名、持久化路径与代码字段之间还不一致（设置面板内部名 `showImages`/`autoResizeImages`/`blockImages` 对应的实际路径是 `terminal.showImages`/`images.autoResize`/`images.blockImages`，见 `crates/kiana-interactive/src/components/settings_selector.rs:251-260` 与 `crates/kiana-config/src/settings/schema.rs:873-886`）。
- **键位文件几乎不校验**：读取失败、JSON 非法、顶层不是对象/数组都静默退化为空配置；非法键位值逐项静默丢弃；`get_conflicts()` 生产路径从不调用，冲突不可见；没有文件监听，改完必须 `/reload`，且扩展自带编辑器可能仍持旧绑定（`crates/kiana-config/src/keybindings/mod.rs:62-67, 940-950, 1022`；`docs/guide/interactive-mode.md:368`）。
- **键位没有分层**：`KeybindingsManager::create` 只读 `<agentDir>/keybindings.json` 一个文件，项目与项目本机无法覆盖（`crates/kiana-config/src/keybindings/mod.rs:940-950`）。
- **settings 分层只服务权限/策略**：`load_session_config_layers` 会组装 System/Managed/Enterprise/User/Project/Local 并 `resolve()`，但结果只用于权限、workspace roots、hooks、http policy；`SettingsManager` 仍只认识 global/project，`tuiMode` 等 UI 设置无法来自 Local 或管理员层（`crates/kiana-session/src/agent_session/setup.rs:40-105, 130-134, 272-311`；`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:39`）。
- **严格校验只发生在管理员层**：用户/项目/本机的坏字段大多被宽容处理，错误不会聚合展示（`crates/kiana-config/src/settings/layers.rs:1-70`）。
- **无障碍与终端调优只有环境变量**：读屏、减动效、ESC 超时、图片协议、真彩、超链接都不在 `settings.json`，也不在 `/settings`（`crates/kiana-interactive/src/interactive_mode.rs:723-728`；`crates/kiana-tui/src/terminal.rs:300-313`；`crates/kiana-tui/src/terminal_image.rs:1177-1201`）。
- **历史与粘贴阈值写死**：历史上限 100、粘贴折叠阈值都不可配置（`crates/kiana-tui/src/components/editor/mod.rs:912, 1206-1217`）。
- **没有集中诊断入口**：不存在 `--check-config` 之类的校验命令，键位与设置的问题只能在运行中零散暴露。
- **文档与平台覆盖不足**：交互文档明确说明只在 Linux x86_64 验证，macOS/Windows 键位与终端行为未实测（`docs/guide/interactive-mode.md:379`）。

## 建议的配置形态

原则：不另造系统，沿用并扩展现有两个 JSON。键位继续单独放（改得频繁、结构扁平），其余所有 TUI 行为收进 `settings.json`；环境变量降级为兼容覆盖层，并在诊断中提示“建议改用设置”。

### 1. 键位：保持扁平 id，补 schema、分层、chord 与诊断

全局文件仍是 `<agentDir>/keybindings.json`，新增可选的 `$schema` 与 `version`（当前加载器已经会跳过 `$schema`，见 `crates/kiana-config/src/keybindings/mod.rs:62-67`）：

```json
{
  "$schema": "https://kiana.dev/schemas/keybindings.schema.json",
  "version": 1,
  "app.message.sendNow": "ctrl+enter",
  "app.message.followUp": ["alt+enter", "ctrl+x enter"],
  "app.history.search": "ctrl+r",
  "tui.input.newLine": ["shift+enter", "ctrl+j"],
  "app.permission.cycle": "shift+tab"
}
```

- 分层：`<agentDir>/keybindings.json` < `<cwd>/.kiana/keybindings.json` < `<cwd>/.kiana/keybindings.local.json`，按 id 覆盖，数组整体替换；项目层在项目未受信时跳过（与 settings 的信任门控一致）。
- chord：空格分隔两段（`"ctrl+x ctrl+s"`），第二段必须在一段时间内续按；超时值放 `settings.json` 的 `input.chordTimeoutMs`（默认 3000）。
- 诊断：加载时收集“未知 id / 非法值 / 平台不可用 / 同上下文冲突”到统一诊断列表，启动状态行提示一次，`/hotkeys` 顶部可展开查看；不再静默丢弃。
- 自动重载：用文件监听（debounce）替换必须手动 `/reload` 的现状；`/reload` 保留为兜底。

### 2. 设置：把 TUI 行为收进 `settings.json`

继续使用现有分层顺序（Builtin < System < Managed < Enterprise < User < Project < Local < CliFlag < Session），并把该顺序真正应用到所有 typed 设置，而不只是权限。新增字段全部挂在已有顶层对象下：

```json
{
  "$schema": "https://kiana.dev/schemas/settings.schema.json",
  "editor": {
    "mode": "emacs",
    "history": { "persist": true, "scope": "cwd", "maxEntries": 1000 },
    "pasteCollapse": { "enabled": true, "minLines": 8, "minChars": 2000 }
  },
  "input": { "chordTimeoutMs": 3000 },
  "completion": { "midLineSlashCommands": false, "triggerCharacters": ["@", "#"] },
  "accessibility": { "screenReader": false, "reduceMotion": false },
  "terminal": {
    "escTimeoutMs": 100,
    "imageProtocol": "auto",
    "hyperlinks": true,
    "trueColor": true
  },
  "images": { "pasteAttachments": true, "maxPasteBytes": 10485760 }
}
```

保留现有键不动：`steeringMode`、`followUpMode`、`externalEditor`、`tuiMode`、`doubleEscapeAction`、`fullscreenCopyOnSelect`、`fullscreenWheelScrollLines`、`terminal.showImages`、`images.autoResize`、`images.blockImages`、`ui.locale`。`editor.mode` 取 `"emacs" | "vim"`；vim 的 insert-mode remap 以后可加 `editor.vim.remaps`，但第一版不做。`images.pasteAttachments` 控制 Ctrl+V 是“插入路径”还是“附加图片”。

### 3. CLI 与命令：补常用入口，不再让用户手改文件

```bash
kiana --screen-reader                 # 等价 KIANA_SCREEN_READER=1
kiana --editor-mode vim               # 本次运行用 vim
kiana --keybindings ./my-keys.json    # 临时键位文件（最高优先级）
kiana --check-config                  # 校验 settings + keybindings，打印诊断并以退出码表示
kiana --image shot.png "解释这张图"    # 显式图片参数（位置参数 @ 继续支持）
```

- `/keybindings`：用外部编辑器打开当前生效的 `keybindings.json`（与 `/settings` 并列）。
- `/vim`：在 emacs/vim 间切换并写回 `editor.mode`。
- `/memory`、`/remember <text>`、`/forget`：对齐 `kiana-memory` 已有的 `WriteSource::User` 语义（`crates/kiana-memory/src/service.rs:45-60`）。
- `/terminal-setup`：按当前终端输出 Shift+Enter/Alt 键的配置片段（Claude Code 的同类做法），把目前只能靠“终端恰好发送 Kitty/modifyOtherKeys 序列”的兼容路径变成可操作步骤。

### 4. 校验、迁移与可发现性

- `settings.json` 与 `keybindings.json` 都带 `$schema`；加载器对未知键给出警告而不是拒绝（保持前向兼容）。
- 统一诊断结构 `{source, path, field, severity, message}`，由 `--check-config`、启动状态行、`/settings` 三处复用；严格级别只对管理员层保持“错误即拒绝”。
- 键位与设置格式变更走版本化迁移：`version` 字段 + 迁移函数（现有 `migrate_keybindings_config` 已具备旧名迁移能力，可扩展）。
- 文档侧只保留一份“配置总览”，`/hotkeys` 与 `/settings` 显示当前生效值与来源层（User/Project/Local/Cli），解决“改了不生效、不知道被哪层覆盖”的问题。

## Kiana 独有能力

- **全屏 transcript 搜索 + 语义提示跳转**：`AltScreenSearchIndex` 建索引，支持搜索、上下匹配、上/下一条语义提示、Ctrl+Home/End（`crates/kiana-tui/src/alt_screen_search.rs:416-510`；`crates/kiana-tui/src/keybindings.rs:373-440`）。
- **`/queue` 单条编辑/删除**：Steering 与 Follow-up 可逐条编辑，保留位置与类型（`crates/kiana-interactive/src/interactive_mode/commands/queue.rs:15`；`panels.rs:46-50`），比“全量取回再重发”更细。
- **`!!` 排除上下文的 Shell**：命令结果展示但不进入模型上下文（`crates/kiana-interactive/src/interactive_mode/commands/bash_compact.rs:218-229`）。
- **终端内联图片与 Mermaid**：Kitty/iTerm2 图片协议、离屏缓存与 alt-screen 贴图（`crates/kiana-tui/src/terminal_image.rs:97-102, 1177-1201`）；Mermaid 在终端内渲染（`crates/kiana-interactive/src/components/mermaid.rs`；`interactive_mode.rs:139-140`）。
- **扩展可自带编辑器与 Widget**：核心只定义接口，扩展可提供 vim/emacs 编辑器与上下挂载组件（`crates/kiana-tui/src/editor_component.rs:56`；`crates/kiana-interactive/src/interactive_mode/extension_ui/widgets.rs:1284`）。
- **平台感知的默认键位 + 运行期 `/hotkeys`**：同一 id 在 win32/WSL/其他平台解析为不同默认键，`/hotkeys` 按当前生效表渲染并显示 Unbound（`crates/kiana-config/src/keybindings/mod.rs:240-255`；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:1027-1028`）。
- **运行中切换 TUI 模式**：fullscreen/regular 可在会话中切换，并有 overlay 保护（`docs/guide/interactive-mode.md:279-283`；`crates/kiana-config/src/settings/defaults.rs:240`）。
- **fd/rg 工具自动下载迁移**：首次运行自动补齐搜索工具，减少输入侧依赖准备（`crates/kiana-coding-agent/src/migrations.rs:697, 743`）。
