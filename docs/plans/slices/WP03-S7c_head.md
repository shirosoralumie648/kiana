## 目标

S7b 已让会话侧在外部设置文件变化时完成 hooks 准入、信任门、重载与
`config_changed` 事件（headless 已验证）。但 interactive UI 的 `handle_event`
仍把该事件落进兜底分支：主题不会刷新、用户看不到任何提示。

本片把 interactive 端补上，并锁定事件在 wire 上的形状：

1. **AC23a 端到端**：已受信项目里，外部把 `.kiana/settings.json` 的 `theme`
   从 `dark` 改成 `light` 后，交互式会话在 **1 秒内**让
   `kiana_theme::current_theme_name()` 变成 `light`，聊天区出现中文热加载提示，
   `settings_manager().get_theme()` 返回新值。
2. **被阻止的变更**：`applied: false` 时渲染中文警告，带上 `blockReason`
   （缺省时用「已阻止」兜底），不刷新主题。
3. **rpc-print parity**：`crates/kiana-rpc-print` 的 `serialize_event_line`
   对两种 `ConfigChanged`（applied / blocked）产出与 `kiana-json` 一致的一行
   JSONL（结尾 `\n`、`blockReason` camelCase、`applied` 为布尔）。

## 背景与现状（实现前请先读这些）

- `AgentSessionEvent::ConfigChanged` 在 S7b 已加入
  `crates/kiana-session/src/agent_session/types.rs`，字段为
  `file: String`、`source: String`、`keys: Vec<String>`、`applied: bool`、
  `block_reason: Option<String>`（serde 重命名为 `blockReason`，`None` 时省略）。
  **本片不改事件定义、不改会话侧任何代码。**
- `crates/kiana-interactive/src/interactive_mode/events.rs` 的
  `handle_event`（约 `:270`）在按事件分发末尾有 `_ => {}`。新增分支放在
  `Condensation` 之后、`_ => {}` 之前。
- `InteractiveMode::apply_runtime_settings()`（`interactive_mode/session.rs:143`）
  与 `apply_theme_from_settings()`（`interactive_mode.rs:2017`，`pub(crate)`）
  都只做同步工作；后者丢弃返回的 future 是安全的设计（见其文档注释）。
- `show_status(&str)` 写 chat 容器并在连续同类状态上复用上一行；`show_warning`
  走 translator 键 `shell.warning`（中英前缀由 locale 决定），**只断言消息本体**。
- 设置面板打开时持有的是一次性快照（`commands/settings.rs` 有原文说明）；
  外部变更后面板值需要重开才刷新。本片**不重建面板**，在报告里说明即可。
- `crates/kiana-rpc-print/src/json_event.rs` 的 `serialize_event_line` =
  `to_json_event`（非 `message_update` 直接 serde）+ `reorder_wire_keys` +
  `serialize_json_line`（`kiana_json::js_object::stringify` + `\n`）。

## 设计决定（实现时不要偏离）

### D1. `events.rs` 新增 `ConfigChanged` 分支

在 `handle_event` 的 `Condensation` 分支之后加：

```rust
AgentSessionEvent::ConfigChanged {
    file,
    source,
    keys,
    applied,
    block_reason,
} => {
    // 外部配置变更：应用成功后刷新运行时设置与主题，并给一行状态；
    // 被阻止时只提示原因。设置面板是打开时快照，不在这里重建。
    if *applied {
        self.apply_runtime_settings();
        self.apply_theme_from_settings();
        let keys = if keys.is_empty() {
            String::new()
        } else {
            format!("（{}）", keys.join(", "))
        };
        self.show_status(&format!("配置已热加载（{source}）：{file}{keys}"));
    } else {
        let reason = block_reason.as_deref().unwrap_or("已阻止");
        self.show_warning(&format!("配置变更未生效（{source}）：{reason}"));
    }
    self.request_render();
}
```

要求：

- 中文文案逐字使用上面的字符串（括号是全角「（）」、分隔符是 `", "`）。
- `file` 必须出现在状态文案里（也避免 unused 变量告警）。
- 分支末尾调用 `self.request_render()`；`show_status` / `show_warning` 内部也会
  请求重绘，重复调用无副作用，保持与 `HookNotification` 分支一致的写法。
- 不要修改既有分支、不要动 `_ => {}`、不要改 `handle_event` 的公共前置逻辑。

### D2. 新测试文件 `crates/kiana-interactive/tests/interactive_mode_config_reload.rs`

文件头模块注释写「WP03-S7c：interactive 侧配置热加载的主题刷新与提示（AC23a）」。

夹具要求：

- `static THEME_LOCK: Mutex<()>` + `fn theme() -> MutexGuard<'static, ()>`
  （与 `interactive_mode_events.rs` 相同的写法：加锁后
  `kiana_theme::init_theme(Some("dark"), false)`）。
- 文件级 `#![allow(clippy::await_holding_lock, reason = "...")]`。
- **不要设置 `KIANA_OFFLINE`**（硬性约束：测试不得在 `ENV_LOCK` 之外改进程环境
  变量；本文件的用例不需要它）。
