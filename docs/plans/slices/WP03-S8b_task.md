WP03-S8b：/config 与 /doctor 斜杠命令、命令表 25 → 27

【上一切片已提交（b9adc8b）：WP03-S8a 配置层级视图】

## 目标

实现 WP03-AC26：内置斜杠命令表 25 → 27（新增 `/config`、`/doctor`，插在 `settings` 之后，
其余条目顺序不变），并让两条命令真正可用：

- (a) `/config` 打开与 `/settings` **完全相同**的只读设置选择器（不引入 tab、不加新面板）；
  集成测试 `config_slash_opens_same_settings_panel` 断言两次渲染逐行一致。
- (b) `/doctor` 渲染宿主启动时注入的 `collect_checks()` 快照 + 实时配置层级视图，
  失败计数以 `show_status` 写到状态行（斜杠命令没有进程退出码，不 assert exit code）；
  渲染器单测用合成的 11 条 `Vec<Check>` 直接调用，不启动 TUI。
- `/config`、`/doctor` 的描述文案进命令表，`kiana-core` 的 fixture 逐字用例改用
  “fixture（25 项 TS 金样，保持不动）+ 两个原生扩展”的方式对齐。
- 数字漂移：AC26 写“打印 11 项检查”，而 `collect_checks()` 现状返回 **13 项**（S8a 报告已提醒）。
  渲染器按传入列表计数、不硬编码；“11 条”只作为合成测试数据的条数使用。

## 背景与现状

- `crates/kiana-core/src/slash_commands.rs`：`BUILTIN_SLASH_COMMANDS` 现为 **25 项**，
  `settings` 起首、`diff` 固定在 `session` 之后、`quit` 末尾运行期拼 `APP_NAME`。
  模块头（第 1 行）、第 12 行“表里 25 项…”、第 32 行“改 25 项表…”、
  `BUILTIN_SLASH_COMMANDS` 的文档注释（“内置斜杠命令（25 项…）”）与 vec 内注释
  （“其余 24 项是固定文案”）都写死了 25/24，必须同步。
- `crates/kiana-core/tests/fixtures/builtin_slash_commands.json` 是 TS 参考实现的
  `JSON.stringify` 金样（24 项 + `diff` = 25 项）。**本切片不改 fixture**；把它当作
  “TS 24 项”的逐字节来源，测试侧在解析结果上插入/剔除原生扩展后再比较。
- `crates/kiana-core/tests/slash_commands.rs` 有两个整表逐字用例：
  `builtin_table_matches_the_ts_golden_fixture`（断言 25 并整体比较）与
  `serialization_round_trips_the_fixture`（序列化后与 fixture 整对象相等）。
  另有 `quit_description_uses_app_name_at_runtime`、`docs_only_commands_are_not_in_the_table`
  等不受影响；`argument_hints_match_the_builtin_table` 只列有 hint 的项，新命令无 hint，
  **不需要改断言**。
- `kiana-interactive` **不依赖** `kiana-coding-agent`（`ARCHITECTURE.md` §2 / lib.rs 模块文档），
  所以 `collect_checks()` 必须在宿主（`kiana-coding-agent/src/app.rs`）调用，再把结果通过
  `InteractiveModeOptions` 注入；`CheckStatus`/`Check`/`summarize` 已在 S8a 上移到
  `crates/kiana-core/src/doctor.rs`（`Check: Clone`），interactive 可以直接用。
- `InteractiveModeOptions`（`interactive_mode.rs:875`）字段全部是 `Option<T>`，派生
  `Default`。全仓库只有 `crates/kiana-coding-agent/src/app.rs:1083` 一处**完整**构造
  （无 `..Default::default()`，已用脚本核对），其余 22 处都用 `..Default::default()`；
  因此新字段只要求改 app.rs 一处。app.rs 的构造点在 `async fn run_main` 内，
  `agent_dir`（第 341 行，`String`）与 `session_cwd`（第 719 行，`String`）在作用域内，
  `crate::doctor::collect_checks(&Path, &Path)` 是 async 函数，`.await` 合法。
- 状态行与聊天区是两个不同的面：`show_status`（`render.rs:1306`）写状态行并记
  `last_status_message`，可被 `test_last_status_message()` 断言；`show_warning`/`show_error`
  是**聊天区**行。AC26(b) 的 FAIL 计数必须走 `show_status`。
