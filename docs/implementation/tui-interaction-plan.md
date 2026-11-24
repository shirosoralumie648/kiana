# Kiana 终端交互改进计划

本轮改进浏览后台任务、在模型工作期间继续输入和等待长回复这三个场景。设计依据见[参考项目调研](../research/tui-reference-survey.md)。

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

### 本轮验收

2026-11-24 在真彩色终端配置下运行两个改动 crate 的测试，2,386 项通过，6 项跳过。可用下列命令复核颜色快照和交互用例。

```sh
env -u NO_COLOR COLORTERM=truecolor TERM=xterm-256color cargo nextest run --offline -p kiana-interactive -p kiana-tui
```

用本地模拟模型驱动 CLI 伪终端，验证了宽屏英文和窄屏中文输入提示、运行中耗时、完整回复及 `/tasks` 开关。宽屏还执行了一条输出固定文本的后台任务，从已结束分组进入详情，读取了实际输出文件。中文窄屏使用 `KIANA_REDUCE_MOTION=1`。
