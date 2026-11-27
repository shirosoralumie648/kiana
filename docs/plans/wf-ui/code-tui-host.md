# TUI 与宿主协议代码现状

> 生成日期：2026-11-27（分支 `integration-hardening` 工作树）
> 读者：Work 交互面设计（模块 30 TUI、模块 31 Desktop）及其旧计划修订者
> 方法：直接阅读本仓库源码与规范。所有 `path:line` 均来自当前工作树；没有使用外部资料，因此本文不含网络来源。少数由代码结构推断、未逐条运行验证的结论会明确标注“推断”或“unverified”。

## 0. 结论速览

1. 终端 UI 基础设施成熟：`kiana-tui`（约 70,173 行）提供组件协议、主屏/备用屏两套渲染器、布局引擎、键位、图片、搜索与选择；`kiana-interactive`（约 83,282 行，其中 `components/` 约 44,554 行）在此之上提供对话流、编辑器、48 个业务组件。
2. 渲染是**宿主驱动**的：没有内部事件循环，宿主每 10 ms `pump_events`，渲染至少间隔 16 ms；Work 的实时状态必须通过 `request_render` 在 UI 线程触发。
3. 主屏渲染器**按行差分**；备用屏渲染器使用 alt screen + 布局引擎，整帧合成后重绘。两种模式都发同步输出序列；主屏把历史留在终端 scrollback，备用屏有应用内滚动、选择、搜索、鼠标。
4. 键位是“47 个 `tui.*` + 4 个覆盖 + 43 个 `app.*` = 90 个 id”，线程本地管理器，配置可改键；默认键存在大量跨上下文冲突（ctrl+p / ctrl+s / ctrl+a / ctrl+o / ctrl+t / ctrl+d 等），Work 必须新增独立上下文而不是复用同名动作。
5. 选择器/对话框统一经 `show_selector` 挂到编辑器容器，`done()` 通过 `spawn_local` 延迟恢复编辑器；通知只有内联状态行、备用屏 Flash、OSC 9、OSC 7501、footer/状态指示器，**没有全局收件箱/未读模型**。
6. 已有 Work UI 只有 headless 文本：`/work` 在 `PANEL_COMMANDS` 中标记 `tui: false`，执行后把纯文本写进聊天区；`/permissions`、`/tasks` 才是真正的 TUI 面板。
7. RPC 已有 6 个 `work.*` 字符串分发命令（approvals / approve / deny / verify / accept / reject），但**不在 `RpcCommandType`、不在 spec、不被 `get_commands` 发现**；缺 list/create/status/runs/submit/close/fork/use，也没有 Work 事件类型与 Work 快照。
8. `AgentSessionEvent` 有 28 个线上事件类型，全部是 agent/message/tool/permission 语义，**没有 Work 生命周期、回执、事实过期、预算、收件箱事件**；审批记录以 custom entry（`kiana.approval.request/decision/execution`）落盘，宿主只能通过通用 `entry_appended` 等间接观察（推断，接入时需确认）。
9. `event_feed` + daemon 已具备多客户端事件流：seq、Durable/Volatile 通道、重放、丢弃队列、SSE/WS/REST、15 s 心跳，可作为桌面/多设备传输底座，但只发布会话事件。
10. 仓库没有 `desktop/`、没有 `kiana-host` crate、未发现 Tauri 依赖；桌面决策（Tauri 2 + React + sidecar stdio JSONL）尚无任何代码，模块 31 需要从协议开始定义。
11. `render_core` 是实验层：只有乐观 pending-user 队列经 `KIANA_NEXT_RENDER_CORE`（默认开）接入；FrameWriter/TranscriptLedger/approval/modal 无生产调用点，不能当作可依赖的现有架构。
12. 技术底线：单线程 `LocalSet`、组件 `!Send`（`Rc`/`RefCell`）、取消用 `CancellationToken`、落盘/协议/模型 JSON 用 `kiana-json`、不升级依赖、新增依赖同步 `ARCHITECTURE.md` 附录 A、Tauri 依赖不进根 workspace。

---

## 1. 组件清单与职责

### 1.1 `kiana-tui`：协议、渲染器与基础组件（约 70,173 行）

#### 1.1.1 核心协议与状态

| 符号 | 位置 | 职责 |
| --- | --- | --- |
| `Component` trait | `crates/kiana-tui/src/tui.rs:363` | 对象安全渲染单元：`render(width) -> Vec<String>`、`handle_input`、`handle_mouse`、`invalidate`；不要求 `Send` |
| `Focusable` trait | `crates/kiana-tui/src/tui.rs:503` | 焦点目标；与 accept/cancel、焦点原因相关 |
| `Tui` trait | `crates/kiana-tui/src/tui.rs:937` | 在 Component 之上增加 `start`/`stop`/`render_now`、顶层子项、焦点、overlay |
| `TuiBase` | `crates/kiana-tui/src/tui.rs:2325` | 两个渲染器共享的持有状态：overlay 栈、焦点状态机、输入队列、渲染调度 |
| `TuiMode` | `crates/kiana-tui/src/tui.rs:911` | `Regular`（主屏）/ `Fullscreen`（备用屏） |
| `RenderDecision` | `crates/kiana-tui/src/tui.rs:2056` | `Idle` / `Now` / `Wait` 渲染决策 |
| `request_render` | `crates/kiana-tui/src/tui.rs:1009`、`:3240` | 组件/宿主请求重绘；在 UI 线程调用 |
| `render_decision` | `crates/kiana-tui/src/tui.rs:3277` | 计算当前该不该出帧 |
| `MIN_RENDER_INTERVAL_MS` | `crates/kiana-tui/src/tui.rs:4271` | 16 ms 最小渲染间隔 |
| `TuiMouseEvent` / `TuiMouseEventResult` | `crates/kiana-tui/src/tui.rs:118` / `:160` | 鼠标事件与消费结果 |
| `is_focusable`、`Container`、overlay 类型 | `crates/kiana-tui/src/index.rs:173-179` | 焦点判定、子项容器、overlay 锚点/边界/句柄 |
| 公共导出面 | `crates/kiana-tui/src/index.rs:1-202` | 176 个符号（91 运行时 + 85 类型）；新增公开符号必须在此补 `pub use` |

#### 1.1.2 渲染器与布局

| 模块 | 位置 | 职责 |
| --- | --- | --- |
| 主屏渲染器 | `crates/kiana-tui/src/main_screen.rs`（2,097 行） | 写主屏/scrollback；首帧全量、后续按行差分；`flush_pending_render` 555、`do_render` 957、`compute_line_diff` 1368、整屏回退计数 437 |
| 备用屏渲染器 | `crates/kiana-tui/src/alt_screen.rs`（5,113 行） | alt screen（`ENTER_ALT_SCREEN` 127，`ESC[?1049h`）、全屏布局、滚动、选择、搜索、鼠标、图片、flash；`TuiAltScreenOptions` 249、`TuiAltScreen` 1209、`take_render_decision_now` 1462、`full_redraw` 4535 |
| 备用屏搜索 | `crates/kiana-tui/src/alt_screen_search.rs` | 全文搜索索引、匹配、搜索框 |
| 布局帧 | `crates/kiana-tui/src/layout.rs:102/140/202/240/327` | `LayoutRect`、`LayoutBox`、`LayoutFrame`、`ScrollbarGeometry`、`measure_height` |
| 布局节点 | `crates/kiana-tui/src/layout_node.rs:78-416` | `LayoutViewport`、`StackLayoutEntry/Type/Align/Node`、`Overscroll`、`ScrollbarVisibility`、`ScrollViewControl`、`ScrollLayoutState/Timers/Node`、`LayoutNode`、`LayoutComponent` |
| 滚轮换算 | `crates/kiana-tui/src/wheel.rs` | 滚轮事件换算成行数 |
| 文本子系统 | `crates/kiana-tui/src/text.rs` | 显示宽度、ANSI/OSC 扫描、换行、截断、按列切片；CJK/泰/老/高棉词词典（`text_tables.rs`、`word_dict.rs` 为私有） |
| Markdown / LaTeX | `crates/kiana-tui/src/markdown.rs`、`latex.rs` | marked 等价 lexer/renderer；LaTeX 渲染 |
| 补全与模糊匹配 | `crates/kiana-tui/src/autocomplete.rs`、`fuzzy.rs` | `@` 文件、斜杠命令、路径补全；模糊过滤 |
| 颜色 | `crates/kiana-tui/src/colors.rs`、`terminal_colors.rs`、`oklab.rs` | 颜色解析、ANSI 拼接、Oklab/OKHSL |

