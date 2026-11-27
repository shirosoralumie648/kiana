## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（`git diff -- Cargo.lock` 为空）。
3. 禁止用 `cargo fmt` 修改既有文件，只能 `cargo fmt --check`。改动前基线（本机实测，2026-11-28）：
   - `cargo fmt --check -p kiana-permissions` 退出 0、0 处差异；
   - `cargo fmt --check -p kiana-coding-agent` 退出 0、0 处差异；
   - `cargo fmt --check -p kiana-session` 退出 1、**54 处差异、18 个文件**（既有基线，其中 `src/agent_session/core_init.rs` 2 处属基线）。
   本切片在 `kiana-permissions` 与 `kiana-coding-agent` 的所有改动（含新增测试）必须保持 0 差异；`kiana-session` 的改动不得让差异总数超过 54 或文件数超过 18。统计命令：`grep -c '^Diff in '`，按文件聚合 `grep '^Diff in ' <log> | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l`。报告里贴改后计数。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。**只允许改触点表内的既有测试文件**（`rule_diagnostics.rs`、`permissions_integration.rs`、`args.rs`、`permission_cli.rs`、`golden/help.txt`），且只做**追加**或最小必要修改；`policy.rs`、`rule_parse.rs`、`path_glob.rs` 内的既有 `#[cfg(test)]` 单测**不得修改**，必须原样通过。特别地：
   - `policy.rs::malformed_rule_actions_do_not_widen_the_rule` 依赖 `rule_from_settings_value` 对 `path` 形状的 `actions: "write"` **保持宽容**（返回规则、不匹配任何动作）。新诊断不覆盖 path 形状的 actions 类型错误。
   - `policy.rs::rules_round_trip_through_settings_json` 要求 `to_settings_value` → `rule_from_settings_value` 往返后 `policy().rules` 与原规则**完全相等**；对象解析必须复用既有构造路径（`PermissionRule::command/path/tool/exact_command` + `with_reason`），不得改变任何字段。
   - `policy.rs::cli_rule_syntax_is_parsed` 要求 `parse_cli_rule("   ", Allow)` 仍为 `None` 且不 panic。
   - `policy.rs::malformed_permissions_object_does_not_disable_the_engine` 要求非对象 `permissions: 5` 仍启用 default 引擎。
5. 测试不得在 `ENV_LOCK` 之外修改进程环境变量；本切片新增用例**一律不得调用 `std::env::set_var` / `remove_var`**。`permission_cli.rs` 的进程级测试通过 `Command::env_clear()` + 显式环境变量构造子进程，属既有 `cli_smoke.rs` 模式，允许。
6. 落盘/协议 JSON 走 `kiana-json`：settings 对象条目的 `raw` 用 `kiana_json::js_object::stringify` 后按字符截 200；不得用 `serde_json::to_string` 生成写盘/诊断 JSON，不得使用 `sort_js_keys`（会改变既有键序）。
7. 保持单线程 `LocalSet` 语义：会话相关新增代码不得引入线程；取消仍用 `CancellationToken`（本切片无新增异步取消逻辑）。`kiana-permissions` 保持同步。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告「未做/偏离」里说明理由，不要静默扩大范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`schemas/`；`docs/plans/` 只写 `WP04-S4_result.md`（不要碰 `README.md`、`ROADMAP.md`、`slices/` 下的既有文件）。
10. 新增注释/文档全部中文；`Display`/`summary()` 的 key_path、code、disposition 字符串保持英文；CLI 既有英文文案（`Invalid --allow rule "..."`、`--deny requires a rule value`）逐字保留。
11. **`cargo test` 不得作为验收门禁**；门禁一律用 `cargo nextest run`。新增测试必须能在 nextest 下独立通过。
12. `cargo check` 的 `--tests` 每包只出现一次；clippy/fmt 的退出码重定向到文件后单独 `echo $?`。
13. 严格保持锁次序：`policy` → `rule_keys` → `glob_diagnostics` → `parse_diagnostics`。`rule_diagnostics()` 只克隆后两者，不取 `policy` 写锁；`normalize_updated_rules` 先克隆 `rule_keys` 并释放锁，再锁 `glob_diagnostics`。不得在持 `glob_diagnostics` 锁时再锁 `parse_diagnostics`（改为传入只读切片）。
14. `settings_config_diagnostics()` 返回类型保持 `Vec<String>`；`apply_cli_permission_overrides` 的调用点必须把返回值并入既有诊断汇总，不得只打印。