- `ConfigLayerView::collect(cwd)` 总是返回 `ConfigLayerSource::ALL` 的 **11 层**
  （不存在的层 `exists=false`、`path=None`），`empty()` 才是零层；因此 `/doctor` 的实时
  视图恒有层级块，“空视图不渲染层级”只由单测覆盖。
- `/settings` 分派在 `commands/mod.rs:889`，直接调 `show_settings_selector()`；`/config`
  复用同一函数即可。`show_selector` 重复打开会替换旧选择器（dispose 旧的、挂新的），
  所以连续 `/settings`、`/config` 是受支持的正常路径。
- 设置选择器 `enable_search: Some(true)`，按宽度 80 渲染含 `Type to search` 提示行；
  测试接缝 `test_selector_render_text()` 会把 `editor_container` 最后一个子组件按宽度 80
  渲染并 `join("\n")`。
- 既有测试接缝（`commands/mod.rs` 末尾，`pub` + `#[doc(hidden)]`）：`test_dispatch_submit`、
  `test_editor_text`、`test_set_editor_text`、`test_has_active_selector`、
  `test_selector_render_text`、`test_last_status_message`。`tests/interactive_mode_commands.rs`
  的 `settings_command_mounts_the_selector` 不调用 `init()`，可作为 `/config` 用例的模板。
- 既有 fmt 基线（不得新增差异）：`cargo fmt --check -p kiana-core` 有 3 处 `Diff in`
  （`src/file_lock.rs:52`、`src/file_lock.rs:108`、`src/lib.rs:122`）；
  `-p kiana-interactive`、`-p kiana-coding-agent` 均为零输出。
- 依赖边界：`kiana-interactive` 的 `[dependencies]` 已含 `kiana-core`、`kiana-config`、
  `kiana-json`、`serde_json`、`kiana-tui`、`kiana-ui-kit`、`tempfile`；`kiana-core` 已含
  `serde_json`。本切片不新增依赖、不改 `Cargo.toml`/`Cargo.lock`。
- `/etc/kiana` 在本机不存在；`rg` 不可用，检索用 `grep`。

## 设计决定

### D1 命令表 25 → 27（`crates/kiana-core/src/slash_commands.rs`）

在 `command("settings", "Open settings menu"),` 之后**紧接着**插入两项（无 `argument_hint`）：

```rust
        command("config", "Open the configuration panel (same as /settings)"),
        command("doctor", "Run read-only environment diagnostics"),
```

其余 25 项的名称、描述、hint、顺序一律不动。文档与单测同步：

- 模块头第 1 行：`BUILTIN_SLASH_COMMANDS`（25 项…）→（27 项…）。
- 第 12 行“表里 25 项的 …” → “表里 27 项的 …”。
- 第 13–15 行的原生扩展说明改成：27 项中 24 项来自 TS 表；`diff`、`config`、`doctor`
  是 Kiana 原生扩展（ADR-015 之后允许扩展该表），`diff` 固定在 `session` 之后、
  `config`/`doctor` 固定在 `settings` 之后，避免影响其余条目的相对顺序。
- 第 32 行“改 25 项表…” → “改 27 项表…”。
- `BUILTIN_SLASH_COMMANDS` 的文档注释“内置斜杠命令（25 项，顺序即 UI 顺序）” → 27 项，
  并在 `diff` 段落里补：`config` 与 `doctor` 也是原生扩展，`/config` 复用设置选择器，
  `/doctor` 的实现在 `kiana-interactive` 的 `commands/doctor.rs`。
- vec 内注释“（其余 24 项是固定文案）” → “（其余 26 项是固定文案）”。
- 单测 `table_has_the_25_builtin_entries_in_order` 改名
  `table_has_the_27_builtin_entries_in_order`，名字数组在 `"settings"` 之后插入
  `"config"`、`"doctor"`，其余顺序不动。
- `crates/kiana-interactive/src/interactive_mode.rs:2435` 的注释
  “（TS 冻结表仍为 24 项）”已过时，改成“（内置表由 TS 的 24 项加 `diff`/`config`/`doctor`
  三个原生扩展组成）”；该文件其余内容不动。
- `argument_hints_match_the_builtin_table`、`quit_uses_app_name_and_docs_commands_are_absent`
  不改。

### D2 fixture 对齐的两个测试（`crates/kiana-core/tests/slash_commands.rs`）

