# WP07-S7 结果报告

## 1. 目标达成

AC24 将 reload 后的自动信任候选判定提取为 `auto_trust_candidate`。只有覆盖值为 `None` 且项目没有需要信任的资源时，才返回传入的 cwd 字符串。函数不规范化返回值，也不读取信任存储。`Some(true)` 和 `Some(false)` 均在资源检查前短路。

| 单测场景 | 预期与结果 |
| --- | --- |
| 空目录，覆盖为 `None` | 返回 `Some(cwd)`。输入末尾带 `/.`，断言返回值与输入逐字相等。 |
| 仅有 `.kiana/agents/x.md`，覆盖为 `None` | 返回 `None`。 |
| 仅有 `AGENTS.md`，覆盖为 `None` | 返回 `None`。 |
| 空目录，覆盖为 `Some(false)` | 返回 `None`。 |

AC25 提取 `format_untrusted_project_banner()`，逐字断言原英文文案，并检查无换行和 ANSI 转义起始字符。生产文案仅插入 `CONFIG_DIR_NAME`。渲染继续使用原来的信任与资源判定、`Spacer` 条件、`ThemeColor::Warning` 和 `(1, 0)` padding。复跑 AC18 既有九行决策表通过，其中交互模式预期为 `false`。

`should_resolve_project_trust` 等于「覆盖为 `None` 且缓存为 `None` 且有需要信任的资源」。到达末支时，第一个分支给出 `should_resolve_project_trust == false`，随后两个分支已经排除存在缓存或显式覆盖的情况。代入两个 `None` 后，该判定等于 `has_trust_requiring_resources`，因此后者在此处必为 `false`。原表达式的 `!has_trust_requiring_resources` 为 `true`，`||` 短路后跳过右侧的 `trust_store.get(&cwd)`。删除右侧读取并保留左侧条件，当前可达路径仍恒为 `true`。资源加载回调继续使用 `captures.trust_store`。

信任 e2e 命中 8 条，`regressions_gate_fixes` 的 4 条通过。`product_e2e` 的 4 条均在绑定 mock provider 端口时被沙箱拒绝，对应产品行为未得到本次 e2e 验证。两个新增单测、AC18 和两个 reload 测试二进制均通过。

## 2. 改动清单

下表使用改动后行号，源文件增删数来自 `git diff --numstat`。

| 文件 | 位置 | 增删 | 内容 |
| --- | --- | --- | --- |
| `crates/kiana-coding-agent/src/cli/project_trust.rs` | 50、110–117、445–486 | +51 / −0 | 引入资源判定函数，提取候选判定并新增四场景单测。 |
| `crates/kiana-coding-agent/src/app.rs` | 721–724、2311–2314 | +7 / −8 | 用模块限定路径调用候选判定，删除不可达的信任存储读取，说明分支不变量。 |
| `crates/kiana-interactive/src/interactive_mode/render.rs` | 507、2100–2122 | +25 / −9 | 提取 banner 文案，新增逐字断言。 |
| `docs/plans/slices/WP07-S7_result.md` | 1–184 | +184 / −0 | 记录本切片改动、实测结果及偏差。 |

```rust
/// reload 后可自动持久化信任的候选 cwd。
///
/// 只有用户没有显式覆盖、且当前项目没有需要信任的资源时才给值；为 `None` 时
/// reload 后不会自动写入信任。`cwd` 原样返回，不做规范化。
pub fn auto_trust_candidate(project_trust_override: Option<bool>, cwd: &str) -> Option<String> {
    (project_trust_override.is_none() && !has_trust_requiring_project_resources(cwd))
        .then(|| cwd.to_string())
}

/// 交互模式启动时的未受信项目 banner 文案（`renderProjectTrustWarningIfNeeded`）。
pub(crate) fn format_untrusted_project_banner() -> String {
    format!(
        "This project is not trusted. Project {} resources and packages are ignored. Use /trust to save a trust decision, then restart kiana.",
        kiana_core::config::CONFIG_DIR_NAME
    )
}
```

## 3. 验证输出