## 触点表（只允许改这些文件）

生产代码：

| 文件 | 改动 |
|---|---|
| `crates/kiana-permissions/src/rule_parse.rs` | 新增 `RuleDiagnostic::summary()`；其余不动 |
| `crates/kiana-permissions/src/path_glob.rs` | 新增 `pub(crate) fn is_unparsed()`（紧挨 `is_compiled`） |
| `crates/kiana-permissions/src/policy.rs` | `PermissionFlags.ask`；引擎字段/构造/`rule_diagnostics()`；`rule_from_settings_value_with_diagnostics`；`settings_engine` 判定；`apply_flags`；`normalize_*` 传 keys |
| `crates/kiana-session/src/agent_session/core_init.rs` | 引擎诊断并入 `config_diagnostics`（hooks extend 之前、按 strict key_path 去重） |
| `crates/kiana-session/src/agent_session/setup.rs` | `session_config_diagnostics` 用 `cwd` 建引擎并追加诊断 |
| `crates/kiana-session/src/agent_session/permissions_api.rs` | 仅更新 doc 注释 |
| `crates/kiana-coding-agent/src/cli/args.rs` | 新增 `permission_ask`、`--ask` 分支、`--allow/--deny` 改 `parse_rule_spec` 判定、help 行 |
| `crates/kiana-coding-agent/src/app.rs` | `permission_flags_from_args` 补 `ask`；`apply_cli_permission_overrides` 返回诊断并并入汇总 |

测试与夹具：

| 文件 | 改动 |
|---|---|
| `crates/kiana-permissions/tests/rule_diagnostics.rs` | 追加 AC13/14/15/16/19 五个测试；保留 `raw_is_truncated` |
| `crates/kiana-session/tests/permissions_integration.rs` | 追加 `malformed_permission_rule_is_reported` |
| `crates/kiana-coding-agent/tests/args.rs` | 扩展 `invalid_permission_rule_is_an_error`；新增 `--ask` 断言 |
| `crates/kiana-coding-agent/tests/permission_cli.rs` | `flags_from_args` 补 `ask`；`parses_all_permission_flags` 补 `--ask`；追加进程级 `invalid_permission_rule_exits_1_in_print_mode` |
| `crates/kiana-coding-agent/tests/golden/help.txt` | 在 `--deny <rule>` 后加 `--ask <rule>` 一行 |

报告：`docs/plans/slices/WP04-S4_result.md`。

明确不动：`kiana-permissions/src/lib.rs`（`summary()` 是方法、`is_unparsed` 是 `pub(crate)`，预计无需导出；若编译确需，先在报告说明）、`kiana-interactive/**`（S6）、`kiana-resources/**`（S6）、`tests/common/**`、`tests/session_support/**`、`tests/cli_smoke.rs`（只作 helper 模板参考）。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo build -p kiana-env
cargo check -p kiana-permissions --tests
cargo check -p kiana-session --tests
cargo check -p kiana-coding-agent --tests

# 选择器自检（匹配数必须 > 0）
cargo nextest list -p kiana-permissions --test rule_diagnostics
cargo nextest list -p kiana-session --test permissions_integration -E 'test(malformed_permission_rule_is_reported)'
cargo nextest list -p kiana-coding-agent --test args -E 'test(invalid_permission_rule_is_an_error)'
cargo nextest list -p kiana-coding-agent --test permission_cli -E 'test(invalid_permission_rule_exits_1_in_print_mode)'