fixture **保持 25 项、一个字节都不改**。模块文档更新为：27 项表 = fixture 的 25 项 +
`config`/`doctor` 两个原生扩展；fixture 仍是 TS 24 项 + `diff` 的逐字节金样。

`builtin_table_matches_the_ts_golden_fixture` 改为：

```rust
#[test]
fn builtin_table_matches_the_ts_golden_fixture() {
    let mut expected: Vec<BuiltinSlashCommand> =
        serde_json::from_str(FIXTURE).expect("fixture is a BuiltinSlashCommand array");
    assert_eq!(expected.len(), 25, "fixture 是 TS 金样，保持 25 项不动");
    let native: Vec<BuiltinSlashCommand> = serde_json::from_value(json!([
        {"name": "config", "description": "Open the configuration panel (same as /settings)"},
        {"name": "doctor", "description": "Run read-only environment diagnostics"},
    ]))
    .expect("native extensions");
    // `settings` 之后插入两项，与 BUILTIN_SLASH_COMMANDS 的 27 项顺序一致。
    expected.splice(1..1, native);
    assert_eq!(expected.len(), 27);
    assert_eq!(&*BUILTIN_SLASH_COMMANDS, &expected);
    assert_eq!(builtin_slash_commands(), expected.as_slice());
}
```

`serialization_round_trips_the_fixture` 改为先把整表序列化，断言 27 项与前三个名字，
再剔除两项后与 fixture 比较：

```rust
#[test]
fn serialization_round_trips_the_fixture() {
    let fixture: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    let mut serialized = serde_json::to_value(&*BUILTIN_SLASH_COMMANDS).expect("serialize");
    let array = serialized.as_array_mut().expect("array of commands");
    assert_eq!(array.len(), 27);
    assert_eq!(array[0]["name"], "settings");
    assert_eq!(array[1]["name"], "config");
    assert_eq!(array[2]["name"], "doctor");
    array.retain(|command| !matches!(command["name"].as_str(), Some("config" | "doctor")));
    assert_eq!(serialized, fixture);
}
```

`json!` 宏已从 `serde_json` 导入（文件顶部现有 `use serde_json::json;`）。

### D3 `InteractiveModeOptions.doctor_checks`（`crates/kiana-interactive/src/interactive_mode.rs`）

在 `startup_diagnostics` 字段之后新增：

```rust
    /// 宿主启动时注入的 `collect_checks()` 快照（`/doctor` 渲染用）。
    ///
    /// `kiana-interactive` 不依赖 `kiana-coding-agent`，采集由宿主完成；`None` 表示宿主
    /// 没有提供快照，`/doctor` 仍渲染实时配置层级并在状态行说明。
    pub doctor_checks: Option<Vec<kiana_core::doctor::Check>>,
```

`init()` 不 `take()` 这个字段（它要在任意时刻被 `/doctor` 读取），保持留在 `options` 里。

### D4 宿主注入（`crates/kiana-coding-agent/src/app.rs`）

`AppMode::Interactive` 的 `InteractiveModeOptions` 完整构造（第 1083 行起）里，在
`startup_diagnostics` 之后加：

```rust
                    doctor_checks: Some(
                        crate::doctor::collect_checks(
                            std::path::Path::new(&agent_dir),
                            std::path::Path::new(&session_cwd),
                        )
                        .await,
                    ),
```

`run_main` 是 async 函数，`.await` 合法；`collect_checks` 只读（S8a 的 `doctor` 约束不变）。
该快照是启动时刻的检查结果（`/doctor` 不重新采集），报告第 4 节要写明这个取舍。

### D5 `commands/doctor.rs`（新建，`crates/kiana-interactive/src/interactive_mode/commands/doctor.rs`）

模块文档用中文说明：只读、快照 vs 实时层级、渲染顺序（报告块 → 状态行）、状态行措辞、
测试接缝只在单测里直接用渲染函数。导入：

```rust
use std::path::Path;
use std::rc::Rc;

use kiana_config::settings::ConfigLayerView;
use kiana_core::doctor::{Check, summarize};
use kiana_tui::components::spacer::Spacer;
use kiana_ui_kit::dynamic_border::DynamicBorder;
use kiana_ui_kit::themed_text::ThemedText;

use super::super::InteractiveMode;
```

**`pub(crate) fn handle_doctor_command(&mut self)`**：