构建和测试使用 `RUSTC_WRAPPER=` 与 `CARGO_TARGET_DIR=/data/cargo-target`。开工分支指针为 `e047a89063486c5d25f5866e1ee03ed08a57bc7e`。

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `cargo check -p kiana-coding-agent -p kiana-interactive` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 13.39s`` |
| `cargo clippy -p kiana-coding-agent -p kiana-interactive`（开工） | 0 | coding-agent 2 条、interactive 7 条告警，耗时 0.64s。 |
| `cargo clippy -p kiana-coding-agent -p kiana-interactive`（最终） | 0 | coding-agent 2 条、interactive 7 条告警，耗时 3.60s。两轮告警内容一致。 |
| `cargo fmt --check -p kiana-coding-agent -p kiana-interactive`（开工） | 0 | 无输出。 |
| `cargo fmt --check -p kiana-coding-agent -p kiana-interactive`（最终） | 0 | 无输出。 |

AC24，退出 0。

```text
$ cargo nextest run -p kiana-coding-agent -E 'test(auto_trust_candidate_requires_no_trust_requiring_resources)'
Starting 1 test across 35 binaries (590 tests skipped)
PASS [   0.015s] (1/1) kiana-coding-agent cli::project_trust::tests::auto_trust_candidate_requires_no_trust_requiring_resources
Summary [   0.016s] 1 test run: 1 passed, 590 skipped
```

信任 e2e，退出 100。

```text
$ cargo nextest run -p kiana-coding-agent -E 'test(/trust_store_read_error_aborts_startup_instead_of_warning|trust_store_write_error_aborts_startup|untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode|approve_flag_loads_project_instructions_without_warning|no_approve_overrides_stored_trust_true|help_and_list_models_never_print_the_untrusted_warning|approve_flag_skips_corrupt_trust_store|agents_only_project_reads_trust_store_and_aborts_on_corrupt_file/)'
Starting 8 tests across 35 binaries (583 tests skipped)
PASS [   1.126s] (5/8) kiana-coding-agent::regressions_gate_fixes trust_store_write_error_aborts_startup
PASS [   1.197s] (6/8) kiana-coding-agent::regressions_gate_fixes agents_only_project_reads_trust_store_and_aborts_on_corrupt_file
PASS [   1.261s] (7/8) kiana-coding-agent::regressions_gate_fixes trust_store_read_error_aborts_startup_instead_of_warning
PASS [   1.299s] (8/8) kiana-coding-agent::regressions_gate_fixes approve_flag_skips_corrupt_trust_store
Summary [   1.300s] 8 tests run: 4 passed, 4 failed, 583 skipped
error: test run failed
```

下列四条均为**已知环境限制**。各用例的完整 stderr 如下。