# 新增验收（必须用 nextest）
cargo nextest run -p kiana-permissions --test rule_diagnostics
cargo nextest run -p kiana-session --test permissions_integration
cargo nextest run -p kiana-coding-agent --test args
cargo nextest run -p kiana-coding-agent --test permission_cli

# 既有回归（不修改，只跑）
cargo nextest run -p kiana-permissions
cargo nextest run -p kiana-session --test config_single_source
cargo nextest run -p kiana-coding-agent --test cli_smoke

# 全量（三 crate；已知时序 flake 允许重试两次并注明）
cargo nextest run -p kiana-permissions -p kiana-session -p kiana-coding-agent

# 诊断通道口径
rg "Ignored malformed" crates | tee /tmp/wp04-s4-ignored.txt | wc -l   # 期望 3，全部在 kiana-interactive
rg -n "parse_cli_rule\(" crates --glob '*.rs' | tee /tmp/wp04-s4-parse-cli.txt

# 依赖面与格式
git diff -- Cargo.lock
cargo fmt --check -p kiana-permissions > /tmp/wp04-s4-fmt-perm.txt 2>&1; echo $?
cargo fmt --check -p kiana-coding-agent > /tmp/wp04-s4-fmt-agent.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/wp04-s4-fmt-session.txt 2>&1; echo $?
grep -c '^Diff in ' /tmp/wp04-s4-fmt-session.txt
grep '^Diff in ' /tmp/wp04-s4-fmt-session.txt | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l

# clippy：开工前先记录基线，收尾逐行 diff
cargo clippy -p kiana-permissions -p kiana-session -p kiana-coding-agent --all-targets --message-format=short 2>&1 | grep -E 'warning:|error:' | sort | uniq -c > /tmp/wp04-s4-clippy-baseline.txt
# ……改代码与测试……
cargo clippy -p kiana-permissions -p kiana-session -p kiana-coding-agent --all-targets --message-format=short 2>&1 | grep -E 'warning:|error:' | sort | uniq -c > /tmp/wp04-s4-clippy-after.txt
diff /tmp/wp04-s4-clippy-baseline.txt /tmp/wp04-s4-clippy-after.txt