1. `let checks = self.inner.borrow().options.doctor_checks.clone();`
2. `let cwd = self.session_manager().get_cwd().to_string();`
   （`auth.rs:266` 同样写法；`Arc<dyn ReadonlySessionManager>` 的方法调用不需要额外 `use`）
3. `let layers = ConfigLayerView::collect(Path::new(&cwd));`
4. `let report = render_doctor_report(checks.as_deref().unwrap_or(&[]), &layers);`
5. 追加到聊天区（与 `/changelog` 相同的四件套）：

   ```rust
   let chat = Rc::clone(&self.inner.borrow().chat_container);
   {
       let mut chat = chat.borrow_mut();
       chat.add_child(Box::new(Spacer::new()));
       chat.add_child(Box::new(DynamicBorder::default()));
       chat.add_child(Box::new(ThemedText::with_padding(
           Box::new(move || report.clone()),
           1,
           0,
       )));
       chat.add_child(Box::new(DynamicBorder::default()));
   }
   ```

6. 状态行（报告块之后，保证状态行仍在底部）：

   ```rust
   match &checks {
       Some(checks) => self.show_status(&doctor_status_line(checks)),
       None => self.show_status("doctor：宿主未提供检查快照，仅显示配置层级"),
   }
   self.request_render();
   ```

**`pub(crate) fn render_doctor_report(checks: &[Check], layers: &ConfigLayerView) -> String`**
逐字格式（全部是 `String` 拼接，不涉及 JSON 序列化）：

- 首行 `"诊断报告（只读）"`。
- 每条 check：`"\n" + status.prefix() + name + ": " + detail`；有 hint 时再拼
  `"\n       hint: " + hint`（7 个空格，与 CLI 逐字一致）。
- `checks.is_empty()` 时拼 `"\n（宿主未提供检查快照，仅显示配置层级）"`。
- `!layers.layers().is_empty()` 时拼 `"\n\n配置层级（低 → 高优先级）："`，然后每层一行：

  ```text
  \n  <source> path=<path|-> exists=<bool> keys=<n> fingerprint=<fp|-> strict=<bool> applied=<bool>
  ```

  路径用 `layer.path` 的 `to_string_lossy`，`None` 显示 `-`；`fingerprint` 取
  `layer.fingerprint.as_deref().unwrap_or("-")`。层之后逐条诊断：

  ```text
  \n    diagnostic: <code> at <key_path|(root)> (line <line>, column <column>): <message>
  ```

  `key_path` 为空时用 `(root)`。最后拼 `"\n配置指纹：" + layers.fingerprint()`。
- 结尾拼 `"\n\n汇总：{total} 项检查，{warn} 项警告，{fail} 项失败"`，`total = checks.len()`，
  `warn`/`fail` 来自 `summarize(checks)`。

**`pub(crate) fn doctor_status_line(checks: &[Check]) -> String`**：

```rust
let summary = summarize(checks);
format!("doctor：{} 项检查，{} 项失败", checks.len(), summary.fail)
```

**单测**（`#[cfg(test)] mod tests`，与实现同文件）：

1. `report_renders_every_check_and_summary`：合成 **11** 条 Check
   （8 个 `ok`、2 个带 hint 的 `warn`、1 个 `fail`，名字可用
   `version`/`terminal`/`settings.global`/`settings.project`/`models`/`session_dir`/
   `sandbox`/`logging`/`auth`/`crashes`/`config.audit`），传 `&ConfigLayerView::empty()`：
   - `starts_with("诊断报告（只读）")`；
   - 每条 check 的 `"[OK]   …"`/`"[WARN] …"`/`"[FAIL] …"` 行都在；
   - 含 `"\n       hint: "` 的两条 hint；
   - 含 `"\n\n汇总：11 项检查，2 项警告，1 项失败"`；
   - **不含** `"配置层级"`（空视图）；
   - `doctor_status_line(&checks) == "doctor：11 项检查，1 项失败"`。
2. `report_includes_live_config_layers`：`tempfile::tempdir()` + 显式
   `kiana_config::settings::ConfigPaths`（四个字段全部指向临时路径，避免依赖进程环境）：
   user 文件写 `{"theme":"dark"}`、project 的 `<cwd>/.kiana/settings.json` 写
   `{"theme":"light","doctorUnknownKey":true}`（两个文件都用 `kiana_json::stringify` 写入），
   `ConfigLayerView::collect_with_paths(&cwd, &paths)` 后 `render_doctor_report(&[], &layers)`：
   - 含 `"\n（宿主未提供检查快照，仅显示配置层级）"` 与 `"\n\n配置层级（低 → 高优先级）："`；
   - 含 `format!(" user path={} exists=true keys=1 fingerprint=sha256:", user_settings.display())`；
   - 含 `"\n  project path="` 与 `" exists=true keys=2 "`；
   - 含 `"diagnostic: unknown-field at doctorUnknownKey (line 1, column"`；
   - 含 `"\n配置指纹：sha256:"` 与 `"\n\n汇总：0 项检查，0 项警告，0 项失败"`；
   - 不含 `"[OK]"`。

