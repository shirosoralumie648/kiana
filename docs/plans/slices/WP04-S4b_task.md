# WP04-S4b：对象形状诊断不得凭空恢复规则（冻结契约对齐）

【上一切片已提交（e92ad173ac436b79c55dfe32195d39a84a3c1846）：test(shell): cover legacy formats, headless acceptance and diagnostics golden (WP05-S8)】

## 目标

WP04-S4 已把非法权限规则诊断化，但实现与冻结测试
`crates/kiana-permissions/tests/rule_parse.rs::display_text_with_reason_and_actions`
（该文件 :379-381）冲突：该测试要求下列三个 settings 对象**不产生任何规则**，而当前实现按
S4 任务书 D4「对象形状错误且无可用 tool 时 deny/ask 恢复 Global」各追加了一条
`PermissionRule::Tool { pattern: "*", decision: Deny }`，导致 `policy().rules` 比期望多 3 条。

本切片修订 D4 的口径并落实。修订后的决策表（**只针对对象形状错误**）：

| 情形 | 处置 |
|---|---|
| 对象内没有可用字符串 `tool`（含 `tool` 缺失、`tool` 非字符串、`tool` 为空串） | 只产出 1 条 `invalid-entry-type` 诊断，`disposition == Dropped`，**不追加任何规则**；severity：Allow → Warning，Deny/Ask → Error |
| 对象内有可用字符串 `tool`（含 `command` 分支硬编码的 `bash`） | 保持现状：deny/ask 恢复 `PermissionRule::tool(tool, decision)` + `DowngradedToToolWide`；allow → Dropped |
| 非对象条目（`42`、`null`、`true`、`["Bash"]`） | 保持现状：deny/ask 恢复 `Tool("*")` + `DowngradedToGlobal`；allow → Dropped（AC16 钉住） |
| 对象但无可识别规则字段（`{}` 等） | 保持现状：deny/ask 恢复 `Tool("*")` + `DowngradedToGlobal`；allow → Dropped（AC16 钉住） |

理由：

1. 冻结测试是硬契约：`rule_parse.rs` 不在本切片触点表，**不得修改**；只能改生产行为。
2. S4 的核心价值是「非法输入可见」，不是「尽量扩大规则范围」。
3. 无 `tool` 可依据的形状错误无法安全收窄到 Tool-wide；恢复 Global 会扩大撤防/审批范围，
   与 fail-closed 的直觉相反。丢弃并报 Error（deny/ask）比凭空全工具生效更诚实。

### 现状事实（工作区已包含 WP04-S4 全部实现，未提交）

- `crates/kiana-permissions/src/policy.rs:2275-2285`：`Err(InvalidRuleShape::EntryType { tool, message })`
  一律走 `invalid_rule_entry(..., tool, message)`；`tool == None` 时 `recover_malformed_rule`
  对 deny/ask 生成 `Tool("*")` + `DowngradedToGlobal`。
- 独立复现（Claude 已跑）：`cargo nextest run -p kiana-permissions` 共 251 项，
  250 通过，唯一失败 `rule_parse::display_text_with_reason_and_actions`
  （`left: 6 条, right: 3 条`，多出的 3 条均为 `Tool { pattern: "*", decision: Deny }`）。
- `crates/kiana-permissions/tests/rule_parse.rs:379-381` 的三个对象（逐字）：

```json
{"glob": "src/**", "actions": "read", "decision": "deny"}
{"glob": "src/**", "actions": ["read", "unknown"], "decision": "deny"}
{"domain": ["example.com"], "decision": "deny"}
```

它们分别命中 `settings_rule_shape` 的「glob actions 不是数组」「glob actions 含未知动作」
「domain 不是字符串」三个 `EntryType { tool: None, .. }` 分支。

### AC-S4b-1：冻结测试原样通过

- `cargo nextest run -p kiana-permissions` 中 `rule_parse::display_text_with_reason_and_actions`
  通过；
- `git diff -- crates/kiana-permissions/tests/rule_parse.rs` 为空（该文件零改动）。

### AC-S4b-2：无 tool 的对象形状错误被丢弃且可见

在 `crates/kiana-permissions/tests/rule_diagnostics.rs` 新增
`#[test] fn object_shape_errors_without_tool_are_dropped()`：

- 用 `engine_with(json!({"mode": "bypass", "deny": [<上面三个对象>]}), &cwd)` 建引擎；
- `engine.policy().rules.is_empty()`；
- `engine.rule_diagnostics()` **恰好 3 条**，顺序 `permissions.deny.0`、`.1`、`.2`；
- 每条 `code == "invalid-entry-type"`、`severity == RuleSeverity::Error`、
  `disposition == RuleDisposition::Dropped`；
- 每条 `raw` 非空且 `raw.chars().count() <= 200`；
- 复用文件内既有 `assert_diagnostic` 助手。