# 工作区
git diff --stat
git status --short
find crates -name '*.snap.new'
```

已知环境限制：`kiana-session` 的个别用例依赖 bwrap；若出现 `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`，用 `KIANA_SANDBOX=landlock` 补充复跑并在报告注明，不得修改用例绕过。已知时序 flake 重试两次，仍失败如实报告。

## 完成定义

- [ ] `RuleDiagnostic::summary()` 落地：空 `key_path` 输出 `"{code}: {message}"`，非空输出 `"{key_path}: {code}: {message}"`；`Display` 仍为 `"{key_path}: {message}"`。
- [ ] `PermissionEngine::rule_diagnostics() -> Vec<RuleDiagnostic>` 公开、可重复调用、顺序 = parse 诊断（发现序）+ glob 编译诊断（规则序）；`PathGlobPattern::is_unparsed()` 落地并在 unparsed 规则上跳过编译期重复诊断（同 key_path + 同 code 判重；仍 `set_compiled(invalid)` 保持 fail-closed）。
- [ ] `PermissionFlags` 有 `ask: Vec<String>`；`from_settings_and_flags` 空判定含 `ask`；全仓 `PermissionFlags` 字面量编译通过（9 处，只有 `app.rs::permission_flags_from_args` 与 `permission_cli.rs::flags_from_args` 是全字段字面量）。
- [ ] `settings_engine` 的「无配置」判定含 `parse_diagnostics.is_empty()`、三个数组键与三个边界键；`off` 的 `Some(None)` 保持。
- [ ] `rule_from_settings_value_with_diagnostics` 按任务书 D4 决策表实现；`rule_from_settings_value` 薄壳保留且行为不变（既有单测通过）。
- [ ] `apply_flags` 对 allow/deny/ask 全部走 `parse_rule_spec`，诊断入 `parse_diagnostics`，规则入 policy 时 `rule_keys` 同步补 `None`；空白串按 D5 合成诊断。
- [ ] `crates/kiana-permissions/tests/rule_diagnostics.rs` 恰有 6 个测试：`raw_is_truncated`、
      `diagnostics_have_key_path_code_and_disposition`（AC13）、
      `invalid_deny_ask_downgrade_to_action_tool_wide`（AC14，`"mode":"workspace"`）、
      `invalid_allow_is_dropped_and_never_grants`（AC15，`"mode":"workspace"`）、
      `entry_type_and_decision_errors`（AC16，bypass 观察）、
      `every_invalid_rule_produces_a_diagnostic`（AC19，守恒，仅 parse 阶段失败输入）。
- [ ] AC13 逐条断言（1 条、key_path=`permissions.deny.0`、code=`unbalanced-bracket`、Error、DowngradedToToolWide、raw 含原串且 ≤200、Display 前缀、两次调用相等）全部落地。
- [ ] AC14 断言：read/ls/grep/find 越界全部 Deny；write 非 Deny；bash Ask；web_fetch Deny；三条诊断 code/disposition/key_path 精确。
- [ ] AC15 断言：三条 dropped/Warning；三处请求均非 Allow；无 Tool-wide Allow。
- [ ] AC16 七个场景全部落地，`ask:[{}]` 恰 1 条 `invalid-entry-type`，`rules:["Bash"]` 为 `invalid-entry-type` + Dropped/Error，deny+`decision:"allow"` 仍 Deny。
- [ ] AC17：`permissions_integration.rs::malformed_permission_rule_is_reported` 通过（含 `permissions.deny.0` 与 `unbalanced-bracket`）；`args.rs::invalid_permission_rule_is_an_error` 扩展且旧精确文案断言保留；`permission_cli.rs::invalid_permission_rule_exits_1_in_print_mode` 进程级退出 1、stderr 含原规则、不挂起；`--ask` 合法值不报错并进引擎。
- [ ] AC19：每个非法输入至少 1 条诊断；守恒等式成立；严重度只有 Error/Warning；`kiana-permissions` 与 `kiana-session` 内 `Ignored malformed` 零命中（`kiana-interactive` 3 处属 S6，报告说明）；`rg -n "parse_cli_rule\(" crates --glob '*.rs'` 生产命中只剩 `policy.rs` 薄封装定义（报告列出全部命中并解释）。
- [ ] `--ask` 进入 help 且 `tests/golden/help.txt` 同步；`--ask requires a rule value` 缺值分支有测试或报告说明（若仅由 `--allow` 同构覆盖，说明即可）。
- [ ] 新增验收 4 条 nextest 命令全部通过；`config_single_source`、`cli_smoke` 回归通过；三 crate 全量零失败（已知 flake 重试后通过并注明）。
- [ ] `kiana-permissions` / `kiana-coding-agent` fmt 零差异；`kiana-session` fmt 差异不超过 54 处/18 文件；clippy 与开工基线逐行一致；`Cargo.lock` 零差异；`find crates -name '*.snap.new'` 为空。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；未修改既有 `#[cfg(test)]` 单测；新增注释为中文。
- [ ] `docs/plans/slices/WP04-S4_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（逐用例列出关键断言结论，AC13–AC19 一一对应）；
      3. 回归与自检的原始命令与结果（fmt 计数、clippy 基线 diff、`rg` 命中清单、`Cargo.lock`）；
      4. 与任务书的偏差（逐条理由；**必须覆盖「与 plan 的已知偏差」第 1–6 条**：interactive 3 处属 S6、skills 属 S6、`off` 层丢弃、非对象 permissions 不新增诊断、settings_engine doc 漂移、args 既有文案保留）；
      5. 未做/偏离（如有，逐条理由；若发现并修复了产品缺陷单列）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