### D6 分派接线（`crates/kiana-interactive/src/interactive_mode/commands/mod.rs`）

- 模块声明区在 `pub mod diff;` 与 `pub mod export_import_share;` 之间按字母序插入
  `pub mod doctor;`。
- 模块文档里的子模块列表（`auth`/`bash_compact`/`diff`/…）补上 `doctor`。
- `dispatch_submit` 在 `if text == "/settings"` 分支之后、`/scoped-models` 之前插入：

  ```rust
        if text == "/config" {
            self.show_settings_selector();
            self.clear_editor();
            return;
        }
        if text == "/doctor" {
            self.handle_doctor_command();
            self.clear_editor();
            return;
        }
  ```

- 模块文档“命令匹配顺序与参数切片长度是 TS 冻结契约”一句补注：`config`/`doctor`
  两条原生扩展固定排在 `settings` 之后。其余分派顺序不动。

### D7 集成测试（`crates/kiana-interactive/tests/interactive_mode_config_reload.rs`）

在文件末尾追加两个用例，并给 `fixture()` 的 `InteractiveModeOptions` 注入合成快照
（只新增字段，不改动既有 `terminal`/`tui_mode` 两行）：

```rust
fn doctor_checks() -> Vec<kiana_core::doctor::Check> {
    use kiana_core::doctor::Check;
    vec![
        Check::ok("version", "kiana 0.1.0"),
        Check::ok("terminal", "TERM=xterm-256color"),
        Check::ok("settings.global", "valid"),
        Check::ok("settings.project", "valid"),
        Check::ok("models", "1 provider entry configured"),
        Check::ok("session_dir", "writable"),
        Check::ok("sandbox", "none"),
        Check::ok("logging", "debug logging disabled"),
        Check::warn("auth", "no provider credentials", "run /login"),
        Check::warn("crashes", "no recent crashes", "no action needed"),
        Check::fail("config.audit", "audit directory blocked", "remove the blocker"),
    ]
}
```

`fixture()` 里加 `doctor_checks: Some(doctor_checks()),`。

`config_slash_opens_same_settings_panel`（AC26(a)，不调用 `init()`，模板是同文件的
`settings_command_mounts_the_selector`）：

```rust
#[tokio::test(flavor = "current_thread")]
async fn config_slash_opens_same_settings_panel() {
    let _theme = theme();
    common::run_local(async {
        let mut fixture = fixture().await;
        fixture.mode.test_set_editor_text("/settings");
        fixture.mode.test_dispatch_submit("/settings");
        assert_eq!(fixture.mode.test_editor_text(), "");
        assert!(fixture.mode.test_has_active_selector());
        let settings_panel = fixture.mode.test_selector_render_text();
        assert!(!settings_panel.is_empty());
        assert!(settings_panel.contains("Type to search"), "{settings_panel}");

        fixture.mode.test_set_editor_text("/config");
        fixture.mode.test_dispatch_submit("/config");
        assert_eq!(fixture.mode.test_editor_text(), "");
        assert!(fixture.mode.test_has_active_selector());
        let config_panel = fixture.mode.test_selector_render_text();
        assert_eq!(
            settings_panel.lines().collect::<Vec<_>>(),
            config_panel.lines().collect::<Vec<_>>(),
            "配置面板应与设置面板逐行一致"
        );
    })
    .await;
}
```

`doctor_slash_renders_report_and_fail_count`（AC26(b) 的接线层补充；渲染器逐字格式由 D5 的
单测负责）：