```text
thread 'no_approve_overrides_stored_trust_true' (4355) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

thread 'untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode' (4353) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

thread 'help_and_list_models_never_print_the_untrusted_warning' (4359) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

thread 'approve_flag_loads_project_instructions_without_warning' (4357) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

AC18，退出 0。

```text
$ cargo nextest run -p kiana-coding-agent -E 'test(should_warn_untrusted_project_follows_the_decision_table)'
Starting 1 test across 35 binaries (590 tests skipped)
PASS [   0.011s] (1/1) kiana-coding-agent cli::project_trust::tests::should_warn_untrusted_project_follows_the_decision_table
Summary [   0.013s] 1 test run: 1 passed, 590 skipped
```

任务书 interactive 定向组，退出 0。

```text
$ cargo nextest run -p kiana-interactive -E 'test(/formats_untrusted_project_banner_verbatim|interactive_mode_reload|interactive_mode_config_reload/)'
Starting 1 test across 52 binaries (1006 tests skipped)
PASS [   0.021s] (1/1) kiana-interactive interactive_mode::render::tests::formats_untrusted_project_banner_verbatim
Summary [   0.025s] 1 test run: 1 passed, 1006 skipped
```

两个 reload 名称是集成测试二进制名。按二进制名补跑覆盖 16 条用例，退出 0。

```text
$ cargo nextest run -p kiana-interactive -E 'binary(=interactive_mode_reload) | binary(=interactive_mode_config_reload)'
Starting 16 tests across 2 binaries (50 binaries skipped)
Summary [   2.029s] 16 tests run: 16 passed, 0 skipped
```

两条 `grep -c` 的实际输出如下。第一条退出 0，第二条因零匹配退出 1。

```text
$ grep -c 'auto_trust_candidate' crates/kiana-coding-agent/src/app.rs
1
$ grep -c '!has_trust_requiring_project_resources(&session_cwd)' crates/kiana-coding-agent/src/app.rs
0
```

`git diff --stat -- Cargo.toml Cargo.lock schemas` 退出 0，无输出。另查根及各 crate 的 `Cargo.toml` 与 `Cargo.lock`，退出 0，无输出。`git diff --check` 退出 0，无输出。

开工和收尾的 `git diff --name-only` 均退出 0。收尾实际输出如下，末尾 10 个已跟踪路径来自开工快照。

```text
crates/kiana-coding-agent/src/app.rs
crates/kiana-coding-agent/src/cli/project_trust.rs
crates/kiana-interactive/src/interactive_mode/render.rs
docs/plans/README.md
docs/plans/ROADMAP.md
docs/plans/plan/00-MASTER-PLAN.md
docs/plans/plan/WP09-plan-todo-ask.md
docs/plans/plan/WP11-memory.md
docs/plans/plan/WP12-work-multiagent.md
docs/plans/plan/WP17-mcp-governance.md
docs/plans/plan/v2/WP15-commands-tui.v2.md
docs/plans/plan/v2/WP21-control-plane-protocol.v2.md
docs/plans/plan/v2/WP22-desktop-mvp.v2.md
```

开工和收尾的 `git status --porcelain` 均退出 0。开工 54 条，含 10 条已跟踪修改和 44 条未跟踪路径。收尾 58 条，含 13 条已跟踪修改和 45 条未跟踪路径。无条目移除，实际新增条目如下，未出现 `*.snap.new`。

```text
 M crates/kiana-coding-agent/src/app.rs
 M crates/kiana-coding-agent/src/cli/project_trust.rs
 M crates/kiana-interactive/src/interactive_mode/render.rs
?? docs/plans/slices/WP07-S7_result.md
```

## 4. 与任务书的偏差

- 在 `app.rs` 显式导入函数名并直接调用，会使命名出现两次。采用模块限定调用满足仅调用点命中一次的验收判据，原导入块和注释保留。
- 末支使用 `!has_trust_requiring_resources`，它在当前分支结构下恒为 `true`。首次使用字面量 `true` 的 clippy 退出 0，但 coding-agent 的告警从 2 条增为 3 条，新增 `clippy::manual_unwrap_or`。保留原短路条件，使前三个分支、告警基线和当前行为均得以保留。若将来判定条件变化使含信任资源的项目进入末支，保留的条件仍会给出未受信结论。
- 全局文件差异包含开工已有的 10 个已跟踪改动。按开工快照计算的新增差异仅含本切片的三个源文件。
- 按任务书原样运行 interactive 过滤式后，补跑了两个 reload 二进制。信任 e2e 有四条受已知端口绑定限制影响，见第 3 节。

## 5. 未做/偏离

- S8 的文档更新、AC09 回归和七 crate 全量门禁留给 S8。
- 四个受沙箱端口限制的 `product_e2e` 用例仍待在允许绑定本地测试端口的环境中复验。此处仅记录该建议。

## 6. 风险

- `app.rs` 的单次命中要求约束该文件的导入方式和注释用词。增加同名导入、注释或字符串会使命中数超出 1。
- banner 测试刻意写死 `.kiana`，依赖 `CONFIG_DIR_NAME` 的当前值。未来修改目录名或文案时，测试会要求显式确认变更。
- 死分支的等价性依赖当前 `should_resolve_project_trust` 定义和分支顺序。未来变更该定义或新增分支时，需要重审末支是否仍能据此决定信任，以及何时应读取存储。
