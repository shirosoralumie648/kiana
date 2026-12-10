# Kiana 终端交互改进计划

第一轮改进后台任务浏览、在模型工作期间继续输入，以及等待长回复的反馈。第二轮覆盖单条队列操作、会话预览、复制代码、读屏审批和 MCP 管理。设计依据见[参考项目调研](../research/tui-reference-survey.md)。

| 工作项 | 预期行为 | 验收方式 |
| --- | --- | --- |
| 后台任务 | `/tasks` 按真实任务状态分组，优先展示需要查看的异常。宽屏可边选任务边看详情，窄屏用 `Tab` 切换。 | 有多个状态、长名称或窄窗口时，选择仍指向同一个任务。只取消选中的可取消任务。 |
| 输入对象与队列 | 在输入区标出普通消息发往的会话，并随空闲、运行或压缩状态提示发送、引导和排队操作。读取有效键位，兼顾中英文、窄屏和扩展编辑器。 | 各种状态下的提示对应真实按键和接收者。命令或 Shell 草稿收起通用消息提示。 |
| 动效与流式反馈 | 打开任务面板时给出简短过渡。工作中显示耗时，减少动效时仍能辨认活动状态。突发回复及时显示，避免逐片段积压重绘。 | 验证关闭动效、长等待、连续输出、窗口变窄及结束回合后的表现。 |

### 实现和验证入口

- 任务列表、详情、筛选、刷新与取消见[任务面板回归测试](../../crates/kiana-interactive/tests/components_tasks_dialog.rs)。
- 普通消息、运行中的引导与跟进见[会话事件测试](../../crates/kiana-interactive/tests/interactive_mode_events.rs)，替换编辑器见[扩展交互测试](../../crates/kiana-interactive/tests/interactive_mode_extension_ui.rs)。
- 边框和工作计时的测试使用可控时钟。突发回复的用例验证同一内容块保留最新快照，并在消息结束事件前交付。[面板动效](../../crates/kiana-interactive/src/components/panel_opening.rs) · [工作指示](../../crates/kiana-interactive/src/components/status_indicator.rs) · [流式事件](../../crates/kiana-interactive/src/interactive_mode/events.rs)

实际键位与操作说明见[交互模式指南](../guide/interactive-mode.md)。

### 第一轮验收

2026-11-24 在真彩色终端配置下运行两个改动 crate 的测试，2,386 项通过，6 项跳过。可用下列命令复核颜色快照和交互用例。

```sh
env -u NO_COLOR COLORTERM=truecolor TERM=xterm-256color cargo nextest run --offline -p kiana-interactive -p kiana-tui
```

用本地模拟模型驱动 CLI 伪终端，验证了宽屏英文和窄屏中文输入提示、运行中耗时、完整回复及 `/tasks` 开关。宽屏还执行了一条输出固定文本的后台任务，从已结束分组进入详情，读取了实际输出文件。中文窄屏使用 `KIANA_REDUCE_MOTION=1`。

## 第二轮计划

| 场景 | 实施目标 | 验收条件 |
| --- | --- | --- |
| 改第二条排队消息 | 在当前会话按条编辑或删除，保留批量取回操作。 | 两条文本相同也能分别选中。操作过期时提示，并保留其他消息的类型和顺序。 |
| 快速浏览历史会话 | `/resume` 让文件预览在后台加载，并合并快速移动产生的请求。 | 慢文件不会阻塞方向键。关闭预览或换到新会话后，旧结果无法覆盖屏幕。 |
| 复制对话里的代码 | `/copy code` 从 Markdown 原文选取围栏代码块。 | 同一块代码在宽、窄终端得到一致文本。覆盖缩进、空行和不同换行符。 |
| 用读屏软件完成审批 | 提供可选的线性呈现，读出请求、可选动作与当前选择，模型工作时使用稳定的文字。 | 验证移动选择、决定、返回输入的顺序，并核对危险动作仍需显式确认。 |

### 对标审查与实施分工

主对话负责确定范围、分派和验收。三名 GPT-6.2-Astra 审查者分别沿队列消费、设置及工具管理、审批及复制呈现追踪实际调用，形成下列工单。GPT-6.2-Sol 负责实现并补回归用例。

