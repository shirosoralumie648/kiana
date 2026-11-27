## 硬性约束

1. **不得**执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout`；工作区
   改动留给审查者。
2. **不得**升级或新增依赖；`Cargo.lock` 必须零变化。只允许使用 workspace 既有依赖
   （`tokio`、`kiana-config`、`kiana-ext-api`、`tempfile` 等）。
3. **禁止**用 `cargo fmt` 修改任何文件；只能 `cargo fmt --check -p <crate>`。
   已知格式化基线（**改动前先各自捕获基线到文件，改动后对比不得新增 `Diff in`**）：
   - `cargo fmt --check -p kiana-session` 当前 **54 处 `Diff in` / 18 个文件**
     （`tests.rs` 8、`subagent_nested_authz.rs` 7、`nested_host.rs` 5、`nested_scope.rs` 4、
     `work_api.rs` 4 等）；`builtin_tools.rs`、`core_init.rs`、`mod.rs` **不在**其中，
     这三个文件必须保持零新增。
   - `cargo fmt --check -p kiana-tools` 当前零输出。
   - `cargo fmt --check -p kiana-core`、`-p kiana-ext-api` 当前零输出。
   捕获命令示例：`cargo fmt --check -p kiana-tools > /tmp/WP05-S3-fmt-before-tools.txt 2>&1; true`。
4. **不得**删除既有用例、不得加 `#[ignore]`、不得放宽既有断言；既有序列化逐字断言必须原样通过。
5. 测试不得在 `ENV_LOCK`（或等价锁）之外修改进程环境变量；本切片测试用
   `settings_env`（`IndexMap`）传 `HOME`，不要 `std::env::set_var`。
6. 磁盘/协议 JSON 走既有通道：本切片不新增落盘 JSON；新字段靠
   `#[serde(default, skip_serializing_if = "Vec::is_empty")]` 保持旧字节。
7. 单线程事件循环：不得引入新的 `Send` 约束破坏点；`LocalSet` 上运行。取消语义走
   `CancellationToken`，不得用轮询/超时替代。
8. 只允许改动「触点表」列出的文件；若确有额外必要，必须在报告第 5 节逐条说明理由。
9. **不得**修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、
   `docs/implementation/`、`docs/plans/`（任务书与报告除外）、`schemas/`。
10. 注释用简体中文，新增公开项必须有文档注释；错误消息/诊断 message 用英文（已逐字指定）。
11. 每个新测试都必须真实执行 shell（除纯函数用例外），不得 mock 掉命令执行路径。
12. `cargo check --tests` 的 `--tests` 只能出现一次；clippy 退出码用
    `cargo clippy ... > file 2>&1; echo $?` 单独取。

## 构建与自检

全部命令在 `/home/ctyun/code/kiana` 下执行，先导出：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把**原始输出**贴进报告：

```bash
# 1. 编译
cargo check -p kiana-core -p kiana-ext-api -p kiana-tools -p kiana-session

# 2. 新增测试
cargo nextest run -p kiana-core --test shell_spawn_args
cargo nextest run -p kiana-tools --test shell_login --test shell_snapshot
cargo nextest run -p kiana-ext-api --test tool_types --test serde_contracts

# 3. 回归测试
cargo nextest run -p kiana-tools --lib
cargo nextest run -p kiana-tools --test bash --test bash_executor --test powershell \
  --test bash_sandbox --test sandbox_outcomes --test execution_policy_gate --test shell_timeout
cargo nextest run -p kiana-core --lib
cargo nextest run -p kiana-extensions --test dispatch
cargo nextest run -p kiana-session --test agent_session_bash_persistence
cargo nextest run -p kiana-session --lib builtin_tools

# 4. 格式（只校验；与第 3 节硬约束里的基线对比）
cargo fmt --check -p kiana-core > /tmp/WP05-S3-fmt-core.txt 2>&1; echo $?
cargo fmt --check -p kiana-ext-api > /tmp/WP05-S3-fmt-ext-api.txt 2>&1; echo $?
cargo fmt --check -p kiana-tools > /tmp/WP05-S3-fmt-tools.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S3-fmt-session.txt 2>&1; echo $?

# 5. clippy
cargo clippy -p kiana-core -p kiana-ext-api -p kiana-tools -p kiana-session --all-targets > /tmp/WP05-S3-clippy.txt 2>&1; echo $?

# 6. 依赖与工作区
git diff --stat
git status --short
git diff -- Cargo.lock   # 必须为空
```