### AC-S4b-3：AC19 守恒表更新

`every_invalid_rule_produces_a_diagnostic` 的 `cases` 表：

- 既有 `("rules", json!({"glob": "src/**", "decision": "deny"}), DowngradedToGlobal)`
  → 期望改为 `Dropped`（glob 缺少 actions 数组，走 `EntryType { tool: None }`）；
- 既有 `("rules", json!({"pattern": true, "decision": "ask"}), DowngradedToGlobal)`
  → 期望改为 `Dropped`（pattern 不是字符串，走 `EntryType { tool: None }`）；
- 追加 AC-S4b-2 的三个冻结对象为 `("rules", <对象>, Dropped)` 三行；
- 守恒等式 `engine.policy().rules.len() == usize::from(disposition != Dropped)` 与末尾
  `classified`/`retained` 汇总逻辑保持不变（不得改动守恒断言，只改期望与加行）。

### AC-S4b-4：其余行为不变

- AC13、AC14、AC15、AC16、AC17 的既有断言全部原样通过，不得放宽、不得删除；
- 以下既有期望必须保持 `DowngradedToToolWide`：
  - `("rules", {"argv": [], "decision": "deny", "tool": "bash"})`
  - `("rules", {"domain": "*", "decision": "ask"})`
  - `("rules", {"command": " ", "decision": "deny"})`
  - `("rules", {"tool": "bash", "decision": "deny", "approved": true})`
  - 既有 glob 值非法循环中的 deny/ask 对象（惰性 `PathGlob` 保留）；
- 非对象条目与 `{}` 在 deny/ask 下仍为 `DowngradedToGlobal`（AC16）；
- CLI flags 段（`PermissionFlags` 的 allow/deny/ask 字符串）行为完全不变：
  空白串 allow → Dropped、deny/ask → Global（走的是 `parse_text_rule`，不是本分支）。

### 实现口径（必须严格遵循这个分支形状）

`crates/kiana-permissions/src/policy.rs` 中 `rule_from_settings_value_with_diagnostics` 的
`EntryType` 分支改为：

```rust
Err(InvalidRuleShape::EntryType { tool, message }) => {
    if let Some(tool) = tool {
        return invalid_rule_entry(
            &stringify_js_value(value),
            key_path,
            Some(decision),
            Some(tool),
            message,
        );
    }
    return RuleParseOutcome {
        rule: None,
        diagnostics: vec![synthesized_diagnostic(
            "invalid-entry-type",
            message,
            invalid_rule_severity(Some(decision)),
            RuleDisposition::Dropped,
            &stringify_js_value(value),
            key_path,
        )],
    };
}
```

硬性要求：

- **不得**修改 `recover_malformed_rule` / `invalid_rule_entry` 本身：它们仍服务非对象与 `{}`
  路径，AC16 要求那些路径继续 Global。
- **不得**修改 `settings_rule_shape` 的错误分类、`InvalidRuleShape` 定义、`settings_command_rule`。
- **不得**修改任何诊断文案（`message` 原样透传）。
- `synthesized_diagnostic` 已在同模块定义（会按字符截 200），直接复用，不要另写截断。
- 除该分支外，`policy.rs` 的其他任何行都不需要改；若发现必须改，先在结果报告「未做/偏离」
  里说明。

### 背景：为什么不是改 `recover_malformed_rule`

`recover_malformed_rule` 同时服务：

1. 非对象条目（`42`/`null`/`true`/`["Bash"]`）——AC16 要求 deny/ask Global；
2. 对象缺少可识别字段（`{}`）——AC16 要求 `ask: [{}]` 恰好 1 条 + Global Ask；
3. `parse_text_rule` 的空规则文本（`"   "`）——AC19 要求 deny/ask Global。

改动它会把上述三类一起变成 Dropped，直接破坏 AC16/AC19 的既有断言。因此只能在
`EntryType` 分支内按 `tool` 是否存在分流。

## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何改写仓库状态或历史的操作；改动留在工作区。工作区当前已包含 WP04-S4 的未提交实现，**不要回滚、不要重排、不要顺手“整理”S4 的代码**。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（`git diff -- Cargo.lock` 为空）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。基线（本机实测）：
   `cargo fmt --check -p kiana-permissions` 退出 0、0 处差异。本切片改后必须仍为 0 差异
   （`grep -c '^Diff in '` 统计）。不得运行 workspace 级 fmt。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。
   - `crates/kiana-permissions/tests/rule_parse.rs` **零改动**（含 `display_text_with_reason_and_actions`）。
   - `crates/kiana-permissions/src/policy.rs` 内的既有 `#[cfg(test)]` 单测**不得修改**，必须原样通过
     （特别是 `malformed_rule_actions_do_not_widen_the_rule`、
     `rules_round_trip_through_settings_json`、`cli_rule_syntax_is_parsed`、
     `malformed_permissions_object_does_not_disable_the_engine`）。
   - `rule_diagnostics.rs` 只允许：改两条既有期望（见 AC-S4b-3）、追加三行 cases、追加一个新测试。
     其余既有断言逐字保留。