- 夹具自己创建 cwd：`tempfile::tempdir()` 下建 `project/`，预先写好
  `project/.kiana/settings.json`（内容 `{"theme":"dark"}`，用
  `kiana_json::stringify`），把该目录作为 `RuntimeHostOptions.cwd` 传给
  `common::runtime_host`，同时 `agent_settings: Some(json!({"theme":"dark"}))`。
  **原因**：watcher 对不存在的 `.kiana` 目录按 5 s 重试，若文件在启动后才随目录
  一起出现，1 秒预算无法保证；预建目录与文件才能测出稳定的 1 s 端到端。
- fixture 持有两个 `TempDir`（cwd 根 + runtime host 自己的 temp）以及
  `agent_dir`、`cwd` 字符串、`mode`、`_faux`、`_engine`，避免提前释放。

用例一（名字必须逐字一致，AC23a 引用它）：

```text
external_settings_edit_applies_theme_within_one_second
```

步骤与断言：

1. `#[tokio::test(flavor = "current_thread")]`，`let _theme = theme();`，
   `common::run_local(async { ... }).await`。
2. 构造夹具，`fixture.mode.init().await`。
3. 断言初始 `kiana_theme::current_theme_name().as_deref() == Some("dark")`。
4. 外部改写 `<cwd>/.kiana/settings.json` 为 `{"theme":"light"}`
   （`std::fs::write` + `kiana_json::stringify`）。
5. 以 `kiana_config::settings::watch::POLL_INTERVAL_MS` 为间隔轮询，
   截止时间 `tokio::time::Instant::now() + Duration::from_secs(1)`：
   直到 `current_theme_name() == Some("light")`；超时 `panic!` 带中文说明。
6. 断言 `fixture.mode.settings_manager().get_theme().as_deref() == Some("light")`。
7. 再用 ≤500 ms 的轮询等 `fixture.mode.chat_render_text()` 含
   `"配置已热加载"`，并断言同一文本含 `"project_settings"`（来源是项目层）。
8. 用例结束前 `fixture.mode` 不需要显式 dispose；TempDir 释放即可。

用例二（名字自取，建议 `blocked_config_change_renders_reason_warning`）：

1. 同样的 `theme()` + `run_local` + 夹具 + `init()`。
2. 直接调用
   `fixture.mode.test_handle_event(&AgentSessionEvent::ConfigChanged { file: "/tmp/settings.json".into(), source: "user_settings".into(), keys: vec!["theme".into()], applied: false, block_reason: Some("project settings changed but the project is not trusted".into()) }).await`。
3. 断言 `chat_render_text()` 含 `"配置变更未生效"` 与
   `"project settings changed but the project is not trusted"`；
   不要断言 `show_warning` 的 translator 前缀（取决于 locale）。

### D3. rpc-print parity 追加用例

在 `crates/kiana-rpc-print/tests/json_event_parity.rs` 末尾追加一个
`#[test]`（建议名 `config_changed_wire_shape_is_locked`）：

1. applied 事件
   `AgentSessionEvent::ConfigChanged { file: "/home/user/.kiana/agent/settings.json", source: "user_settings", keys: vec!["theme"], applied: true, block_reason: None }`：
   - `to_json_event(&event)` 等于
     `json!({"type":"config_changed","file":...,"source":"user_settings","keys":["theme"],"applied":true})`；
   - `serialize_event_line(&event)` 以 `\n` 结尾，且整行等于
     `format!("{}\n", kiana_json::js_object::stringify(&expected))`。
2. blocked 事件（`source: "project_settings"`、`keys: vec![]`、
   `applied: false`、`block_reason: Some("denied by hook")`）：
   - 投影结果含 `"blockReason":"denied by hook"`，且 `"applied":false`、
     `"keys":[]`；
   - 整行同样与 `kiana_json::js_object::stringify(&expected) + "\n"` 逐字节一致。

如果 `kiana_json::js_object::stringify` 在测试中不可用，改用 `kiana_json::stringify`
并在报告中说明（二者应当一致；以实际 API 为准）。

## 触点表

| 文件 | 动作 |
|---|---|
| `crates/kiana-interactive/src/interactive_mode/events.rs` | 新增 `ConfigChanged` 分支（约 20 行） |
| `crates/kiana-interactive/tests/interactive_mode_config_reload.rs` | 新建（两个用例） |
| `crates/kiana-rpc-print/tests/json_event_parity.rs` | 追加一个 parity 用例 |
| `docs/plans/slices/WP03-S7c_result.md` | 报告（六节） |

除上表外不允许改任何文件。尤其不要改 `types.rs`、`config_watch.rs`、
`common/mod.rs`（夹具复用现有公开项即可）。

## 本切片不做

- 不重建设置面板、不给面板加实时刷新（快照限制保持现状，报告第 5 节说明）。
- 不做 doctor 层级视图与 `/config`、`/doctor`（S8）。
- 不改会话侧热加载、事件定义、审计与信任门口径。
- 不改任何既有测试的断言，不新增 `#[ignore]`。