注意：`cargo nextest run -p kiana-session --lib builtin_tools` 若 nextest 不支持该
过滤写法，用 `cargo nextest run -p kiana-session --lib -E 'test(builtin_tools)'`，
报告里说明实际命令。

## 完成定义

- [ ] `cargo check` 四个 crate 全部通过，无 warning（新代码引入的 warning 必须清零）。
- [ ] `crates/kiana-core/tests/shell_spawn_args.rs` 6 个用例全绿：
      `argv_login_flag_maps_c_to_lc`、`argv_login_without_login_keeps_c`、
      `argv_login_stdin_transport_keeps_s_with_diagnostic`、
      `argv_login_without_c_token_prepends_l`、`script_compose_starts_with_source`、
      `script_compose_orders_source_prefix_command`。
- [ ] `crates/kiana-tools/tests/shell_login.rs` 3 个用例全绿（AC07）：
      `login_shell_behavior`（LOGIN/NOLOGIN 端点逐字）、
      `snapshot_failure_falls_back_to_login`（诊断恰好 1 条、content 不含）、
      `wsl_login_diagnostic`（argv 仍 `-s`、诊断恰好 1 条、命令正常执行）。
- [ ] `crates/kiana-tools/tests/shell_snapshot.rs` 9 个用例全绿（AC08 六个 + AC09 三个）：
      `snapshot_contents`（第一行/第二行逐字、全部子串命中、`!contains("export -p")`、
      0600/0700）、`snapshot_alias_from_rc`（`snapshot-alias`）、`snapshot_permissions`、
      `snapshot_creation_timeout_falls_back`（`elapsed < 2s`、文件 0、runner 1、
      诊断 `shell snapshot creation timed out after 200ms`、首个命令成功）、
      `snapshot_disabled_writes_nothing`、`snapshot_cached_across_commands`（runner 1、文件 1）、
      `missing_snapshot_recreates_once`（诊断恰好 1 条 recreation、生成次数 1→2、现存文件 1）、
      `snapshot_alias_visible`（`ll is aliased`）、`login_keeps_source_line`
      （同时含 `LOGIN` 与 `ll is aliased`）。
- [ ] `compose_shell_script` 输出以 `source '<snapshot>' 2>/dev/null || true` 开头（单引号），
      顺序 source → extglob → prefix → 用户命令。
- [ ] `BashExecOptions.login`、`BashExecResult.diagnostics`、
      `BashToolDetails.shell_diagnostics` 三处落点完成；全部 19/22/3 处字面量同步
      （数量与「字面量清单」一致；若与 grep 实测不符，以实测为准并在报告说明）。
- [ ] 既有序言化断言逐字通过；新增 serde 用例证明空字段省略与旧 JSON 兼容。
- [ ] 诊断只进 `details`，所有涉及用例都断言 `content`/`text_output` 不含诊断文本。
- [ ] `kiana-session` 的 `builtin_tools` 用例全绿：会话级快照提供者 `OnceLock` 懒构造、
      `login`/`snapshot` 注入、`sandbox` 两分支（`Some` 走 `with_sandbox` 语义、
      `None` 走 `from_env` 语义）不回归。
- [ ] 回归测试全部通过（第 3 节命令清单）。
- [ ] `cargo fmt --check` 与基线一致（只允许既有 `Diff in` 数量不变；`kiana-tools`、
      `kiana-core`、`kiana-ext-api` 零输出；`kiana-session` 不超过 54 处且
      `builtin_tools.rs`/`core_init.rs`/`mod.rs` 不新增）。
- [ ] `cargo clippy` 通过，无新增 warning。
- [ ] `git diff -- Cargo.lock` 为空。
- [ ] 报告 `docs/plans/slices/WP05-S3_result.md` 包含：
      1. 改动摘要（按文件）；
      2. 实现要点（状态机、诊断矩阵、脚本组装、接线）；
      3. 测试结果原始输出（第 2 节命令清单）；
      4. **取舍说明**：计划口径 18/20 处字面量 vs 实际 19/22/3；AC09(b)
          「文件计数 1 → 2」按生成次数验收的解释；`commandPrefix` 仍由
          `ShellExecute` 持有的理由；快照产物为 Kiana 自创恢复脚本的格式说明；
          `shell_argv` 与 TS `getSpawnArgs` 的差异（D11）；stdin 传输不 compose；
          `BashExecOptions` 文档注明仅 bash 有意义；
          `kiana-session` fmt 基线 54 处/18 文件（计划任务书写 2 处是旧口径错误）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