| 已核实的差距 | 可借鉴的具体行为 | Sol 实施范围与验收条件 |
| --- | --- | --- |
| 压缩结束重放时，首条 A 尚未完成预检，后续 B 就可能进入空闲 agent 的队列。若 A 启动失败，下次无关请求可能先消费 B。 | Codex 根据真实回合状态推进输入。[队列消费](https://github.com/openai/codex/blob/f64f003d985ae59e82b4c63b37fe8c494d203ce9/codex-rs/tui/src/chatwidget/input_flow.rs) | 按首条的预检、接管或启动结果移交后续消息。失败时 A/B 顺序及类型仍可见，正常路径逐条投递一次。 |
| 无参 `/mcp` 打开只有配置快照的原生面板，已连接服务的状态和工具在这个入口不可见。内置扩展另有实时管理器。 | Codex 的工具清单取自运行时发现结果。[MCP 展示](https://github.com/openai/codex/blob/f64f003d985ae59e82b4c63b37fe8c494d203ce9/codex-rs/tui/src/history_cell/mcp.rs) | 从命令入口接到 Kiana 已有的实时管理动作。用本地 MCP 服务验证可见工具，检查无扩展回退和登录子命令。 |
| 代码块预览可带入不可见的双向控制符，读屏审批正文也可能带入终端控制字符。 | Codex 在终端标题中显式识别控制字符。[字符分类](https://github.com/openai/codex/blob/f64f003d985ae59e82b4c63b37fe8c494d203ce9/codex-rs/tui/src/terminal_title.rs) | 将这些字符在预览和审批里显示为可读转义。覆盖普通阿拉伯文、组合表情、审批多行结构，并验证复制结果保留原文。 |

### 第二轮验收

- **队列与复制**　在 42 列与 125 列的 CLI 伪终端里，模型工作时连续排入两条相同文本，用 `/queue` 删除选中项，再从回复中复制代码。另在 80 列终端通过独立 X11 剪贴板读取实际结果，逐字节核对了缩进、空行和 CRLF。缺少模型密钥的回归用例还验证了压缩后的两条消息均可取回，普通新请求不会消费它们，恢复配置后按原顺序各投递一次。[会话队列测试](../../crates/kiana-session/tests/agent_session_queue.rs) · [压缩重放测试](../../crates/kiana-interactive/tests/interactive_mode_events.rs) · [复制测试](../../crates/kiana-interactive/src/interactive_mode/commands/copy_code.rs)
- **会话预览**　用两份包含不同尾部消息的 JSONL 启动 `kiana --resume`，展开预览后用方向键切换，终端显示各自的尾部消息。组件测试借助可控的慢读取验证旧结果和关闭后的结果会被忽略。[预览实现与并发测试](../../crates/kiana-interactive/src/components/session_selector.rs) · [选择器测试](../../crates/kiana-interactive/tests/components_session_selector.rs)
- **读屏审批**　在 Linux 的 VTE 终端中启用 `KIANA_SCREEN_READER=1`，让本地模拟模型请求运行 `printf reader-check`。Orca 的语音输出日志记录了请求和选项，向下移动后读出第二项。按 Esc 拒绝后能在输入框继续写草稿。测试使用英文界面和虚拟音频输出。[审批呈现与测试](../../crates/kiana-interactive/src/render_core/approval.rs) · [静态工作提示测试](../../crates/kiana-interactive/src/components/status_indicator.rs)
- **MCP 管理**　在常规和全屏 CLI 中连接仓库自带的 Node stdio 服务。两种模式都能看到已连接的服务与 `echo` 工具，每按一次 Enter 就显示对应页面。停用和重新启用后分别核对了 `mcp.json`，按 Esc 退回编辑器后可提交 `/session`。验收中还修复了弹窗事件在错误线程派发导致的退出，以及异步翻页后必须再按一次键才能刷新的问题。[stdio 测试服务](../../crates/kiana-extensions/tests/fixtures/mcp_cli/stdio-server.mjs) · [管理面板回归](../../crates/kiana-interactive/tests/interactive_mode_panels.rs)

2026-11-24 使用锁定依赖离线构建 CLI。当时六个 crate 的验收共 4,836 项通过、11 项跳过。下方命令使用现有 crate 名复核，同一命令涵盖已并入 `kiana-extensions` 的内建扩展。MCP 登录命令验证了不存在的服务器会返回扩展提示；真实账号的 OAuth 授权流程未验证。

```sh
env -u NO_COLOR COLORTERM=truecolor TERM=xterm-256color cargo nextest run --locked --offline \
  --profile ci --test-threads 6 -p kiana-agent-core -p kiana-session -p kiana-tui \
  -p kiana-interactive -p kiana-extensions
```

## 第三轮计划

2026-11-25，三名 GPT-6.2-Astra 分别检查权限面板、会话导航和命令反馈。主对话把以下三个可复现问题交给 GPT-6.2-Sol，验收使用临时工作区、会话文件和设置。

| 操作与缺口 | 参考行为与实现范围 | 验收 |
| --- | --- | --- |
| 在 `/permissions` 的 Workspace 页选中设置提供的目录，按 `d`、`y` 总是报不支持。新增时，格式错误的 `addDirs` 也可能被当成成功。 | Codex 将命令行追加的可写根作为独立配置输入，Gemini 会将目录变更错误反馈给用户。Kiana 应按来源修改配置，保存成功后同步本次会话的权限引擎和工具，保留 cwd 和独立授权。[Codex 配置](https://github.com/openai/codex/blob/44308610ef5cbc03d149707735878b0c8743b2df/codex-rs/core/src/config/mod.rs) · [Gemini 目录操作](https://github.com/google-gemini/gemini-cli/blob/03862c4164844c6cf8063b4cc48546ec1609cf2e/packages/cli/src/ui/commands/directoryCommand.tsx) | 可编辑目录删除后重启仍有效。cwd 与 CLI 根受保护；同一路径出现在多个来源时保留独立授权。配置形状错误、写盘失败时留在原操作界面，当前权限不变。 |
| 在 `/resume` 搜索两个同名会话后，右方向键用于移动搜索光标，用户无法打开选中会话的预览。 | 借鉴 Codex 为选中会话提供独立查看键的做法，为 Kiana 的两个会话选择器入口提供可重绑的预览键。[Codex 会话选择器](https://github.com/openai/codex/blob/44308610ef5cbc03d149707735878b0c8743b2df/codex-rs/tui/src/resume_picker.rs#L1683-L1703) | 在宽、窄屏筛选后选择第二项，打开其预览，再收起，搜索词和选中项均保留。搜索框内的方向键仍可编辑文本。 |
| 设置的 Shell 不可用时，`!pwd` 对应命令卡按成功收尾，错误另起一行。 | 借鉴 Codex 对未完成执行卡显式设置失败终态，在原卡结束动效并展示原因。正常退出、非零退出、取消和启动错误分别处理。[Codex 执行卡](https://github.com/openai/codex/blob/44308610ef5cbc03d149707735878b0c8743b2df/codex-rs/tui/src/exec_cell/model.rs#L188) | 用隔离配置指定不存在的 Shell；在同张命令卡看到命令和一次具体错误。正常与取消路径各自保留真实结果。 |

### 第三轮验收

- **目录权限**　在临时项目中分别删除 User、Project 和 Local 独立授权的目录，重新启动 CLI 核对结果和同文件的其他设置。为同一路径再传入 `--add-dir` 时，面板标为只读并保留原授权。另让本地模拟模型在同一个只读会话两次调用实际 `read` 工具，第一次读到临时文件，撤销目录后第二次收到拒绝。独立复核还覆盖了旧配置的 `null` 语义以及两个写入者同时首次创建设置文件时的合并。[面板回归](../../crates/kiana-interactive/tests/interactive_mode_commands.rs) · [设置写入回归](../../crates/kiana-config/tests/settings_permissions.rs)
- **搜索后的预览**　两份临时 JSONL 使用相同搜索词和不同的尾部标记。115 列的 `kiana --resume` 和 42 列聊天内的 `/resume` 均能打开第二项、收起并再次打开。将预览重绑为 F4 后也能读取同一项。[选择器回归](../../crates/kiana-interactive/tests/components_session_selector.rs)
- **命令卡**　使用无效的临时 `shellPath` 提交 `!pwd`，在该命令卡边框内看到了唯一一条 Shell 启动错误。使用有效 Shell 分别验证成功、退出码 7 和 Esc 取消。[命令卡实现与测试](../../crates/kiana-interactive/src/components/bash_execution.rs)

## 第四轮计划

第三轮给会话预览增加独立按键后，Astra 又沿用户寻找快捷键的路径检查了 `/hotkeys`。现有帮助手写列出部分操作，已经可用的全屏对话搜索、切换匹配、提示词跳转和会话选择器预览均缺少说明。

Sol 在这份帮助中按界面标明操作，读取本机实际键位。验收覆盖默认键、重绑、解绑和两个上下文，原有的扩展快捷键应继续可见。Codex 的帮助用同一份生效配置生成搜索操作的提示。[快捷键提示来源](https://github.com/openai/codex/blob/44308610ef5cbc03d149707735878b0c8743b2df/codex-rs/tui/src/bottom_pane/chat_composer.rs#L838) · [搜索帮助](https://github.com/openai/codex/blob/44308610ef5cbc03d149707735878b0c8743b2df/codex-rs/tui/src/bottom_pane/shortcut_overlay.rs#L182)

### 第四轮验收

常规和全屏 CLI 都验证了默认和自定义键位。将预览改绑为 F4、全屏搜索改绑为 F8，再解除“下一条提示词”的绑定后，帮助分别显示 F4、F8 和 `Unbound`。同一配置下，F4 能在筛选后的会话列表打开预览。[命令帮助](../../crates/kiana-interactive/src/interactive_mode/commands/misc.rs) · [输出回归](../../crates/kiana-interactive/tests/interactive_mode_commands.rs)

11 月 25 日按锁定依赖离线构建了 CLI。第三、四轮合并验收覆盖四个受影响的 crate，共 2,972 项通过、5 项跳过。

```sh
env -u NO_COLOR COLORTERM=truecolor TERM=xterm-256color cargo nextest run --locked --offline \
  --profile ci --test-threads 6 -p kiana-config -p kiana-policy -p kiana-session -p kiana-interactive
```
