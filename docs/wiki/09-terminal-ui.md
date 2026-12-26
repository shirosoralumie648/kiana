# Kiana 终端界面

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | Agent 会话、Work 个人工作台、共享终端组件和可选外部客户端 |
| 负责维护者 | `kiana-coding-agent`、`kiana-tui`、`kiana-server`、`kiana-session` |
| 最后核对 | 2026-12-26，核对合一终端、共享快捷键、原生审批和对话内命令 |
| 操作指南 | [Agent 与 Work](user/interactive-mode.md) · [团队交付](user/work-teams.md) |

## 当前界面拓扑

```text
kiana / kiana --app agent → 合一终端，先打开 Agent
kiana work                → 合一终端，先打开 Work
  ├─ Agent → agent_tui → 进程内 Kiana RPC → 项目会话
  └─ Work  → 个人 Work 会话
       ├─ PM Home → app/work_tui → DeskClient + Office
       │    └─ /web → 同进程的本机网页
       └─ 已选中的个人工作 → agent_tui → 进程内 Kiana RPC

kiana --app work / kiana work --classic → 独立会话视图
原生视图 → terminal_ui → kiana_tui::terminal::ProcessTerminal
```

[交互分派](../../crates/kiana-coding-agent/src/app/modes/interactive.rs)先创建首个标签的会话。[合一终端](../../crates/kiana-coding-agent/src/app/modes/unified.rs)在首次切换时启动另一个标签，各自保留项目或个人目录、会话和审批。点击顶栏或按 `Ctrl+Tab`、`F12`、`Ctrl+6` 切换。未指定 `--classic`、未携带初始消息和图片的普通个人 Work 启动可进入个人工作台。若已经选中工作，保留焦点并打开会话视图。此时显式执行 `/work home`，由原进程打开团队工作台。已有会话仍由进程内 RPC 持有，工作台通过 `DeskClient` 对话。镜像事件会被消费，额外的交互请求默认取消。工作台不继承项目执行授权。`--classic` 保持会话视图。项目 Work 使用项目自己的 PM 记录。打印模式、独立 RPC 与 ACP 保持原有入口。

## 哪一层拥有什么

| 入口或组件 | 职责和边界 |
| --- | --- |
| [agent_tui](../../crates/kiana-coding-agent/src/agent_tui/mod.rs) | 输入与历史、模型和强度选择、文件路径补全、Markdown、工具预览、计划编辑与请求队列 |
| [app/work_tui](../../crates/kiana-coding-agent/src/app/work_tui/mod.rs) | 个人工作台。栏目、当前选中项、各对话草稿、提及、组队与交付表单只属于前端 |
| [terminal_ui](../../crates/kiana-coding-agent/src/terminal_ui/mod.rs) | 原始模式、键盘、鼠标、窗口变化、光标、字形簇编辑、主题与色深、菜单、内容换行和终端恢复 |
| [进程内 RPC](../../crates/kiana-coding-agent/src/terminal_ui/rpc.rs) | 复用 Kiana 的请求与事件契约。默认路径通过进程内管道传输，启动会话不需要外部客户端、监听端口或额外凭据 |
| [会话命令](../../crates/kiana-session/src/panel_commands.rs) | Work 状态、权限和诊断等业务结果。模型、工具、信任、用量和落盘均由运行时决定 |
| [团队和项目](16-work-teams.md) | Board、Office 与项目执行方持有实际状态。网页和终端共用本机 PM 进程，项目目录授权按各自入口传入 |

## Agent 与 Work 的显示状态

### 会话视图

启动时先用 `get_commands` 获取运行时注册的扩展、模板和技能。内置命令保留自己的名称。命令面板检索和[文件补全](../../crates/kiana-coding-agent/src/agent_tui/paths.rs)只操作本地输入。文件名索引在后台按项目目录建立，遵守忽略规则，略过符号链接。只插入可编辑的路径文本，目录浏览仍可用 `Ctrl+T` 打开。