5. 测试不得修改进程环境变量；本切片不得调用 `std::env::set_var` / `remove_var`。
6. 落盘/诊断 JSON 继续走 `kiana-json`：`stringify_js_value` = `kiana_json::js_object::stringify`；
   `synthesized_diagnostic` 负责按字符截 200。不得引入 `serde_json::to_string` 生成诊断 raw。
7. `kiana-permissions` 保持同步、无新线程、无新锁；本切片不得改动任何锁次序或引擎字段。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在结果报告「未做/偏离」里说明理由，
   不要静默扩大范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`schemas/`；
   `docs/plans/` 只写 `WP04-S4b_result.md`（不要碰 `README.md`、`ROADMAP.md`、`slices/` 下的既有文件，
   包括 S4 的 head/tail/task/result）。
10. 新增注释全部中文；诊断 `code`、`disposition`、`key_path` 字符串保持英文。
11. **`cargo test` 不得作为验收门禁**；门禁一律用 `cargo nextest run`。
12. `cargo check` 的 `--tests` 每包只出现一次；命令退出码重定向到文件后单独 `echo $?`；
    输出贴到结果报告时保留统计行。
13. 报告必须如实：三 crate 全量中若有环境受限失败（只读目录、TCP、Bubblewrap 等），
    列出失败用例名与错误摘要，不得写成“全绿”。
14. 提交信息由 Claude 负责，你不要写任何 git 操作，也不要在报告里给提交建议之外的仓库操作。

## 触点表（只允许改这些文件）

生产代码：

| 文件 | 改动 |
|---|---|
| `crates/kiana-permissions/src/policy.rs` | 仅 `rule_from_settings_value_with_diagnostics` 的 `Err(InvalidRuleShape::EntryType { .. })` 分支：按 `tool.is_some()` 分流，`None` 分支只产 Dropped 诊断 |

测试：

| 文件 | 改动 |
|---|---|
| `crates/kiana-permissions/tests/rule_diagnostics.rs` | AC-S4b-2 新测试；AC-S4b-3 两条期望 + 三行 cases |

报告：

| 文件 | 改动 |
|---|---|
| `docs/plans/slices/WP04-S4b_result.md` | 新建，按下述六节 |

其他一切文件（含 `rule_parse.rs`、`path_glob.rs`、`rule_parse.rs` 的所有测试、`kiana-core`、
`kiana-session`、`kiana-coding-agent`、`Cargo.*`、`docs/plans/` 其他文件）**不得改动**。

## 构建与自检（按序执行，退出码落文件）

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

cargo check -p kiana-permissions --tests > /tmp/s4b_check.log 2>&1; echo $? > /tmp/s4b_check.exit
cargo nextest run -p kiana-permissions > /tmp/s4b_nextest.log 2>&1; echo $? > /tmp/s4b_nextest.exit
cargo fmt --check -p kiana-permissions > /tmp/s4b_fmt.log 2>&1; echo $? > /tmp/s4b_fmt.exit
git diff -- Cargo.lock > /tmp/s4b_lock.diff
git diff -- crates/kiana-permissions/tests/rule_parse.rs > /tmp/s4b_frozen.diff
```

期望：

- check 退出 0；
- nextest 退出 0，**整包全绿**（`kiana-permissions` 为纯逻辑 crate，不受只读目录/TCP 影响；
  当前 251 项，修复后应为 252 项附近，具体以实测为准，必须 0 失败）；
- fmt 退出 0、`grep -c '^Diff in ' /tmp/s4b_fmt.log` 为 0；
- `Cargo.lock` diff 为空；
- `rule_parse.rs` diff 为空。

## 结果报告（`docs/plans/slices/WP04-S4b_result.md`）

六节，简体中文，允许英文代码标识符：

1. **目标达成**：逐条对应 AC-S4b-1..4，贴关键断言代码/测试名。
2. **改动清单**：每个文件、每处改动、行数；`policy.rs` 贴改后分支完整代码。
3. **验证输出**：上面五条命令的退出码与关键统计行（nextest 的 `Summary` 行、fmt 计数、
   两个 diff 是否为空）。不得伪造。
4. **与 WP04-S4 任务书 D4 的偏差**：说明本切片把「无 tool → deny/ask Global」修订为
   「无 tool → Dropped」，以及为什么（冻结测试 + fail-closed 范围最小化）。
5. **未做/偏离**：无则写“无”；有任何触点表外的必要改动必须在此说明。
6. **风险**：例如 deny/ask 对象形状错误现在不再兜底为 Tool-wide/Global，依赖该兜底的
   下游（若有）需改配置；说明你的判断依据。
