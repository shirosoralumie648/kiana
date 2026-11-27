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