[发送逻辑](../../crates/kiana-coding-agent/src/agent_tui/composer.rs)区分当前任务的补充和下一轮请求。新消息使用 `prompt`，运行中按 `Enter` 时附带 `streamingBehavior=steer`。如果消息抵达时旧任务已经结束，按服务返回的 `started` 开始跟踪新回合。最后一段正文到达后还可能有工具、重试和收尾工作。队列要等回合成功结束、追加请求得到响应、审批卡和交互面板关闭后再发送下一条。

[会话选择](../../crates/kiana-coding-agent/src/agent_tui/sessions.rs)按当前项目列出会话，允许在任务运行时浏览。切换前重新核对本项目的会话编号，等待任务和审批结束。由 RPC 运行时创建、恢复或分支，然后重新读取会话句柄、命令、历史和模型目录。未发送的输入、暂存、图片和暂停的队列按会话编号及工作焦点分别留在内存中。分支从历史提问之前开始，待编辑的原问题不会自动发送，项目文件保持原状。

[对话视图](../../crates/kiana-coding-agent/src/agent_tui/feed/viewport.rs)按记录和折行位置保留阅读进度。点工具标题只切换这一个结果，统一展开或收起时重置单项选择。

输入框以 `!` 开头直接运行命令：空输入框按 `!` 进入命令状态，边框和提示明显变化，`Esc` 或删掉 `!` 退出。回车后通过 `bash` RPC 直接运行，输出以「你的命令」独立样式留在对话里，与 Agent 运行的命令区分；折叠时显示末尾 5 行，`Enter` 展开或收起，`c` 复制。默认只把命令和结果记进对话，等用户下一句再让模型处理；`/settings` 里的「命令结束后让模型继续」可改为运行后马上让模型接着处理（仅本次运行有效）。用户亲手输入的命令无需审批，只跳过权限引擎的 `Ask` 结论，`Deny`、安全地板、只读和沙箱拒绝保持不变；运行在当前目录和用户环境，提示写明沙箱内、沙箱外还是远程项目。`↑`/`↓` 浏览命令历史并恢复草稿，路径补全仅在本地项目可用；运行中按 `Esc` 停止。输出发给模型的部分按运行时上限截断，界面保留流式完整内容并显示截断提示和完整输出路径。只有用户亲手在命令状态输入才触发，粘贴的多行文字、模型回答和文件里的 `!` 不触发。后台运行（#399）、远程项目的路径补全和完整输出读取留待后续。

[Git 差异面板](../../crates/kiana-coding-agent/src/agent_tui/diff.rs)仅在本地 Agent 可用。用户打开时按当前目录读取已跟踪文件，复用有输出上限、超时和取消能力的 Git 接口。切换范围或关闭面板时取消旧请求。审批对话框优先于面板，面板打开时后续消息留在队列。快照不会写入会话。

[扩展注册](../../crates/kiana-config/src/models/runtime/registration.rs)在启动时合并为一批，本地刷新完成后再绑定临时密钥、读取指定渠道目录。运行时新增或移除单个渠道仍会触发后台刷新。

`/context peek` 查看下一次请求的分段、字节和受保护范围。显式开启 [PM 编辑](user/subagents.md) 后，`/context` 显示最近的变更与请求状态，`/context undo` 在下一次请求恢复原投影。

底栏显示会话投影的估算值，回合结束、换模型或执行 Work 命令后重新计算。`/context` 估算下一次请求，包含工具定义等内容。`/context all` 展示完整报告。`/status` 汇总当前会话和配置文件路径，`/runtime` 读取脱敏的运行时报告。

原生会话在读取命令目录和进入事件循环后都会接收扩展消息。`notify` 生成本地通知，`setStatus` 和 `setWidget` 分别按键更新或清除文本，在 `/status` 展开。它们不参与输入历史、回复复制和模型请求。