```rust
#[tokio::test(flavor = "current_thread")]
async fn doctor_slash_renders_report_and_fail_count() {
    let _theme = theme();
    common::run_local(async {
        let mut fixture = fixture().await;
        fixture.mode.test_set_editor_text("/doctor");
        fixture.mode.test_dispatch_submit("/doctor");
        assert_eq!(fixture.mode.test_editor_text(), "");
        assert_eq!(
            fixture.mode.test_last_status_message(),
            "doctor：11 项检查，1 项失败"
        );
        let rendered = fixture.mode.chat_render_text();
        assert!(rendered.contains("诊断报告（只读）"), "{rendered}");
        assert!(
            rendered.contains("[FAIL] config.audit: audit directory blocked"),
            "{rendered}"
        );
        assert!(rendered.contains("配置层级（低 → 高优先级）："), "{rendered}");
        assert!(
            rendered.contains("汇总：11 项检查，2 项警告，1 项失败"),
            "{rendered}"
        );
    })
    .await;
}
```

注意：该用例的 `ConfigLayerView::collect` 读默认路径（进程环境 + 临时 cwd），只断言上面这些
稳定子串，不断言层内容；它不是 AC 要求的“直接调用渲染函数”，D5 的两个单测才是。

### D8 报告

报告写入 `docs/plans/slices/WP03-S8b_result.md`，六节齐全（目标与结论、变更清单、验证结果、
越界与取舍说明、遗留问题、`git status --short`）。第 4 节必须写明：

- AC 的“11 项检查”与运行时 `collect_checks()` 现状 13 项的数字漂移，以及本切片按传入列表
  渲染、不硬编码；
- fixture 保持 25 项不动，测试用插入/剔除对齐；
- `/doctor` 用启动快照（不重新采集）与中文标题/英文检查行的语言口径；
- D7 的 `/doctor` 派发用例是超出 AC 的补充（AC 只要求直接调用渲染函数）。

第 5 节写明：运行时 `/doctor` 会显示 13 项检查；快照可能随会话进行而过期。

## 触点表

| 文件 | 动作 |
|---|---|
| `crates/kiana-core/src/slash_commands.rs` | 改：表 25 → 27、文档与单测同步 |
| `crates/kiana-core/tests/slash_commands.rs` | 改：两个逐字用例改为 fixture + 原生扩展对齐 |
| `crates/kiana-interactive/src/interactive_mode.rs` | 改：`InteractiveModeOptions` 新增 `doctor_checks`；第 2435 行注释同步 |
| `crates/kiana-interactive/src/interactive_mode/commands/mod.rs` | 改：`mod doctor;`、模块文档、`/config`/`/doctor` 分派 |
| `crates/kiana-interactive/src/interactive_mode/commands/doctor.rs` | 新建：渲染器、状态行、处理器、两个单测 |
| `crates/kiana-interactive/tests/interactive_mode_config_reload.rs` | 改：fixture 注入快照 + 两个集成用例 |
| `crates/kiana-coding-agent/src/app.rs` | 改：`doctor_checks` 注入一处 |
| `docs/plans/slices/WP03-S8b_result.md` | 新建：报告 |

## 本切片不做

- 不改 `builtin_slash_commands.json` fixture（TS 金样保持 25 项）。
- 不引入 tab / 新的设置面板；`/config` 与 `/settings` 必须是同一个选择器。
- 不把 `collect_checks()` 搬进 `kiana-interactive`，也不在 `/doctor` 时重新采集。
- 不改 CLI `kiana doctor` 的人类/JSON 输出，不改 `Check`/`CheckStatus` 类型。
- 不改 `schemas/`、`docs/implementation/`、`reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。

## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-interactive` 已含
  `kiana-core`、`kiana-config`、`kiana-json`、`serde_json`、`kiana-tui`、`kiana-ui-kit`、
  `tempfile`；`kiana-core` 已含 `serde_json`。任何一处出现 `Cargo.lock` 变化即为失败。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要重排无关代码。
  fmt 基线：`kiana-core` 有 3 处 `Diff in`（`src/file_lock.rs:52`、`src/file_lock.rs:108`、
  `src/lib.rs:122`），本切片**不得新增**；`kiana-interactive` 与 `kiana-coding-agent`
  必须保持零输出。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`crates/kiana-core/tests/slash_commands.rs`
  的 fixture 文件一个字节都不改；两个整表用例按 D2 改为“fixture + 原生扩展”对齐。
- 写入磁盘的 JSON 必须走 `kiana-json`：单测里写设置文件用 `kiana_json::stringify`。
  渲染报告是纯文本 `String`，允许 `format!`/`push_str`，不要序列化成 JSON。
