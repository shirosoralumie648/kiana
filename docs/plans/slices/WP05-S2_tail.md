## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-tools` 已含
  `kiana-config`、`kiana-json`、`kiana-core`、`kiana-ext-api`、`kiana-agent-core`、
  `kiana-session-core`、`serde_json`、`indexmap`、`tempfile`（集成测试可直接用主依赖）；
  `kiana-session` 已依赖 `kiana-tools`。任何一处出现 `Cargo.lock` 变化即为失败。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要重排无关代码。
  fmt 基线：`kiana-tools` 必须零输出；`kiana-session` 有 2 处既有 `Diff in`
  （`src/agent_session/core_init.rs:120`、`src/agent_session/core_init.rs:838`），
  本切片**不得新增**，也不得顺手“修掉”这 2 处。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`tests/tool_definitions_golden.rs`
  允许把 `descriptions_are_the_verbatim_ts_texts` **改名**并更新 bash/powershell 两条
  期望串（ADR-016），其余 6 条描述断言与全部结构断言不得放宽。
- 写入磁盘的 JSON 必须走 `kiana-json`：新测试里写项目设置用
  `kiana_json::js_object::stringify`。工具 schema 本身继续用既有 `serde_json::json!`
  （与现状一致，不经磁盘）。
- 单线程事件循环：本切片不涉及 `spawn_local`/`Rc`/`RefCell`，新增测试用
  `#[tokio::test]` 即可；不要引入线程或 `Send` 改造。
- **测试不得在 `ENV_LOCK` 之外改进程环境变量**；新增测试不要调用 `std::env::set_var`。
- 本地 ops 一律显式 `create_local_bash_operations(None)`，避开本机 Bubblewrap 后端的
  NETLINK_ROUTE 问题；测试不得依赖默认沙箱路径。
- `LocalShellOperations::exec` 的 `resolve_timeout_ms` 调用与 `timeout:<秒>` 协议串
  保持原样；不得给 ops 层加默认值。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-tools/src/bash.rs`
  - `crates/kiana-tools/src/powershell.rs`
  - `crates/kiana-tools/src/index.rs`
  - `crates/kiana-tools/tests/shell_timeout.rs`（新建）
  - `crates/kiana-tools/tests/tool_definitions_golden.rs`
  - `crates/kiana-tools/tests/fixtures/tool-definitions.golden.json`
  - `crates/kiana-tools/tests/powershell.rs`
  - `crates/kiana-session/src/agent_session/builtin_tools.rs`
  - `docs/plans/slices/WP05-S2_result.md`（报告本身）
- 修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-tools -p kiana-session
cargo nextest run -p kiana-tools --test shell_timeout
cargo nextest run -p kiana-tools --test tool_definitions_golden
cargo nextest run -p kiana-tools --test bash
cargo nextest run -p kiana-tools --test powershell
cargo nextest run -p kiana-tools --test index
cargo nextest run -p kiana-tools --lib
cargo nextest run -p kiana-session --lib builtin_tools
cargo fmt --check -p kiana-tools
cargo fmt --check -p kiana-session
cargo clippy -p kiana-tools -p kiana-session
git diff --stat
git status --short
```

黄金 fixture 的“只动 4 个 path”用机器检查（不要凭肉眼）：

```bash
git show HEAD:crates/kiana-tools/tests/fixtures/tool-definitions.golden.json > /tmp/tool-definitions.base.json
jq 'del(.["bash"]["description"],
        .["bash"]["parameters"]["properties"]["timeout"]["description"],
        .["powershell"]["description"],
        .["powershell"]["parameters"]["properties"]["timeout"]["description"])' \
  crates/kiana-tools/tests/fixtures/tool-definitions.golden.json > /tmp/tool-definitions.stripped.json
jq 'del(.["bash"]["description"],
        .["bash"]["parameters"]["properties"]["timeout"]["description"],
        .["powershell"]["description"],
        .["powershell"]["parameters"]["properties"]["timeout"]["description"])' \
  /tmp/tool-definitions.base.json > /tmp/tool-definitions.base.stripped.json
cmp /tmp/tool-definitions.base.stripped.json /tmp/tool-definitions.stripped.json && echo "ONLY_EXPECTED_PATHS_CHANGED"
```

（`jq` 输出格式差异不影响结论：两个输入走同一 `jq` 过滤，`cmp` 比的是两边过滤后的字节。）

说明：

- `cargo fmt --check -p kiana-tools` 必须零输出；`-p kiana-session` 的 `Diff in` 必须仍是
  2 处且文件集合不变。
- `cargo check`/`clippy` 不得出现 error；既有 warning 可以保留，但不得新增本切片引入的
  warning。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`
  （不在本切片运行的测试二进制里）。如遇其他时序失败，先重试两次并如实记录；
  不要改测试或放宽断言。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。

## 完成定义

- `TimeoutPolicy`（`default_ms`/`max_ms`）落在 `crates/kiana-tools/src/bash.rs` 并公开
  导出到 `kiana_tools::bash`；`TimeoutPolicy::default()` = 120000/600000；
  `from_shell_settings` 对 0 / default>max / max=0 防御式回落。
- `resolve_timeout_ms_with_policy` 返回裸毫秒 `f64`：`None → default_ms`；
  非法值文案逐字 `Invalid timeout: must be a finite number of seconds`；
  超限文案逐字 `Invalid timeout: maximum is {max 秒} seconds`；`resolve_timeout_ms`
  行为不变。
- `ShellExecute::execute` 在 spawn 前把生效秒数写入 `BashExecOptions.timeout`
  （`missing_timeout_uses_default` 与 `effective_seconds_passed_to_operations` 记录到
  精确 `Some(1.0)`）；非法/超限值在 spawn 前失败，ops 调用次数为 0。
- `LocalShellOperations` 直连路径仍是“不注入默认值”（`direct_exec_keeps_no_default`）。
- schema 的 timeout 描述为 `Timeout in seconds (optional, default 120, maximum 600)`
  （默认策略），工具描述尾句为
  `Optionally provide a timeout in seconds (default 120, maximum 600).`；
  自定义 300000/600000 时描述为 `default 300`（`schema_timeout_text_uses_js_number_formatting`
  与 `shell_description_reflects_timeout_settings` 通过）。
- `crates/kiana-tools/tests/shell_timeout.rs` 的 11 个用例全部通过：
  `missing_timeout_uses_default`、`effective_seconds_passed_to_operations`、
  `resolve_uses_builtin_default`、`invalid_default_falls_back_to_builtin`、
  `fast_command_not_killed`、`direct_exec_keeps_no_default`、
  `explicit_timeout_over_max_rejected`、`max_timeout_from_settings`、
  `timeout_unit_conversion`、`invalid_timeout_text_unchanged`、`timeout_unit_compat`。
- 黄金 fixture 只变化 4 个 path（jq + cmp 输出 `ONLY_EXPECTED_PATHS_CHANGED`）；
  `tool_definitions_golden` 全部用例通过；`tests/bash.rs`、`tests/powershell.rs`、
  `tests/index.rs`、`--lib` 全部通过（既有 timeout 用例不受影响）。
- `builtin_tools.rs` 用 `get_shell_settings()` 接线：bash 与 powershell 选项都带
  `timeout_policy: Some(...)`；`cargo nextest run -p kiana-session --lib builtin_tools`
  通过。
- `cargo check`/`cargo clippy` 两个 crate 通过；fmt 基线不退化；`Cargo.lock` 无变化。
- 报告六节齐全，第 4 节写明 D9 要求的五处取舍。