[事件适配](../../crates/kiana-coding-agent/src/terminal_ui/events.rs)将工具调用、结果和请求关联到当前回合。模型因空回答、纯思考或把工具调用写成文字而自动重试时，界面显示对应原因；重试耗尽或回合最终没有回答时，回合标为失败并显示“模型没有给出回答”以及重试、`/model` 换模型的指引。中间一次空回答随后重试成功不会提前标失败。[交互卡](../../crates/kiana-coding-agent/src/agent_tui/dialog.rs)一次只处理队首。命令呈现完整文本和工作目录，文件写入呈现目标和内容，长内容分页查看。文件改动预览按编辑前后的整份文件生成，左边列新旧行号，改动前后各留 2 行上下文，只给同一行里改动的字加标记（有色终端反色，无色终端用下划线），并保留 `-` / `+` 区分删除和新增。预览不显示 `@@` 头和 `\ No newline at end of file`，文件末尾换行有变化时用中文说明。算不出预览时直接写明原因，不拿片段冒充预览。审批卡空间不够时，每个改动块至少保留一行删除和一行新增，其余以「还有 N 行，PgDn 查看」提示并可翻页查看完整内容。普通命令默认选中「仅允许这一次」。高风险命令、非命令许可和沙箱拦截后的重跑默认选中拒绝。按 `1`、`y` 或 `Y` 选中「仅允许这一次」；卡片提供第 2 项时，按 `2` 选中所示范围的本会话许可。`↑` / `↓` 或 `Shift+Tab` 移动选中项，`Enter` 提交当前选项。`3`、`n`、`N` 或 `Tab` 打开拒绝理由输入框，填写时 `Tab` 返回选择。每张卡出现后的 400ms 内和主输入框正在打字时按键受防误触规则限制，详见[权限说明](user/permissions.md#在终端批准和重跑)。理由仅绑定对应请求。未知、过期、重复或已撤销的请求不能得到额外授权。

[权限选择器](../../crates/kiana-coding-agent/src/agent_tui/settings/permissions.rs)在原生 Agent 中接管 `/permissions`，保留 `/permissions report`。主输入框的 `Shift+Tab` 只循环工作区权限、自动编辑、只读和默认权限。运行中也调用同一个会话权限引擎。计划模式禁止切换。跳过权限检查受策略限制，必须完整显示警告后再按 `Y`。保存默认档位时对照用户设置原值，只改 `permissions.mode`，写入冲突时保留当前权限。

[模型面板](../../crates/kiana-coding-agent/src/agent_tui/settings.rs)同时处理 `/model` 和 `/effort`。后者聚焦强度行。面板按模型能力列出可选档位，`←→` 调整，`Tab` 切换保存范围。提交时重新核对目录，选择「设为默认」后通过会话调用 [set_default_model_with_thinking](../../crates/kiana-config/src/settings/manager_model.rs) 一起保存渠道、型号和逐模型强度。Work、经典界面和非交互式命令保留各自的入口。

[计划编辑](../../crates/kiana-coding-agent/src/agent_tui/plan.rs)持有打开时的版本快照。保存前检测版本是否变化。计划审批走[专用请求](../../crates/kiana-server/src/rpc_mode/ui/plan.rs)，由会话核对版本和有效期。用户可继续规划或批准当前版本。普通审批允许显式选择自动编辑，严格模式和进入计划前只读的会话不提供该选项。预选项取自 `planning.approval.defaultChoice`，严格模式固定预选继续规划。普通 RPC 的交互格式不变。退出时取消未决请求、停止活跃回合、恢复终端并收束运行时。

### 个人工作台

首页可以直接与管家对话。空白首页的操作根据实际团队和待办生成。右栏显示当前团队与待处理交付，窗口变窄后折为单栏。`F1–F7` 分别是管家、进行中、产物、流程、成员、项目和团队。`F8` 查看按键。`Ctrl+P` 或 `Alt+K` 打开命令面板，`Ctrl+F` 在列表检索。`Ctrl+G` 打开管家和成员对话列表。`F9` 或 `/next` 优先选择“需要你”的第一项。原团队任务列表仍可用 `/tasks` 打开。

[回复预览](../../crates/kiana-coding-agent/src/app/work_tui/reply.rs)只在本终端持有管家对话的当前回合时订阅事件。预览使用助手公开的文本增量和操作阶段，完成后从工作台同步正式记录。失败或停止会暂停队列。原输入可以填回空输入框，已有草稿时通过 `Ctrl+R` 找回。离开首页会暂停待发消息，成员和组队对话不会接收这些消息。

列表按稳定编号选择，显示与执行分开。`@` 候选可以明确团队和成员，补全不会发送。流程预览从步骤依赖计算可并行的分组。任务详情显示实际进度、当前版本、负责人、交接和验收标准。普通本机派工卡在完整答复后提供核对，可用 `/dispatch` 再看。`Enter` 开始，`E` 修改，`P` 只出计划，`Esc` 放弃。终端单次接单使用已登记并复核的目录。F6 的批次和原文读取另需显式目录授权。F2 合看项目与团队，顶部“需要你 / 在做 / 已交付”计数和列表行来自同一份状态；失败或需要核对的行上可直接按 `R` 重试、`S` 换人、`D` 标成完成、`L` 看记录。工单详情先给结论、改了什么、怎么验证的、风险（有才显示）和要你做什么，助手原话单列在“助手说”；UUID、run 编号、修订和版本串收进默认收起的“技术细节”，按 `T` 展开。按 `V` 或 `L` 打开排好版的记录，原始 JSON 放在技术细节最底下。重试和换人会从原目标重新执行，已经做好的部分也会重做。仅在收到真实回执后显示验收、用量和改动摘要。重新显示工单不会启动项目 Agent。计划、单聊、委派和验收的区别见[团队工作台](user/work-teams.md)。

### 显示与输入

切换 Work 栏目时，标签和鼠标点击范围保持原位。普通界面的底栏显示最多四组可点击的当前按键和当前模型、思考强度与权限。Ultra 开启时显示「Ultra 开」。窗口变窄时，底栏按整组收起次要内容。先按顺序为前几组提示预留空间，优先显示发送、鼠标选字或恢复点击和命令入口，并按需收起思考强度、上下文占用和模型名。会话列表在回合活跃时显示「本轮结束后可切换」。审批和填写表单使用自己的按键提示。

### 终端用语与间距

- 先写结果，再说明用户下一步能做什么。每句话只说一件事。命令名、路径、模型名和用户输入原样显示。
- 一组提示写成 `Enter 发送`，组间由底栏组件留三列。并列状态用 ` · ` 分开。表格按终端显示列对齐。
- 句子用标点分隔，中文和英文单词、数字之间留一格。标签的选中态只改变样式，无色终端在预留位置显示选中符号。
- 固定界面文字用内建中英文语言包，先翻译再计算显示宽度和点击范围。
- 底栏的纯说明文字不加按键前缀，不登记点击。可点击快捷键最多四组，说明文字不占名额。

| 功能 | 终端用语 |
| --- | --- |
| `/pmp` | 按交付组队 |
| `F9` 或 `/next` | 跳到等你处理的第一件事 |
| `off` | 关闭思考 |
| 不能关闭思考的型号最低档 | 最少思考 |
| `workspace` | 工作区权限 |

**在做**（#284，最后核对 2026-12-23）继续迁移其余终端文案，检查旧称、手写间距和写死的中文。请五位第一次使用 Kiana 的用户解释 30 条常见提示和报错，目标每位理解至少 27 条。主要页面的宽度回归由 #309 覆盖。

`--tui-mode` 优先于显式 `tuiMode`。未设置时 Agent 使用普通屏幕，Work 使用全屏。主题根据当前明暗外观和终端色深选择，支持真彩色、256 色、16 色和无色。编辑器按字形簇和显示列处理中文、组合字符和多行粘贴。`Enter` 提交和 `Ctrl+J` 换行分开。屏幕渲染在右侧保留一列，避免终端自动折行滚屏。

[本地队列](../../crates/kiana-coding-agent/src/terminal_ui/composer.rs)最多保留 16 条普通文字。Agent 用 `Tab` 加入，私人管家首页在回复时用 `Enter` 加入。队列保存目标会话、工作焦点、模型和计划模式，发送前复核。如果目标改变，先暂停并提示用户取回。队列内容不会当命令、审批决定或成员指令执行。暂存和撤销记录只跟随所在的草稿，退出终端时释放。

[鼠标输入](../../crates/kiana-coding-agent/src/terminal_ui/mouse.rs)复用 `kiana-tui` 的 SGR 解析。普通屏幕和全屏都启用按键跟踪与 SGR 坐标，退出时先关闭跟踪。`Ctrl+\` 切换终端选字。`TERM=dumb` 或 `KIANA_TUI_MOUSE=0` 启动时关闭跟踪。

渲染时按终端显示列为可见控件登记操作和范围，子视图按自身尺寸裁剪，再平移到父视图。左右分栏分别处理滚轮。点击要求左键在同一格按下、松开。窗口尺寸变化会取消尚未完成的点击。[Agent](../../crates/kiana-coding-agent/src/agent_tui/pointer.rs) 打开审批卡时只登记卡片操作，选择和确认分别处理。[Work](../../crates/kiana-coding-agent/src/app/work_tui/pointer.rs) 通过条目编号定位成员、步骤和任务。消息、模型输出与粘贴内容不参与按钮识别。

## Bridge 演进

有兼容需求时可显式设置 `KIANA_TERMINAL_CLIENT=external`，仅会话视图才会调用 [codex_ui](../../crates/kiana-coding-agent/src/codex_ui/mod.rs)。此时按 `KIANA_CODEX_BIN`、同目录 `kiana-codex`、`PATH` 中的 `codex` 依次寻找兼容客户端，使用带短期凭据的本机 WebSocket。只设置程序路径不会切换默认界面。个人团队工作台的路由优先。默认安装和日常使用无需该客户端。

兼容客户端的上游 revision 记录在 `third_party/codex/REVISION`，构建工具为 `scripts/build_codex_ui.py`。打包此组件时保留修订校验、补丁记录、许可证和 NOTICE。真实渠道名、模型标识与第三方版权归属保持原值。

## 界面与动效检查点

Unix PTY 排版矩阵使用正式终端入口、隔离档案和本机模拟模型，在 60、80、120、200 列各检查中英文的 Agent、设置、帮助、会话列表、模型、命令审批、Work 管家、进行中和团队。测试读取每次绘制的行和显示列，检查右侧留白、完整快捷键、Work 待处理数、标签点击位置、分栏、帮助列与中英文混排表格。单独的 25×19 场景验证思考强度、保存范围与确认键在窄窗口里可点，并读取写入的设置确认结果。

新增 Work 主页面、Agent Picker 或子面板时，编译会要求在各自 `mod.rs` 文件末尾登记。需要纳入主要排版回归的路由同时加到 [`layout.rs`](../../crates/kiana-coding-agent/tests/u3_terminal_support/layout.rs) 的 `Surface` 和操作路径。专题面板继续由对应的功能测试验证。相关改动会触发 `precheck.py` 编译档中的排版矩阵，Linux CI 的工作区集成测试也运行该用例。

历史回归分别提取了 `8fd47d25` 和 `35bf28bc` 修复前后的渲染代码，使用同一份现行 `kiana-tui` 依赖做隔离验证。修复前的 25 列模型范围行出现多余的省略号，表格标题行仍是 Markdown 原文。修复后的源码通过了保存范围、点击坐标和表格列对齐检查。当前矩阵另外用最新构建的可执行文件从正常入口验证这些场景。

- [ ] 使用隔离档案打开 Agent 和 Work，检查目录、身份、模型以及无模型时的操作。默认路径不执行外部客户端。
- [ ] 在宽屏、窄屏、无色、tmux 和 screen 中检查中文输入、粘贴、光标、缩放、停止和退出。
- [ ] 检查左右分栏滚动、鼠标选字切换、按下后缩放、重复点选审批选项和退出后的终端恢复。
- [ ] 逐项验证命令、文件、问题卡、计划版本与拒绝理由，检查实际文件和模型收到的工具结果。
- [ ] 验证工作台切换保留各自草稿，定位和预览不触发运行或验收。核对团队状态、工单和下游结果。

在构建主程序后，指定 `KIANA_TEST_BIN` 指向刚构建的 `kiana`，运行以下回归。Python 用例使用临时目录和本机模拟模型。Rust 终端用例在 Unix PTY 上运行。单独测量启动速度时使用 `--ignored --nocapture` 并注明构建类型。

```bash
cargo test -p kiana-coding-agent --tests -- u3_terminal::
python3 scripts/test_agent_tui.py
python3 scripts/test_agent_preferences.py
python3 scripts/test_interaction_tui.py
python3 scripts/test_terminal_mouse.py
python3 scripts/test_work_navigation_tui.py
python3 scripts/test_work_team_tui.py
```