#### 1.1.3 `kiana-tui::components` 基础组件（16 个）

| 组件 | 位置（文件行数） | 职责 |
| --- | --- | --- |
| `Editor` | `crates/kiana-tui/src/components/editor/mod.rs:858`（5,273） | 多行编辑器：光标/选区、kill ring、撤销、粘贴、补全、提交；`EditorTui` 705、`Options` 695 |
| `Input` | `crates/kiana-tui/src/components/input.rs:94`（935） | 单行输入 |
| `SelectList` | `crates/kiana-tui/src/components/select_list.rs:203`（721） | 通用列表选择：过滤、激活、布局选项 |
| `SettingsList` | `crates/kiana-tui/src/components/settings_list.rs:247`（887） | 设置项列表与行内编辑 |
| `ScrollView` | `crates/kiana-tui/src/components/scroll_view.rs:542`（863） | 子项滚动视口、滚动条、跟随末尾、滚动控制 |
| `Stack` / `VStack` / `HStack` | `components/stack.rs`（717）、`v_stack.rs:188`、`h_stack.rs:219` | 纵向/横向组合与栈布局 |
| `Box` | `crates/kiana-tui/src/components/box_component.rs:433` | 边框/内边距容器（导出名 `Box`） |
| `Text` | `crates/kiana-tui/src/components/text_component.rs:234` | 样式文本行 |
| `TruncatedText` | `crates/kiana-tui/src/components/truncated_text.rs:130` | 按宽度截断 |
| `Loader` / `CancellableLoader` | `components/loader.rs`（729）、`cancellable_loader.rs:234` | 旋转指示与可取消加载 |
| `Markdown` | `crates/kiana-tui/src/components/markdown/mod.rs`（903） | Markdown → ANSI 行 |
| `Image` | `crates/kiana-tui/src/components/image.rs`（789） | Kitty/iTerm2 图片组件 |
| `MouseRegion` | `crates/kiana-tui/src/components/mouse_region.rs:86` | 鼠标命中区域与回调 |
| `Spacer` | `crates/kiana-tui/src/components/spacer.rs:76` | 空白占位 |

#### 1.1.4 终端、输入、键位、通知等支撑模块

| 模块 | 位置 | 职责与要点 |
| --- | --- | --- |
| `terminal` | `crates/kiana-tui/src/terminal.rs`（2,370） | `ProcessTerminal` 705；stdin 读取线程 744/2166；`poll_input` 889、`poll_resize` 942；`with_output` 可无线程 687/787 |
| `terminal_colors` | `crates/kiana-tui/src/terminal_colors.rs` | `Terminal` trait、`Color`、`TextStyle`、`TerminalColors`、`ProgramStatus`；serde 字段名即 JSON 形状 |
| `terminal_image` | `crates/kiana-tui/src/terminal_image.rs`（2,545） | 能力探测 1182/1216/1225；Kitty/iTerm2 编码、OSC 8 链接；默认单元格 9x18（39/71/2018/2086）；环境覆盖见 1177-1179 |
| `keys` | `crates/kiana-tui/src/keys.rs` | legacy 与 Kitty 协议按键解析、修饰键、release/repeat |
| `stdin` | `crates/kiana-tui/src/stdin.rs` | 输入分片缓冲，拼出完整转义序列/粘贴 |
| `keybindings` | `crates/kiana-tui/src/keybindings.rs`（851） | 47 个 `tui.*` id（68）、`KeybindingsManager` 466、线程本地 `get_keybindings` 644 / `set_keybindings` 635、冲突报告 |
| `flash` | `crates/kiana-tui/src/flash.rs`（198） | 备用屏顶部瞬时消息栈；`DEFAULT_DURATION_MS` 1000；懒截止时间，由宿主合成 |
| `program_status` | `crates/kiana-tui/src/program_status.rs` | OSC 7501 程序状态；`MAX_MESSAGE_BYTES` 2048 |
| `editor_component` | `crates/kiana-tui/src/editor_component.rs` | 可替换编辑器契约 `EditorComponent` |
| `native` | `crates/kiana-tui/src/native.rs` | 平台层：剪贴板、修饰键、VT 输入；feature 门控（x11/darwin/win32），默认无原生剪贴板 |

### 1.2 `kiana-interactive`：交互模式与业务组件（约 83,282 行）

#### 1.2.1 核心模块