- 单线程事件循环：`commands/doctor.rs` 只用同步代码 + `Rc`/`RefCell`，不要引入线程或 `Send` 改造；
  不新增 `spawn_local`。
- **测试不得在 `ENV_LOCK` 之外改进程环境变量**；新增测试不要调用 `std::env::set_var`。
- `/doctor` 必须保持只读：不得写、锁、创建任何配置文件或目录；配置层级只读 `ConfigLayerView::collect`。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-core/src/slash_commands.rs`
  - `crates/kiana-core/tests/slash_commands.rs`
  - `crates/kiana-interactive/src/interactive_mode.rs`
  - `crates/kiana-interactive/src/interactive_mode/commands/mod.rs`
  - `crates/kiana-interactive/src/interactive_mode/commands/doctor.rs`（新建）
  - `crates/kiana-interactive/tests/interactive_mode_config_reload.rs`
  - `crates/kiana-coding-agent/src/app.rs`
  - `docs/plans/slices/WP03-S8b_result.md`（报告本身）
- 修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-core -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-core --lib slash_commands
cargo nextest run -p kiana-core --test slash_commands
cargo nextest run -p kiana-interactive --lib doctor
cargo nextest run -p kiana-interactive --test interactive_mode_config_reload
cargo nextest run -p kiana-interactive --test interactive_mode_commands
cargo nextest run -p kiana-session --test panel_commands
cargo nextest run -p kiana-coding-agent --lib doctor
cargo fmt --check -p kiana-core
cargo fmt --check -p kiana-interactive
cargo fmt --check -p kiana-coding-agent
cargo clippy -p kiana-core
cargo clippy -p kiana-interactive
cargo clippy -p kiana-coding-agent
git diff --stat
git status --short
```

说明：

- `cargo fmt --check -p kiana-core` 的 `Diff in` 必须仍为 3 处且文件集合不变；
  `-p kiana-interactive`、`-p kiana-coding-agent` 必须零输出。
- `cargo check`/`clippy` 不得出现 error；既有 warning 可以保留，但不得新增本切片引入的 warning。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（不在本切片
  运行的测试二进制里）。如遇其他时序失败，先重试两次并如实记录；不要改测试或放宽断言。
- 新增的 `/doctor` 派发用例会读默认配置路径（进程环境 + 临时 cwd）；只断言 D7 列出的稳定子串，
  若因环境差异失败，先重试两次，仍失败则在报告第 5 节写明实际输出，**不得删断言**。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。

## 完成定义

- `BUILTIN_SLASH_COMMANDS` 为 27 项：`settings` 之后是 `config`、`doctor`，其余 25 项
  名称/描述/hint/顺序不变；模块文档与 vec 注释不再出现“25 项/24 项”的过时表述
  （`table_has_the_27_builtin_entries_in_order` 通过）。
- `crates/kiana-core/tests/slash_commands.rs` 两个整表用例通过，fixture 文件未改动
  （`git status --short` 不出现该 fixture）。
- `InteractiveModeOptions` 新增 `doctor_checks: Option<Vec<kiana_core::doctor::Check>>`；
  `app.rs` 的 Interactive 构造点注入 `collect_checks(agent_dir, session_cwd).await`；
  其余 22 个构造点不需要改动（`..Default::default()`）。
- `commands/doctor.rs` 提供 `handle_doctor_command`、`render_doctor_report`、
  `doctor_status_line`，渲染格式逐字符合 D5；两个单测通过；`/doctor` 报告进聊天区、
  `doctor：N 项检查，M 项失败` 进状态行（`show_status`，不是 `show_warning`）。
- `/config` 分派复用 `show_settings_selector()`；`config_slash_opens_same_settings_panel`
  通过，两次渲染逐行相等且含 `Type to search`。
- `doctor_slash_renders_report_and_fail_count` 通过（状态行精确等于
  `doctor：11 项检查，1 项失败`，聊天区含报告标题、FAIL 行、层级标题与汇总行）。
- `cargo nextest run -p kiana-interactive --test interactive_mode_commands` 全绿（既有 `/settings`
  用例不受影响）；`cargo nextest run -p kiana-session --test panel_commands` 全绿
  （面板命令与内置表无重名）。
- 三个 crate 的 `cargo check`/`cargo clippy` 通过；fmt 基线不退化；`Cargo.lock` 无变化。
- 报告六节齐全，第 4 节写明 D8 要求的四处取舍，第 5 节写明 13 项漂移与快照时效性。