| 模块 | 位置 | 职责 |
| --- | --- | --- |
| `InteractiveMode` | `crates/kiana-interactive/src/interactive_mode.rs:3003`（init）、`:3297`（`run`） | 交互模式状态机：构造渲染器、挂载组件、`get_user_input() -> session.prompt()` 循环；类型是 `Rc<RefCell<...>>`，有借用纪律 |
| 渲染器组合根 | `crates/kiana-interactive/src/tui_renderer.rs:814`（`create_interactive_tui`）、`:1407`（`InteractiveTuiReference`） | 按 `tui_mode` 组装主屏/全屏渲染器；`pump_events` 328/987；模块文档 42 说明“每 10 ms 轮询一次”；`children()` 为文档化 panic 路径，取子项用 `take_children` |
| 聊天视口 | `crates/kiana-interactive/src/chat_viewport.rs:50`（Options）、`:106`（create） | 根布局：transcript `ScrollView`（跟随末尾）+ 底部 dock（pending/status/editor/footer）；编辑器容器承载选择器 |
| 命令与选择器编排 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs`（1,305） | `run_after_dispatch` 88、`SelectorCreation` 180、`show_selector` 231、`setup_key_handlers` 416、`dispatch_submit` 881 |
| 面板命令桥 | `crates/kiana-interactive/src/interactive_mode/commands/panels.rs`（69） | `/work`、`/restore` 异步执行后写聊天区；`/permissions`、`/tasks`、`/queue` 打开 TUI 面板 |
| 任务面板桥 | `crates/kiana-interactive/src/interactive_mode/commands/tasks.rs`（178） | 异步取快照后 `mount_tasks_selector` + `show_selector`；取消/刷新 `spawn_local`；`Weak` 槽位 |
| 队列面板桥 | `crates/kiana-interactive/src/interactive_mode/commands/queue.rs`（189） | 管理队列选择器 |
| 渲染/状态输出 | `crates/kiana-interactive/src/interactive_mode/render.rs`（2,106） | `show_status` 1306、`show_error` 1396、`show_panel_text` 1420、`show_warning` 1438、新版本通知 1464 |
| 通知事件 | `crates/kiana-interactive/src/interactive_mode/events.rs`（1,340） | `should_notify_turn_end` 127、`notify_turn_end` 231-238（OSC 9）、`notify_background_task_completed` 248-257；调用点 357/734 |
| 扩展 UI | `crates/kiana-interactive/src/interactive_mode/extension_ui/mod.rs`（2,944）、`widgets.rs`（1,676） | 内部 `UiRequest` 578 共 23 个变体（Notify/SetStatus/SetWorking/SetWidget/SetFooter/SetHeader/SetTitle/PasteToEditor/SetEditorText/AddAutocomplete/Select/Input/Editor/CustomStart/PermissionCard 等），远多于 RPC 暴露的 9 个方法 |
| 生命周期 | `crates/kiana-interactive/src/interactive_mode/lifecycle.rs`（941） | 关停路径直接 `std::process::exit`，不展开栈、不跑 `Drop` |
| 输入 | `crates/kiana-interactive/src/interactive_mode/input.rs`（638） | 输入循环与提交/取消路由 |
| 实验渲染核心 | `crates/kiana-interactive/src/render_core/`（`frame` 609、`history` 413、`transcript` 609、`pending_user` 256、`approval` 1110、`modal` 865、`i18n` 903、`mod` 63） | 只有 pending-user 队列经 `KIANA_NEXT_RENDER_CORE`（默认开）接入；FrameWriter/TranscriptLedger 无生产调用点 |
| 渲染核心宿主 | `crates/kiana-interactive/src/interactive_mode/render_core_host.rs`（434） | 实验层与交互模式之间的桥 |

#### 1.2.2 业务组件（48 个 barrel，按用途分组）

barrel 位于 `crates/kiana-interactive/src/components/index.rs`（166 行），并再导出 `kiana-ui-kit` 9 个共用小件（BorderedLoader、CountdownTimer、`render_diff`、DynamicBorder、key hint、kiana_logo、ThemedText、VisualLinePreview、truncate_to_visual_lines）。新增组件需要新建模块并在 barrel 再导出；`public_api` 测试断言类型同一性。

**消息与执行展示**

| 组件 | 位置 | 职责 |
| --- | --- | --- |
| `user_message` | `components/user_message.rs:89`（280） | 用户消息块 |
| `assistant_message` | `components/assistant_message.rs:79`（455） | 助手消息块 |
| `tool_execution` | `components/tool_execution.rs:359`（1,254） | 工具调用/结果的流式展示 |
| `bash_execution` | `components/bash_execution.rs:149`（535） | Bash 执行展示 |
| `thinking_selector` | `components/thinking_selector.rs:170`（438） | 思考级别选择 |
| `compaction_summary` | `components/compaction_summary.rs`（348） | 压缩摘要 |
| `branch_summary` | `components/branch_summary.rs`（214） | 分支摘要 |
| `custom_message` / `custom_entry` | `components/custom_message.rs`（252）、`custom_entry.rs`（245） | 自定义消息/会话条目展示 |
| `skill_invocation` | `components/skill_invocation.rs`（257） | 技能调用展示 |
| `markdown_transform` | `components/markdown_transform.rs`（242） | Markdown 转换 |
| `mermaid` | `components/mermaid.rs`（3,005） | Mermaid 图渲染 |

**选择器、设置与对话框**

| 组件 | 位置 | 职责 |
| --- | --- | --- |
| `PermissionsDialog` | `components/permissions_dialog.rs:878`（2,611；Options 849） | 权限审批卡片：允许/拒绝/永久允许，键盘与回调；fail-closed 语义 |
| `TasksDialog` | `components/tasks_dialog.rs:636`（2,012；Row 233、Snapshot 371、Callbacks 599、Options 624） | 后台任务快照、取消/刷新回调、异步刷新 |
| `TreeSelector` | `components/tree_selector.rs:3068`（3,357） | 会话树导航与选择 |
| `SessionSelector` | `components/session_selector.rs:2515`（3,261） | 会话选择/恢复；另有 `session_selector_search.rs`（1,575） |
| `SettingsSelector` | `components/settings_selector.rs:1735`（3,050） | 设置分组与编辑 |
| `ConfigSelector` | `components/config_selector.rs`（2,573） | 配置项选择 |
| `ModelSelector` | `components/model_selector.rs:1331`（1,566） | 模型选择 |
| `ScopedModelsSelector` | `components/scoped_models_selector.rs`（1,200） | 作用域模型选择 |
| `ThemeSelector` | `components/theme_selector.rs:74`（174） | 主题选择 |
| `TrustSelector` | `components/trust_selector.rs:116`（351） | 项目信任选择 |
| `LoginDialog` | `components/login_dialog.rs:310`（953） | 登录流程 |
| `OAuthSelector` | `components/oauth_selector.rs`（522） | OAuth 选择 |
| `McpDialog` | `components/mcp_dialog.rs:551`（1,382；Snapshot 219、Callbacks 446、Options 472） | MCP 服务器状态/操作 |
| `FirstTimeSetup` | `components/first_time_setup.rs`（630） | 首次启动向导 |
| `SettingsSubmenu` | `components/settings_submenu.rs`（1,098） | 设置子菜单 |
| `UserMessageSelector` | `components/user_message_selector.rs`（428） | 选择历史用户消息 |
| `ShowImagesSelector` | `components/show_images_selector.rs`（202） | 图片列表 |
| `ExtensionSelector` / `ExtensionEditor` / `ExtensionInput` | `extension_selector.rs`（350）、`extension_editor.rs`（350）、`extension_input.rs`（327） | 扩展 UI 选择/编辑/输入 |
| `CustomEditor` | `components/custom_editor.rs:110`（931；Options 100） | 扩展自定义编辑器 |
| `PanelOpening` | `components/panel_opening.rs:8/24`（109） | 面板打开动画：50 ms 步进 + `spawn_local` + `request_render` |

**指示器、页脚与杂项**

| 组件 | 位置 | 职责 |
| --- | --- | --- |
| `FooterComponent` | `components/footer.rs:471`（1,059） | 页脚：模型、权限模式、上下文、扩展状态等 |
| `StatusIndicator` | `components/status_indicator.rs`（1,135） | 工作/重试/压缩等状态指示 |
| `ApprovalModeIndicator` | `components/approval_mode_indicator.rs`（208） | 审批模式指示 |
| `Armin` / `EarendilAnnouncement` / `RadiusLoginSelector` | `armin.rs`（1,074）、`earendil_announcement.rs`（178）、`radius_login_selector.rs`（402） | 产品内公告/彩蛋/登录变体 |
| `EasterEgg3D` | `components/easter_egg_3d.rs`（3,728） | 3D 彩蛋 |

### 1.3 `kiana-rpc-print`：宿主协议（约 11,112 行）

| 模块 | 位置 | 职责 |
| --- | --- | --- |
| `rpc_types` | `crates/kiana-rpc-print/src/rpc_types.rs`（1,300） | `RpcCommandType` 84（33 变体，`ALL` 159）、`RpcResponse` 533、`RpcSessionState` 659、`RpcExtensionUIMethod` 776（9 方法）、扩展 UI 请求 807/响应 1018/1036 |
| `rpc_mode` | `crates/kiana-rpc-print/src/rpc_mode.rs`（3,555） | JSONL stdin/stdout 服务；字符串分发；实际 39 个 match 臂（文档写“33 个命令”，已漂移）；6 个 `work.*` 在 1392-1516；`get_commands` 1937 只返回 extension/prompt-template/skill |
| `json_event` | `crates/kiana-rpc-print/src/json_event.rs`（377） | `event_type_from_value` 135、`to_json_event` 153；`message_update` 投影键序 `type/usage/assistantMessageEvent` |
| `event_feed` | `crates/kiana-rpc-print/src/event_feed.rs`（844） | 多客户端事件流：容量 4096/48、`MAX_AHEAD` 1024、15 s 心跳、`server.connected`；`EventChannel` 59、`FeedEvent` 68、`WireEvent` 234、`publish` 356、`subscribe` 416；SSE/WS 帧与 durable 日志 |
| `daemon` | `crates/kiana-rpc-print/src/daemon.rs`（661） | HTTP 路由 `/events`（SSE 或 WebSocket）、`/events/latest?limit=N`、`/healthz`；除 healthz 外要求 bearer token；`channel_for_event_type` 439；`publish_json` 449 |
| `print_mode` | `crates/kiana-rpc-print/src/print_mode.rs` | 一次性 text/json 输出；`serialize_wire_line` / `serialize_event_line` |

### 1.4 `kiana-session`：面板命令与 Work 后端（约 63,535 行）

| 符号 | 位置 | 职责 |
| --- | --- | --- |
| `PANEL_COMMANDS` | `crates/kiana-session/src/panel_commands.rs:81` | `permissions`（tui:true，83-87）、`tasks`（tui:true，89-93）、`work`（tui:false，95-101）、`restore`（tui:false，103-107） |
| `WORK_COMMAND_USAGE` | `crates/kiana-session/src/panel_commands.rs:111` | `/work` 全部子命令用法 |
| `is_panel_command` / `is_panel_command_text` | `crates/kiana-session/src/panel_commands.rs:125` | 识别面板命令 |
| `execute_headless` | `crates/kiana-session/src/panel_commands.rs:143` | 无 TUI 执行入口 |
| `execute_work` | `crates/kiana-session/src/panel_commands.rs:176` | `/work` 参数解析与后端调用 |
| `format_work_status` / `format_work_list` | `crates/kiana-session/src/panel_commands.rs:579` / `:599` | 纯文本状态/列表 |
| Work 存储 | `crates/kiana-session/src/subagent/work_store.rs:741`（`WorkState`）、`:899`（`WorkLifecycle`）、`:980`（`WorkHeader`）、`:1551`（`DurableWorkStore`） | 持久化 Work 账本 |
| Work 请求/结果 | `crates/kiana-session/src/subagent/work.rs:146`（`WorkRequest`）、`:458`（`WorkResult`） | 运行协议与回执 |
| 验收 | `crates/kiana-session/src/subagent/verify.rs:88`（`WorkVerdict`）、`:110`（`WorkAcceptanceDecision`） | 三态判定与决策 |
| 审批 | `crates/kiana-session/src/approval_broker.rs:145`（`ApprovalView`） | 审批视图、等待者表、custom entry 折叠 |
| Work API | `crates/kiana-session/src/agent_session/work_api.rs:9/64/77/93/115/153/357/460/497/513` | create/headers/runs/submit/finish verification/verify/force accept/close/fork/graph |
| 审批 API | `crates/kiana-session/src/agent_session/session_admin.rs:87/100/116` | `pending_approvals` / `approve_work` / `deny_work` |

---

## 2. 布局与渲染机制

### 2.1 两种渲染模式

- 模式由 `tui_mode` 决定：`TuiMode::Regular` → `TuiMainScreen`；`TuiMode::Fullscreen` → `TuiAltScreen`（组合逻辑见 `crates/kiana-interactive/src/tui_renderer.rs:814` 与 `crates/kiana-tui/src/lib.rs:58-77`）。
- 两种模式共享 `TuiBase` 的 overlay 栈、焦点状态机、输入队列与渲染调度（`tui.rs:2325`）。
- 组件只负责按给定宽度产出文本行；没有 CSS/弹性盒，垂直布局由组件树拼接，备用屏额外有布局引擎。

### 2.2 主屏：按行差分 + scrollback

- 首帧全量写出，之后比较新帧与已写状态，只重写变化区间（`compute_line_diff`，`main_screen.rs:1368`）。
- 整屏回退存在多类触发：首帧、终端宽/高变化（979/980）、`clear_on_shrink`（1045）等，均由 `do_render`（957）内部判定；整屏回退计数可从 `full_redraws`（437）读取。
- 每帧用同步输出包裹（`main_screen.rs:105/106` 的起止序列），减少闪烁与撕裂。
- 历史行留在终端 scrollback；应用侧不持有“向上滚动”的完整模型。主屏渲染器没有备用屏那套选择/搜索/布局状态（选择与搜索在 `alt_screen` / `alt_screen_search`）；滚动由终端承担。
- 已知风险：超宽行会 panic；文件系统写入失败会 panic；`ProcessTerminal` 忽略输出错误（`crates/kiana-tui/src/lib.rs:78-92`）。

**对 Work 的含义**：主屏适合“聊天流 + 一次性输出”（当前 `/work` 正是这样），不适合常驻的 Work 工作台；要做多栏、固定 Work 面板、鼠标选择与搜索，应走备用屏。

### 2.3 备用屏：alt screen + 布局引擎

- 进入序列 `ESC[?1049h`（`alt_screen.rs:127`），并关闭自动换行、开启鼠标、清屏、隐藏光标（1950）。
- `TuiAltScreenOptions`（249）提供：`wheel_scroll_lines`、`mouse`、搜索框样式、`scroll_to_end_indicator`、`open_url`、`right_click_paste`、`copy_on_select`、`copy_selection`。
- 布局：`LayoutNode`/`ScrollLayoutNode`（`layout_node.rs:389/366`）声明尺寸与滚动语义；`LayoutFrame`（`layout.rs:202`）完成测量/分配/绘制/命中测试；支持 `Stack`、`Overscroll`、滚动条可见性策略、滚动视图定时器（惯性/回弹）。
- 每帧：从组件树渲染 → 布局裁剪 → overlay 合成 → flash 合成（`composite_flashes` 4374）→ 与上一帧比较 → 整屏重绘或按区域输出；`full_redraw` 4535；`full_redraws` 1581 计数。
- 应用内能力：滚动、文本选择、复制、全文搜索、OSC 8 链接打开、右键粘贴、Kitty/iTerm2 图片（`terminal_image.rs`）。
- 退出时恢复主屏与终端状态；若进程直接 `exit`，恢复依赖显式路径（见 4.6/8.1）。

### 2.4 帧调度

- 组件或宿主调用 `request_render` → `render_decision` 得出 `Idle/Now/Wait`；`Wait` 依据 16 ms 最小间隔（`tui.rs:4271`）。
- 宿主（`InteractiveMode::run` 启动的轮询任务）每 10 ms 调 `pump_events`（`tui_renderer.rs:42`、`:328`）：轮询输入/定时器/尺寸 → 分发输入 → 到点出帧。
- Regular 路径由 `TuiMainScreen::flush_pending_render`（555）消费决策并直接 `do_render()`；Fullscreen 路径先 `take_render_decision_now`（1462），返回 true 后再 `render_now`（`kiana-tui/src/lib.rs:69-74`）。
- `kiana-tui` 没有自己的事件循环；`ProcessTerminal` 只为 stdin 起读取线程（744/2166），UI 状态仍只在 LocalSet 线程。
- Flash 也没有独立定时器：截止时间懒计算，由宿主每帧合成（`flash.rs` 文档与实现）。

**对 Work 的含义**：后台 Worker/审批/预算变化必须把消息送回 UI 线程（channel/`spawn_local`），再 `request_render`；不能在 worker 线程直接改组件或渲染。10 ms 轮询与 16 ms 节流意味着高频 Work 事件需要合并/去抖，否则会放大渲染成本。

### 2.5 聊天视口的实际布局

`create_chat_viewport`（`crates/kiana-interactive/src/chat_viewport.rs:106`）构造：

```text
VStack
├── transcript ScrollView（跟随末尾，可向上滚动）
└── dock
    ├── pending user / status 行
    ├── editor_container（挂载 Editor 或选择器）
    └── footer
```

选择器不是独立窗口，而是替换 `editor_container` 的内容（见 4.1）。这决定了：现有架构没有“多面板/分栏/浮动窗口”抽象；Work 工作台要么新建备用屏布局，要么在聊天流中插入面板组件。

### 2.6 实验层 `render_core` 的真实状态

- `pending_user`（256 行）是唯一经 `KIANA_NEXT_RENDER_CORE`（默认开）接入的生产路径；`FrameWriter`、`TranscriptLedger`、`approval`、`modal` 没有生产调用点（按全仓调用点检索，推断为实验未接线）。
- 模块文档与目录：`crates/kiana-interactive/src/render_core/mod.rs:63`、`frame.rs:609`、`history.rs:413`、`transcript.rs:609`、`approval.rs:1110`、`modal.rs:865`、`i18n.rs:903`。
- **设计时不要把“已有 approval/modal 渲染核心”当作前提**；需要审批 UI 时应基于现有 `PermissionsDialog` 或新建组件。

---

## 3. 键位系统

### 3.1 组成

- `kiana-tui`：`KEYBINDING_IDS: [&str; 47]`（`crates/kiana-tui/src/keybindings.rs:68`），覆盖编辑器、选择器、滚动、剪贴板等通用动作。
- 4 个兼容覆盖：在 TUI 47 个 id 之上做别名/覆盖（`kiana-config` 注释，约 430 行）。
- `kiana-config`：43 个 `app.*` id，默认表由 `app_keybindings_for` 生成（`crates/kiana-config/src/keybindings/mod.rs:222`）。
- 合计 90 个 id；仓库注释明确写“TUI 47 + 4 覆盖 + APP 43 = 90”（同文件约 430）。
- 管理器是线程本地单例：`KeybindingsManager`（`keybindings.rs:466`）、`get_keybindings` 644、`set_keybindings` 635；支持用户配置改键与冲突报告（`KeybindingConflict`）。

### 3.2 默认 app 动作示例（带行号）

| 动作 | 默认键 | 位置 |
| --- | --- | --- |
| `app.interrupt` | 中断 | `kiana-config/src/keybindings/mod.rs:234` |
| `app.clear` | 清屏 | `:235` |
| `app.exit` | 退出 | `:236` |
| `app.suspend` | 挂起 | `:241` |
| `app.thinking.save` | ctrl+s | `:251` |
| `app.model.cycleForward` | ctrl+p | `:252-254` |
| `app.session.togglePath` | ctrl+p | `:340` |
| `app.session.toggleSort` | ctrl+s | `:345` |
| `app.models.save` | ctrl+s | `:357` |
| `app.models.enableAll` | ctrl+a | `:358` |
| `app.models.toggleProvider` | ctrl+p | `:361` |
| `app.tree.filter.all` | ctrl+a | `:396` |

### 3.3 上下文与冲突

- 同名默认键被多个上下文复用：
  - ctrl+p：模型循环（252）、会话路径（340）、模型提供方（361）。
  - ctrl+s：保存思考级别（251）、会话排序（345）、保存模型选择（357）。
  - ctrl+a：启用全部模型（358）、树过滤全部（396）。
- 现有做法靠“当前挂载的组件/模式”决定谁消费；`setup_key_handlers`（`commands/mod.rs:416`）安装全局处理，`run_after_dispatch`（88）与 `dispatch_submit`（881）处理提交后顺序；Escape 有明确的优先级链（见 `commands/mod.rs` 文档与实现）。
- 选择器内部按键由组件自己处理（`SelectList`、`SettingsList`、编辑器等），全局处理只负责未被消费的键。

### 3.4 输入解析与鼠标

- legacy 与 Kitty 协议解析在 `keys.rs`；分片与括号粘贴在 `stdin.rs`；release/repeat 可区分。
- 备用屏开启 SGR 鼠标；滚轮、点击、拖拽选择、右键粘贴由 `TuiAltScreenOptions` 控制；主屏主要依赖终端本身。
- `MouseRegion`（`components/mouse_region.rs:86`）提供组件级命中区域。

**对 Work 的含义**：应新增 `app.work.*` 命名空间与“Work 上下文”，显式声明是否在编辑器/选择器/工作台获得焦点；不要复用 ctrl+p/ctrl+s/ctrl+a 这些已三重占用的键。Work 的 approve/deny/verify 等动作需要冲突检测与可发现性（帮助/页脚提示）。

---

## 4. 对话框、选择器与通知

### 4.1 `show_selector` 生命周期

位置：`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:231`；相关：`SelectorCreation` 180、`run_after_dispatch` 88、`setup_key_handlers` 416。

1. 清空/替换 `editor_container` 的当前内容；
2. 挂载 `SharedComponentProxy` 包装的选择器组件，设置焦点目标；
3. 生成选择器 token；选择器完成时 `done()` 返回结果；
4. `done()` 通过 `spawn_local` **延迟**恢复编辑器，避免 `RefCell` 重入借用；
5. token/dispose 负责清理与焦点恢复。

该机制被 `/tasks`、`/queue`、模型/主题/会话/设置选择器、权限对话框等复用；它是“模态替换编辑器”的模型，不是独立窗口管理器。

### 4.2 选择器与对话框组件

- 通用底座：`SelectList`（`select_list.rs:203`）与 `SettingsList`（`settings_list.rs:247`）。
- `PermissionsDialog`（`permissions_dialog.rs:878`）：审批卡片，支持允许/拒绝/永久允许等选项，回调把决定交给宿主；键盘交互与 fail-closed 语义是现有最接近“审批收件箱单条”的实现。
- `TasksDialog`（`tasks_dialog.rs:636`）：`Snapshot` 371 生成行，`Callbacks` 599 提供取消/刷新；异步刷新用 `spawn_local`，用 `Weak` 槽位避免悬垂引用（`commands/tasks.rs:178`）。这是“长任务面板 + 周期刷新”的现成范式。
- 会话/树/模型/设置/信任/登录/MCP 等选择器见 1.2.2 表。
- 扩展自定义 UI：`CustomEditor`、`ExtensionSelector/Editor/Input`，由 `UiRequest`（23 变体）驱动；RPC 只暴露其中 9 个方法（`rpc_types.rs:776`）。
- `PanelOpening`（`panel_opening.rs:8/24`）：50 ms 步进动画，可作为面板出现的过渡参考。

### 4.3 通知与状态呈现

| 手段 | 位置 | 行为 | 局限 |
| --- | --- | --- | --- |
| 内联状态行 `show_status` | `interactive_mode/render.rs:1306` | 在聊天/编辑器区域显示状态，按消息合并/替换 | 不是持久通知，不跨会话 |
| 错误 `show_error` | `render.rs:1396` | 错误文本 | 同上 |
| 面板文本 `show_panel_text` | `render.rs:1420` | `/work`、`/restore` 等的纯文本输出 | 无结构化交互 |
| 警告 `show_warning` | `render.rs:1438` | 警告文本 | 同上 |
| 新版本通知 | `render.rs:1464` | 版本提示 | 产品专用 |
| 备用屏 Flash | `crates/kiana-tui/src/flash.rs` | 顶部瞬时消息栈，默认 1,000 ms | 仅 alt screen 合成；宿主驱动 |
| OSC 9 桌面通知 | `interactive_mode/events.rs:231-238`、`:248-257` | 回合结束/后台任务完成时尝试系统通知；`should_notify_turn_end` 127 控制抑制 | 依赖终端支持；未在真实终端逐款验证（unverified） |
| OSC 7501 程序状态 | `crates/kiana-tui/src/program_status.rs` | 向终端报告程序状态，`MAX_MESSAGE_BYTES` 2048 | 仅根记录；终端支持不一 |
| Footer | `components/footer.rs:471` | 模型/权限/上下文/扩展状态常驻 | 空间有限，无历史 |
| 状态指示器 | `components/status_indicator.rs`（1,135） | 工作/重试/压缩状态 | 绑定编辑器边框 |
| 审批模式指示 | `components/approval_mode_indicator.rs`（208） | 当前审批模式 | 只读指示 |
| 扩展 UI notify/setStatus/setWidget | `rpc_types.rs:776`；`extension_ui/mod.rs:578` | 扩展可写状态/小部件 | 9 个 RPC 方法 < 23 个内部变体 |

**缺口**：没有统一的“通知中心/收件箱/未读计数/持久提醒”模型；Work 的 inbox、ReturnView、handoff、预算告警、记忆候选审批需要新建 UI 与状态，而不是复用现有通知。

---

## 5. 已有 Work 相关 UI

### 5.1 TUI：只有 headless `/work` 文本

- `PANEL_COMMANDS`（`crates/kiana-session/src/panel_commands.rs:81`）：
  - `permissions`：`tui: true`（83-87）；
  - `tasks`：`tui: true`（89-93）；
  - `work`：`tui: false`（95-101），描述为 “Create, inspect, run, verify, close or switch Work”；
  - `restore`：`tui: false`（103-107）。
- `WORK_COMMAND_USAGE`（111）列出：`list`、`create <objective> [--accept <criterion>]...`、`use <id>`、`status [id]`、`runs <id>`、`submit <id>`、`verify <id>`、`accept <id> [--force --reason <text>]`、`reject <id>`、`close <id>`、`archive <id>`、`fork <id>`、`approvals [--all]`、`approve <approvalId>`、`deny <approvalId> [--reason <text>]`、`legacy on|off`、`clear`。
- 执行链：`execute_work`（176）解析参数 → 调 Work API → `format_work_status`（579）/`format_work_list`（599）产出纯文本；交互侧 `panels.rs:14-19` 仅对 `/work`、`/restore` 特判并异步执行，`show_panel_text`/`show_warning` 写聊天区。
- 没有 Work 选择器、Work 面板、Work 键位、Work 鼠标交互、实时刷新；每次命令只给一次性文本快照。
- `/permissions`、`/tasks`、`/queue` 是现有可参考的“TUI 面板 + 异步快照”路径。

### 5.2 RPC：6 个未文档化 `work.*` 命令

位置：`crates/kiana-rpc-print/src/rpc_mode.rs:1392-1516`；门面方法：`:314`（verify_work）、`:322`（force_accept_work）、`:333`（finish_work_verification）、`:344`（pending_approvals）、`:354`（approve_work）、`:362`（deny_work）。

| 命令 | 参数 | 语义 |
| --- | --- | --- |
| `work.approvals` | `includeDecided` | 列出待处理/已决定审批 |
| `work.approve` | `approvalId` | 批准审批记录 |
| `work.deny` | `approvalId`、`reason` | 拒绝审批记录 |
| `work.verify` | `workId` | 执行验收校验 |
| `work.accept` | `workId`、`force`、`reason` | 接受；`force` 必须带非空 reason，并记录为未验证接受（1451-1495） |
| `work.reject` | `workId` | 拒绝 |

缺口：

- 不在 `RpcCommandType`（`rpc_types.rs:84`，33 变体）中，因此类型化客户端看不到；
- 不在 `spec/ca-rpc-print.md`（全文件检索 `work` 无命中）；
- `get_commands`（`rpc_mode.rs:1937`）只列 extension/prompt-template/skill，未知命令回退在约 1969，客户端无法发现 `work.*`；
- 没有 `work.list`、`work.create`、`work.status`、`work.runs`、`work.submit`、`work.close`、`work.fork`、`work.use`；这些只能走 `/work` 文本或直接 SDK；
- 所有参数是手工从 JSON 读，无 schema、无类型化请求/响应；
- 没有 Work 快照/版本/游标，也没有 Work 事件。

### 5.3 Work 后端数据模型（UI 可直接消费的字段）

- `WorkHeader`（`crates/kiana-session/src/subagent/work_store.rs:980`）：`work_uid`、`work_id`、`conversation_id`、`owner_conversation_id`、`reference_only`、`forked_from`、`objective`、`constraints`、`acceptance_criteria`、`default_profile`、`state`、`active_run_id`、`created_at_ms`、`updated_at_ms`、`created_by`、`legacy_resumed_from`、`detached`、`runs: BTreeMap<String, WorkRecord>`。
- `WorkLifecycle`（`:899`）：`Open`、`Running`、`AwaitingApproval`、`Submitted`、`Accepted`、`UserAcceptedUnverified`、`NeedsManualReconciliation`、`Rejected`、`Closed`、`Archived`；`accepts_new_run` 仅 open/submitted/rejected；`is_final` 为 accepted/useraccepted/needsmanual/closed/archived。
- `WorkState`（`:741`）：持久化 `status` 标签，Running/Terminal 两种运行态。
- `WorkRequest`（`subagent/work.rs:146`）：协议版本、work/run/plan id、profile、prompt、mode、approval、recovery、acceptance_policy/criteria、workdir、isolation、depth、max_turns、token_budget、timeout_seconds、max_calls、read_only、resumable、profile_hash。
- `WorkResult`（`:458`）：`terminal`、`usage`、`acceptance`、`evidence: Vec<WorkEvidence>`、`session_file`、`isolation`、`review_gate`、起止时间。
- `WorkVerdict`（`subagent/verify.rs:88`）：`Accepted` / `Rejected` / `Unverified`。
- `WorkAcceptanceDecision`（`:110`）：work/run、verdict、criteria、criteria_hash、workspace_revision、evidence_verified/mismatches/unverifiable、reasons。
- `ApprovalView`（`approval_broker.rs:145`）：审批记录 + 决定 + 状态；请求 data 字段含 `approvalId`、`workUid`、`workId`、`runId`、`toolCallId`、`tool`、`prompt`、`reason`、`argsDigest`、`resourceScope`、`policyVersion`、`profileHash`、`permissionMode`、`createdAtMs`、`expiresAtMs`。
- 审批持久化：请求/决定/执行分别是 append-only custom entry（`kiana.approval.request` / `.decision` / `.execution`，`approval_broker.rs:25-29`）；`fold_approvals` 218 折叠出 `ApprovalView`；同一 `approvalId` 首个请求有效，绑定 `approvalId + toolCallId + argsDigest + work/run`，模型不能替换参数（模块文档 7-11）。
- Work API：`work_api.rs` 的 create/headers/runs/submit/finish verification/verify/force accept/close/fork/graph；`work_lifecycle.rs:70-84` 把审批模式接进 subagent runtime。
- 注意：这些是**数据模型**，没有对应的 Work UI 组件或事件类型。

---

## 6. RPC 事件类型与 schema 位置

### 6.1 传输与命令

- `rpc_mode` 是 JSONL：stdin 一行一条命令，stdout 一行一条响应/事件；扩展 UI 响应按 `type` + `id` 关联。
- 命令类型化枚举 `RpcCommandType`（`rpc_types.rs:84`）33 个：abort、abort_bash、abort_retry、bash、clear_queue、clone、compact、cycle_model、cycle_thinking_level、export_html、follow_up、fork、get_available_models、get_available_thinking_levels、get_commands、get_entries、get_fork_messages、get_last_assistant_text、get_messages、get_session_stats、get_state、get_tree、new_session、prompt、set_auto_compaction、set_auto_retry、set_follow_up_mode、set_model、set_session_name、set_steering_mode、set_thinking_level、steer、switch_session。
- 实际分发是字符串 match，共 39 个臂：33 个类型化命令 + 6 个 `work.*`；文档仍写“33 个命令”，已漂移。
- `RpcResponse`（533）：统一 `id/type/command/success/data/error` 形状；`RpcSessionState`（659）含 model、thinkingLevel、isStreaming、isCompacting、steeringMode、followUpMode、sessionFile、sessionId、sessionName、autoCompactionEnabled、messageCount、pendingMessageCount，**无 Work 字段**。
- 扩展 UI：`RpcExtensionUIMethod`（776）9 个方法（select/confirm/input/editor/notify/setStatus/setWidget/setTitle/set_editor_text）；请求结构 807 是固定字段超集，按方法使用不同键序；响应 1018/1036。内部 `UiRequest` 有 23 变体（`extension_ui/mod.rs:578`）。

### 6.2 会话事件 28 类（`AgentSessionEvent`，`crates/kiana-session/src/agent_session/types.rs:154`）

```text
agent_start, agent_end, agent_settled, queue_update,
compaction_start, compaction_end, condensation, hook_notification,
entry_appended, session_info_changed, thinking_level_changed,
auto_retry_start, auto_retry_end,
summarization_retry_scheduled, summarization_retry_attempt_start,
summarization_retry_finished, bash_execution_update,
permission_requested, permission_decided, permission_denied,
turn_start, turn_end, message_start, message_update, message_end,
tool_execution_start, tool_execution_update, tool_execution_end
```

- 没有 `work_*`、`approval_*`、`receipt_*`、`fact_*`、`budget_*`、`inbox_*`、`handoff_*`、`memory_candidate_*` 变体。
- 审批实时观察：审批请求/决定以 custom entry 落盘（5.3），事件层只有通用 `entry_appended` 等；宿主若要“审批到达即弹窗”，需要新增专用事件或在宿主侧监听 entry 并解析 `kiana.approval.*`（推断，需接入确认）。
- `json_event`（`json_event.rs:135/153`）把事件投影为线上 JSON；`message_update` 固定键序 `type/usage/assistantMessageEvent`；必须用 `kiana-json` 序列化。

### 6.3 `event_feed` 与 daemon

- `WireEvent`（`event_feed.rs:234`）：`seq`、`channel`、`type`（serde rename）、`data`；`publish`（356）先 `serde_json::to_value` 再 `kiana_json::js_object::stringify`，保证最终字节稳定（符合项目 JSON 规则）。
- 通道：`Durable` / `Volatile`（59）；容量 4096/48，`MAX_AHEAD` 1024；15 s 心跳（50）；首个事件 `server.connected`（52）；`subscribe`（416）按 connected → replay → live 顺序；队列满时丢弃策略按通道不同（详见实现）。
- 事件分类：`message_update`、`tool_execution_update`、`bash_execution_update` 为 Volatile，其余 Durable（`daemon.rs:439`）。
- HTTP daemon（`daemon.rs`）：`/events`（SSE 或 WebSocket）、`/events/latest?limit=N`、`/healthz`；除 `/healthz` 外要求 bearer token（146-174；SSE 207；WS 261）。
- 装配：`crates/kiana-coding-agent/src/app.rs` 的 `--serve`（1024-1030）与 `run_daemon_mode`（2973/2980）；`session.subscribe` 事件经 `serde_json::to_value` + `event_type_from_value` + `channel_for_event_type` + `feed.publish`；durable 日志路径约 `~/.kiana/daemon-events/<session>.jsonl`。
- `print_mode` 提供一次性 text/json 输出。

### 6.4 schema 的“唯一来源”与文档位置

- 当前 Rust 类型就是事实 schema：`rpc_types.rs`、`json_event.rs`、`event_feed.rs`、`agent_session/types.rs`。
- 规范文档：`spec/ca-rpc-print.md` §2.2 json-event（291）、§2.5 rpc-types（708）及 §2.5.1-2.5.6、§2.6 rpc-mode（926）、§4.1 JSONL framing（2201）、§4.4 wire records（2418）、§4.4.7 extension UI（2545）、§4.4.8 session event differences（2556）。
- `spec/ca-rpc-print.md` 中**没有** `work.*`、`event_feed`、daemon、`server.connected` 的条目（检索无命中）；TUI 规范见 `spec/tui-core.md`、`spec/tui-text.md`、`spec/tui-components.md`。
- 因此模块 30/31 若新增 Work 命令/事件，必须同时更新 Rust 类型、`get_commands`、spec 与客户端；否则会重复今天 `work.*` 的“存在于服务端但不可发现、不可类型化”的问题。

---

## 7. 可复用点与必须新增点

### 7.1 可直接复用

| 需求 | 现有可复用 | 位置 / 说明 |
| --- | --- | --- |
| 全屏 Work 工作台 | `TuiAltScreen` + 布局/滚动/选择/搜索/鼠标 | `alt_screen.rs:1209`、`layout.rs:202`、`layout_node.rs:389`、`alt_screen_search.rs` |
| 聊天内 Work 摘要/回执流 | 主屏 + `ChatViewport` + `Markdown`/`ToolExecution` | `chat_viewport.rs:106`、`main_screen.rs:957`、`components/markdown/mod.rs` |
| Work 列表/树/选择 | `SelectList`、`TreeSelector`、`SessionSelector`、`SettingsList` | 1.1.3 / 1.2.2 |
| 长任务面板与刷新 | `TasksDialog` 的 Snapshot/Callbacks/`spawn_local`/`Weak` 模式 | `tasks_dialog.rs:636`、`commands/tasks.rs:178` |
| 审批卡片 | `PermissionsDialog` 的选项/键盘/回调/fail-closed | `permissions_dialog.rs:878` |
| 模态选择器生命周期 | `show_selector` + token + 延迟恢复编辑器 | `commands/mod.rs:231` |
| 内联状态/警告/错误 | `show_status`/`show_warning`/`show_error`/`show_panel_text` | `render.rs:1306/1438/1396/1420` |
| 顶部瞬时提示 | `flash.rs`（仅备用屏） | `flash.rs` |
| 桌面通知 | OSC 9（回合结束/后台任务完成） | `events.rs:231-257` |
| 页脚常驻指标 | `FooterComponent`、`StatusIndicator`、`ApprovalModeIndicator` | 1.2.2 |
| 多客户端事件流 | `event_feed` + daemon（seq/重放/SSE/WS/心跳） | `event_feed.rs:234/356/416`、`daemon.rs` |
| Work 数据/验收/审批 | `WorkHeader`、`WorkResult`、`WorkVerdict`、`WorkAcceptanceDecision`、`ApprovalView`、Work API | 5.3 |
| 取消 | `CancellationToken` + `spawn_local` 异步命令模式 | 现有 `/tasks`、`/work` 桥接 |

### 7.2 必须新增（按层）

**TUI（模块 30）**

1. Work 专用视图模型：从 `WorkHeader`/`WorkRecord`/`WorkResult`/`ApprovalView` 派生 UI 状态；不要把 `WorkHeader` 直接当渲染状态。
2. Work 工作台：Work 列表/当前 Work 头部/Objective/约束/验收标准/运行树（含 Sub-PM 树）/回执（结论 + evidence locators + applicable versions + unknowns）/事实版本与过期标记/验收门三态/预算表/收件箱/ReturnView/handoff 包/记忆候选审批/CompileReport。
3. Work 上下文与键位：`app.work.*`（open/switch/run/verify/accept/reject/close/approve/deny/fork/archive/inbox/handoff），显式焦点上下文，冲突检测与帮助。
4. Work 实时订阅：Work 事件或“快照 + 游标/水位”增量；合并/去抖后 `request_render`；断线重连与快照重建。
5. 审批收件箱：跨 Work/Run 的待办列表、过期/TTL、批量操作；不能只靠单条 `PermissionsDialog`。
6. 通知语义：预算告警、审批到达、Run 完成/失败、事实过期、记忆候选、handoff 请求的持久提醒与未读模型。
7. 回执/事实的渲染组件：locator 可点击（OSC 8/鼠标）、版本徽章、证据折叠、unknown 列表、验收 tri-state 颜色/文案。
8. 终端能力降级：无图片/无真彩/无链接/窄终端下的布局与信息优先级。

**RPC / 宿主协议（模块 30/31 共用）**

1. 类型化 Work 命令：`work.list/create/get/status/runs/submit/verify/accept/reject/close/archive/fork/use/approvals/approve/deny`（现有 6 个迁入 `RpcCommandType` 或新枚举），带请求/响应 schema。
2. Work 事件：lifecycle/awaiting approval/receipt/verification/acceptance/fact staleness/budget/inbox/handoff/memory candidate；或统一 `work.updated` + 快照版本。
3. Work 快照与游标：`workUid`、`state`、`revision/seq`、`activeRunId`、`runs`、`pendingApprovals`、`budget`、`inbox`；支持 `snapshot`、`delta`、`resync`。
4. `get_commands` 与 spec 同步；能力协商/协议版本；错误码与重试语义。
5. 取消语义：每个长操作（submit/verify/run）明确 `CancellationToken` 的宿主侧表达与幂等性。
6. 所有新增 wire JSON 走 `kiana-json`；键序、数字格式、转义稳定；字段演进需版本化。

**Desktop（模块 31）**

1. `kiana-host` sidecar 不存在：需新建 crate 或二进制（注意“tauri 依赖不进根 workspace”），定义 stdio JSONL 握手、版本、请求关联、事件订阅、重连。
2. React 状态层：Work 列表/详情/收件箱/审批/预算/事实/回执的归一化 store；快照 + 增量 + 水位；乐观更新与回滚。
3. 桌面交互面：多栏/命令面板/通知中心/审批收件箱/Work 切换器/handoff 预览/CompileReport；复用 TUI 的语义而不是复用 TUI 组件。
4. 与 TUI 共享协议：同一套 Work 命令/事件/快照，避免两端语义分叉。
5. 多设备身份与订阅过滤（模块 24 相关）：设备 id、能力、通知偏好、断点续传。
6. 终端/进程生命周期：sidecar 崩溃、会话恢复、协议不兼容降级；TUI 的 `std::process::exit` 清理模型不能直接照搬到桌面。

---

## 8. 技术限制

### 8.1 单线程 `LocalSet` 与 `!Send`

- 主程序运行在 `tokio::task::LocalSet`；组件不要求 `Send`，`Rc`/`RefCell` 是设计使然（`crates/kiana-tui/src/lib.rs:39-44`、`tui.rs:363`）。
- UI 状态只能在 UI 线程修改；后台线程必须通过通道/`spawn_local` 回传；`ProcessTerminal` 的 stdin 读取线程只是字节生产者（`terminal.rs:744/2166`）。
- 借用纪律：`InteractiveMode` 是 `Rc<RefCell<...>>`；选择器 `done()` 延迟恢复编辑器正是为避免重入（`commands/mod.rs:231` 及其文档）。
- 退出路径直接 `std::process::exit`（`interactive_mode/lifecycle.rs`），不跑 `Drop`；终端恢复依赖显式 `stop`。桌面 sidecar 必须自己管理生命周期与崩溃恢复。

### 8.2 取消

- 取消用 `CancellationToken`，沿调用链显式传递；不要用轮询或超时替代取消语义（项目硬约束）。
- 现有异步面板命令用 `spawn_local` + `Weak` 槽位；Work 的 run/verify/submit 需要同样模式，并明确“取消后状态是什么”（例如 Run 进入哪个终态、审批是否保留）。

### 8.3 渲染与错误处理

- 没有统一错误类型：`Component::render` 返回 `Vec<String>`，`Terminal::write`/`render_now` 返回 `()`；主屏超宽行、渲染期文件写入失败会 panic；`ProcessTerminal` 忽略输出错误（`lib.rs:78-92`）。
- 主屏：
  - 适合流式追加，滚动交给终端；
  - 差分依赖已写行状态，宽/高变化、clear-on-shrink 等会整屏回退；
  - 没有应用侧全文搜索/选择模型。
- 备用屏：
  - 全屏合成与布局，能力最强，但每帧成本更高；
  - 退出/崩溃需恢复主屏与鼠标/光标；
  - 滚动状态、选择、搜索是渲染器内部状态，宿主组件要遵循其控制接口。
- 实验 `render_core` 不应作为依赖；只有 pending-user 队列接入生产。

### 8.4 终端能力探测

- `TerminalCapabilities`（`terminal_image.rs:118`）；`detect_capabilities` 1182 / `detect_capabilities_default` 1216 / `get_capabilities` 1225。
- 环境覆盖：`KIANA_HYPERLINKS`、`KIANA_IMAGE_PROTOCOL`、`KIANA_TRUE_COLOR`（文档 1177-1179）；能力缓存是线程本地；`reset_capabilities_cache`/`set_capability_overrides` 可测试。
- 默认单元格 9x18（39/71/2018/2086）；真实尺寸依赖终端查询，查询失败时布局按默认值（图片行数/鼠标命中会不精确）。
- 图片协议 Kitty/iTerm2 与 OSC 8 链接并非所有终端支持；Work 的回执 locator、证据预览、图表需要文本降级路径。
- OSC 9 通知和 OSC 7501 程序状态同样依赖终端；未在真实终端逐款验证（unverified）。

### 8.5 协议与依赖

- 落盘/协议/模型 JSON 必须走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`），不能用 `serde_json` 直接产出字节；`event_feed.publish` 是现有范例（先 `to_value`，最终 `kiana_json::js_object::stringify`）。
- 不升级依赖；新增依赖需同步 `ARCHITECTURE.md` 附录 A；Tauri 依赖不进根 workspace。
- 当前命令枚举与分发已漂移（33 vs 39），新增 Work 命令必须同步 `RpcCommandType`（或替代类型）、`ALL`、`as_str`、`RpcCommand`、分发、`get_commands`、spec、测试。

### 8.6 规模与性能

- `kiana-tui` 约 70k 行、`kiana-interactive` 约 83k 行；全量构建/测试成本高，Work 新组件应尽量复用现有底座，避免复制渲染/布局逻辑。
- 10 ms 轮询 + 16 ms 节流 + 主屏整屏回退意味着高频 Work 事件（token/预算/工具流）需要批处理；备用屏每帧全量合成，复杂工作台要控制可见行数与布局节点数。
- 终端 scrollback 有上限；Work 回执/证据若只写主屏，长期会被截断，必须有结构化存储与可重新打开的视图（TUI 面板或桌面）。

---

## 9. 对模块 30/31 设计的直接约束（摘要）

1. **30 TUI**：把 Work 工作台设计成备用屏（`TuiAltScreen`）或“聊天 + 可打开面板”，不要假设主屏能常驻多栏；复用 `ScrollView`/`SelectList`/`TasksDialog`/`PermissionsDialog`/`show_selector`；新增 `app.work.*` 上下文与键位；实时更新走“快照 + 游标 + 合并渲染”。
2. **31 Desktop**：当前无 `desktop/`、无 `kiana-host`、无 Tauri 依赖；必须先定义 sidecar stdio JSONL 协议与 Work 快照/事件，再谈 UI；协议与 TUI 共用，tauri 依赖隔离在根 workspace 之外。
3. **共同**：现有 6 个 `work.*` 是“半成品协议”，必须类型化、可发现、可订阅；Work 事件/快照/审批收件箱/回执/事实过期/预算/记忆候选是新增重点；所有 JSON 走 `kiana-json`，所有异步沿 `CancellationToken`，所有 UI 状态留在 LocalSet 线程。
